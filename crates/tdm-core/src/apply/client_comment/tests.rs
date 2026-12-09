//! client-comment.test.ts 의 내부 경우와 조사 §5.2 위험의 TS 탐침 값. applyScript 를 거치는 경우는 version_comment 의 하네스(test_support)로 돈다 —
//! ALTER 처리기가 더하는 컬럼은 다른 모듈의 것이라 견주지 않고 MySQL 이 실행하는 글과 만든 루틴, 거부를 본다.
//! 아래 표: 받는 스크립트의 실행하는 글은 /tmp/rust-core-t12/probe/gen.ts, 위험 값은 probe/risk.ts 가 TS 로 찍었다
use super::*;
use crate::apply::version_comment::test_support::{
    assert_executed, assert_fast, assert_probe, fill, rejected, routine_names,
};
use crate::js::{Pos, byte_to_utf16};
use crate::lexer::tokenize;
use crate::parse_dump::split_for_apply;

/// TS ROUTINE: 루틴 본문의 SELECT 에 hint 를 둔 스크립트 (구분자 delimiter)
fn routine(hint: &str, delimiter: &str) -> String {
    format!(
        "ALTER TABLE t ADD a INT;\nDELIMITER {delimiter}\nCREATE PROCEDURE p() BEGIN SELECT {hint} 1; END{delimiter}\nDELIMITER ;\nALTER TABLE t ADD b INT;\n"
    )
}

/// 받는 표의 스크립트가 만든 루틴: 루틴 본문이 있는 것은 p 하나, 없는 것은 없다 (TS outcome 의 '/ p')
fn assert_routines(table: &[(&str, &[&str])]) {
    for (script, _) in table {
        let want: &[&str] = if script.contains("CREATE PROCEDURE") {
            &["p"]
        } else {
            &[]
        };
        assert_eq!(routine_names(script), want, "{script:?}");
    }
}

