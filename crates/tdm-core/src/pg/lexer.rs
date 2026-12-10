//! PostgreSQL 덤프(td-export SQL)용 lexer 와 문장 나누기. MySQL lexer 와 별개다.
//! 위치는 모두 바이트 단위이고, `tokens()` 는 입력의 모든 바이트를 빈틈없이 덮는다.
//! 생성 DDL 의 안전 검사(`pg/ddl/guard.rs`)와 파서가 이 인용 경계에 기댄다 — 문자열·달러 인용·인용 식별자·주석의 범위를
//! PG·psql 렉서와 같게 둔다. 같게 읽지 못하는 꼴(문자열 이어 쓰기, 숫자에 붙은 이름 글자)은 흉내 내지 않고
//! `has_unsafe_form` 으로, psql 이 문장 끝으로 보지 않는 `;` 는 `psql_holds_open` 으로 찾아 거부한다. 바꿀 때는 가드 시험을 함께 본다

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Comment,
    Statement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanItem {
    pub kind: ItemKind,
    pub text: String,
    /// 첫 글자의 1-기준 줄 번호
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
    pub items: Vec<ScanItem>,
    /// 문자열·인용 식별자·달러 인용·블록 주석 안에서 입력이 끝났거나, 서버가 앞 문자열로 이어 읽는 `'…'` 가 있다 — 어느 쪽이든
    /// 서버와 문장 경계가 다를 수 있다
    pub unterminated: bool,
    /// 마지막 문장이 `;` 없이 끝났다
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Word,
    QuotedIdent,
    String,
    DollarString,
    Number,
    Punct,
    Operator,
    Comment,
    Space,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
}

const OPERATOR_CHARS: &[u8] = b"+-*/<>=~!@#%^&|`?:";

fn is_word_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_word_part(b: u8) -> bool {
    is_word_start(b) || b.is_ascii_digit() || b == b'$'
}

/// `'` 로 시작하는 문자열의 끝(exclusive)과 닫혔는지. `escapes` 면 `\x` 를 건너뛴다 (E'…')
fn scan_quoted(b: &[u8], open: usize, quote: u8, escapes: bool) -> (usize, bool) {
    let mut i = open + 1;
    while i < b.len() {
        match b[i] {
            b'\\' if escapes => i += 2,
            c if c == quote => {
                if b.get(i + 1) == Some(&quote) {
                    i += 2;
                } else {
                    return (i + 1, true);
                }
            }
            _ => i += 1,
        }
    }
    (b.len(), false)
}

/// `$$` 또는 `$tag$` 여는 표지의 길이. `$1` 같은 것은 None.
/// 태그 글자는 PG·psql 과 같다: `dolq_start [A-Za-z\200-\377_]`, `dolq_cont [A-Za-z\200-\377_0-9]`
fn dollar_tag_len(b: &[u8], at: usize) -> Option<usize> {
    let mut i = at + 1;
    if b.get(i) == Some(&b'$') {
        return Some(2);
    }
    if !b
        .get(i)
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_' || *c >= 0x80)
    {
        return None;
    }
    while b
        .get(i)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c >= 0x80)
    {
        i += 1;
    }
    (b.get(i) == Some(&b'$')).then_some(i + 1 - at)
}

fn scan_block_comment(b: &[u8], at: usize) -> (usize, bool) {
    let mut depth = 0usize;
    let mut i = at;
    while i < b.len() {
        if b[i..].starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else if b[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return (i, true);
            }
        } else {
            i += 1;
        }
    }
    (b.len(), false)
}

fn scan_number(b: &[u8], at: usize) -> usize {
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let mut i = digits(at);
    if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i = digits(i + 1);
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        if b.get(i + 1 + sign).is_some_and(u8::is_ascii_digit) {
            i = digits(i + 1 + sign);
        }
    }
    i
}

fn scan_operator(b: &[u8], at: usize) -> usize {
    let mut i = at;
    while i < b.len() && OPERATOR_CHARS.contains(&b[i]) {
        // 연산자 문자열 속에서도 주석 시작은 연산자가 아니다
        if i > at && (b[i..].starts_with(b"--") || b[i..].starts_with(b"/*")) {
            break;
        }
        i += 1;
    }
    i
}

