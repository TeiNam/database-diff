//! TS 탐침이 찍은 표 (/tmp/rust-core-t12/probe 의 gen.ts·risk.ts·os.ts — 스크립트는 TS 테스트·조사 원문 그대로, 값은 TS 하네스 결과)
pub(super) const US_ACCEPTED: &[(&str, &[&str])] = &[(
    "\u{FEFF}ALTER TABLE t ADD `a\u{A0}b` INT COMMENT 'x\u{A0}y';\nALTER TABLE t ADD c INT /* \u{A0} */;\nALTER TABLE t ADD d INT -- \u{A0}\n;\n# \u{A0}\nALTER TABLE t ADD e INT;\nALTER TABLE t ADD f INT /*!99999 \u{A0}, ADD g INT */;",
    &[
        "ALTER TABLE t ADD `a\u{A0}b` INT COMMENT 'x\u{A0}y'",
        "ALTER TABLE t ADD c INT /* \u{A0} */",
        "ALTER TABLE t ADD d INT --",
        "ALTER TABLE t ADD e INT",
        "ALTER TABLE t ADD f INT",
    ],
)];
pub(super) const US_LEADING_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "/*!99999 \u{A0} */;\nALTER TABLE t ADD a INT;",
        &["ALTER TABLE t ADD a INT"],
    ),
    (
        "ALTER TABLE t ADD a INT;\n-- \u{A0}\n/* \u{A0} */;\nDELIMITER ;;\nCREATE PROCEDURE p() BEGIN SELECT 1; END ;;\nDELIMITER ;\nALTER TABLE t ADD b INT;",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n\u{A0}\n",
        &["ALTER TABLE t ADD a INT"],
    ),
];
pub(super) const US_RISK: &[(&str, &str)] = &[
    // us_nel_in_word
    (
        "ALTER TABLE t ADD a\u{85}b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a\u0085b INT"}}],"hidden":null}"#,
    ),
    // us_bom_between
    (
        "ALTER TABLE t ADD\u{FEFF}a INT;",
        r#"{"statements":[{"err":["ApplyFailure","\ub530\uc634\ud45c\u00b7\uc8fc\uc11d \ubc16\uc5d0 ASCII \uac00 \uc544\ub2cc \uacf5\ubc31(U+FEFF)\uc774 \uc788\uc2b5\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc774 \uae00\uc790\ub97c \uacf5\ubc31\uc73c\ub85c \ubcf4\uc9c0 \uc54a\uace0 \uc774\ub984\uc758 \uae00\uc790\ub85c \uc77d\uc5b4, \uc774\ub984\uc774 \uadf8 \uae00\uc790\ub85c \uc2dc\uc791\ud558\uac70\ub098 \ub05d\ub098\ub294 \uceec\ub7fc\u00b7\ud14c\uc774\ube14\uc744 \ub9cc\ub4e4\uac70\ub098 \ubb38\uc7a5\uc744 \uac70\ubd80\ud569\ub2c8\ub2e4 (\uc2e4\ud589\ud55c \uc2a4\ud06c\ub9bd\ud2b8\uac00 \ubcf4\ud1b5 \uacf5\ubc31\uc774\uc5c8\ub2e4\uba74 \uadf8 \uae00\ub85c \ubc14\uafd4 \ub123\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // us_mvs_in_word
    (
        "ALTER TABLE t ADD a\u{180E}b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a\u180eb INT"}}],"hidden":null}"#,
    ),
    // us_zwsp_in_word
    (
        "ALTER TABLE t ADD a\u{200B}b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a\u200bb INT"}}],"hidden":null}"#,
    ),
    // us_ogham_between
    (
        "ALTER TABLE t ADD \u{1680}a INT;",
        r#"{"statements":[{"err":["ApplyFailure","\ub530\uc634\ud45c\u00b7\uc8fc\uc11d \ubc16\uc5d0 ASCII \uac00 \uc544\ub2cc \uacf5\ubc31(U+1680)\uc774 \uc788\uc2b5\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc774 \uae00\uc790\ub97c \uacf5\ubc31\uc73c\ub85c \ubcf4\uc9c0 \uc54a\uace0 \uc774\ub984\uc758 \uae00\uc790\ub85c \uc77d\uc5b4, \uc774\ub984\uc774 \uadf8 \uae00\uc790\ub85c \uc2dc\uc791\ud558\uac70\ub098 \ub05d\ub098\ub294 \uceec\ub7fc\u00b7\ud14c\uc774\ube14\uc744 \ub9cc\ub4e4\uac70\ub098 \ubb38\uc7a5\uc744 \uac70\ubd80\ud569\ub2c8\ub2e4 (\uc2e4\ud589\ud55c \uc2a4\ud06c\ub9bd\ud2b8\uac00 \ubcf4\ud1b5 \uacf5\ubc31\uc774\uc5c8\ub2e4\uba74 \uadf8 \uae00\ub85c \ubc14\uafd4 \ub123\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // us_line_separator_between
    (
        "ALTER TABLE t ADD a\u{2028} INT;",
        r#"{"statements":[{"err":["ApplyFailure","\ub530\uc634\ud45c\u00b7\uc8fc\uc11d \ubc16\uc5d0 ASCII \uac00 \uc544\ub2cc \uacf5\ubc31(U+2028)\uc774 \uc788\uc2b5\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc774 \uae00\uc790\ub97c \uacf5\ubc31\uc73c\ub85c \ubcf4\uc9c0 \uc54a\uace0 \uc774\ub984\uc758 \uae00\uc790\ub85c \uc77d\uc5b4, \uc774\ub984\uc774 \uadf8 \uae00\uc790\ub85c \uc2dc\uc791\ud558\uac70\ub098 \ub05d\ub098\ub294 \uceec\ub7fc\u00b7\ud14c\uc774\ube14\uc744 \ub9cc\ub4e4\uac70\ub098 \ubb38\uc7a5\uc744 \uac70\ubd80\ud569\ub2c8\ub2e4 (\uc2e4\ud589\ud55c \uc2a4\ud06c\ub9bd\ud2b8\uac00 \ubcf4\ud1b5 \uacf5\ubc31\uc774\uc5c8\ub2e4\uba74 \uadf8 \uae00\ub85c \ubc14\uafd4 \ub123\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // us_narrow_nbsp_in_word
    (
        "ALTER TABLE t ADD a\u{202F}b INT;",
        r#"{"statements":[{"err":["ApplyFailure","\ub530\uc634\ud45c\u00b7\uc8fc\uc11d \ubc16\uc5d0 ASCII \uac00 \uc544\ub2cc \uacf5\ubc31(U+202F)\uc774 \uc788\uc2b5\ub2c8\ub2e4 \u2014 MySQL \uc740 \uc774 \uae00\uc790\ub97c \uacf5\ubc31\uc73c\ub85c \ubcf4\uc9c0 \uc54a\uace0 \uc774\ub984\uc758 \uae00\uc790\ub85c \uc77d\uc5b4, \uc774\ub984\uc774 \uadf8 \uae00\uc790\ub85c \uc2dc\uc791\ud558\uac70\ub098 \ub05d\ub098\ub294 \uceec\ub7fc\u00b7\ud14c\uc774\ube14\uc744 \ub9cc\ub4e4\uac70\ub098 \ubb38\uc7a5\uc744 \uac70\ubd80\ud569\ub2c8\ub2e4 (\uc2e4\ud589\ud55c \uc2a4\ud06c\ub9bd\ud2b8\uac00 \ubcf4\ud1b5 \uacf5\ubc31\uc774\uc5c8\ub2e4\uba74 \uadf8 \uae00\ub85c \ubc14\uafd4 \ub123\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // us_leading_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT;\n😀\u{2009};\nALTER TABLE t ADD b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD `\ud83d\ude00` INT"}},{"ok":{"leading":[],"skipped":[],"executed":"\ud83d\ude00"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD b INT"}}],"hidden":null}"#,
    ),
    // us_leading_line_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT;\n-- 😀\n\u{205F};\nALTER TABLE t ADD b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD `\ud83d\ude00` INT"}},{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 3)\uc758 \ub530\uc634\ud45c\u00b7\uc8fc\uc11d \ubc16\uc5d0 ASCII \uac00 \uc544\ub2cc \uacf5\ubc31(U+205F)\uc774 \uc788\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \uc774 \uae00\uc790\ub97c \uacf5\ubc31\uc73c\ub85c \ubcf4\uc9c0 \uc54a\uc544 \uadf8 \uae00\uc744 \ubb38\uc7a5\uc73c\ub85c \ubcf4\ub0b4 MySQL \uc774 1064 \ub85c \uba48\ucd94\uac70\ub098, \ub4a4\uc758 DELIMITER \uc904\uc744 \uba85\ub839\uc73c\ub85c \uc77d\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 (\ubcf4\ud1b5 \uacf5\ubc31\uc774\uc5c8\ub2e4\uba74 \uadf8 \uae00\ub85c \ubc14\uafd4 \ub123\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
];
