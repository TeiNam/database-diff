//! cursor.ts: 토큰 배열 위를 움직이는 파서 도우미. 오류는 `ParseError`·`DigitLeadingNameError` 로 낸다
use crate::error::CoreError;
use crate::js::js_trim;
use crate::lexer::{Token, TokenType};

/// TS `lineOf`: UTF-16 자리 pos 앞에 있는 줄 수 (첫 줄이 1). 호출마다 O(pos) 다 (오류 문구에 쓴다)
pub fn line_of(src: &str, pos: usize) -> usize {
    let mut units = 0;
    let mut lines = 1;
    for c in src.chars() {
        if units >= pos {
            break;
        }
        units += c.len_utf16();
        if c == '\n' {
            lines += 1;
        }
    }
    lines
}

/// first 부터 공백 없이 이어진 단어·숫자 토큰의 마지막 (렉서는 따옴표 없는 2024_sales 를 숫자 2024 와 단어 _sales 로 나눈다). rest 는 first 뒤의 토큰
fn adjacent_end<'t>(first: &'t Token, rest: &'t [Token]) -> &'t Token {
    let mut end = first;
    for t in rest {
        if t.s != end.e || !matches!(t.t, TokenType::Word | TokenType::Number) {
            break;
        }
        end = t;
    }
    end
}

pub struct Cursor<'a> {
    pub i: usize,
    pub toks: &'a [Token],
    pub src: &'a str,
}

impl<'a> Cursor<'a> {
    pub fn new(toks: &'a [Token], src: &'a str) -> Self {
        Self { i: 0, toks, src }
    }

    pub fn done(&self) -> bool {
        self.i >= self.toks.len()
    }

    pub fn peek(&self, offset: usize) -> Option<&'a Token> {
        self.toks.get(self.i + offset)
    }

    /// TS `next()`: 끝이면 None 이 아니라 오류다
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<&'a Token, CoreError> {
        let t = self
            .toks
            .get(self.i)
            .ok_or_else(|| self.error("예상치 못한 끝", None))?;
        self.i += 1;
        Ok(t)
    }

    /// 연속된 단어가 모두 일치하는지. 토큰을 toUpperCase 로 바꿔 견준다 (`ſet` 도 SET 이다, 조사 §5.2)
    pub fn is_word(&self, words: &[&str]) -> bool {
        words.iter().enumerate().all(|(k, w)| {
            self.peek(k).is_some_and(|t| {
                t.t == TokenType::Word && t.v.chars().flat_map(char::to_uppercase).eq(w.chars())
            })
        })
    }

    pub fn accept_word(&mut self, words: &[&str]) -> bool {
        if !self.is_word(words) {
            return false;
        }
        self.i += words.len();
        true
    }

    pub fn expect_word(&mut self, words: &[&str]) -> Result<(), CoreError> {
        if self.accept_word(words) {
            return Ok(());
        }
        Err(self.error(&format!("{} 필요", words.join(" ")), None))
    }

    pub fn is_op(&self, v: &str) -> bool {
        self.peek(0)
            .is_some_and(|t| t.t == TokenType::Op && t.v == v)
    }

    pub fn accept_op(&mut self, v: &str) -> bool {
        if !self.is_op(v) {
            return false;
        }
        self.i += 1;
        true
    }

    pub fn expect_op(&mut self, v: &str) -> Result<(), CoreError> {
        if self.accept_op(v) {
            return Ok(());
        }
        Err(self.error(&format!("'{v}' 필요"), None))
    }

    /// 이름 (백틱 식별자·단어). 숫자로 시작하는 이름(2024_sales·4x)은 렉서가 숫자와 단어로 나누므로 읽지 못한다 — MySQL 은 숫자로만 되지 않은 이름이면 식별자로 읽으니
    /// 백틱으로 감싸라고 안내한다 (리뷰 9회차 Claude 참고 3. 렉서는 바꾸지 않는다)
    pub fn ident(&mut self) -> Result<&'a str, CoreError> {
        let t = self.next()?;
        if matches!(t.t, TokenType::Ident | TokenType::Word) {
            return Ok(&t.v);
        }
        if t.t != TokenType::Number || !t.v.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(self.error("식별자 필요", Some(t)));
        }
        let end = adjacent_end(t, self.toks.get(self.i..).unwrap_or_default());
        let name = self.src.get(t.bs..end.be).unwrap_or_default();
        let message =
            format!("식별자 필요 — 숫자로 시작하는 이름({name})은 백틱(`)으로 감싸 주세요");
        Err(CoreError::digit_leading_name_error(
            self.located(&message, Some(t)),
        ))
    }

    pub fn string(&mut self) -> Result<&'a str, CoreError> {
        let t = self.next()?;
        if t.t != TokenType::String {
            return Err(self.error("문자열 필요", Some(t)));
        }
        Ok(&t.v)
    }

    /// '(' 를 이미 소비한 상태에서 짝이 맞는 ')' 까지 소비하고 그 토큰을 반환
    pub fn close_paren(&mut self) -> Result<&'a Token, CoreError> {
        let mut depth = 1;
        loop {
            let t = self.next()?;
            if t.t != TokenType::Op {
                continue;
            }
            if t.v == "(" {
                depth += 1;
            } else if t.v == ")" {
                depth -= 1;
                if depth == 0 {
                    return Ok(t);
                }
            }
        }
    }

    /// 괄호 블록을 소비하고 안쪽 토큰을 반환
    pub fn paren_tokens(&mut self) -> Result<&'a [Token], CoreError> {
        self.expect_op("(")?;
        let start = self.i;
        self.close_paren()?;
        Ok(self.toks.get(start..self.i - 1).unwrap_or_default())
    }

    /// 괄호 블록을 소비하고 안쪽 원문을 반환 (JS trim)
    pub fn paren_raw(&mut self) -> Result<&'a str, CoreError> {
        let open = self.peek(0);
        self.expect_op("(")?;
        let close = self.close_paren()?;
        let start = open.map_or(close.bs, |t| t.be);
        Ok(js_trim(self.src.get(start..close.bs).unwrap_or_default()))
    }

    /// 값 하나의 원문: 리터럴, 단어, 괄호식, CURRENT_TIMESTAMP(3), b'0'
    pub fn value_raw(&mut self) -> Result<&'a str, CoreError> {
        let first = self.next()?;
        let mut last = first;
        if first.t == TokenType::Op && first.v == "(" {
            last = self.close_paren()?;
        } else if let Some(n) = self.peek(0).filter(|n| n.s == first.e) {
            if n.t == TokenType::String {
                last = self.next()?;
            } else if n.t == TokenType::Op && n.v == "(" {
                self.i += 1;
                last = self.close_paren()?;
            }
        }
        Ok(self.src.get(first.bs..last.be).unwrap_or_default())
    }

    /// TS `error(message, at = this.peek())`: at 이 없으면 지금 토큰 자리다
    pub fn error(&self, message: &str, at: Option<&Token>) -> CoreError {
        CoreError::parse_error(self.located(message, at.or_else(|| self.peek(0))))
    }

    fn located(&self, message: &str, at: Option<&Token>) -> String {
        match at {
            Some(t) => format!("{message} (줄 {})", line_of(self.src, t.s)),
            None => format!("{message} (줄 끝)"),
        }
    }
}

