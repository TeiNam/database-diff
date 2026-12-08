//! comment-text.ts: '-- ' 주석 줄 만들기. 주석 줄에 들어가는 모든 문자열(객체·컬럼 이름, 사유, notes, 주석 처리한 SQL)은 여기를 거친다.
//! 백틱 식별자는 줄바꿈을 담을 수 있어(`a\nDROP TABLE x;`) 그대로 넣으면 주석이 끝나고 다음 줄이 실행문이 된다 (주입).
//! 줄바꿈·CR·그 밖의 제어 문자를 '\n'·'\r'·'\xHH' 표기로 바꿔 한 줄 안에 가둔다 (탭은 줄을 끝내지 않으므로 둔다)
use std::sync::LazyLock;

use regex_lite::{Captures, Regex};
use serde_json::Value;

use crate::api::read_arg;
use crate::error::CoreError;

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "commentLine" => Some(
            read_arg::<String>(name, args.first().unwrap_or(&Value::Null))
                .map(|text| Value::String(comment_line(&text))),
        ),
        _ => None,
    }
}

/// TS `CONTROL` `/[\x00-\x08\x0a-\x1f\x7f]/g` 를 `NAMED[c] ?? \xHH` (소문자 2자리 16진)로 바꾼다
pub fn escape_comment_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0'..='\x08' | '\x0a'..='\x1f' | '\x7f' => {
                out.push_str(&format!("\\x{:02x}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out
}

/// 블록 주석 표식 무력화: '*/' → '*\/', '/*' → '/\*' (왼쪽부터 겹치지 않게). 실행 문장 경계 검사(statement-check)가 mysql 클라이언트를
/// 블록 주석 밖에 두지만, 혹시 클라이언트가 블록 주석 안이라면 '-- ' 줄 속 '*/' 가 그 주석을 닫아 줄의 나머지가 실행문이 된다 (12회차 심층 방어)
static COMMENT_MARK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\*/|/\*").expect("상수 정규식"));

fn neutralize(text: &str) -> String {
    let mark = |m: &Captures| if &m[0] == "*/" { "*\\/" } else { "/\\*" };
    COMMENT_MARK.replace_all(text, mark).into_owned()
}

/// 한 줄 안내: '-- ' + 이스케이프한 text (머리 주석의 객체 이름, notes, 수동 확인 사유)
pub fn comment_line(text: &str) -> String {
    format!("-- {}", neutralize(&escape_comment_text(text)))
}

/// 여러 줄 SQL 을 줄마다 주석 처리한다 (SQL 의 줄바꿈은 줄을 나누고, 줄 안의 다른 제어 문자는 이스케이프한다).
/// 주석 처리한 SQL 은 DBA 가 주석을 벗겨 그대로 실행할 수 있어야 하므로 블록 주석 표식은 바꾸지 않는다 (/*!50100 … */ 등)
pub fn comment_lines(sql: &str) -> String {
    sql.split('\n')
        .map(|line| format!("-- {}", escape_comment_text(line)))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::call;

    /// TS: escapeCommentText › 줄바꿈·CR·제어 문자를 이스케이프하고 탭·일반 문자는 둔다
    #[test]
    fn escapes_newlines_and_control_chars_but_keeps_tab() {
        assert_eq!(
            escape_comment_text("a\nb\r\nc\u{0}d\u{7f}e\tf */ ;"),
            "a\\nb\\r\\nc\\x00d\\x7fe\tf */ ;"
        );
    }

    /// 조사 §5.2: 제어 문자는 소문자 2자리 16진이다. C1 제어 문자·U+2028 은 그대로 둔다
    #[test]
    fn control_chars_become_lowercase_hex() {
        assert_eq!(
            escape_comment_text("\u{1}\u{1f}\u{7f}\u{1b}\t\u{85}\u{9f}\u{2028}"),
            "\\x01\\x1f\\x7f\\x1b\t\u{85}\u{9f}\u{2028}"
        );
    }

    /// 블록 주석 표식은 왼쪽부터 겹치지 않게 무력화한다
    #[test]
    fn comment_line_neutralizes_block_comment_marks() {
        assert_eq!(
            comment_line("a\nb\u{1}*/x/*\u{7f}"),
            "-- a\\nb\\x01*\\/x/\\*\\x7f"
        );
        assert_eq!(comment_line("/*/"), "-- /\\*/");
        assert_eq!(comment_line("*/*"), "-- *\\/*");
    }

    /// 여러 줄은 줄마다 주석 처리하고 줄 안의 제어 문자만 이스케이프한다 (블록 주석 표식은 둔다)
    #[test]
    fn comment_lines_comment_each_line() {
        assert_eq!(comment_lines("a\nb\r\u{1}"), "-- a\n-- b\\r\\x01");
        assert_eq!(comment_lines("/*!50100 x */"), "-- /*!50100 x */");
        assert_eq!(comment_lines(""), "-- ");
    }

    #[test]
    fn dispatches_comment_line() {
        assert_eq!(
            call("commentLine", r#"["a\n*/"]"#),
            r#"{"ok":"-- a\\n*\\/"}"#
        );
    }
}
