//! version-comment.test.ts 의 내부 경우와 조사 §5.2 위험의 TS 탐침 값. applyScript 를 거치는 경우는 하네스(test_support)로 돈다 — 다른 모듈(ALTER·SET 처리기,
//! applyScript 의 '적용할 DDL 문장이 없습니다')이 내는 결과는 견주지 않고 이 모듈들이 내는 것(실행하는 글·거부)만 본다. 같은 파일의 splitForApply 셋은
//! parse_dump/tests.rs 가 옮겼다. 아래 표: 받는 스크립트의 실행하는 글은 /tmp/rust-core-t12/probe/gen.ts, 위험 값은 probe/risk.ts 가 TS 로 찍었다
use super::test_support::{
    apply_to, assert_executed, assert_fast, assert_probe, assert_re_export, fill, rejected,
    routine_names, td_export,
};
use super::*;
use crate::apply::state::test_support::empty_state;
use crate::lexer::tokenize;
use crate::parse_dump::{parse_sql_dump, split_for_apply};

/// TS: 8.0·8.4 가 모두 건너뛰는 실행 주석 › 통째로 감싼 문장은 주석뿐인 문장이라 적용하지 않는다 (문장 수에는 센다).
/// 없는 테이블의 ALTER(2번 문장)와 '적용할 DDL 문장이 없습니다'는 ALTER 처리기·applyScript 의 것이라 실행하는 글만 본다
#[test]
fn wrapped_statement_is_comment_only() {
    assert_executed(VC_WRAPPED);
}

/// TS: … › 문장 가운데의 것은 그 글만 건너뛴다 (뒤에 이어진 문장도, 실행하는 주석 안에 든 것도)
#[test]
fn skips_only_the_comment_inside_a_statement() {
    assert_executed(VC_MIDDLE);
}

/// TS: … › 건너뛰는 SET 은 세션 값을 바꾸지 않는다 — 모르는 값도 그대로 모른다. 건너뛴 SET 은 실행하는 글이 없다.
/// 세션 값을 정하는 SET 처리기는 다른 모듈이라 그 값을 상태에 두고, 뒤 루틴이 그 값을 기억하는지(모르면 거부하는지) 본다
#[test]
fn skipped_set_changes_no_session_value() {
    assert_executed(VC_SKIPPED_SET);
    let mut st = empty_state();
    st.sql_mode = "STRICT_TRANS_TABLES".into();
    apply_to(&mut st, VC_SKIPPED_SET[0].0).unwrap();
    assert_eq!(
        st.model.routines[0].sql_mode.as_deref(),
        Some("STRICT_TRANS_TABLES")
    );
    let unknown = "서버 변수 값(@@global·@@persist 의 sql_mode)은 알 수 없습니다";
    let mut st = empty_state();
    st.sql_mode_unknown = Some(unknown.into());
    let f = apply_to(&mut st, VC_SKIPPED_SET[1].0).unwrap_err();
    assert_re_export(&f, 4, &[unknown]);
}

/// TS: … › 루틴을 통째로 감싼 것은 건너뛰고, 루틴 정의 안의 것은 지금처럼 거부한다
#[test]
fn wrapped_routine_is_skipped_and_marks_in_routine_are_rejected() {
    assert_executed(VC_WRAPPED_ROUTINE);
    assert!(routine_names(VC_WRAPPED_ROUTINE[0].0).is_empty());
    let f = rejected(
        "DELIMITER //\nCREATE PROCEDURE p() BEGIN /*!99999 SELECT 1; */ SELECT 2; END //\nDELIMITER ;",
    );
    assert_re_export(&f, 1, &["루틴 정의 안의 실행 주석"]);
}

