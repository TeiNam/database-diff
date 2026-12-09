//! lexer.ts: SQL 텍스트를 토큰으로 나눈다. MySQL SHOW CREATE 출력 형식을 대상으로 한다.
//! 토큰 위치(`s`·`e`)는 TS 와 같은 UTF-16 단위이고, 원문을 자르는 바이트 위치(`bs`·`be`)를 함께 둔다.
//! 위치는 훑으면서 함께 센다 (판정 12: 토큰마다 UTF-16 ↔ 바이트를 처음부터 다시 세지 않는다)
use std::collections::HashSet;

use crate::error::CoreError;
use crate::js::{Pos, is_js_space, utf16_len};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenType {
    Ident,
    String,
    Number,
    Word,
    Op,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub t: TokenType,
    /// 디코딩된 값 (따옴표·이스케이프 제거)
    pub v: String,
    /// 원문 시작 오프셋 (UTF-16)
    pub s: usize,
    /// 원문 끝 오프셋 (UTF-16, exclusive)
    pub e: usize,
    /// `s` 의 바이트 위치
    pub bs: usize,
    /// `e` 의 바이트 위치
    pub be: usize,
}

/// 렉서가 토큰 없이 지나가는 것 가운데 ALTER 적용이 따로 보는 것 (리뷰 11회차 R11-2·Claude F5). 덤프 파서는 주지 않으므로 토큰은 그대로다.
/// `at` 은 원문 자리다: TS 의 `at`(UTF-16)과 그 바이트 위치
pub trait LexWatch {
    /// '/*!' 를 실행 주석으로 열었다: at 은 '/*!' 의 자리, digits 는 뒤에 붙은 버전 숫자 ('' 이면 번호 없음)
    fn versioned(&mut self, at: Pos, digits: &str);
    /// 열린 실행 주석을 닫는 '*/' 를 읽었다 (따옴표·주석 안의 것은 아니다): at 은 '*/' 의 자리 (리뷰 13회차)
    fn closed(&mut self, at: Pos);
    /// 열린 실행 주석 안에서 일반 블록 주석('/* … */' — '/*!'·'/*+' 는 아니다)을 열었다: at 은 그 '/*' 의 자리 (리뷰 14회차 F1)
    fn nested(&mut self, at: Pos);
    /// 힌트('/*+ … */')를 주석으로 건너뛰었다: at 은 '/*+' 의 자리 (리뷰 14회차 — mysql 8.0 클라이언트는 힌트를 지우지 않고 버퍼에 남긴다)
    fn hinted(&mut self, at: Pos);
    /// 실행 주석 밖에서 일반 블록 주석('/* … */')을 건너뛰었다: at 은 그 '/*' 의 자리 (리뷰 15회차 후속 — mysql 클라이언트가 안의 '/*' 를 달리 읽는 것을 본다)
    fn commented(&mut self, at: Pos);
    /// ASCII 가 아닌 공백(NBSP U+00A0·U+3000·U+FEFF … — JS 의 \s)을 토큰 사이 공백으로 건너뛰었다 (MySQL 은 이름의 글자로 읽는다). at 은 그 글자의 자리
    fn space(&mut self, at: Pos);
}

/// 문자열 규칙. no_backslash_escapes: SQL_MODE 의 NO_BACKSLASH_ESCAPES (백슬래시를 이스케이프로 보지 않음).
/// discard_versioned: 버전 번호가 붙은 버전 주석(/*!NNNNN …*/)을 그 버전보다 낮은 서버처럼 주석으로 건너뛴다 (첫 '*/' 까지 —
/// 서버는 그 안의 따옴표를 보지 않는다). 번호 없는 '/*!' 는 어느 서버든 실행하므로 그대로 토큰으로 읽는다.
/// watch: 실행 주석의 여는 표지와 건너뛴 ASCII 밖 공백을 알린다 (LexWatch — 토큰은 바뀌지 않는다)
#[derive(Default)]
pub struct LexMode<'w> {
    pub no_backslash_escapes: bool,
    pub discard_versioned: bool,
    pub watch: Option<&'w mut dyn LexWatch>,
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, CoreError> {
    tokenize_with(src, LexMode::default())
}

/// TS `tokenize(src, mode)`
pub fn tokenize_with(src: &str, mode: LexMode) -> Result<Vec<Token>, CoreError> {
    lex_tokens(src, mode, Pos::default()).collect()
}

