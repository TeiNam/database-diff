//! unicode-space.test.ts 의 내부 경우와 조사 §5.2 위험의 TS 탐침 값. applyScript 를 거치는 경우는 version_comment 의 하네스(test_support)로 돈다 —
//! ALTER 처리기가 더하는 컬럼(이름·COMMENT)은 다른 모듈의 것이라 견주지 않고 MySQL 이 실행하는 글과 거부를 본다.
//! 아래 표: 받는 스크립트의 실행하는 글은 /tmp/rust-core-t12/probe/gen.ts, 위험 값은 probe/risk.ts 가 TS 로 찍었다
use crate::apply::types::RE_EXPORT;
use crate::apply::version_comment::test_support::{
    Failure, assert_executed, assert_probe, rejected, routine_names,
};
use crate::lexer::tokenize;

const NBSP: char = '\u{A0}';
const IDEOGRAPHIC: char = '\u{3000}';
const BOM: char = '\u{FEFF}';

/// TS expectRejected: 문장 번호, 안내의 글자 코드, RE_EXPORT 로 끝나는지
fn assert_rejected(f: &Failure, index: usize, code: &str) {
    assert_eq!(f.index, index, "{f:?}");
    let part = format!("ASCII 가 아닌 공백(U+{code})");
    assert!(f.reason.contains(&part), "{f:?}");
    assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
}

/// TS: 따옴표·주석 밖의 ASCII 가 아닌 공백 › %s 는 RE_EXPORT 로 거부한다
#[test]
fn rejects_non_ascii_spaces_outside_quotes_and_comments() {
    for (script, code) in [
        (format!("ALTER TABLE t ADD {NBSP}nick VARCHAR(20);"), "00A0"),
        (format!("ALTER TABLE t ADD nick{NBSP} INT;"), "00A0"),
        (
            format!("CREATE TABLE u (\n{NBSP}{NBSP}id INT PRIMARY KEY\n);"),
            "00A0",
        ),
        (format!("{NBSP}ALTER TABLE t ADD nick INT;"), "00A0"),
        (format!("ALTER TABLE t ADD {IDEOGRAPHIC}nick INT;"), "3000"),
        (
            format!("ALTER TABLE t ADD a INT;\n{BOM}ALTER TABLE t ADD b INT;"),
            "FEFF",
        ),
        (
            format!("SET{NBSP}@x = 1;\nALTER TABLE t ADD a INT;"),
            "00A0",
        ),
        (
            format!("/*!40101 SET{NBSP} NAMES utf8mb4 */;\nALTER TABLE t ADD a INT;"),
            "00A0",
        ),
    ] {
        let index = if script.starts_with("ALTER TABLE t ADD a INT;") {
            2
        } else {
            1
        };
        assert_rejected(&rejected(&script), index, code);
    }
}

/// TS: … › 문자열·백틱·주석과 건너뛰는 실행 주석 안의 것, 스크립트 맨 앞 BOM 은 받는다 (문장 다섯)
#[test]
fn accepts_spaces_in_quotes_comments_and_skipped_comments() {
    assert_executed(US_ACCEPTED);
}

/// TS: … › 건너뛰는 실행 주석의 */ 바로 뒤 NBSP 는 RE_EXPORT 로 거부한다 (변이 M1)
#[test]
fn rejects_space_right_after_skipped_comment() {
    let f = rejected(&format!("ALTER TABLE t ADD /*!99999 x */{NBSP}nick INT;"));
    assert_rejected(&f, 1, "00A0");
}

/// TS: … › 렉서는 그대로 토큰 사이의 NBSP 를 공백으로 건너뛴다 (덤프 파서)
#[test]
fn lexer_still_skips_spaces_between_tokens() {
    let toks = tokenize(&format!("ADD {NBSP}nick INT")).unwrap();
    let values: Vec<&str> = toks.iter().map(|t| t.v.as_str()).collect();
    assert_eq!(values, ["ADD", "nick", "INT"]);
}

const ROUTINE: &str = "DELIMITER ;;\nCREATE PROCEDURE p() BEGIN SELECT 1; END ;;\nDELIMITER ;\nALTER TABLE t ADD b INT;";

/// TS: 문장 앞 덩어리의 ASCII 가 아닌 공백 › %s 의 것은 RE_EXPORT 로 거부한다 (안내에 그 줄)
#[test]
fn rejects_non_ascii_spaces_before_the_statement() {
    for (script, index, line) in [
        (format!("ALTER TABLE t ADD a INT;\n{NBSP}\n{ROUTINE}"), 2, 2),
        (format!("ALTER TABLE t ADD a INT;\n{NBSP}{ROUTINE}"), 2, 2),
        (
            format!(
                "ALTER TABLE t ADD a INT;\nDELIMITER {NBSP};;\nCREATE PROCEDURE p() BEGIN SELECT 1; END ;;\nDELIMITER ;"
            ),
            2,
            2,
        ),
        (
            format!("ALTER TABLE t ADD a INT;\n{NBSP};\nALTER TABLE t ADD b INT;"),
            2,
            2,
        ),
        (
            format!("/*!40101 {IDEOGRAPHIC} */;\nALTER TABLE t ADD b INT;"),
            1,
            1,
        ),
    ] {
        let code = if script.contains(IDEOGRAPHIC) {
            "3000"
        } else {
            "00A0"
        };
        let f = rejected(&script);
        assert_rejected(&f, index, code);
        assert!(f.reason.contains(&format!("줄 {line}")), "{f:?}");
    }
}

/// TS: … › 건너뛰는 실행 주석·주석 안의 것과 마지막 문장 뒤의 것은 받는다 (루틴 p 도 만든다)
#[test]
fn accepts_spaces_in_skipped_comments_comments_and_after_last_statement() {
    assert_executed(US_LEADING_ACCEPTED);
    assert_eq!(routine_names(US_LEADING_ACCEPTED[1].0), ["p"]);
}

/// 조사 §5.2 (unicode-space): JS 공백 집합 — U+0085·U+180E·U+200B 는 공백이 아니라 단어의 글자이고 U+FEFF·U+1680·U+2028·U+202F 는 공백이다.
/// 안내의 코드는 첫 UTF-16 단위, 줄은 대리 쌍 뒤에서도 TS 와 같다
#[test]
fn matches_ts_probe_on_the_js_space_set() {
    assert_probe(US_RISK);
}

mod ts_values;
use ts_values::*;