/// TS: … › 구분자가 건너뛰는 주석 안에 있으면 MySQL 처럼 닫히지 않은 주석으로 거부하고, 그 안의 주석은 RE_EXPORT 로 거부한다
#[test]
fn skipped_comment_must_close_before_the_delimiter() {
    let f = rejected("/*!99999 SET @a = 1; SET @b = 2 */;\nALTER TABLE t ADD c INT;");
    assert_eq!(f.index, 1);
    assert!(f.reason.contains("(MySQL 1064)"), "{f:?}");
    let f = rejected("/*!99999 ALTER TABLE t ADD c INT /* 메모 */ */;");
    assert_re_export(&f, 1, &["/*!99999"]);
    // 첫 '*/' 와 겹친 '/*/' 도 안의 주석이다
    let f = rejected("ALTER TABLE t ADD a INT /*!99999 /*/ , ADD b INT */;");
    assert_re_export(&f, 1, &["/*!99999 안의 주석"]);
}

/// TS: … › 건너뛰는 실행 주석 안의 줄 주석은 RE_EXPORT 로 거부한다 — %s
#[test]
fn rejects_line_comment_in_skipped_comment() {
    for script in [
        "/*!99999 -- ignored */ ALTER TABLE t ADD real_col INT;\nALTER TABLE t ADD second_col INT;",
        "/*!99999 # ignored */ ALTER TABLE t ADD real_col INT;\nALTER TABLE t ADD second_col INT;",
        "ALTER TABLE t ADD a INT /*!99999 # 나중에 */\n , ADD b INT */;",
        "ALTER TABLE t ADD a INT /*!99999 -- todo */\r\n , ADD b INT */;",
        "ALTER TABLE t ADD a INT /*!99999 , ADD b INT --\tnote\n */;",
    ] {
        assert_re_export(&rejected(script), 1, &["/*!99999", "줄 주석"]);
    }
}

/// TS: … › 마지막 문장 뒤의 건너뛰는 주석 안에서 줄 주석이 DDL 을 삼켜도 거부하고, 안내에 그 줄을 밝힌다
#[test]
fn rejects_line_comment_after_last_statement_with_its_line() {
    for end in ["", "\n", "\n*/\n"] {
        let f = rejected(&format!(
            "ALTER TABLE t ADD a INT;\n/*!99999 -- x */ ALTER TABLE t ADD c INT;{end}"
        ));
        assert_eq!((f.index, f.line), (0, 2), "{f:?}");
        let part = "마지막 문장 뒤(줄 2)의 건너뛰는 실행 주석 /*!99999 안의 줄 주석";
        assert_re_export(&f, 0, &[part]);
    }
    assert_executed(VC_TRAILING_CLOSED);
}

/// TS: … › 줄 주석이 아닌 -- 와 건너뛰는 주석 밖의 줄 주석, 실행하는 주석 안의 줄 주석은 받는다
#[test]
fn accepts_dashes_and_line_comments_outside_skipped_comments() {
    assert_executed(VC_LINE_COMMENT_ACCEPTED);
}

/// TS: 실행하는 실행 주석 (번호 없음, 80046 이하) › %s 는 안의 글을 실행한다
#[test]
fn runs_unnumbered_and_low_versions() {
    assert_executed(VC_RUNS);
}

/// TS: … › 구분자까지 닫히지 않은 실행하는 주석은 1064 로 거부한다 — %s
#[test]
fn rejects_running_comment_unclosed_at_the_delimiter() {
    for (script, index) in [
        (
            "/*!40101 ALTER TABLE t ADD c INT ;\n*/;\nALTER TABLE t ADD d INT;",
            1,
        ),
        ("ALTER TABLE t ADD c INT /*!40101 , ADD d INT ;\n*/;", 1),
        ("/*! ALTER TABLE t ADD c INT ;\n*/;", 1),
        ("/*!40101 ALTER TABLE t COMMENT '*/' ;\n*/;", 1),
        ("/*!40101 ALTER TABLE t ADD c INT -- x */\n;\n*/;", 1),
        (
            "/*!40101 ALTER TABLE t ADD c INT /*!99999 , ADD d INT */ ;\n*/;",
            1,
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!40101 ALTER TABLE t ADD c INT",
            2,
        ),
        (
            "/*!40101 ;\nALTER TABLE t ADD c INT */;\nALTER TABLE t ADD d INT;",
            1,
        ),
        ("/*!40101 ;\n*/;\nALTER TABLE t ADD c INT;", 1),
    ] {
        let f = rejected(script);
        assert_eq!(f.index, index, "{script:?} → {f:?}");
        assert!(f.reason.contains("(MySQL 1064)"), "{f:?}");
    }
}