/// 토큰을 하나씩 만든다. `mode` 는 매 문자열마다 읽으므로 호출자가 도중에 바꿀 수 있다 (덤프 안의 SET SQL_MODE, `LexTokens::mode`).
/// start: 읽기 시작할 원문 자리 — 그 앞에서 연 주석·따옴표는 없는 것으로 본다 (문장 나누기가 DELIMITER 줄 끝에서 새로 읽는다, 리뷰 14회차 F3).
/// 오류(LexError)를 낸 뒤에는 토큰이 없다 (TS 제너레이터는 throw 로 끝난다)
pub fn lex_tokens<'a, 'w>(src: &'a str, mode: LexMode<'w>, start: Pos) -> LexTokens<'a, 'w> {
    debug_assert!(
        src.is_char_boundary(start.byte),
        "글자 경계가 아닌 시작 자리"
    );
    LexTokens {
        src,
        at: start,
        versioned: 0,
        failed: false,
        mode,
    }
}

pub struct LexTokens<'a, 'w> {
    src: &'a str,
    /// 다음에 읽을 자리
    at: Pos,
    /// 열려 있는 /*!NNNNN 주석 수
    versioned: usize,
    failed: bool,
    pub mode: LexMode<'w>,
}

impl Iterator for LexTokens<'_, '_> {
    type Item = Result<Token, CoreError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let item = self.scan();
        self.failed = matches!(item, Some(Err(_)));
        item
    }
}

impl LexTokens<'_, '_> {
    fn scan(&mut self) -> Option<Result<Token, CoreError>> {
        let src = self.src;
        loop {
            let rest = src.get(self.at.byte..)?;
            let c = rest.chars().next()?;
            if is_js_space(c) {
                if !c.is_ascii()
                    && let Some(watch) = self.mode.watch.as_deref_mut()
                {
                    watch.space(self.at);
                }
                self.skip(&rest[..c.len_utf8()]);
                continue;
            }
            if let Some(len) = self.version_mark_len(rest) {
                self.skip(&rest[..len]);
                self.versioned += 1;
                continue;
            }
            if self.versioned > 0 && rest.starts_with("*/") {
                if let Some(watch) = self.mode.watch.as_deref_mut() {
                    watch.closed(self.at);
                }
                self.skip("*/");
                self.versioned -= 1;
                continue;
            }
            match comment_len(rest, self.at.utf16) {
                Err(e) => return Some(Err(e)),
                Ok(Some(len)) => {
                    if let Some(watch) = self.mode.watch.as_deref_mut() {
                        watch_block_comment(rest, self.versioned, self.at, watch);
                    }
                    self.skip(&rest[..len]);
                    continue;
                }
                Ok(None) => {}
            }
            return Some(self.read_token(rest, c));
        }
    }

    /// 공백·주석이 아닌 자리의 토큰 하나
    fn read_token(&mut self, rest: &str, c: char) -> Result<Token, CoreError> {
        if matches!(c, '`' | '\'' | '"') {
            let backslash = c != '`' && !self.mode.no_backslash_escapes;
            let Some((v, len)) = read_quoted(rest, c, backslash) else {
                return Err(CoreError::lex_error(format!(
                    "닫히지 않은 따옴표 (위치 {})",
                    self.at.utf16
                )));
            };
            let t = if c == '`' {
                TokenType::Ident
            } else {
                TokenType::String
            };
            return Ok(self.token(t, v, &rest[..len]));
        }
        let (t, len) = if let Some(len) = hex_bit_len(rest) {
            (TokenType::Number, len)
        } else if c.is_ascii_digit() {
            let len = rest
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.');
            (TokenType::Number, len.count())
        } else if is_word_start(c) {
            let len = rest.find(|ch: char| !is_word_char(ch));
            (TokenType::Word, len.unwrap_or(rest.len()))
        } else {
            (TokenType::Op, c.len_utf8())
        };
        let raw = &rest[..len];
        Ok(self.token(t, raw.to_owned(), raw))
    }

    /// 지금 자리에서 시작하는 raw 를 토큰으로 지나간다
    fn token(&mut self, t: TokenType, v: String, raw: &str) -> Token {
        let start = self.at;
        self.skip(raw);
        Token {
            t,
            v,
            s: start.utf16,
            e: self.at.utf16,
            bs: start.byte,
            be: self.at.byte,
        }
    }

    /// 지금 자리에서 시작하는 raw 를 지나간다
    fn skip(&mut self, raw: &str) {
        self.at.byte += raw.len();
        self.at.utf16 += utf16_len(raw);
    }

