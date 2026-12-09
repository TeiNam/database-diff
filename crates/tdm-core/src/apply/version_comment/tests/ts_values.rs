//! TS 탐침이 찍은 표 (/tmp/rust-core-t12/probe 의 gen.ts·risk.ts·os.ts — 스크립트는 TS 테스트·조사 원문 그대로, 값은 TS 하네스 결과)
pub(super) const VC_WRAPPED: &[(&str, &[&str])] = &[
    (
        "/*!99999 ALTER TABLE t ADD COLUMN phantom INT */;\nALTER TABLE t ADD COLUMN real_col INT;",
        &["", "ALTER TABLE t ADD COLUMN real_col INT"],
    ),
    (
        "/*!80500 ALTER TABLE t ADD COLUMN phantom INT */;\nALTER TABLE nope ADD COLUMN x INT;",
        &["", "ALTER TABLE nope ADD COLUMN x INT"],
    ),
    ("/*!99999 ALTER TABLE t ADD COLUMN phantom INT */;", &[""]),
];
pub(super) const VC_MIDDLE: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD d INT /*!90000 , ADD e INT */;",
        &["ALTER TABLE t ADD d INT"],
    ),
    (
        "/*!99999 ALTER TABLE t ADD s1 INT */ ALTER TABLE t ADD s2 INT;",
        &["ALTER TABLE t ADD s2 INT"],
    ),
    (
        "/*!40101 ALTER TABLE t ADD n1 INT /*!99999 , ADD n2 INT */ */;",
        &["ALTER TABLE t ADD n1 INT                          */"],
    ),
];
pub(super) const VC_SKIPPED_SET: &[(&str, &[&str])] = &[
    (
        "SET sql_mode='STRICT_TRANS_TABLES';\n/*!99999 SET sql_mode='' */;\nCREATE PROCEDURE p() SELECT 1;",
        &[
            "SET sql_mode='STRICT_TRANS_TABLES'",
            "",
            "CREATE PROCEDURE p() SELECT 1",
        ],
    ),
    (
        "SET GLOBAL sql_mode='STRICT_TRANS_TABLES';\nSET SESSION sql_mode=@@global.sql_mode;\n/*!99999 SET SESSION sql_mode='' */;\nCREATE PROCEDURE p() SELECT 1;",
        &[
            "SET GLOBAL sql_mode='STRICT_TRANS_TABLES'",
            "SET SESSION sql_mode=@@global.sql_mode",
            "",
            "CREATE PROCEDURE p() SELECT 1",
        ],
    ),
    (
        "SET FOREIGN_KEY_CHECKS=0;\n/*!99999 SET FOREIGN_KEY_CHECKS=1 */;\nDROP TABLE parent;",
        &["SET FOREIGN_KEY_CHECKS=0", "", "DROP TABLE parent"],
    ),
];
pub(super) const VC_WRAPPED_ROUTINE: &[(&str, &[&str])] = &[(
    "/*!99999 CREATE PROCEDURE p() SELECT 1 */;\nALTER TABLE t ADD c INT;",
    &["", "ALTER TABLE t ADD c INT"],
)];
pub(super) const VC_TRAILING_CLOSED: &[(&str, &[&str])] = &[(
    "ALTER TABLE t ADD a INT;\n/*!99999 */;\n/*!99999 x\n*/",
    &["ALTER TABLE t ADD a INT", ""],
)];
pub(super) const VC_LINE_COMMENT_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT /*!99999 , ADD b INT --*/;",
        &["ALTER TABLE t ADD a INT"],
    ),
    (
        "ALTER TABLE t ADD a INT /*!99999 , ADD b INT */ -- 메모 */\n;",
        &["ALTER TABLE t ADD a INT                         -- 메모 */"],
    ),
    (
        "ALTER TABLE t ADD a INT /*!40101 , ADD b INT -- 메모\n */;",
        &["ALTER TABLE t ADD a INT /*!40101 , ADD b INT -- 메모\n */"],
    ),
];
pub(super) const VC_LAST_DELIMITER_LINE: &[(&str, &[&str])] = &[(
    "ALTER TABLE t ADD a INT;\nDELIMITER ;; /*!99999 -- x */ ALTER TABLE t ADD c INT;",
    &["ALTER TABLE t ADD a INT"],
)];
pub(super) const VC_SEMICOLON_ENDED: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT;\n/*!40101 */;\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/*+ x */;\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
];
pub(super) const VC_RUNS: &[(&str, &[&str])] = &[
    (
        "/*!80046 ALTER TABLE t ADD COLUMN a INT */;",
        &["ALTER TABLE t ADD COLUMN a INT */"],
    ),
    (
        "/*! ALTER TABLE t ADD COLUMN a INT */;",
        &["ALTER TABLE t ADD COLUMN a INT */"],
    ),
    (
        "/*!40101 ALTER TABLE t ADD COLUMN a INT */;",
        &["ALTER TABLE t ADD COLUMN a INT */"],
    ),
    (
        "ALTER TABLE t ADD a INT /*!80023 INVISIBLE */;",
        &["ALTER TABLE t ADD a INT /*!80023 INVISIBLE */"],
    ),
    (
        "/*!80000ALTER TABLE t ADD COLUMN a INT */;",
        &["ALTER TABLE t ADD COLUMN a INT */"],
    ),
];
pub(super) const VC_CLOSED_TOGETHER: &[(&str, &[&str])] = &[
    (
        "/*!40101 ALTER TABLE t ADD a INT /*!40101 , ADD b INT */ ;",
        &["ALTER TABLE t ADD a INT /*!40101 , ADD b INT */"],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/*!40101 ;\n",
        &["ALTER TABLE t ADD a INT"],
    ),
];
pub(super) const VC_TRAILING_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT;\n/*!40101 -- x */ ALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD a INT"],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/*!80046 -- x */ ALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD a INT"],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/*! -- x */ ALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD a INT"],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/*!1 # x */ ALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD a INT"],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/*!80499 -- 메모\n*/;",
        &["ALTER TABLE t ADD a INT"],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/*!100000 # 메모\r\n*/;",
        &["ALTER TABLE t ADD a INT"],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/*!80400 -- 닫지 않은 주석",
        &["ALTER TABLE t ADD a INT"],
    ),
];
pub(super) const VC_CHUNK_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "/*!80400 */;\nALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD c INT"],
    ),
    (
        "/*!80047 */ ;\nALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD c INT"],
    ),
    (
        "/*!40101 */;\nALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD c INT"],
    ),
    (
        "/*! */;\nALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD c INT"],
    ),
    (
        "/*!99999 */;\n/*!80499 -- 메모\n*/;\nALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD c INT"],
    ),
    (
        "DELIMITER ;; /*!80400 */\nDELIMITER ;\nALTER TABLE t ADD c INT;",
        &["ALTER TABLE t ADD c INT"],
    ),
];
pub(super) const VC_DELIMITER_LINE_MARKS: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ;; /*!40101 x\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT /* 메모 */;",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT /* 메모 */",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ;; /*!99999 x\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT /* 메모 */;",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT /* 메모 */",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ;; /*!80400 x /*!1 y\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT /* 메모 */;",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT /* 메모 */",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ;; /*!40101 /* x */ y\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT /* 메모 */;",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT /* 메모 */",
        ],
    ),
];
pub(super) const VC_CLOSES_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "DELIMITER $$\n/*!40101 ALTER TABLE t ADD c INT */;$$\nDELIMITER ;",
        &["ALTER TABLE t ADD c INT */;"],
    ),
    (
        "/*!40101 ALTER TABLE t ADD a INT /*!99999 , ADD b INT */ */;",
        &["ALTER TABLE t ADD a INT                         */"],
    ),
    (
        "ALTER TABLE t ADD c INT /* x */;",
        &["ALTER TABLE t ADD c INT /* x */"],
    ),
];
pub(super) const VC_COMMENTS_OUTSIDE: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT /*!40101 , ADD b INT */ /* x */ , ADD c INT /* y */;",
        &["ALTER TABLE t ADD a INT /*!40101 , ADD b INT */ /* x */ , ADD c INT /* y */"],
    ),
    (
        "ALTER TABLE t ADD a INT /*!40101 , ADD b INT /*+ x */ */;",
        &["ALTER TABLE t ADD a INT /*!40101 , ADD b INT /*+ x */ */"],
    ),
];
pub(super) const VC_RISK: &[(&str, &str)] = &[
    // vc_blank_surrogates
    (
        "ALTER TABLE t ADD /*!99999 😀\n한 */ a INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[[18,34]],"executed":"ALTER TABLE t ADD            \n     a INT"}}],"hidden":null}"#,
    ),
    // vc_blank_after_emoji
    (
        "ALTER TABLE t ADD `😀한` INT /*!99999 , ADD b INT */ , ADD c INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[[28,51]],"executed":"ALTER TABLE t ADD `\ud83d\ude00\ud55c` INT                         , ADD c INT"}}],"hidden":null}"#,
    ),
    // vc_wrapped_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT;\n/*!99999 ALTER TABLE t ADD `😀` INT */;\nALTER TABLE t ADD d INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD `\ud83d\ude00` INT"}},{"ok":{"leading":[],"skipped":[[28,66]],"executed":""}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD d INT"}}],"hidden":null}"#,
    ),
    // vc_wrapped_routine
    (
        "/*!99999 CREATE PROCEDURE p() BEGIN /*!99999 SELECT 1; */ END */;",
        r#"{"statements":[{"err":["ApplyFailure","\uac74\ub108\ub6f0\ub294 \uc2e4\ud589 \uc8fc\uc11d /*!99999 \uac00 \ubb38\uc7a5 \uc548\uc5d0\uc11c \ub2eb\ud788\uc9c0 \uc54a\uc558\uc2b5\ub2c8\ub2e4 (MySQL 1064)"]},{"err":["ApplyFailure","\uc9dd \uc5c6\ub294 '*/' \uac00 \uc788\uc2b5\ub2c8\ub2e4 \u2014 MySQL \uc740 \ub2eb\uc744 \uc2e4\ud589 \uc8fc\uc11d\uc774 \uc5c6\ub294 '*/' \ub97c '*' '/' \ub85c \uc77d\uc2b5\ub2c8\ub2e4 \u2014 \uc2e4\ud589 \uc8fc\uc11d\uc740 \ucc98\uc74c \ub9cc\ub09c '*/' \uc5d0\uc11c \uc548\uc5d0\uc11c \uc5f0 \uc2e4\ud589 \uc8fc\uc11d\uacfc \ud568\uaed8 \ub2eb\ud799\ub2c8\ub2e4 (MySQL 1064)"]}],"hidden":null}"#,
    ),
    // vc_zero_version
    (
        "/*!00000 ALTER TABLE t ADD a INT */;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT */"}}],"hidden":null}"#,
    ),
    // vc_last_run
    (
        "/*!80046 ALTER TABLE t ADD a INT */;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT */"}}],"hidden":null}"#,
    ),
    // vc_first_either
    (
        "/*!80047 ALTER TABLE t ADD a INT */;",
        r#"{"statements":[{"err":["ApplyFailure","\uc2e4\ud589 \uc8fc\uc11d /*!80047 \ub294 \uc11c\ubc84 \ubc84\uc804\uc5d0 \ub530\ub77c \uc2e4\ud589 \uc5ec\ubd80\uac00 \uac08\ub9bd\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc11c\ubc84 \ubc84\uc804\uc774 \uadf8 \ubc88\ud638 \uc774\uc0c1\uc77c \ub54c\ub9cc \uc548\uc758 \uae00\uc744 \uc2e4\ud589\ud558\ub294\ub370 8.0.46 \uc740 \uac74\ub108\ub6f0\uace0 8.4 \ub294 \ud310\uc5d0 \ub530\ub77c \uc2e4\ud589\ud569\ub2c8\ub2e4 (8.4.11 \uc740 80411 \uae4c\uc9c0) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // vc_last_either
    (
        "/*!80499 ALTER TABLE t ADD a INT */;",
        r#"{"statements":[{"err":["ApplyFailure","\uc2e4\ud589 \uc8fc\uc11d /*!80499 \ub294 \uc11c\ubc84 \ubc84\uc804\uc5d0 \ub530\ub77c \uc2e4\ud589 \uc5ec\ubd80\uac00 \uac08\ub9bd\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc11c\ubc84 \ubc84\uc804\uc774 \uadf8 \ubc88\ud638 \uc774\uc0c1\uc77c \ub54c\ub9cc \uc548\uc758 \uae00\uc744 \uc2e4\ud589\ud558\ub294\ub370 8.0.46 \uc740 \uac74\ub108\ub6f0\uace0 8.4 \ub294 \ud310\uc5d0 \ub530\ub77c \uc2e4\ud589\ud569\ub2c8\ub2e4 (8.4.11 \uc740 80411 \uae4c\uc9c0) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // vc_first_skip
    (
        "/*!80500 ALTER TABLE t ADD a INT */;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[[0,35]],"executed":""}}],"hidden":null}"#,
    ),
    // vc_leading_last_line_comment
    (
        "ALTER TABLE t ADD a INT;\n/*!80400 x\n-- 메모 😀 */;\nALTER TABLE t ADD b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"err":["ApplyFailure","\uc2e4\ud589 \uc8fc\uc11d /*!80400 \ub294 \uc11c\ubc84 \ubc84\uc804\uc5d0 \ub530\ub77c \uc2e4\ud589 \uc5ec\ubd80\uac00 \uac08\ub9bd\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc11c\ubc84 \ubc84\uc804\uc774 \uadf8 \ubc88\ud638 \uc774\uc0c1\uc77c \ub54c\ub9cc \uc548\uc758 \uae00\uc744 \uc2e4\ud589\ud558\ub294\ub370 8.0.46 \uc740 \uac74\ub108\ub6f0\uace0 8.4 \ub294 \ud310\uc5d0 \ub530\ub77c \uc2e4\ud589\ud569\ub2c8\ub2e4 (8.4.11 \uc740 80411 \uae4c\uc9c0) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // vc_leading_comment_before_last_line
    (
        "ALTER TABLE t ADD a INT;\n/*!80400 -- 메모 😀\n*/;\nALTER TABLE t ADD b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD b INT"}}],"hidden":null}"#,
    ),
    // vc_leading_newline_last
    (
        "ALTER TABLE t ADD a INT;\n/*!80400 -- 메모\n\n*/;\nALTER TABLE t ADD b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD b INT"}}],"hidden":null}"#,
    ),
    // vc_trailing_last_line_comment
    (
        "ALTER TABLE t ADD a INT;\n/*!80400 한\n# 😀 */ ALTER TABLE t ADD c INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"err":["ApplyFailure","\uc2e4\ud589 \uc8fc\uc11d /*!80400 \ub294 \uc11c\ubc84 \ubc84\uc804\uc5d0 \ub530\ub77c \uc2e4\ud589 \uc5ec\ubd80\uac00 \uac08\ub9bd\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc11c\ubc84 \ubc84\uc804\uc774 \uadf8 \ubc88\ud638 \uc774\uc0c1\uc77c \ub54c\ub9cc \uc548\uc758 \uae00\uc744 \uc2e4\ud589\ud558\ub294\ub370 8.0.46 \uc740 \uac74\ub108\ub6f0\uace0 8.4 \ub294 \ud310\uc5d0 \ub530\ub77c \uc2e4\ud589\ud569\ub2c8\ub2e4 (8.4.11 \uc740 80411 \uae4c\uc9c0) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // vc_trailing_unclosed_both
    (
        "ALTER TABLE t ADD a INT;\n/*!99999 😀\n -- x",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"err":["ApplyFailure","\uac74\ub108\ub6f0\ub294 \uc2e4\ud589 \uc8fc\uc11d /*!99999 \uac00 \ubb38\uc7a5 \uc548\uc5d0\uc11c \ub2eb\ud788\uc9c0 \uc54a\uc558\uc2b5\ub2c8\ub2e4 (MySQL 1064)"]}],"hidden":null}"#,
    ),
    // vc_stray_close_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT */;",
        r#"{"statements":[{"err":["ApplyFailure","\uc9dd \uc5c6\ub294 '*/' \uac00 \uc788\uc2b5\ub2c8\ub2e4 \u2014 MySQL \uc740 \ub2eb\uc744 \uc2e4\ud589 \uc8fc\uc11d\uc774 \uc5c6\ub294 '*/' \ub97c '*' '/' \ub85c \uc77d\uc2b5\ub2c8\ub2e4 (MySQL 1064)"]}],"hidden":null}"#,
    ),
    // vc_nested_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT /*!40101 , ADD b INT /* 😀 */ */;",
        r#"{"statements":[{"err":["ApplyFailure","\uc2e4\ud589 \uc8fc\uc11d /*!40101 \uc548\uc758 \uc8fc\uc11d('/* \u2026 */')\uc740 \ubc1b\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\uac00 \ud310\uacfc \uc124\uc815(--comments)\uc5d0 \ub530\ub77c \uc2e4\ud589 \uc8fc\uc11d\uacfc \uac19\uc740 \uc904\uc5d0\uc11c \uc5f0 \uc8fc\uc11d\uc744 \ub458\uc9f8 '*/' \uae4c\uc9c0 \uc9c0\uc6b0\uace0 \ubcf4\ub0b4\uac70\ub098 \uadf8\ub300\ub85c \ubcf4\ub0b4 MySQL \uc774 \uc2e4\ud589\ud558\ub294 \uae00\uc774 \ub2ec\ub77c\uc9d1\ub2c8\ub2e4 \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // vc_trim_space_after_skipped
    (
        "/*!99999 x */\u{3000}ALTER TABLE t ADD a INT;",
        r#"{"statements":[{"err":["ApplyFailure","\ub530\uc634\ud45c\u00b7\uc8fc\uc11d \ubc16\uc5d0 ASCII \uac00 \uc544\ub2cc \uacf5\ubc31(U+3000)\uc774 \uc788\uc2b5\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc774 \uae00\uc790\ub97c \uacf5\ubc31\uc73c\ub85c \ubcf4\uc9c0 \uc54a\uace0 \uc774\ub984\uc758 \uae00\uc790\ub85c \uc77d\uc5b4, \uc774\ub984\uc774 \uadf8 \uae00\uc790\ub85c \uc2dc\uc791\ud558\uac70\ub098 \ub05d\ub098\ub294 \uceec\ub7fc\u00b7\ud14c\uc774\ube14\uc744 \ub9cc\ub4e4\uac70\ub098 \ubb38\uc7a5\uc744 \uac70\ubd80\ud569\ub2c8\ub2e4 (\uc2e4\ud589\ud55c \uc2a4\ud06c\ub9bd\ud2b8\uac00 \ubcf4\ud1b5 \uacf5\ubc31\uc774\uc5c8\ub2e4\uba74 \uadf8 \uae00\ub85c \ubc14\uafd4 \ub123\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // vc_crlf_and_bom
    (
        "\u{FEFF}ALTER TABLE t ADD a INT /*!99999 , ADD b INT\r\n */;\r\n",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[[24,48]],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
];