/// 토큰으로 나누고, 닫히지 않은 채 끝났는지 함께 돌려준다
fn lex(s: &str) -> (Vec<Token>, bool) {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut unterminated = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let (kind, end) = if c.is_ascii_whitespace() {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            (TokenKind::Space, j)
        } else if b[i..].starts_with(b"--") {
            // PG·psql 처럼 `\r` 에서도 끝난다 (non_newline [^\n\r])
            let j = b[i..]
                .iter()
                .position(|&x| x == b'\n' || x == b'\r')
                .map_or(b.len(), |p| i + p);
            (TokenKind::Comment, j)
        } else if b[i..].starts_with(b"/*") {
            let (j, closed) = scan_block_comment(b, i);
            unterminated |= !closed;
            (TokenKind::Comment, j)
        } else if c == b'\'' {
            let (j, closed) = scan_quoted(b, i, b'\'', false);
            unterminated |= !closed;
            (TokenKind::String, j)
        } else if matches!(c, b'e' | b'E') && b.get(i + 1) == Some(&b'\'') {
            let (j, closed) = scan_quoted(b, i + 1, b'\'', true);
            unterminated |= !closed;
            (TokenKind::String, j)
        } else if c == b'"' {
            let (j, closed) = scan_quoted(b, i, b'"', false);
            unterminated |= !closed;
            (TokenKind::QuotedIdent, j)
        } else if c == b'$'
            && let Some(n) = dollar_tag_len(b, i)
        {
            let tag = &b[i..i + n];
            match b[i + n..].windows(n).position(|w| w == tag) {
                Some(p) => (TokenKind::DollarString, i + n + p + n),
                None => {
                    unterminated = true;
                    (TokenKind::DollarString, b.len())
                }
            }
        } else if c == b'$' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let mut j = i + 1;
            while b.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            (TokenKind::Number, j)
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            // `.5` 는 앞의 `.` 을 소수점으로 읽는다
            let j = if c == b'.' {
                scan_number(b, i + 1)
            } else {
                scan_number(b, i)
            };
            (TokenKind::Number, j)
        } else if is_word_start(c) {
            let mut j = i + 1;
            while j < b.len() && is_word_part(b[j]) {
                j += 1;
            }
            (TokenKind::Word, j)
        } else if matches!(c, b'(' | b')' | b'[' | b']' | b',' | b';' | b'.') {
            (TokenKind::Punct, i + 1)
        } else if OPERATOR_CHARS.contains(&c) {
            (TokenKind::Operator, scan_operator(b, i))
        } else {
            // 그 밖의 글자(`{` `\` `$` 홀로 등)는 한 글자 연산자로 둔다
            (TokenKind::Operator, i + 1)
        };
        out.push(Token {
            kind,
            start: i,
            end,
        });
        i = end;
    }
    (out, unterminated)
}

/// PG 서버·psql 이 이 lexer 와 토큰 경계를 다르게 끊을 수 있는 꼴 (설계 §8.3). 흉내 내지 않고 거부한다
pub fn has_unsafe_form(text: &str) -> bool {
    let b = text.as_bytes();
    let toks = tokens(text);
    (0..toks.len()).any(|k| continues_string(&toks[k..], b) || glued_number(&toks[k], b))
}

/// 문자열 뒤 줄바꿈(`\n`·`\r`)이 든 공백·주석 다음의 `'…'`. 서버는 앞 문자열로 이어 읽고(scan.l `quotecontinue`, E'…' 면
/// 이은 조각의 `\'` 도 이스케이프다), psql 과 이 lexer 는 새 문자열로 읽는다. 문자열 종류를 가리지 않는다
fn continues_string(toks: &[Token], b: &[u8]) -> bool {
    let Some((first, rest)) = toks.split_first() else {
        return false;
    };
    if first.kind != TokenKind::String {
        return false;
    }
    let mut newline = false;
    for t in rest {
        let piece = &b[t.start..t.end];
        match t.kind {
            TokenKind::Space | TokenKind::Comment => {
                newline |= piece.iter().any(|&c| c == b'\n' || c == b'\r');
            }
            // PG17+ 의 공백 `\v` 는 이 lexer 에서 한 글자 연산자다
            TokenKind::Operator if piece == b"\x0b" => {}
            TokenKind::String => return newline && piece[0] == b'\'',
            _ => return false,
        }
    }
    false
}