/// TS: … › 안에서 연 실행하는 주석은 처음 만난 */ 에서 함께 닫히고, 마지막 문장 뒤의 것은 앞 DDL 을 모두 적용한 뒤라 받는다
#[test]
fn inner_running_comment_closes_with_the_outer() {
    assert_executed(VC_CLOSED_TOGETHER);
}

/// TS: 서버 버전에 따라 실행 여부가 갈리는 실행 주석 › /*!%s …*/ 는 8.0.46 이 건너뛰고 8.4 판에 따라 실행해 RE_EXPORT 로 거부한다
#[test]
fn rejects_versions_that_differ_between_servers() {
    for version in ["80047", "80400", "80411", "80412", "80499"] {
        let mark = format!("/*!{version}");
        let f = rejected(&format!("/*!{version} ALTER TABLE t ADD COLUMN a INT */;"));
        assert_re_export(&f, 1, &[&mark, "서버 버전"]);
        let f = rejected(&format!(
            "ALTER TABLE t ADD a INT /*!{version} , ADD b INT */;"
        ));
        assert_re_export(&f, 1, &[&mark]);
    }
}

/// TS: … › 번호가 다섯 자리가 아닌 /*!%s …*/ 는 RE_EXPORT 로 거부한다 (MySQL 8.0·8.4 가 번호를 다르게 읽는다)
#[test]
fn rejects_versions_that_are_not_five_digits() {
    for digits in ["1", "8004", "100000", "800460"] {
        let f = rejected(&format!("/*!{digits} ALTER TABLE t ADD COLUMN a INT */;"));
        assert_re_export(&f, 1, &[&format!("/*!{digits}"), "다섯 자리"]);
    }
}

/// TS: 마지막 문장 뒤의 실행 주석 › 판에 따라 건너뛰는 번호에서 줄 주석이 첫 */ 를 가리면 RE_EXPORT 로 거부하고 그 줄을 밝힌다 — %s
#[test]
fn rejects_hidden_close_after_last_statement_for_any_skippable_version() {
    for (tail, mark) in [
        ("/*!100000 -- x */ ALTER TABLE t ADD c INT;", "/*!100000"),
        ("/*!100000 # x */ ALTER TABLE t ADD c INT;", "/*!100000"),
        ("/*!80400 -- x */ ALTER TABLE t ADD c INT;", "/*!80400"),
        ("/*!80047 -- x */ ALTER TABLE t ADD c INT;", "/*!80047"),
        (
            "/*!80499 -- ignored */ ALTER TABLE t ADD real_col INT;",
            "/*!80499",
        ),
        (
            "/*!80499 # ignored */ ALTER TABLE t ADD real_col INT;\r\n",
            "/*!80499",
        ),
    ] {
        let f = rejected(&format!("ALTER TABLE t ADD a INT;\r\n\r\n{tail}"));
        assert_eq!((f.index, f.line), (0, 3), "{f:?}");
        let part = format!(
            "마지막 문장 뒤(줄 3)의 서버 버전에 따라 건너뛰는 실행 주석 {mark} 안의 줄 주석"
        );
        assert_re_export(&f, 0, &[&part]);
    }
}

/// TS: … › %j 는 받는다 (실행하는 주석 안의 줄 주석과 첫 '*/' 앞 줄에서 끝나는 줄 주석)
#[test]
fn accepts_line_comments_that_hide_nothing_after_last_statement() {
    assert_executed(VC_TRAILING_ACCEPTED);
}

/// TS: … › 8.0·8.4 가 모두 건너뛰는 번호 안의 줄 주석은 첫 */ 를 가리지 않아도 거부한다 (보수적)
#[test]
fn rejects_any_line_comment_in_comment_skipped_by_both() {
    let f = rejected("ALTER TABLE t ADD a INT;\n/*!99999 -- 메모\n*/;");
    let part = "마지막 문장 뒤(줄 2)의 건너뛰는 실행 주석 /*!99999 안의 줄 주석";
    assert_re_export(&f, 0, &[part]);
}

