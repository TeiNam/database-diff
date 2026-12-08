//! sql-safety.ts: 출력 DDL 에 따옴표 없이 들어가는 입력 값의 허용 목록 (MD·SQL 덤프 출처 공통, 스펙 4.6 주입 방지).
//! 이름은 quote_ident, 문자열은 quote_string 으로 인용하므로 여기서는 인용하지 않고 그대로 찍는 값만 본다.
//! 맞지 않으면 UnsafeValueError 다 — 파서가 그 객체를 parse-error 로 남긴다
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::comment_scan::scan_gaps;
use crate::error::CoreError;
use crate::js::{js_trim, quote_json_string, regex};
use crate::lexer::{LexMode, Token, TokenType, tokenize};

/// ON UPDATE 에 올 수 있는 값 (SHOW CREATE·information_schema 표기). `$` 는 글 끝뿐이다
static ON_UPDATE_VALUE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^current_timestamp(\(\d*\))?$"));

fn fail<T>(what: &str, value: &str) -> Result<T, CoreError> {
    Err(CoreError::unsafe_value_error(format!(
        "{what} 값이 허용 형식이 아닙니다: {}",
        quote_json_string(value)
    )))
}

/// 엔진·문자셋·콜레이션·행 형식 등 식별자형 값 `/^\w+$/` (ASCII 단어 글자)
fn is_word_value(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// mysql 클라이언트가 문장 밖에서 명령으로 읽는 단어 (줄 맨 앞) `/^DELIMITER$/i`
fn is_client_command(word: &str) -> bool {
    word.eq_ignore_ascii_case("DELIMITER")
}

pub fn assert_word<'a>(value: &'a str, what: &str) -> Result<&'a str, CoreError> {
    if is_word_value(value) {
        Ok(value)
    } else {
        fail(what, value)
    }
}

pub fn assert_on_update(value: &str) -> Result<&str, CoreError> {
    if ON_UPDATE_VALUE.is_match(value) {
        Ok(value)
    } else {
        fail("ON UPDATE", value)
    }
}

fn lex(src: &str, what: &str) -> Result<Vec<Token>, CoreError> {
    tokenize(src).or_else(|e| {
        if e.kind == "LexError" {
            fail(what, src)
        } else {
            Err(e)
        }
    })
}

/// 토큰 사이(앞뒤 포함)에 공백 말고 다른 글자가 있으면 주석이다 (lexer 는 주석을 건너뛴다).
/// 토큰 자리를 자를 수 없으면 주석이 있다고 본다 (fail-closed)
fn has_comment(src: &str, toks: &[Token]) -> bool {
    let mut pos = 0;
    for (start, end) in toks
        .iter()
        .map(|t| (t.bs, t.be))
        .chain([(src.len(), src.len())])
    {
        if src
            .get(pos..start)
            .is_none_or(|gap| !js_trim(gap).is_empty())
        {
            return true;
        }
        pos = end;
    }
    false
}

fn is_op(t: Option<&Token>, values: &[&str]) -> bool {
    t.is_some_and(|t| t.t == TokenType::Op && values.contains(&t.v.as_str()))
}

/// 식(Default 식, 인덱스 식, 생성 컬럼 식, CHECK 식)과 뷰 본문: 문장 끝(;)·주석·괄호 불균형·클라이언트 명령(DELIMITER, '\\g' 같은
/// 백슬래시 명령)이 있으면 거부한다. 한 식 안에서는 어느 것도 나올 수 없다.
/// allow_comments: SHOW CREATE VIEW 본문처럼 주석이 문장 경계를 바꾸지 않는 출처 (최종 단일 문장 검사가 다시 본다). 그때도 주석은
/// 평평해야 한다 — 주석 안 '/*', hint 안 백슬래시·delimiter 는 mysql 클라이언트의 주석 경계를 바꾼다 (comment-scan, 12회차)
pub fn assert_expression<'a>(
    src: &'a str,
    what: &str,
    allow_comments: bool,
) -> Result<&'a str, CoreError> {
    let toks = lex(src, what)?;
    if !allow_comments && has_comment(src, &toks) {
        return fail(what, src);
    }
    if allow_comments && !scan_gaps(src, &toks, &LexMode::default()).safe {
        return fail(what, src);
    }
    let mut depth: i64 = 0;
    for t in &toks {
        if t.t == TokenType::Word && is_client_command(&t.v) {
            return fail(what, src);
        }
        if t.t != TokenType::Op {
            continue;
        }
        match t.v.as_str() {
            ";" | "\\" => return fail(what, src),
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth < 0 {
                    return fail(what, src);
                }
            }
            _ => {}
        }
    }
    if depth == 0 { Ok(src) } else { fail(what, src) }
}