    /// 지금 자리의 '/*!' 실행 주석 표지 길이 — 표지는 뒤에 붙은 버전 숫자까지다. 표지가 아니거나 discard_versioned 로 주석이 되면 None
    fn version_mark_len(&mut self, rest: &str) -> Option<usize> {
        let after = rest.strip_prefix("/*!")?;
        let digits = &after[..after.bytes().take_while(u8::is_ascii_digit).count()];
        if self.mode.discard_versioned && !digits.is_empty() {
            return None;
        }
        if let Some(watch) = self.mode.watch.as_deref_mut() {
            watch.versioned(self.at, digits);
        }
        Some(3 + digits.len())
    }
}

/// 건너뛴 주석이 블록 주석이면 알린다: 힌트('/*+')는 hinted, 실행 주석 안(versioned > 0)의 일반 주석은 nested, 그 밖의 일반 주석은 commented.
/// mysql 클라이언트는 일반 블록 주석만 주석으로 지우고(8.0 기본) 실행 주석('/*!' — discard_versioned 로 건너뛴 것도)·힌트는 그대로 보낸다
fn watch_block_comment(rest: &str, versioned: usize, at: Pos, watch: &mut dyn LexWatch) {
    let Some(mark) = rest.strip_prefix("/*") else {
        return;
    };
    match mark.bytes().next() {
        Some(b'!') => {}
        Some(b'+') => watch.hinted(at),
        _ if versioned > 0 => watch.nested(at),
        _ => watch.commented(at),
    }
}

/// rest 맨 앞 주석(블록 '/* … */', '-- …', '# …')의 길이(바이트). 주석이 아니면 None. at 은 오류 문구의 자리(UTF-16)
fn comment_len(rest: &str, at: usize) -> Result<Option<usize>, CoreError> {
    if let Some(body) = rest.strip_prefix("/*") {
        return match body.find("*/") {
            Some(end) => Ok(Some(2 + end + 2)),
            None => Err(CoreError::lex_error(format!(
                "닫히지 않은 주석 (위치 {at})"
            ))),
        };
    }
    if !is_dash_comment(rest) && !rest.starts_with('#') {
        return Ok(None);
    }
    Ok(Some(rest.find('\n').map_or(rest.len(), |end| end + 1)))
}

/// '--' 줄 주석: 뒤에 공백·탭·개행 같은 공백 문자나 제어 문자(`[\x00-\x20\x7f]`)가 오거나 입력이 끝나야 한다 (MySQL 서버 sql_lex.cc 규칙).
/// mysql 클라이언트는 제어 문자 뒤를 주석으로 보지 않으므로 최종 단일 문장 검사(statement-check)가 제어 문자 섞인 주석을 따로 거부한다
pub(crate) fn is_dash_comment(rest: &str) -> bool {
    rest.strip_prefix("--")
        .is_some_and(|after| after.bytes().next().is_none_or(|b| b <= 0x20 || b == 0x7f))
}

/// WORD_START `[A-Za-z_$\u0080-￿]`: u 플래그가 없어 대리 쌍 두 단위에도 맞으므로 U+0080 이상 모든 글자다 (조사 H7)
fn is_word_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$' || !c.is_ascii()
}

/// WORD_CHAR `[A-Za-z0-9_$\u0080-￿]`
fn is_word_char(c: char) -> bool {
    is_word_start(c) || c.is_ascii_digit()
}

/// 그 자리의 16진수·비트 리터럴 길이: 0x00FF, 0b101 (뒤에 단어 문자가 이어지면 리터럴이 아니다), x'0A', b'101' — 한 토큰(number)으로 원문 그대로 둔다.
/// TS 의 sticky `HEX_BIT` (`0x[0-9A-Fa-f]+|0b[01]+|[xX]'[0-9A-Fa-f]*'|[bB]'[01]*'`) 를 갈래 순서대로 손으로 푼다. 리터럴은 ASCII 라 바이트 = UTF-16
fn hex_bit_len(rest: &str) -> Option<usize> {
    let b = rest.as_bytes();
    let run = |ok: fn(&u8) -> bool| b.iter().skip(2).take_while(|c| ok(c)).count();
    let is_bit = |c: &u8| matches!(c, b'0' | b'1');
    let quoted = |n: usize| (b.get(2 + n) == Some(&b'\'')).then_some(3 + n);
    let len = match b {
        [b'0', b'x', ..] => Some(run(u8::is_ascii_hexdigit))
            .filter(|&n| n > 0)
            .map(|n| 2 + n),
        [b'0', b'b', ..] => Some(run(is_bit)).filter(|&n| n > 0).map(|n| 2 + n),
        [b'x' | b'X', b'\'', ..] => quoted(run(u8::is_ascii_hexdigit)),
        [b'b' | b'B', b'\'', ..] => quoted(run(is_bit)),
        _ => None,
    }?;
    let word_follows = rest
        .get(len..)
        .and_then(|after| after.chars().next())
        .is_some_and(is_word_char);
    if b.first() == Some(&b'0') && word_follows {
        return None;
    }
    Some(len)
}