/// 괄호 깊이 0의 쉼표로 토큰을 나눈다 (끝의 빈 묶음은 버린다)
pub fn split_top_level(toks: &[Token]) -> Vec<&[Token]> {
    let mut out = Vec::new();
    let mut depth = 0i64;
    let mut start = 0;
    for (k, t) in toks.iter().enumerate() {
        if t.t != TokenType::Op {
            continue;
        }
        match t.v.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            "," if depth == 0 => {
                out.push(&toks[start..k]);
                start = k + 1;
            }
            _ => {}
        }
    }
    if start < toks.len() {
        out.push(&toks[start..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;

    fn values(toks: &[Token]) -> Vec<&str> {
        toks.iter().map(|t| t.v.as_str()).collect()
    }

    /// 조사 §5.2: isWord 는 토큰을 toUpperCase 로 바꿔 견준다 (ſet → SET, ındex → INDEX, straße → STRASSE)
    #[test]
    fn is_word_compares_unicode_uppercase() {
        let src = "ſet ındex straße";
        let toks = tokenize(src).unwrap();
        let mut c = Cursor::new(&toks, src);
        assert!(c.is_word(&["SET", "INDEX"]));
        assert!(!c.is_word(&["set"]));
        c.i = 2;
        assert!(c.is_word(&["STRASSE"]));
        assert!(c.accept_word(&["STRASSE"]));
        assert!(c.done());
    }

    /// lineOf 는 UTF-16 자리 앞의 줄 수다 (대리 쌍 가운데 자리도 센다)
    #[test]
    fn line_of_counts_lines_before_utf16_position() {
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 9].map(|p| line_of("a\n😀\nb", p)),
            [1, 1, 2, 2, 2, 3, 3]
        );
    }

    /// 오류 문구는 `(줄 N)` 또는 `(줄 끝)` 으로 끝난다
    #[test]
    fn errors_name_the_line_or_the_end() {
        let src = "CREATE\n😀 TABLE";
        let toks = tokenize(src).unwrap();
        let mut c = Cursor::new(&toks, src);
        c.expect_word(&["CREATE"]).unwrap();
        assert_eq!(
            c.expect_word(&["VIEW"]),
            Err(CoreError::parse_error("VIEW 필요 (줄 2)"))
        );
        assert_eq!(
            c.expect_word(&["NOT", "NULL"]),
            Err(CoreError::parse_error("NOT NULL 필요 (줄 2)"))
        );
        c.i = 3;
        assert_eq!(
            c.next(),
            Err(CoreError::parse_error("예상치 못한 끝 (줄 끝)"))
        );
        assert_eq!(
            c.expect_op("("),
            Err(CoreError::parse_error("'(' 필요 (줄 끝)"))
        );
    }

    /// 따옴표 없는 숫자 시작 이름은 붙어 있는 단어·숫자까지 원문으로 보여 주는 DigitLeadingNameError 다
    #[test]
    fn ident_reports_digit_leading_names() {
        let src = "x\n2024_sales y";
        let toks = tokenize(src).unwrap();
        let mut c = Cursor::new(&toks, src);
        assert_eq!(c.ident(), Ok("x"));
        assert_eq!(
            c.ident(),
            Err(CoreError::digit_leading_name_error(
                "식별자 필요 — 숫자로 시작하는 이름(2024_sales)은 백틱(`)으로 감싸 주세요 (줄 2)"
            ))
        );
    }

    /// 숫자로 시작하지 않는 숫자 토큰(x'0A')·문자열은 그냥 ParseError 다
    #[test]
    fn ident_rejects_hex_literal_and_string() {
        let src = "x'0A' 'str' `id`";
        let toks = tokenize(src).unwrap();
        let mut c = Cursor::new(&toks, src);
        assert_eq!(c.ident(), Err(CoreError::parse_error("식별자 필요 (줄 1)")));
        assert_eq!(c.ident(), Err(CoreError::parse_error("식별자 필요 (줄 1)")));
        assert_eq!(
            c.string(),
            Err(CoreError::parse_error("문자열 필요 (줄 1)"))
        );
    }

    /// 괄호 원문·값 원문은 원문을 그대로 자른다 (ASCII 밖 글자 앞뒤)
    #[test]
    fn raw_values_slice_the_source() {
        let src = "('한글' , x) DEFAULT CURRENT_TIMESTAMP(3) b'0' _utf8mb4'é' (1 + 2)";
        let toks = tokenize(src).unwrap();
        let mut c = Cursor::new(&toks, src);
        assert_eq!(c.paren_raw(), Ok("'한글' , x"));
        c.expect_word(&["DEFAULT"]).unwrap();
        let raws: Vec<&str> = (0..4).map(|_| c.value_raw().unwrap()).collect();
        assert_eq!(
            raws,
            ["CURRENT_TIMESTAMP(3)", "b'0'", "_utf8mb4'é'", "(1 + 2)"]
        );
        assert!(c.done());
    }

    /// 괄호 깊이 0 의 쉼표로 나눈다. 끝의 빈 묶음은 버리고 가운데 빈 묶음은 둔다
    #[test]
    fn split_top_level_splits_on_depth_zero_commas() {
        let src = "(a, (b, c), d,) e";
        let toks = tokenize(src).unwrap();
        let mut c = Cursor::new(&toks, src);
        let groups: Vec<Vec<&str>> = split_top_level(c.paren_tokens().unwrap())
            .into_iter()
            .map(values)
            .collect();
        assert_eq!(
            groups,
            [vec!["a"], vec!["(", "b", ",", "c", ")"], vec!["d"]]
        );
        assert_eq!(c.peek(0).map(|t| t.v.as_str()), Some("e"));
        assert!(split_top_level(&[]).is_empty());
        let toks = tokenize("a,,b").unwrap();
        let groups: Vec<Vec<&str>> = split_top_level(&toks).into_iter().map(values).collect();
        assert_eq!(groups, [vec!["a"], vec![], vec!["b"]]);
    }

    /// 닫히지 않은 괄호는 끝에서 멈춘다
    #[test]
    fn unclosed_paren_is_unexpected_end() {
        let toks = tokenize("(a").unwrap();
        let mut c = Cursor::new(&toks, "(a");
        assert_eq!(
            c.paren_tokens(),
            Err(CoreError::parse_error("예상치 못한 끝 (줄 끝)"))
        );
    }
}