/// TS: … › 어느 판이든 건너뛸 수 있는 번호 안의 주석은 RE_EXPORT 로 거부한다
#[test]
fn rejects_comment_inside_skippable_comment_after_last_statement() {
    for (script, part) in [
        (
            "ALTER TABLE t ADD a INT;\n/*!99999 /* x */ -- y */ ALTER TABLE t ADD c INT;",
            "마지막 문장 뒤(줄 2)의 건너뛰는 실행 주석 /*!99999 안의 주석",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!80400 /*!99999 */ -- y */ ALTER TABLE t ADD c INT;",
            "서버 버전에 따라 건너뛰는 실행 주석 /*!80400 안의 주석",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!99999 /*/ */ -- y */ ALTER TABLE t ADD c INT;",
            "/*!99999 안의 주석",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!40101 /* x */ -- y */ ALTER TABLE t ADD c INT;",
            "마지막 문장 뒤(줄 2)의 실행 주석 /*!40101 안의 주석",
        ),
    ] {
        assert_re_export(&rejected(script), 0, &[part]);
    }
}

/// TS: … › 번호 바로 뒤에 붙은 주석도 안의 주석으로 거부한다
#[test]
fn rejects_comment_right_after_the_version() {
    for (script, index, part) in [
        (
            "ALTER TABLE t ADD a INT /*!99999/* x */ , ADD b INT */;",
            1,
            "건너뛰는 실행 주석 /*!99999 안의 주석은 받지 않습니다",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!99999/* x */ -- y */ ALTER TABLE t ADD c INT;",
            0,
            "마지막 문장 뒤(줄 2)의 건너뛰는 실행 주석 /*!99999 안의 주석은 받지 않습니다",
        ),
        (
            "/*!99999/* x */ */;\nALTER TABLE t ADD c INT;",
            1,
            "앞 문장 뒤(줄 1)의 건너뛰는 실행 주석 /*!99999 안의 주석은 받지 않습니다",
        ),
    ] {
        assert_re_export(&rejected(script), index, &[part]);
    }
}

/// TS: … › 문장이 없는 스크립트면 스크립트의 줄을 밝힌다
#[test]
fn names_script_line_when_there_is_no_statement() {
    let f = rejected("-- 메모\n/*!80400 -- x */ ALTER TABLE t ADD c INT;");
    let part = "스크립트(줄 2)의 서버 버전에 따라 건너뛰는 실행 주석 /*!80400";
    assert_re_export(&f, 0, &[part]);
}

/// TS: 문장 나누기와 렉서 › 렉서는 버전 번호와 상관없이 실행 주석의 내용을 토큰으로 읽는다 (덤프의 /*!80023 INVISIBLE */)
#[test]
fn lexer_reads_version_comment_content_as_tokens() {
    let toks = tokenize("KEY `k` (`c`) /*!99999 INVISIBLE */").unwrap();
    let values: Vec<&str> = toks.iter().map(|t| t.v.as_str()).collect();
    assert_eq!(values, ["KEY", "k", "(", "c", ")", "INVISIBLE"]);
    let dump = parse_sql_dump(&td_export(
        "CREATE TABLE `v` (\n  `id` int NOT NULL,\n  `c` int DEFAULT NULL /*!80023 INVISIBLE */,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;",
    ))
    .unwrap();
    assert!(dump.warnings.is_empty(), "{:?}", dump.warnings);
    let columns: Vec<(&str, bool)> = dump.model.tables[0]
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.invisible))
        .collect();
    assert_eq!(columns, [("id", false), ("c", true)]);
}

/// TS: 문장 없이 끝난 덩어리의 실행 주석 › %j 뒤의 DDL 도 적용한다
#[test]
fn accepts_ddl_after_statementless_chunks() {
    assert_executed(VC_CHUNK_ACCEPTED);
}