/// rest 맨 앞의 따옴표 글을 읽는다: (디코딩한 값, 닫는 따옴표까지의 길이(바이트)). 닫히지 않았으면 None.
/// 따옴표 두 개는 따옴표 하나다. backslash 이면 백슬래시 이스케이프를 푼다 (`ESCAPES[n] ?? n`: 모르는 것은 백슬래시만 버린다)
fn read_quoted(rest: &str, quote: char, backslash: bool) -> Option<(String, usize)> {
    let mut value = String::new();
    let mut chars = rest.char_indices().skip(1);
    while let Some((k, c)) = chars.next() {
        if c == quote {
            if rest[k + 1..].starts_with(quote) {
                value.push(quote);
                chars.next();
                continue;
            }
            return Some((value, k + 1));
        }
        if c == '\\' && backslash {
            // 백슬래시가 마지막 글자면 닫히지 않은 따옴표다
            let (_, n) = chars.next()?;
            match escape(n) {
                Some(decoded) => value.push_str(decoded),
                None => value.push(n),
            }
            continue;
        }
        value.push(c);
    }
    None
}

/// TS `ESCAPES`. \% 와 \_ 는 LIKE 패턴 밖에서 백슬래시를 남긴 두 글자다 (MySQL 8.0.46·8.4.11 실측, 매뉴얼 "String Literals")
fn escape(n: char) -> Option<&'static str> {
    Some(match n {
        '0' => "\0",
        'n' => "\n",
        'r' => "\r",
        't' => "\t",
        'Z' => "\x1a",
        'b' => "\x08",
        '%' => "\\%",
        '_' => "\\_",
        _ => return None,
    })
}

pub fn quote_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// SHOW CREATE TABLE 의 문자열 인용 규칙 (sql_show.cc append_unescaped). TS 의 replace 6번과 같은 결과를 한 번에 만든다
/// (뒤 replace 가 만드는 백슬래시는 앞의 백슬래시 replace 를 다시 거치지 않는다)
pub fn quote_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("''"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '\x1a' => out.push_str("\\Z"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// 원문에 나오는 따옴표 식별자(`…`) 값. 문자열·주석 안은 빼고, 토큰으로 나눌 수 없으면 None
pub fn quoted_identifiers(src: &str) -> Option<Vec<String>> {
    let tokens = tokenize(src).ok()?;
    Some(
        tokens
            .into_iter()
            .filter(|t| t.t == TokenType::Ident)
            .map(|t| t.v)
            .collect(),
    )
}

/// TS `TABLE_KEYWORD` `/^(FROM|JOIN|STRAIGHT_JOIN)$/i`
const TABLE_KEYWORDS: &[&str] = &["FROM", "JOIN", "STRAIGHT_JOIN"];

/// '(' 앞에 오지만 함수 이름이 아닌 키워드 (TS `NOT_CALL`)
const NOT_CALL: &[&str] = &[
    "FROM",
    "JOIN",
    "STRAIGHT_JOIN",
    "IN",
    "ON",
    "AS",
    "AND",
    "OR",
    "NOT",
    "XOR",
    "EXISTS",
    "WHERE",
    "SELECT",
    "USING",
    "ANY",
    "ALL",
    "SOME",
    "UNION",
    "VALUES",
    "OVER",
    "WINDOW",
    "LATERAL",
    "WITH",
    "INTERVAL",
    "HAVING",
    "BY",
    "THEN",
    "ELSE",
    "WHEN",
    "CASE",
    "IS",
];

/// JS `/^(…)$/i`: ASCII 대소문자만 접는다
fn is_keyword(v: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|k| v.eq_ignore_ascii_case(k))
}

/// SELECT 본문에서 FROM/JOIN 뒤에 오는 테이블 이름 (`schema`.`table` 은 table). 토큰으로 나눌 수 없으면 None.
/// local: 현재 스키마 이름들. 주면 다른 스키마로 한정된 참조(`ext`.`t`)는 로컬 객체가 아니므로 뺀다 (SHOW CREATE VIEW 는 현재 스키마
/// 한정자를 생략하고 다른 스키마만 한정한다). 주지 않으면 한정자를 보지 않는다
pub fn table_references(src: &str, local: Option<&HashSet<String>>) -> Option<Vec<String>> {
    let tokens = tokenize(src).ok()?;
    Some(relation_names(&tokens, local))
}

fn relation_names(tokens: &[Token], local: Option<&HashSet<String>>) -> Vec<String> {
    let mut out = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        if tok.t != TokenType::Word || !is_keyword(&tok.v, TABLE_KEYWORDS) {
            continue;
        }
        let rest = &tokens[i + 1..];
        let j = rest.iter().take_while(|t| is_op(Some(t), "(")).count();
        let Some(first) = rest.get(j).filter(|t| t.t == TokenType::Ident) else {
            continue;
        };
        let second = rest.get(j + 2).filter(|t| t.t == TokenType::Ident);
        match second {
            Some(table) if is_op(rest.get(j + 1), ".") => {
                if is_local(&first.v, local) {
                    out.push(table.v.clone());
                }
            }
            _ => out.push(first.v.clone()),
        }
    }
    out
}

