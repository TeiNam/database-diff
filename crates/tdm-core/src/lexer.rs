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
mod tests {
    use super::*;
    use crate::js::{byte_to_utf16, utf16_slice};
    use TokenType::{Ident, Number, Op, Word};

    const STR: TokenType = TokenType::String;

    fn assert_tokens(src: &str, expected: &[(TokenType, &str)]) {
        let toks = tokenize(src).unwrap();
        let got: Vec<(TokenType, &str)> = toks.iter().map(|t| (t.t, t.v.as_str())).collect();
        assert_eq!(got, expected, "{src:?}");
    }

    fn values(src: &str) -> Vec<String> {
        tokenize(src).unwrap().into_iter().map(|t| t.v).collect()
    }

    fn first(src: &str) -> String {
        tokenize(src).unwrap().into_iter().next().unwrap().v
    }

    fn lex_error(src: &str) -> CoreError {
        tokenize(src).unwrap_err()
    }

    fn tk(t: TokenType, v: &str, s: usize, e: usize) -> (TokenType, String, usize, usize) {
        (t, v.to_owned(), s, e)
    }

    /// 종류·값·UTF-16 위치. 바이트 위치로 자른 원문이 UTF-16 위치로 자른 원문과 같은지도 본다
    fn positioned(src: &str, mode: LexMode) -> Vec<(TokenType, String, usize, usize)> {
        let toks = tokenize_with(src, mode).unwrap();
        for t in &toks {
            assert_eq!(
                &src[t.bs..t.be],
                utf16_slice(src, t.s, t.e),
                "{src:?} {t:?}"
            );
        }
        toks.into_iter().map(|t| (t.t, t.v, t.s, t.e)).collect()
    }

    /// 알림을 `이름 UTF-16자리` 로 적고, 함께 받은 바이트 자리도 모은다
    #[derive(Default)]
    struct Log(Vec<String>, Vec<Pos>);

    impl Log {
        fn push(&mut self, event: String, at: Pos) {
            self.0.push(event);
            self.1.push(at);
        }

        /// 바이트 자리가 UTF-16 자리와 같은 글자를 가리킨다
        fn assert_bytes_match(&self, src: &str) {
            for at in &self.1 {
                assert_eq!(byte_to_utf16(src, at.byte), at.utf16, "{src:?} {at:?}");
            }
        }
    }

    impl LexWatch for Log {
        fn versioned(&mut self, at: Pos, digits: &str) {
            self.push(format!("versioned {} {digits}", at.utf16), at);
        }
        fn closed(&mut self, at: Pos) {
            self.push(format!("closed {}", at.utf16), at);
        }
        fn nested(&mut self, at: Pos) {
            self.push(format!("nested {}", at.utf16), at);
        }
        fn hinted(&mut self, at: Pos) {
            self.push(format!("hinted {}", at.utf16), at);
        }
        fn commented(&mut self, at: Pos) {
            self.push(format!("commented {}", at.utf16), at);
        }
        fn space(&mut self, at: Pos) {
            self.push(format!("space {}", at.utf16), at);
        }
    }

    /// TS: tokenize › 식별자·문자열·단어·숫자·기호를 구분한다
    #[test]
    fn tokenize_separates_ident_string_word_number_op() {
        assert_tokens(
            "`a``b` 'it''s' DEFAULT 10 (",
            &[
                (Ident, "a`b"),
                (STR, "it's"),
                (Word, "DEFAULT"),
                (Number, "10"),
                (Op, "("),
            ],
        );
    }

    /// TS: tokenize › 버전 주석 표식은 버리고 내용은 토큰으로 남긴다
    #[test]
    fn version_comment_marker_is_dropped_and_content_kept() {
        assert_eq!(
            values("KEY `k` (`c`) /*!80000 INVISIBLE */"),
            ["KEY", "k", "(", "c", ")", "INVISIBLE"]
        );
    }