/// TS: … › 건너뛰는 주석 안의 주석·줄 주석과 다섯 자리가 아닌 번호는 거부한다
#[test]
fn rejects_chunk_comments_inside_skipped_and_bad_versions() {
    let f = rejected("/*!99999 -- 메모\n*/;\nALTER TABLE t ADD c INT;");
    assert_re_export(&f, 1, &["/*!99999", "줄 주석"]);
    let f = rejected("/*!99999 /* 메모 */ */;\nALTER TABLE t ADD c INT;");
    assert_re_export(&f, 1, &["/*!99999", "안의 주석"]);
    let f = rejected("/*!1 */;\nALTER TABLE t ADD c INT;");
    assert_re_export(&f, 1, &["/*!1", "다섯 자리"]);
}

/// TS: … › 건너뛰는 주석이 덩어리 안에서 닫히지 않으면 뒤에서 닫혀도 1064 로 거부한다 — %j
#[test]
fn rejects_chunk_comment_closed_in_a_later_chunk() {
    for script in [
        "/*!99999 ;\nALTER TABLE t ADD c INT */;",
        "/*!99999 ;\n*/;\nALTER TABLE t ADD c INT;",
        "/*!80400 ;\n*/;\nALTER TABLE t ADD c INT;",
    ] {
        let f = rejected(script);
        assert_eq!(f.index, 1, "{f:?}");
        assert!(f.reason.contains("(MySQL 1064)"), "{f:?}");
    }
}

/// TS: … › 판에 따라 갈리는 번호의 첫 */ 를 가린 줄 주석·안의 주석·닫히지 않은 것은 거부한다
#[test]
fn rejects_either_version_chunks_that_read_differently() {
    for (script, part) in [
        (
            "/*!80400 -- x */ ALTER TABLE t ADD c INT /*\n*/;\nALTER TABLE t ADD d INT;",
            "서버 버전에 따라 건너뛰는 실행 주석 /*!80400 안의 줄 주석",
        ),
        (
            "/*!80400 # x */ ALTER TABLE t ADD c INT /*\r\n*/;\r\nALTER TABLE t ADD d INT;",
            "/*!80400 안의 줄 주석",
        ),
        (
            "/*!80400 /* x */ -- y */ ALTER TABLE t ADD c INT /*\n*/;\nALTER TABLE t ADD d INT;",
            "/*!80400 안의 주석",
        ),
        (
            "/*!80400 /* 메모 */ */;\nALTER TABLE t ADD d INT;",
            "/*!80400 안의 주석",
        ),
    ] {
        assert_re_export(&rejected(script), 1, &[part]);
    }
    let f = rejected("/*!80400 ;\nALTER TABLE t ADD c INT */;\nALTER TABLE t ADD d INT;");
    assert_eq!(f.index, 1);
    assert!(f.reason.contains("(MySQL 1064)"), "{f:?}");
}

/// TS: … › 문장 앞 덩어리의 거부는 표지가 있는 줄을 밝힌다 — %s
#[test]
fn names_the_line_of_leading_chunk_marks() {
    for (script, line, reason) in [
        (
            "ALTER TABLE t ADD a INT;\n/*!40101 ;\n\n\nALTER TABLE t ADD b INT;",
            5,
            "앞 문장 뒤(줄 2)의 실행 주석 /*!40101 가 구분자까지 닫히지 않았습니다 (MySQL 1064)",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!80400 -- x */ ALTER TABLE t ADD c INT /*\n*/;\n\nALTER TABLE t ADD d INT;",
            5,
            "앞 문장 뒤(줄 2)의 서버 버전에 따라 건너뛰는 실행 주석 /*!80400 안의 줄 주석",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!80400 /* x */ */;\n\nALTER TABLE t ADD d INT;",
            4,
            "앞 문장 뒤(줄 2)의 서버 버전에 따라 건너뛰는 실행 주석 /*!80400 안의 주석",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!99999 ;\n*/;\n\nALTER TABLE t ADD d INT;",
            5,
            "앞 문장 뒤(줄 2)의 건너뛰는 실행 주석 /*!99999 가 구분자까지 닫히지 않았습니다 (MySQL 1064)",
        ),
        (
            "ALTER TABLE t ADD a INT;\n\n/*!1 */;\nALTER TABLE t ADD d INT;",
            4,
            "앞 문장 뒤(줄 3)의 실행 주석 /*!1 의 버전 번호가 다섯 자리가 아닙니다",
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!40101\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;",
            4,
            "앞 문장 뒤(줄 2)의 실행 주석 /*!40101 가 DELIMITER 줄 앞에서 닫히지 않았습니다 (MySQL 1064)",
        ),
    ] {
        let f = rejected(script);
        assert_eq!((f.index, f.line), (2, line), "{f:?}");
        assert!(f.reason.contains(reason), "{f:?}");
    }
}