/// 숫자 상수 바로 뒤(또는 `.` 하나 뒤)의 이름 글자. PG13·14 는 `1.e5references` 를 `1.e5` 와 낱말로, 15+ 는 `1abc` 를 오류로,
/// 16+ 는 `1_000`·`0x1F` 를 숫자 하나로 읽는다. 매개변수 `$1.f` 의 `.` 은 PG 도 따로 읽는다
fn glued_number(t: &Token, b: &[u8]) -> bool {
    if t.kind != TokenKind::Number {
        return false;
    }
    let dot = b[t.start] != b'$' && b.get(t.end) == Some(&b'.');
    b.get(t.end + usize::from(dot))
        .is_some_and(|&c| is_word_start(c))
}

/// 입력의 모든 바이트를 덮는 토큰열 (Space·Comment 포함)
pub fn tokens(s: &str) -> Vec<Token> {
    lex(s).0
}

/// 증분 줄 번호 계산기. 위치는 늘어나는 순서로만 물어야 한다
struct LineCounter {
    pos: usize,
    line: usize,
}

impl LineCounter {
    fn new() -> Self {
        Self { pos: 0, line: 1 }
    }

    /// 직전 위치와 `pos` 사이의 `\n` 만 세어 `pos` 의 줄 번호를 돌려준다
    fn at(&mut self, s: &str, pos: usize) -> usize {
        self.line += s.as_bytes()[self.pos..pos]
            .iter()
            .filter(|&&c| c == b'\n')
            .count();
        self.pos = pos;
        self.line
    }
}

/// `CREATE [OR REPLACE] FUNCTION|PROCEDURE` 문장의 SQL 표준 본문(`BEGIN ATOMIC … END`, PG14+) 깊이.
/// 괄호 밖의 BEGIN·CASE·END 를 세되, 이름·본문의 `begin` 단어와 가르려고 ATOMIC 이 뒤따를 때만 연다(서버 문법과 같다).
/// psql 14+ 는 ATOMIC 없이도 연다 — 그 차이는 `psql_holds_open` 이 찾아 가드가 거부한다. 깊이가 남아 있으면 `;` 가 문장을
/// 끝내지 않는다
#[derive(Default)]
struct AtomicBody {
    /// 문장 앞 네 단어 (소문자)
    head: Vec<String>,
    paren: usize,
    depth: usize,
    /// 바로 앞 단어가 괄호 밖 BEGIN 이었다
    after_begin: bool,
}

/// 문장 앞 단어들(소문자)이 `CREATE [OR REPLACE] FUNCTION|PROCEDURE` 다 (psqlscan.l `psqlscan_is_create_routine`)
fn is_routine_head(head: &[String]) -> bool {
    let head: Vec<&str> = head.iter().map(String::as_str).collect();
    matches!(
        head.as_slice(),
        ["create", "function" | "procedure", ..]
            | ["create", "or", "replace", "function" | "procedure", ..]
    )
}