    /// TS: tokenize › 일반 주석은 건너뛴다
    #[test]
    fn plain_comments_are_skipped() {
        assert_eq!(values("/* Table : x */ CREATE -- 끝\n"), ["CREATE"]);
    }

    /// TS: tokenize › -- 뒤에 공백·탭·개행·제어 문자가 오거나 입력이 끝나면 주석이다 (MySQL 서버 규칙, 11회차 3)
    #[test]
    fn dash_comment_needs_space_control_or_end() {
        assert_eq!(values("a --\tb\nc"), ["a", "c"]);
        assert_eq!(values("a --\nb"), ["a", "b"]);
        assert_eq!(values("a --\r\nb"), ["a", "b"]);
        assert_eq!(values("a --\u{1} b\nc"), ["a", "c"]);
        assert_eq!(values("a --"), ["a"]);
        assert_eq!(values("1--1"), ["1", "-", "-", "1"]);
        assert_eq!(values("a --b"), ["a", "-", "-", "b"]);
    }

    /// TS: tokenize › 백슬래시 이스케이프를 디코딩한다
    #[test]
    fn backslash_escapes_are_decoded() {
        assert_eq!(first("'a\\nb\\\\c'"), "a\nb\\c");
    }

    /// TS: tokenize › \% 와 \_ 는 백슬래시를 남기고, 모르는 이스케이프는 백슬래시를 버린다
    #[test]
    fn backslash_percent_and_underscore_keep_backslash() {
        assert_eq!(first("'rate 5\\% off'"), "rate 5\\% off");
        assert_eq!(first("'a\\_b'"), "a\\_b");
        assert_eq!(first("\"a\\%b\\_c\""), "a\\%b\\_c");
        assert_eq!(first("'a\\xb\\é'"), "axbé");
        assert_eq!(first("'\\\\%'"), "\\%");
    }

    /// TS: tokenize › NO_BACKSLASH_ESCAPES 에서는 \% 도 글자 그대로다
    #[test]
    fn no_backslash_escapes_keeps_backslash_percent() {
        let mode = LexMode {
            no_backslash_escapes: true,
            ..LexMode::default()
        };
        assert_eq!(tokenize_with("'a\\%b'", mode).unwrap()[0].v, "a\\%b");
    }

    /// TS: tokenize › 토큰 오프셋으로 원문을 복원할 수 있다
    #[test]
    fn token_offsets_restore_source() {
        let src = "COMMENT '한글, 쉼표'";
        let toks = tokenize(src).unwrap();
        let str = &toks[1];
        assert_eq!(utf16_slice(src, str.s, str.e), "'한글, 쉼표'");
        assert_eq!(&src[str.bs..str.be], "'한글, 쉼표'");
    }

    /// TS: tokenize › 닫히지 않은 문자열은 오류
    #[test]
    fn unclosed_string_is_error() {
        let e = lex_error("'abc");
        assert_eq!(e.kind, "LexError");
        assert!(e.message.contains("닫히지 않은 따옴표"), "{}", e.message);
    }

    /// TS: quote › MySQL SHOW CREATE 규칙으로 인용한다
    #[test]
    fn quotes_like_show_create() {
        assert_eq!(quote_ident("a`b"), "`a``b`");
        assert_eq!(quote_string("it's\n\\"), "'it''s\\n\\\\'");
        assert_eq!(quote_string("\0\u{1a}\r"), "'\\0\\Z\\r'");
    }

    /// TS: quote › 백슬래시를 남긴 \% 값은 \\% 로 인용해 다시 읽으면 같은 값이다
    #[test]
    fn backslash_percent_value_quotes_back_to_same_value() {
        assert_eq!(quote_string("rate 5\\% off"), "'rate 5\\\\% off'");
        assert_eq!(first(&quote_string("a\\_b\\%c")), "a\\_b\\%c");
    }