/// TS: … › DELIMITER 줄의 인자 뒤 실행 주석은 mysql 클라이언트처럼 버린다 — %s (루틴 p 도 만든다)
#[test]
fn ignores_marks_after_delimiter_argument() {
    assert_executed(VC_DELIMITER_LINE_MARKS);
    for (script, _) in VC_DELIMITER_LINE_MARKS {
        assert_eq!(routine_names(script), ["p"]);
    }
}

/// TS: … › 마지막 문장 뒤의 DELIMITER 줄도 같다 (넷 모두 a)
#[test]
fn ignores_marks_after_last_delimiter_argument() {
    assert_executed(VC_LAST_DELIMITER_LINE);
}

/// TS: … › DELIMITER 줄의 닫히지 않은 실행 주석 뒤의 짝 없는 */ 는 문장의 글이다
#[test]
fn stray_close_after_ignored_mark_is_statement_text() {
    let f = rejected(
        "ALTER TABLE t ADD a INT;\nDELIMITER ;; /*!99999\nALTER TABLE t ADD c INT;;\n*/ ALTER TABLE t ADD d INT;;\nDELIMITER ;",
    );
    assert_eq!((f.index, f.line), (3, 4), "{f:?}");
}

/// TS: … › 구분자 없이 실행 주석 바로 뒤에 둔 DELIMITER 줄은 RE_EXPORT 로 거부한다 — %s
#[test]
fn rejects_delimiter_line_right_after_mark() {
    for (script, index, line) in [
        (
            "ALTER TABLE t ADD a INT;\n/*!40101 */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;",
            2,
            2,
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!99999 */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;",
            2,
            2,
        ),
        (
            "ALTER TABLE t ADD a INT;\nDELIMITER ;;\n/*!99999 */\n\nDELIMITER $$\nCREATE PROCEDURE p() SELECT 1$$\nDELIMITER ;\nALTER TABLE t ADD b INT;",
            2,
            3,
        ),
        (
            "ALTER TABLE t ADD a INT;\n/*!80400 */ -- memo\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;",
            2,
            2,
        ),
        (
            "/*!40101 */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;",
            1,
            1,
        ),
    ] {
        let part = format!("앞 문장 뒤(줄 {line})의 실행 주석 /*!");
        assert_re_export(&rejected(script), index, &[&part, "DELIMITER 줄"]);
    }
}

/// TS: … › 구분자 없이 힌트 바로 뒤에 둔 DELIMITER 줄도 RE_EXPORT 로 거부한다
#[test]
fn rejects_delimiter_line_right_after_hint() {
    let f = rejected(
        "ALTER TABLE t ADD a INT;\n/*+ x */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;",
    );
    assert_re_export(&f, 2, &["앞 문장 뒤(줄 2)의 힌트 /*+", "DELIMITER 줄"]);
}

/// TS: … › ';' 로 끝낸 실행 주석 뒤의 DELIMITER 줄은 받는다 · ';' 로 끝낸 힌트 뒤의 DELIMITER 줄도 받는다 (넷 모두 a·b 와 루틴 p)
#[test]
fn accepts_delimiter_line_after_semicolon_ended_chunk() {
    assert_executed(VC_SEMICOLON_ENDED);
    for (script, _) in VC_SEMICOLON_ENDED {
        assert_eq!(routine_names(script), ["p"]);
    }
}