/// TS: 둘째 줄부터 mysql 클라이언트가 달리 읽는 글이 든 여러 줄 힌트 › RE_EXPORT 로 거부한다 — %s
#[test]
fn rejects_multiline_hints_the_client_reads_differently() {
    let cases: Vec<(String, usize, usize)> = vec![
        ("ALTER TABLE t ADD a INT;\n/*+ 메모: 이 컬럼은\n   VIP 등급입니다; 삭제 금지 */\nALTER TABLE t ADD b INT;\n".into(), 2, 2),
        ("ALTER TABLE t ADD a INT /*+ step 1\n  then step 2; done */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(), 1, 0),
        ("/*+------------------------------+\n | v2: 등급 추가; 포인트 추가 |\n +------------------------------+*/\nALTER TABLE t ADD a INT;\n".into(), 1, 1),
        ("ALTER TABLE t ADD a INT /*+ x\n y\n z; */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(), 1, 0),
        ("ALTER TABLE t ADD a INT;\n/*+ a\n b; */;\nALTER TABLE t ADD c INT;\n".into(), 2, 2),
        ("ALTER TABLE t ADD a INT;\nDELIMITER $$\n/*+ a\n b$$ */$$\nDELIMITER ;\nALTER TABLE t ADD c INT;\n".into(), 2, 3),
        (routine("/*+ x\n ;; */", ";;"), 2, 0),
        (routine("/*+ x\n $$ */", "$$"), 2, 0),
        ("ALTER TABLE t ADD a INT;\nALTER TABLE t ADD b INT /*+ note\n don't */;\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD c INT;\n".into(), 2, 0),
        ("ALTER TABLE t ADD a INT /*+ x\n \" */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(), 1, 0),
        ("ALTER TABLE t ADD a INT /*+ x\n ` */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(), 1, 0),
        ("ALTER TABLE t ADD a INT;\n/*+ note\n# end */\nALTER TABLE t ADD b INT;\n".into(), 2, 2),
        ("ALTER TABLE t ADD a INT /*+ x\n-- y */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(), 1, 0),
        ("ALTER TABLE t ADD a INT /*+ x\n /* y */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(), 1, 0),
        ("ALTER TABLE t ADD a INT /*+ x\n \\g */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(), 1, 0),
        ("ALTER TABLE t ADD a INT /*+ x\n \\c */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(), 1, 0),
    ];
    for (script, index, line) in cases {
        let f = rejected(&script);
        assert_eq!(f.index, index, "{script:?} → {f:?}");
        assert!(f.reason.contains("여러 줄에 걸친 힌트 /*+"), "{f:?}");
        let head = if line > 0 {
            format!("앞 문장 뒤(줄 {line})의 ")
        } else {
            "여러 줄".into()
        };
        assert!(f.reason.starts_with(&head), "{f:?}");
        assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
    }
}

/// TS: … › 받는다 — %s (두 클라이언트 모두 렉서와 같다)
#[test]
fn accepts_multiline_hints_both_clients_read_as_lexed() {
    assert_executed(CC_MULTILINE_ACCEPTED);
    assert_routines(CC_MULTILINE_ACCEPTED);
}

/// TS: 힌트·건너뛰는 실행 주석 안의 '\' › 힌트 안의 것은 RE_EXPORT 로 거부한다 — %s
#[test]
fn rejects_client_commands_in_hints() {
    let cases: Vec<(String, usize, usize)> = vec![
        (
            "ALTER TABLE t ADD a INT /*+ \\g */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(),
            1,
            0,
        ),
        (
            "ALTER TABLE t ADD a INT /*+ \\G */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(),
            1,
            0,
        ),
        (
            "ALTER TABLE t ADD a INT /*+ \\c */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(),
            1,
            0,
        ),
        (
            "ALTER TABLE t ADD a INT /*+ \\j */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(),
            1,
            0,
        ),
        (
            "ALTER TABLE t ADD a INT /*+ \\\\ */, ADD b INT;\nALTER TABLE t ADD c INT;\n".into(),
            1,
            0,
        ),
        (routine("/*+ \\g */", ";;"), 2, 0),
        (
            "ALTER TABLE t ADD a INT;\n/*+ \\g */;\nALTER TABLE t ADD b INT;\n".into(),
            2,
            2,
        ),
    ];
    for (script, index, line) in cases {
        let f = rejected(&script);
        assert_eq!(f.index, index, "{script:?} → {f:?}");
        let head = if line > 0 {
            format!("앞 문장 뒤(줄 {line})의 힌트 /*+ 안")
        } else {
            "힌트 /*+ 안".into()
        };
        assert!(f.reason.starts_with(&head), "{f:?}");
        assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
    }
}

/// TS: … › 건너뛰는 실행 주석 안의 것도 RE_EXPORT 로 거부한다 — %s
#[test]
fn rejects_client_commands_in_skipped_comments() {
    for (script, index) in [
        (
            "/*!99999 \\g */ ALTER TABLE t ADD a INT;\nALTER TABLE t ADD b INT;\n",
            1,
        ),
        ("/*!99999 \\c */;\nALTER TABLE t ADD a INT;\n", 1),
        (
            "ALTER TABLE t ADD a INT;\n/*!99999 \\. /tmp/x.sql\n*/;\n",
            2,
        ),
    ] {
        let f = rejected(script);
        assert_eq!(f.index, index, "{script:?} → {f:?}");
        assert!(
            f.reason.contains("건너뛰는 실행 주석 /*!99999 안의 '\\'"),
            "{f:?}"
        );
        assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
    }
}

/// TS: … › 마지막 문장 뒤 힌트의 파일을 읽는 '\.' 도 거부하고 그 줄을 밝힌다 (그 파일의 ALTER 를 실행한다)
#[test]
fn rejects_client_command_in_hint_after_last_statement() {
    let f = rejected("ALTER TABLE t ADD a INT;\n/*+ \\. /tmp/x.sql\n*/\n");
    assert_eq!((f.index, f.line), (0, 2), "{f:?}");
    assert!(
        f.reason.starts_with("마지막 문장 뒤(줄 2)의 힌트 /*+ 안"),
        "{f:?}"
    );
    assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
}

/// TS: … › 받는다 — %s ('\N' 은 그대로 두고, 일반 주석 안의 '\' 는 읽지 않는다)
#[test]
fn accepts_backslash_n_and_backslashes_in_plain_comments() {
    assert_executed(CC_BACKSLASH_ACCEPTED);
}

/// TS: 일반 주석·힌트 안의 '/*' › RE_EXPORT 로 거부한다 — %s
#[test]
fn rejects_comment_openers_the_client_reads_differently() {
    for (script, index, line, part) in [
        (
            "ALTER TABLE t ADD a INT /* x /*/ , ADD b INT;\nALTER TABLE t ADD c INT;\n",
            1,
            0,
            "'/*/'",
        ),
        (
            "ALTER TABLE t ADD a INT /*/*/, ADD b INT;\nALTER TABLE t ADD c INT;\n",
            1,
            0,
            "'/*/'",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/* x /*/\nALTER TABLE t ADD b INT;\n",
            2,
            2,
            "'/*/'",
        ),
        (
            "ALTER TABLE t ADD a INT /* x /*! y */ , ADD b INT */;\nALTER TABLE t ADD c INT;\n",
            1,
            0,
            "'/*!'·'/*+'",
        ),
        (
            "ALTER TABLE t ADD a INT /* x /*+ y */ , ADD b INT */;\nALTER TABLE t ADD c INT;\n",
            1,
            0,
            "'/*!'·'/*+'",
        ),
        (
            "ALTER TABLE t ADD a INT /*+ x /*! y; */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
            1,
            0,
            "힌트 /*+ 안의 '/*!'",
        ),
    ] {
        let f = rejected(script);
        assert_eq!(f.index, index, "{script:?} → {f:?}");
        assert!(f.reason.contains(part), "{f:?}");
        if line > 0 {
            let head = format!("앞 문장 뒤(줄 {line})의 ");
            assert!(f.reason.starts_with(&head), "{f:?}");
        }
        assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
    }
}

/// TS: … › 받는다 — %s (두 클라이언트와 렉서가 같다)
#[test]
fn accepts_comment_openers_read_alike() {
    assert_executed(CC_OPEN_ACCEPTED);
    assert_routines(CC_OPEN_ACCEPTED);
}

/// TS: … › 안의 '/*' 뒤 남는 '*/' 는 두 클라이언트 모두 1064 다 (짝 없는 '*/')
#[test]
fn close_left_after_inner_opener_is_a_stray_close() {
    for script in [
        "ALTER TABLE t ADD a INT /* x /* y */ , ADD b INT */;\n",
        "ALTER TABLE t ADD a INT /*+ x /* y */, ADD b INT */;\n",
    ] {
        let f = rejected(script);
        assert_eq!(f.index, 1, "{f:?}");
        assert!(f.reason.contains("짝 없는 '*/'"), "{f:?}");
    }
}

/// 조사 §5.2 (client-comment): 원문 자리는 UTF-16 이다 — 대리 쌍·한글 뒤의 힌트·주석, 마지막 문장 뒤의 힌트 자리(hidden), 닫지 않은 힌트
#[test]
fn matches_ts_probe_after_non_ascii_text() {
    assert_probe(CC_RISK);
}

/// 조사 §5.2 (client-comment :85): 안내의 번호는 /^\d*/ 로 앞 32자리까지만 보인다 — 문장 안의 건너뛰는 주석은 다섯 자리라 하네스로는 닿지 않아 바로 부른다.
/// TS 탐침 값 (probe/values.ts cc_long_digits_direct — 자리 [25, 74])
#[test]
fn skipped_command_shows_at_most_32_digits() {
    let digits = "1234567890".repeat(4);
    let text = format!("ALTER TABLE t ADD 😀 INT /*!{digits} \\g */;");
    let split = split_for_apply(&text).unwrap();
    let s = &split.statements[0];
    let at = |byte| Pos {
        utf16: byte_to_utf16(&text, byte),
        byte,
    };
    let start = text.find("/*!").unwrap();
    let end = start + text[start..].find("*/").unwrap() + 2;
    let region = Region {
        start: at(start),
        end: at(end),
    };
    assert_eq!((region.start.utf16, region.end.utf16), (25, 74));
    let written = tokenize(&s.statement.ddl).unwrap();
    let e = assert_no_command_in_skipped(&text, s, &written, &[region]).unwrap_err();
    assert_eq!(e.kind, "ApplyFailure");
    assert_eq!(
        e.message,
        "건너뛰는 실행 주석 /*!12345678901234567890123456789012 안의 '\\' 는 받지 않습니다 — mysql 클라이언트는 따옴표·일반 주석 밖의 '\\' 를 클라이언트 명령으로 읽어, '\\g'·'\\G' 는 거기서 문장을 끊어 보내고 '\\c' 는 버퍼를 비우며 '\\.' 은 파일을 읽어 실행하고 모르는 명령은 오류로 멈춥니다 ('\\N' 만 그대로 둡니다) — td-export 로 다시 뽑아 올려 주세요"
    );
}

/// TS apply-performance-statements (COMMAND_CASES 의 힌트·주석): 힌트·주석마다 그 안만 훑는다 — 3 초 안에 (리뷰 15회차 F4, 판정 12)
#[test]
fn hints_and_comments_stay_linear() {
    const HEAD: &str = "ALTER TABLE member ADD a INT ";
    assert_fast(&fill(|_| "/*+ x\n y */".into(), " ", HEAD, ";"), None);
    assert_fast(&fill(|_| "/* x */".into(), " ", HEAD, ";"), None);
    assert_fast(&fill(|_| "/*".into(), " ", HEAD, " */;"), None);
    // 15바이트를 넘는 구분자는 그 DELIMITER 줄에서 거부한다 — 문장 나누기와 힌트 검사는 그대로 원문 길이에 비례해야 한다
    let long = "$".repeat(50_000);
    let head = format!("DELIMITER {long}\n{HEAD}");
    assert_fast(&fill(|_| "/*+ x\n y */".into(), " ", &head, &long), Some(1));
}

mod ts_values;
use ts_values::*;