    /// TS: tableReferences · quotedIdentifiers › FROM/JOIN 뒤 식별자만 테이블 참조로 본다 (괄호 조인·schema.table·서브쿼리)
    #[test]
    fn table_references_take_identifiers_after_from_join() {
        let body = "select `a`.`id` AS `b`,(select count(0) from `c`) AS `n` from ((`a` join `shop`.`d` `x` on((`x`.`id` = `a`.`id`))) left join `e` on(true)) where (`a`.`k` = 'from `f`')";
        assert_eq!(table_references(body, None).unwrap(), ["c", "a", "d", "e"]);
    }

    /// TS: tableReferences · quotedIdentifiers › 문자열 안 식별자는 빼고, 닫히지 않은 따옴표면 undefined
    #[test]
    fn identifiers_in_strings_are_skipped_and_unclosed_is_none() {
        assert_eq!(
            quoted_identifiers("concat(_utf8mb4'`x`', `y`)").unwrap(),
            ["y"]
        );
        assert_eq!(quoted_identifiers("'abc"), None);
        assert_eq!(table_references("from `a` where 'x", None), None);
    }

    fn refs(relations: &[&str], routines: &[&str]) -> References {
        let owned = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        References {
            relations: owned(relations),
            routines: owned(routines),
        }
    }

    /// TS: viewReferences › FROM/JOIN 테이블(relations)과 함수 호출(routines)을 나눠 내고 별칭·컬럼·문자열은 뺀다
    #[test]
    fn view_references_split_relations_and_routines() {
        let body = "select `shop`.`tax`(`o`.`amt`) AS `chat_log`,'`log`' AS `s` from (`o` join `shop`.`m`) where coalesce(`o`.`x`, 0)";
        assert_eq!(
            view_references(body, None),
            Some(refs(&["o", "m"], &["tax", "coalesce"]))
        );
        assert_eq!(view_references("from `a` where 'x", None), None);
    }

    /// TS: viewReferences › 현재 스키마 목록을 주면 다른 스키마로 한정된 테이블·함수는 로컬 참조가 아니다 (11회차 6)
    #[test]
    fn local_schemas_drop_other_schema_references() {
        let body = "select `ext`.`fn`(`t`.`a`) AS `x`,`shop`.`g`() AS `y`,`h`() AS `z` from ((`ext`.`t` join `shop`.`m`) join `u`)";
        let shop = HashSet::from(["shop".to_owned()]);
        assert_eq!(
            view_references(body, Some(&shop)),
            Some(refs(&["m", "u"], &["g", "h"]))
        );
        assert_eq!(
            view_references(body, Some(&HashSet::new())),
            Some(refs(&["u"], &["h"]))
        );
        let candidates = ["t", "fn"].map(String::from);
        assert_eq!(
            object_references(body, &candidates, Some(&shop)),
            refs(&["m", "u"], &["g", "h"])
        );
    }

    /// TS: viewReferences › 토큰으로 나눌 수 없으면 후보 중 `이름` 이 나오는 것을 양쪽 모두로 본다 (안전 쪽)
    #[test]
    fn unlexable_body_counts_quoted_candidates_both_ways() {
        let candidates = ["f", "t", "u"].map(String::from);
        assert_eq!(
            object_references("select `f`() from `t` where 'x", &candidates, None),
            refs(&["f", "t"], &["f", "t"])
        );
    }

    /// TS: 16진수·비트 리터럴 › 0x…, 0b…, x'…', b'…' 는 한 토큰이다
    #[test]
    fn hex_and_bit_literals_are_one_token() {
        assert_tokens(
            "DEFAULT 0x00FF DEFAULT 0b101 DEFAULT X'0A0B' DEFAULT b'101' 0xZZ",
            &[
                (Word, "DEFAULT"),
                (Number, "0x00FF"),
                (Word, "DEFAULT"),
                (Number, "0b101"),
                (Word, "DEFAULT"),
                (Number, "X'0A0B'"),
                (Word, "DEFAULT"),
                (Number, "b'101'"),
                (Number, "0"),
                (Word, "xZZ"),
            ],
        );
    }