/// psql 이 문장 끝으로 보지 않는 `;` 가 있다 (psqlscan.l, 14–18 같음). psql 은 괄호 깊이(인용·주석 밖 `(`·`)`, 대괄호는
/// 세지 않는다)와 begin 셈이 0 일 때만 `;` 에서 끊는다. begin 셈은 괄호 밖 첫 단어들이 `CREATE [OR REPLACE] FUNCTION|PROCEDURE`
/// 인 문장에서 괄호 밖 `begin` +1, begin 안의 `case` +1, `end` -1 이다 — ATOMIC 이 없어도, 이름·옵션의 `begin` 도 센다(13 은
/// 세지 않는다). psql 은 `)` 로 0 아래로 내려가지 않으므로 지나친 `)` 도 이 꼴로 본다. 이 셈은 거부에만 쓴다: psql 은 그 `;` 뒤의
/// 머리 줄과 다음 문장을 한 질의로 붙여 옛 인코딩·설정으로 읽는다
pub fn psql_holds_open(text: &str) -> bool {
    let (mut paren, mut begin) = (0usize, 0usize);
    let mut head: Vec<String> = Vec::new();
    for t in tokens(text) {
        let piece = &text[t.start..t.end];
        match t.kind {
            TokenKind::Punct if piece == "(" => paren += 1,
            TokenKind::Punct if piece == ")" => match paren.checked_sub(1) {
                Some(p) => paren = p,
                None => return true,
            },
            TokenKind::Punct if piece == ";" => {
                if paren > 0 || begin > 0 {
                    return true;
                }
                head.clear();
            }
            // psql 은 괄호 안 이름을 머리에도 셈에도 넣지 않는다 (psqlscan_track_identifier)
            TokenKind::Word if paren == 0 => {
                let word = piece.to_ascii_lowercase();
                if head.len() < 4 {
                    head.push(word.clone());
                }
                if !is_routine_head(&head) {
                    continue;
                }
                match word.as_str() {
                    "begin" => begin += 1,
                    "case" if begin > 0 => begin += 1,
                    "end" => begin = begin.saturating_sub(1),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    false
}

impl AtomicBody {
    fn is_routine(&self) -> bool {
        is_routine_head(&self.head)
    }

    fn feed(&mut self, kind: TokenKind, piece: &str) {
        let after_begin = std::mem::take(&mut self.after_begin);
        match kind {
            TokenKind::Punct if piece == "(" => self.paren += 1,
            TokenKind::Punct if piece == ")" => self.paren = self.paren.saturating_sub(1),
            TokenKind::Word => {
                let word = piece.to_ascii_lowercase();
                if self.head.len() < 4 {
                    self.head.push(word.clone());
                }
                if self.paren > 0 || !self.is_routine() {
                    return;
                }
                match word.as_str() {
                    "begin" => self.after_begin = true,
                    "atomic" if after_begin => self.depth += 1,
                    "case" if self.depth > 0 => self.depth += 1,
                    "end" => self.depth = self.depth.saturating_sub(1),
                    _ => {}
                }
            }
            TokenKind::Space | TokenKind::Comment => self.after_begin = after_begin,
            _ => {}
        }
    }
}

/// 최상위 주석과 `;` 로 끝나는 문장으로 나눈다
pub fn scan(text: &str) -> Scan {
    let (toks, unterminated) = lex(text);
    let unterminated =
        unterminated || (0..toks.len()).any(|k| continues_string(&toks[k..], text.as_bytes()));
    let mut items = Vec::new();
    let mut open: Option<usize> = None; // 열린 문장의 시작 바이트
    let mut body = AtomicBody::default();
    let mut cut = false;
    let mut lines = LineCounter::new();
    for t in &toks {
        match (open, t.kind) {
            (None, TokenKind::Space) => {}
            (None, TokenKind::Comment) => items.push(ScanItem {
                kind: ItemKind::Comment,
                text: text[t.start..t.end].to_string(),
                line: lines.at(text, t.start),
            }),
            (None, _) => {
                if is_semicolon(text, t) {
                    // 빈 문장 `;` 도 문장으로 낸다
                    items.push(statement(text, t.start, t.end, lines.at(text, t.start)));
                } else {
                    open = Some(t.start);
                    body = AtomicBody::default();
                    body.feed(t.kind, &text[t.start..t.end]);
                }
            }
            (Some(start), _) if is_semicolon(text, t) && body.depth == 0 => {
                items.push(statement(text, start, t.end, lines.at(text, start)));
                open = None;
            }
            (Some(_), kind) => body.feed(kind, &text[t.start..t.end]),
        }
    }
    if let Some(start) = open {
        // 뒤따르는 공백·주석은 문장이 아니므로 떼어 낸다
        let end = toks
            .iter()
            .rev()
            .find(|t| t.start >= start && !matches!(t.kind, TokenKind::Space | TokenKind::Comment))
            .map_or(text.len(), |t| t.end);
        items.push(statement(text, start, end, lines.at(text, start)));
        cut = true;
    }
    Scan {
        items,
        unterminated,
        cut,
    }
}

fn is_semicolon(text: &str, t: &Token) -> bool {
    t.kind == TokenKind::Punct && &text[t.start..t.end] == ";"
}

fn statement(text: &str, start: usize, end: usize, line: usize) -> ScanItem {
    ScanItem {
        kind: ItemKind::Statement,
        text: text[start..end].to_string(),
        line,
    }
}

/// 괄호 깊이 0 의 `,` 로 나누고 각 조각을 trim 한다
pub fn split_top_level(s: &str) -> Vec<String> {
    if s.trim().is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut from = 0;
    for t in tokens(s) {
        if t.kind != TokenKind::Punct {
            continue;
        }
        match &s[t.start..t.end] {
            "(" | "[" => depth += 1,
            ")" | "]" => depth = depth.saturating_sub(1),
            "," if depth == 0 => {
                parts.push(s[from..t.start].trim().to_string());
                from = t.end;
            }
            _ => {}
        }
    }
    parts.push(s[from..].trim().to_string());
    parts
}

/// 깊이 0·인용 밖에서 단어 하나인 `keyword` 가 처음 나오는 바이트 위치 (대소문자 무시)
pub fn find_top_level_keyword(s: &str, keyword: &str) -> Option<usize> {
    let mut depth = 0usize;
    for t in tokens(s) {
        let piece = &s[t.start..t.end];
        match t.kind {
            TokenKind::Punct if piece == "(" || piece == "[" => depth += 1,
            TokenKind::Punct if piece == ")" || piece == "]" => depth = depth.saturating_sub(1),
            TokenKind::Word if depth == 0 && piece.eq_ignore_ascii_case(keyword) => {
                return Some(t.start);
            }
            _ => {}
        }
    }
    None
}

/// 앞의 식별자 하나와 소비한 바이트 수. 따옴표 없는 것은 소문자로 접는다
pub fn read_ident(s: &str) -> Option<(String, usize)> {
    let b = s.as_bytes();
    match b.first()? {
        b'"' => {
            let (end, closed) = scan_quoted(b, 0, b'"', false);
            closed.then(|| (s[1..end - 1].replace("\"\"", "\""), end))
        }
        &c if is_word_start(c) => {
            let end = b.iter().position(|&x| !is_word_part(x)).unwrap_or(b.len());
            Some((s[..end].to_ascii_lowercase(), end))
        }
        _ => None,
    }
}

/// `[schema.]name` 을 읽는다
pub fn read_qualified(s: &str) -> Option<(Option<String>, String, usize)> {
    let (first, n) = read_ident(s)?;
    if s.as_bytes().get(n) == Some(&b'.')
        && let Some((second, m)) = read_ident(&s[n + 1..])
    {
        return Some((Some(first), second, n + 1 + m));
    }
    Some((None, first, n))
}

/// 정수 글(앞의 `-` 하나는 된다). td-export 는 시퀀스·identity 옵션 값을 이렇게 쓴다 — `1.5`·`1e3`·`+1`·빈칸이 든 글은 아니다
pub(crate) fn is_integer(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

pub fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

pub fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `'…'` 또는 `E'…'` 하나를 값으로 푼다. 뒤에 다른 것이 붙었거나 모르는 이스케이프면 None
pub fn unquote_literal(s: &str) -> Option<String> {
    let (body, is_e) = match s.strip_prefix(['e', 'E']) {
        Some(rest) => (rest, true),
        None => (s, false),
    };
    let b = body.as_bytes();
    if b.first() != Some(&b'\'') {
        return None;
    }
    let (end, closed) = scan_quoted(b, 0, b'\'', is_e);
    if !closed || end != b.len() {
        return None;
    }
    let inner = body[1..end - 1].replace("''", "'");
    if !is_e {
        return Some(inner);
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'b' => '\u{8}',
            'f' => '\u{c}',
            // 8·16진수·유니코드 이스케이프는 다루지 않는다
            'x' | 'u' | 'U' | '0'..='7' => return None,
            other => other,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests;