/// TS: 짝 없는 */ › MySQL 처럼 1064 로 거부한다 — %s
#[test]
fn rejects_stray_close() {
    for (script, index) in [
        ("ALTER TABLE t ADD c INT */;", 1),
        ("CREATE PROCEDURE p() SELECT 1 */;", 1),
        (
            "DELIMITER $$\nALTER TABLE t ADD c INT */;$$\nDELIMITER ;",
            1,
        ),
        ("/*!40101 ALTER TABLE t ADD c INT */ */;", 1),
        (
            "/*!40101 ALTER TABLE t ADD a INT /*!40101 , ADD b INT */ */;",
            1,
        ),
        (
            "/*!40101 ALTER TABLE t ADD a INT /*!40101 , ADD b INT */ , ADD c INT */;",
            1,
        ),
        ("ALTER TABLE t ADD a INT;\n*/;", 2),
        ("/*!40101 /*!40101 */ */;\nALTER TABLE t ADD c INT;", 1),
    ] {
        let f = rejected(script);
        assert_eq!(f.index, index, "{script:?} → {f:?}");
        assert!(f.reason.contains("짝 없는 '*/'"), "{f:?}");
        assert!(f.reason.ends_with("(MySQL 1064)"), "{f:?}");
    }
}

/// TS: … › 문장을 감싼 실행 주석의 닫힘·건너뛰는 주석의 닫힘·일반 주석의 끝은 받는다
#[test]
fn accepts_closes_that_pair() {
    assert_executed(VC_CLOSES_ACCEPTED);
}

/// TS: 실행하는 실행 주석 안의 일반 주석 › 문장 안의 것은 RE_EXPORT 로 거부한다 — %s
#[test]
fn rejects_comment_inside_running_comment() {
    for (script, mark) in [
        (
            "ALTER TABLE t ADD a INT /*!40101 , ADD b INT /* x */ , ADD c INT */ , ADD d INT /*!40101 , ADD e INT */;",
            "/*!40101",
        ),
        (
            "ALTER TABLE t ADD a INT /*!40101 /* x */ , ADD b INT */ , ADD c INT */;",
            "/*!40101",
        ),
        ("ALTER TABLE t ADD a INT /*! , ADD b INT /* x */ */;", "/*!"),
        (
            "ALTER TABLE t ADD a INT /*!40101 , ADD b INT\n/* x */ , ADD c INT */ , ADD d INT;",
            "/*!40101",
        ),
    ] {
        let part = format!("실행 주석 {mark} 안의 주석");
        assert_re_export(&rejected(script), 1, &[&part]);
    }
}

/// TS: … › 문장 없는 덩어리의 것은 표지의 줄을 밝혀 거부한다
#[test]
fn rejects_comment_inside_running_comment_in_chunk() {
    let f = rejected("ALTER TABLE t ADD a INT;\n/*!40101 /* x */ */;\nALTER TABLE t ADD c INT;");
    assert_re_export(&f, 2, &["앞 문장 뒤(줄 2)의 실행 주석 /*!40101 안의 주석"]);
}

/// TS: … › 마지막 문장 뒤의 것도 거부하고 그 줄을 밝힌다 (렉서가 뒤 ALTER 를 삼킨다) — %s
#[test]
fn rejects_comment_inside_running_comment_after_last_statement() {
    for (script, line, part) in [
        (
            "ALTER TABLE t ADD a INT;\n/*!40101 /* x */ -- y */ ALTER TABLE t ADD c INT */;\n",
            2,
            "마지막 문장 뒤(줄 2)의 실행 주석 /*!40101",
        ),
        (
            "ALTER TABLE t ADD a INT;\r\n/*! /* x */ -- y */ ALTER TABLE t ADD c INT */;\r\n",
            2,
            "마지막 문장 뒤(줄 2)의 실행 주석 /*!",
        ),
        (
            "/*!40101 /* x */ -- y */ ALTER TABLE t ADD c INT */;\n",
            1,
            "스크립트(줄 1)의 실행 주석 /*!40101",
        ),
    ] {
        let f = rejected(script);
        assert_eq!((f.index, f.line), (0, line), "{f:?}");
        assert_re_export(&f, 0, &[&format!("{part} 안의 주석")]);
    }
}