    /// 조사 H7: WORD_START·WORD_CHAR 의 `[\u0080-￿]` 는 대리 쌍 두 단위에 모두 맞는다 → U+0080 이상 모든 글자. 위치는 UTF-16 이다
    #[test]
    fn non_ascii_chars_are_word_chars_and_positions_are_utf16() {
        assert_eq!(
            positioned("😀a é1 1😀 a\u{85}b", LexMode::default()),
            [
                tk(Word, "😀a", 0, 3),
                tk(Word, "é1", 4, 6),
                tk(Number, "1", 7, 8),
                tk(Word, "😀", 8, 10),
                tk(Word, "a\u{85}b", 11, 14),
            ]
        );
    }

    /// 조사 §5.2: `/\s/` 는 토큰 앞에서만 JS 공백으로 건너뛰고, ASCII 밖 공백은 watch.space 로 알린다. 단어 안에서는 단어 글자다
    #[test]
    fn js_space_before_token_is_skipped_and_watched() {
        let src = "\u{A0}a,\u{3000}b,\u{FEFF}'c' \u{2028}d";
        let mut log = Log::default();
        let mode = LexMode {
            watch: Some(&mut log),
            ..LexMode::default()
        };
        assert_eq!(
            positioned(src, mode),
            [
                tk(Word, "a", 1, 2),
                tk(Op, ",", 2, 3),
                tk(Word, "b", 4, 5),
                tk(Op, ",", 5, 6),
                tk(STR, "c", 7, 10),
                tk(Word, "d", 12, 13),
            ]
        );
        assert_eq!(log.0, ["space 0", "space 3", "space 6", "space 11"]);
        log.assert_bytes_match(src);
        // U+0085 는 JS 공백이 아니라 단어 글자다
        assert_eq!(values("a\u{A0}b \u{85}c"), ["a\u{A0}b", "\u{85}c"]);
    }

    /// 실행 주석 표지·닫힘·안쪽 주석·힌트·일반 주석을 UTF-16 자리로 알린다. discardVersioned 는 번호 붙은 실행 주석을 주석으로 건너뛴다
    #[test]
    fn watch_reports_marks_comments_and_hints() {
        let mut log = Log::default();
        let mode = LexMode {
            watch: Some(&mut log),
            ..LexMode::default()
        };
        let src = "é /*!80000 a /* x */ */ /*+ h */ /* c */ b";
        let toks = tokenize_with(src, mode).unwrap();
        assert_eq!(
            toks.iter().map(|t| t.v.as_str()).collect::<Vec<_>>(),
            ["é", "a", "b"]
        );
        assert_eq!(
            log.0,
            [
                "versioned 2 80000",
                "nested 13",
                "closed 21",
                "hinted 24",
                "commented 33"
            ]
        );
        log.assert_bytes_match(src);
        let mut log = Log::default();
        let mode = LexMode {
            discard_versioned: true,
            watch: Some(&mut log),
            ..LexMode::default()
        };
        let toks = tokenize_with("/*!80000 x */ y /*! z */", mode).unwrap();
        assert_eq!(
            toks.iter().map(|t| t.v.as_str()).collect::<Vec<_>>(),
            ["y", "z"]
        );
        assert_eq!(log.0, ["versioned 16 ", "closed 22"]);
    }

    /// 조사 §5.2: sticky `HEX_BIT` 는 그 자리에서만 맞는다. 0x…·0b… 뒤에 단어 글자(ASCII 밖 글자 포함)가 오면 리터럴이 아니다
    #[test]
    fn hex_bit_literal_matches_only_at_token_start() {
        assert_eq!(
            positioned("1 0x1F ax'0A' 0x1G 0b2 x'0G'", LexMode::default()),
            [
                tk(Number, "1", 0, 1),
                tk(Number, "0x1F", 2, 6),
                tk(Word, "ax", 7, 9),
                tk(STR, "0A", 9, 13),
                tk(Number, "0", 14, 15),
                tk(Word, "x1G", 15, 18),
                tk(Number, "0", 19, 20),
                tk(Word, "b2", 20, 22),
                tk(Word, "x", 23, 24),
                tk(STR, "0G", 24, 28),
            ]
        );
        assert_eq!(
            positioned("0x1F😀", LexMode::default()),
            [tk(Number, "0", 0, 1), tk(Word, "x1F😀", 1, 6)]
        );
        assert_eq!(
            positioned("0x1F\u{A0}", LexMode::default()),
            [tk(Number, "0", 0, 1), tk(Word, "x1F\u{A0}", 1, 5)]
        );
        assert_eq!(
            positioned("X'0a'b", LexMode::default()),
            [tk(Number, "X'0a'", 0, 5), tk(Word, "b", 5, 6)]
        );
    }