fn is_op(t: Option<&Token>, v: &str) -> bool {
    t.is_some_and(|t| t.t == TokenType::Op && t.v == v)
}

fn is_local(schema: &str, local: Option<&HashSet<String>>) -> bool {
    local.is_none_or(|l| l.contains(schema))
}

/// 뷰 본문이 쓰는 객체 이름. relations: FROM/JOIN 뒤 테이블·뷰 (테이블·뷰 이름 공간), routines: `이름`( 형태의 함수 호출
/// (`schema`.`fn`( 은 fn. 함수 이름 공간 — 같은 이름의 테이블과 무관하다). local 은 table_references 와 같다 (다른 스키마 함수도 뺀다)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct References {
    pub relations: Vec<String>,
    pub routines: Vec<String>,
}

/// 별칭(AS 뒤)·컬럼 참조(`t`.`c`)·문자열·주석 안의 이름은 빼고, 토큰으로 나눌 수 없으면 None
pub fn view_references(src: &str, local: Option<&HashSet<String>>) -> Option<References> {
    let tokens = tokenize(src).ok()?;
    let qualifier = |i: usize| {
        let schema = tokens.get(i.checked_sub(2)?)?;
        let is_name = matches!(schema.t, TokenType::Ident | TokenType::Word);
        (is_name && is_op(tokens.get(i - 1), ".")).then_some(schema.v.as_str())
    };
    let calls = tokens.iter().enumerate().filter(|&(i, tok)| {
        let callable = tok.t == TokenType::Ident
            || (tok.t == TokenType::Word && !is_keyword(&tok.v, NOT_CALL));
        callable && is_op(tokens.get(i + 1), "(") && qualifier(i).is_none_or(|q| is_local(q, local))
    });
    let routines = unique(calls.map(|(_, tok)| tok.v.clone()).collect());
    Some(References {
        relations: unique(relation_names(&tokens, local)),
        routines,
    })
}

/// `[...new Set(names)]`: 처음 나온 순서대로 겹친 이름을 뺀다
fn unique(names: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    names
        .into_iter()
        .filter(|n| seen.insert(n.clone()))
        .collect()
}

/// 뷰 본문이 쓰는 객체 이름 (view_references). 토큰으로 나눌 수 없으면 후보 중 `이름` 이 나오기만 해도 양쪽 모두로 본다 (안전 쪽).
/// 뷰 생성 순서·객체 카드 복사 묶음·수동 확인 전파가 같은 판정을 쓰도록 한곳에 둔다
pub fn object_references(
    body: &str,
    candidates: &[String],
    local: Option<&HashSet<String>>,
) -> References {
    if let Some(refs) = view_references(body, local) {
        return refs;
    }
    let hits: Vec<String> = unique(candidates.to_vec())
        .into_iter()
        .filter(|n| body.contains(&quote_ident(n)))
        .collect();
    References {
        relations: hits.clone(),
        routines: hits,
    }
}

#[cfg(test)]
mod tests;