/// MySQL 데이터 타입: 이름(단어) 뒤에 선택적인 괄호 하나 — 숫자 목록(varchar(32), decimal(10,2)) 또는 문자열 목록(enum·set) —
/// 그 뒤에 수식 단어(unsigned, zerofill, CHARACTER SET x, COLLATE x …). 단어는 \w+ 만 허용한다
pub fn assert_data_type(src: &str) -> Result<&str, CoreError> {
    const WHAT: &str = "타입";
    let toks = lex(src, WHAT)?;
    if toks.is_empty() || has_comment(src, &toks) {
        return fail(WHAT, src);
    }
    let is_word = |t: Option<&Token>| {
        t.is_some_and(|t| t.t == TokenType::Word && is_word_value(&t.v) && !is_client_command(&t.v))
    };
    let words_from = |i: usize| {
        let rest = toks.get(i..).unwrap_or_default();
        i + rest.iter().take_while(|t| is_word(Some(t))).count()
    };
    let mut i = words_from(0);
    if i == 0 {
        return fail(WHAT, src);
    }
    if is_op(toks.get(i), &["("]) {
        i += 1;
        // 값(숫자·문자열)과 구분자(',' 또는 닫는 ')')가 번갈아 온다
        loop {
            let arg = toks.get(i);
            i += 1;
            if !arg.is_some_and(|t| matches!(t.t, TokenType::Number | TokenType::String)) {
                return fail(WHAT, src);
            }
            let sep = toks.get(i);
            i += 1;
            if !is_op(sep, &[",", ")"]) {
                return fail(WHAT, src);
            }
            if is_op(sep, &[")"]) {
                break;
            }
        }
    }
    let end = words_from(i);
    if end == toks.len() {
        Ok(src)
    } else {
        fail(WHAT, src)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 받는 값은 그대로 돌려주고, 거부한 값은 UnsafeValueError `{what} 값이 허용 형식이 아닙니다: {JSON.stringify 표기}` 다 (값은 TS 탐침)
    fn check(
        what: &str,
        accepted: &[&str],
        rejected: &[(&str, &str)],
        f: impl Fn(&str) -> Result<&str, CoreError>,
    ) {
        for v in accepted {
            assert_eq!(f(v), Ok(*v), "{v:?}");
        }
        for (v, shown) in rejected {
            let e = f(v).expect_err(v);
            let message = format!("{what} 값이 허용 형식이 아닙니다: {shown}");
            assert_eq!((e.kind, e.message), ("UnsafeValueError", message), "{v:?}");
        }
    }

    /// TS: client-boundary › '식·뷰 본문(allowComments)의 주석 안 /* 는 거부한다'
    #[test]
    fn rejects_slash_star_inside_comments_with_allow_comments() {
        assert!(assert_expression("select 1 /* /*! */ AS `a`", "뷰 본문", true).is_err());
        assert!(assert_expression("select /*+ \\! id */ 1", "뷰 본문", true).is_err());
        assert_eq!(
            assert_expression("select 1 /* x */ AS `a`", "뷰 본문", true),
            Ok("select 1 /* x */ AS `a`")
        );
    }

    /// 조사 §5.2 :19 — 문구의 값은 JSON.stringify 표기다 (", \, 제어 문자는 이스케이프하고 ASCII 밖·U+2028 은 그대로).
    /// 조사 §5.2 :10 — `/^\w+$/` 는 ASCII 단어 글자이고 `$` 는 끝뿐이다 (끝 줄바꿈 앞에서 맞지 않는다)
    #[test]
    fn word_value_is_ascii_word_chars_and_message_is_json_quoted() {
        check(
            "엔진",
            &["InnoDB", "utf8mb4_0900_ai_ci"],
            &[
                ("é", "\"é\""),
                ("", "\"\""),
                ("a b", "\"a b\""),
                ("a\n", "\"a\\n\""),
                ("a\"\u{1}é😀 \\\u{2028}", "\"a\\\"\\u0001é😀 \\\\\u{2028}\""),
            ],
            |v| assert_word(v, "엔진"),
        );
    }

    /// 조사 §5.2 :12 — `/^current_timestamp(\(\d*\))?$/i`: ASCII 대소문자 무시(ı 는 i 가 아니다), ASCII 숫자, 끝 줄바꿈 없음
    #[test]
    fn on_update_value_is_current_timestamp_with_optional_digits() {
        check(
            "ON UPDATE",
            &[
                "CURRENT_TIMESTAMP",
                "current_timestamp(6)",
                "current_timestamp()",
            ],
            &[
                ("CURRENT_TIMESTAMP(6)\n", "\"CURRENT_TIMESTAMP(6)\\n\""),
                ("current_timestamp(٣)", "\"current_timestamp(٣)\""),
                ("now()", "\"now()\""),
                ("current_tımestamp", "\"current_tımestamp\""),
                ("CURRENT_TIMESTAMP (6)", "\"CURRENT_TIMESTAMP (6)\""),
                ("current_timestamp(6", "\"current_timestamp(6\""),
                ("current_timestampx", "\"current_timestampx\""),
            ],
            assert_on_update,
        );
    }

    /// 식: 문장 끝(;)·백슬래시·괄호 불균형·DELIMITER(ASCII 대소문자 무시)·주석(줄 주석·#·실행 주석)·LexError 는 거부한다.
    /// allowComments 는 평평한 주석만 받고 문장 끝·괄호 불균형은 그대로 거부한다
    #[test]
    fn expression_rejects_statement_ends_comments_and_client_commands() {
        check(
            "식",
            &[
                "a + 1",
                "((a))",
                "delımiter",
                "f(\u{3000}a)",
                "concat('a;', `b\\`)",
            ],
            &[
                ("a; b", "\"a; b\""),
                ("a \\ b", "\"a \\\\ b\""),
                ("(a", "\"(a\""),
                ("a)", "\"a)\""),
                (")(", "\")(\""),
                ("DeLiMiTeR", "\"DeLiMiTeR\""),
                ("a /* x */", "\"a /* x */\""),
                ("a -- x\n", "\"a -- x\\n\""),
                ("'unclosed", "\"'unclosed\""),
                ("a # x", "\"a # x\""),
                ("a /*! b */", "\"a /*! b */\""),
            ],
            |v| assert_expression(v, "식", false),
        );
        check(
            "뷰 본문",
            &["select 1 -- c\n", "select /*!50000 1 */"],
            &[
                ("select 1 /* x */;", "\"select 1 /* x */;\""),
                ("select (1 /* x */", "\"select (1 /* x */\""),
            ],
            |v| assert_expression(v, "뷰 본문", true),
        );
    }

    /// 타입: \w+ 단어들 + 괄호 하나(숫자·문자열 목록) + 단어들. ASCII 밖 글자는 lexer 가 단어에 붙이므로 거부된다
    #[test]
    fn data_type_is_words_with_one_argument_list() {
        let rejected = [
            "int(",
            "int(1,)",
            "int ()",
            "",
            " ",
            "delimiter",
            "int /* x */",
            "int(1)(2)",
            "(1)",
            "int(1) x(2)",
            "é",
            "int(a)",
            "set('a' 'b')",
            "int(1",
            "int\u{3000}unsigned",
            "int\u{A0}unsigned",
            "int(1) DELIMITER",
            "varchar(1')",
        ]
        .map(|v| (v, format!("\"{v}\"")));
        let rejected: Vec<(&str, &str)> = rejected.iter().map(|(v, s)| (*v, s.as_str())).collect();
        check(
            "타입",
            &[
                "varchar(32)",
                "decimal(10,2) unsigned zerofill",
                "enum('a','b')",
                "int unsigned",
                "varchar(32) CHARACTER SET utf8mb4",
                "double precision",
            ],
            &rejected,
            assert_data_type,
        );
    }
}