/// TS: … › 실행 주석 밖·닫힌 뒤의 주석과 힌트(/*+ … */)는 받는다 (두 클라이언트가 같다)
#[test]
fn accepts_comments_outside_running_comment() {
    assert_executed(VC_COMMENTS_OUTSIDE);
}

/// 조사 §5.2 (version-comment): 원문 자리는 UTF-16 이고(대리 쌍·한글 뒤), blank 는 줄바꿈 밖의 UTF-16 단위마다 공백 하나다(/[^\n]/g — 대리 쌍은 둘).
/// 줄 주석은 첫 '*/' 앞 마지막 줄만 본다(lastIndexOf('\n')), 번호는 Number 로 가른다(00000·80046·80047·80499·80500), trim 은 JS 공백(U+3000)을 뗀다
#[test]
fn matches_ts_probe_on_positions_blanks_versions_and_trim() {
    assert_probe(VC_RISK);
}

/// 조사 §5.2 (version-comment :130): executedText 를 바로 부른다 — 문장 앞에서 연 주석은 ddl 앞에서 시작하고(음수 자리), 앞의 U+3000 과
/// 뒤의 NBSP 는 JS trim 이 뗀다. TS 탐침 값 (probe/values.ts vc_trim_direct)
#[test]
fn executed_text_trims_js_spaces_around_skipped_comments() {
    let text = "/*!99999 x */\u{3000}ALTER TABLE t ADD a INT\u{A0}/*!99999 y */\u{FEFF};";
    let split = split_for_apply(text).unwrap();
    let s = &split.statements[0];
    assert_eq!(
        s.statement.ddl,
        "x */\u{3000}ALTER TABLE t ADD a INT\u{A0}/*!99999 y */"
    );
    let skipped = skipped_comments(text, s).unwrap();
    assert_eq!(executed_text(s, &skipped), "ALTER TABLE t ADD a INT");
}

const NBSP: char = '\u{A0}';
const AFTER_DDL: &str = "ALTER TABLE member ADD a INT;\n";

/// TS apply-performance-statements: 건너뛰는 실행 주석과 NBSP — 1,000,000자 문장 하나를 3 초 안에 (리뷰 12회차 Claude F2)
#[test]
fn skipped_comments_and_spaces_stay_linear() {
    assert_fast(
        &fill(
            |_| "/*!99999*/".into(),
            "",
            "ALTER TABLE member ADD a INT ",
            ";",
        ),
        None,
    );
    let head = format!(
        "ALTER TABLE member ADD a INT {}/*!99999 ",
        "/*!99999*/".repeat(50_000)
    );
    let spaces = 1_000_000 - head.len() - "*/;".len();
    assert_fast(
        &format!("{head}{}*/;", NBSP.to_string().repeat(spaces)),
        None,
    );
}

/// TS apply-performance-statements: 마지막 문장 뒤와 문장 없는 덩어리의 실행 주석 — 3 초 안에 (리뷰 13회차 F1·R13-1)
#[test]
fn trailing_marks_stay_linear() {
    let marks = |mark: &'static str, tail: &str, failure| {
        assert_fast(&fill(|_| mark.into(), "", AFTER_DDL, tail), failure);
    };
    marks("/*!", "", None);
    marks("/*!40101 ", "", None);
    marks("/*!99999 ", "", Some(0));
    marks("/*!80400 ", "", Some(0));
    marks("/*!99999 ", "*/", Some(0));
    marks("/*!99999 */", "", None);
    marks("/*!80400 -- x\n*/", "", None);
    assert_fast(
        &fill(
            |_| "/*!80400 -- x\n*/;".into(),
            "",
            "",
            &format!("\n{AFTER_DDL}"),
        ),
        None,
    );
}

mod ts_values;
use ts_values::*;