    /// 조사 §5.2: `[0-9.]` 는 한 토큰이다 (`1.2.3`)
    #[test]
    fn digits_and_dots_are_one_number_token() {
        assert_eq!(
            positioned("1.2.3 .5 1..2", LexMode::default()),
            [
                tk(Number, "1.2.3", 0, 5),
                tk(Op, ".", 6, 7),
                tk(Number, "5", 7, 8),
                tk(Number, "1..2", 9, 13),
            ]
        );
    }

    /// 조사 §5.2: `ESCAPES[n] ?? n` — 모르는 이스케이프는 다음 글자(대리 쌍이면 글자 전체)를 그대로 둔다
    #[test]
    fn unknown_escape_keeps_the_next_char() {
        assert_eq!(first("'\\é\\😀\\q\\''"), "é😀q'");
        assert_eq!(first("'\\0\\Z\\b\\t\\r'"), "\0\u{1a}\u{8}\t\r");
        assert_eq!(first("`a\\nb`"), "a\\nb");
        assert_eq!(lex_error("'ab\\").message, "닫히지 않은 따옴표 (위치 0)");
    }

    /// 조사 §5.2: 오류 위치 `(위치 N)` 은 UTF-16 단위다
    #[test]
    fn error_positions_count_utf16_units() {
        assert_eq!(
            lex_error("😀 'abc"),
            CoreError::lex_error("닫히지 않은 따옴표 (위치 3)")
        );
        assert_eq!(
            lex_error("é😀 /* x"),
            CoreError::lex_error("닫히지 않은 주석 (위치 4)")
        );
    }

    /// mode 는 문자열마다 읽는다 (호출자가 도중에 바꾼다). 오류 뒤에는 토큰이 없다
    #[test]
    fn lex_tokens_reads_mode_per_string_and_stops_after_error() {
        let mut tokens = lex_tokens("'a\\nb' 'a\\nb'", LexMode::default(), Pos::default());
        assert_eq!(tokens.next().unwrap().unwrap().v, "a\nb");
        tokens.mode.no_backslash_escapes = true;
        assert_eq!(tokens.next().unwrap().unwrap().v, "a\\nb");
        assert!(tokens.next().is_none());
        let mut tokens = lex_tokens("a 'b", LexMode::default(), Pos::default());
        assert_eq!(tokens.next().unwrap().unwrap().v, "a");
        assert_eq!(
            tokens.next().unwrap().unwrap_err().message,
            "닫히지 않은 따옴표 (위치 2)"
        );
        assert!(tokens.next().is_none());
    }

    /// start 자리부터 읽는다. 그 앞에서 연 주석은 없는 것으로 본다 ('*/' 는 기호 둘)
    #[test]
    fn lex_tokens_starts_at_the_given_position() {
        let toks: Vec<Token> =
            lex_tokens("/* é */ b", LexMode::default(), Pos { utf16: 5, byte: 6 })
                .collect::<Result<_, _>>()
                .unwrap();
        assert_eq!(
            toks.iter()
                .map(|t| (t.t, t.v.as_str(), t.s, t.e, t.bs, t.be))
                .collect::<Vec<_>>(),
            [
                (Op, "*", 5, 6, 6, 7),
                (Op, "/", 6, 7, 7, 8),
                (Word, "b", 8, 9, 9, 10)
            ]
        );
    }
}
