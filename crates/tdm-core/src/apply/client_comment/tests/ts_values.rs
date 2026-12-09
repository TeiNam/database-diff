//! TS 탐침이 찍은 표 (/tmp/rust-core-t12/probe 의 gen.ts·risk.ts·os.ts — 스크립트는 TS 테스트·조사 원문 그대로, 값은 TS 하네스 결과)
pub(super) const CC_MULTILINE_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT /*+ x\n y */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /*+ x\n y */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT /*+ x; y\n z */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /*+ x; y\n z */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT /*+ x\n y */ COMMENT 'q', ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /*+ x\n y */ COMMENT 'q', ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ;;\nCREATE PROCEDURE p() BEGIN SELECT /*+ BKA(t)\n NO_ICP(t) */ 1; END;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT /*+ BKA(t)\n NO_ICP(t) */ 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ;;\nCREATE PROCEDURE p() BEGIN SELECT /*+ x\n ; */ 1; END;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT /*+ x\n ; */ 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER $$\nCREATE PROCEDURE p() BEGIN SELECT /*+ x\n ; */ 1; END$$\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT /*+ x\n ; */ 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "/* 일반 주석: 이 컬럼은\n   VIP 등급입니다; 삭제 금지 */\nALTER TABLE t ADD a INT;\n",
        &["ALTER TABLE t ADD a INT"],
    ),
];
pub(super) const CC_BACKSLASH_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT /*+ \\N */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /*+ \\N */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT /* \\g */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /* \\g */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "/*!99999 \\N */ ALTER TABLE t ADD a INT;\nALTER TABLE t ADD b INT;\n",
        &["ALTER TABLE t ADD a INT", "ALTER TABLE t ADD b INT"],
    ),
];
pub(super) const CC_OPEN_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT /* x /* y */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /* x /* y */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT /*/ x */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /*/ x */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/* x /* y */\nALTER TABLE t ADD b INT;\n",
        &["ALTER TABLE t ADD a INT", "ALTER TABLE t ADD b INT"],
    ),
    (
        "ALTER TABLE t ADD a INT /* x\n /* y */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /* x\n /* y */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ;;\nCREATE PROCEDURE p() BEGIN SELECT 1; /* x /* y */ SELECT 1; END;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT 1; /* x /* y */ SELECT 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT /*+ x /* y */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /*+ x /* y */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT /*+ x /*! y */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /*+ x /*! y */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT /*+ x /* y; */, ADD b INT;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT /*+ x /* y; */, ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
];
pub(super) const CC_RISK: &[(&str, &str)] = &[
    // cc_multiline_after_emoji
    (
        "ALTER TABLE t ADD `😀한` INT;\n/*+ 메모 😀\n 둘째; 줄 */\nALTER TABLE t ADD b INT;\n",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD `\ud83d\ude00\ud55c` INT"}},{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 2)\uc758 \uc5ec\ub7ec \uc904\uc5d0 \uac78\uce5c \ud78c\ud2b8 /*+ \uc758 \ub458\uc9f8 \uc904\ubd80\ud130 \uad6c\ubd84\uc790\u00b7\ub530\uc634\ud45c\u00b7\uc8fc\uc11d('#'\u00b7'-- '\u00b7'/*')\u00b7'\\' \uac00 \uc788\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 '/*+' \ub97c \uc5f0 \uc904\uc5d0\uc11c\ub9cc \uadf8 \uc548\uc744 \ud78c\ud2b8\ub85c \ubcf4\uace0 \ub2e4\uc74c \uc904\ubd80\ud130\ub294 \ud78c\ud2b8 \ubc16\uc758 \uae00\ub85c \uc77d\uc5b4, \uadf8 \uc790\ub9ac\uc5d0\uc11c \ubb38\uc7a5\uc744 \ub04a\uac70\ub098 \ubb38\uc790\uc5f4\u00b7\uc8fc\uc11d\uc744 \uc5f4\uac70\ub098 \ud074\ub77c\uc774\uc5b8\ud2b8 \uba85\ub839\uc744 \uc2e4\ud589\ud574 MySQL \uc774 1064 \ub85c \uba48\ucd94\uac70\ub098 \ud310\uc5d0 \ub530\ub77c \ub2e4\ub978 \uae00\uc744 \uc2e4\ud589\ud569\ub2c8\ub2e4 (\ud78c\ud2b8\ub294 \ud55c \uc904\uc5d0 \uc4f0\uace0, \uba54\ubaa8\ub77c\uba74 '/*+' \ub300\uc2e0 '/*' \ub85c \uc368 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // cc_command_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT /*+ 😀\\g */, ADD b INT;\n",
        r#"{"statements":[{"err":["ApplyFailure","\ud78c\ud2b8 /*+ \uc548\uc758 '\\' \ub294 \ubc1b\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \ub530\uc634\ud45c\u00b7\uc77c\ubc18 \uc8fc\uc11d \ubc16\uc758 '\\' \ub97c \ud074\ub77c\uc774\uc5b8\ud2b8 \uba85\ub839\uc73c\ub85c \uc77d\uc5b4, '\\g'\u00b7'\\G' \ub294 \uac70\uae30\uc11c \ubb38\uc7a5\uc744 \ub04a\uc5b4 \ubcf4\ub0b4\uace0 '\\c' \ub294 \ubc84\ud37c\ub97c \ube44\uc6b0\uba70 '\\.' \uc740 \ud30c\uc77c\uc744 \uc77d\uc5b4 \uc2e4\ud589\ud558\uace0 \ubaa8\ub974\ub294 \uba85\ub839\uc740 \uc624\ub958\ub85c \uba48\ucda5\ub2c8\ub2e4 ('\\N' \ub9cc \uadf8\ub300\ub85c \ub461\ub2c8\ub2e4) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // cc_conditional_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT /*+ 😀 /*! 한; */, ADD b INT;\n",
        r#"{"statements":[{"err":["ApplyFailure","\ud78c\ud2b8 /*+ \uc548\uc758 '/*!' \ub4a4\uc5d0 \uad6c\ubd84\uc790\u00b7\ub530\uc634\ud45c\u00b7\uc8fc\uc11d('#'\u00b7'-- '\u00b7'/*')\u00b7'\\' \uac00 \uc788\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \ud78c\ud2b8 \uc548\uc758 '/*!' \ubd80\ud130 \uadf8 \ud78c\ud2b8\ub97c \uc2e4\ud589 \uc8fc\uc11d\uc73c\ub85c \ubcf4\uc544 \uadf8 \uc790\ub9ac\uc5d0\uc11c \ubb38\uc7a5\uc744 \ub04a\uac70\ub098 \ubb38\uc790\uc5f4\u00b7\uc8fc\uc11d\uc744 \uc5f4\uc5b4 MySQL \uc774 1064 \ub85c \uba48\ucda5\ub2c8\ub2e4 (\ud78c\ud2b8 \uc548\uc5d0 '/*!' \ub97c \uc4f0\uc9c0 \ub9d0\uc544 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // cc_overlap_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT;\n/* 😀 /*/\nALTER TABLE t ADD b INT;\n",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD `\ud83d\ude00` INT"}},{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 2)\uc758 \uc8fc\uc11d\uc758 \ub2eb\ub294 '*/' \uc55e\uc5d0 '/' \uac00 \ubd99\uc5b4 \uc788\uc2b5\ub2c8\ub2e4('/*/') \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \uadf8 '/*' \ub97c \uc0c8 \uc8fc\uc11d\uc758 \uc2dc\uc791\uc73c\ub85c \uc77d\uc5b4 \ub2eb\ub294 '*/' \ub97c \ub193\uce58\uace0 \ub4a4 \uae00\uc744 \uc8fc\uc11d\uc73c\ub85c \ubcf4\uc544, 8.0 \uc740 \uc9c0\uc6b0\uace0 8.4 \ub294 MySQL \uc5d0 \uadf8\ub300\ub85c \ubcf4\ub0b4 \ud310\uc5d0 \ub530\ub77c \uc2e4\ud589\ud558\ub294 \uae00\uc774 \uac08\ub9bd\ub2c8\ub2e4 ('/' \uc640 '*/' \uc0ac\uc774\uc5d0 \uacf5\ubc31\uc744 \ub450\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // cc_marker_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT /* 😀 /*+ 한 */ , ADD b INT */;\n",
        r#"{"statements":[{"err":["ApplyFailure","\uc8fc\uc11d \uc548\uc5d0 \uc2e4\ud589 \uc8fc\uc11d\u00b7\ud78c\ud2b8 \ud45c\uc9c0('/*!'\u00b7'/*+')\uac00 \uc788\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \uadf8 \ub4a4\uc758 \uccab '*/' \ub97c \ud45c\uc9c0\uc758 \ub2eb\ud798\uc73c\ub85c \ubcf4\uace0 \uc8fc\uc11d\uc744 \ub2e4\uc74c '*/' \uae4c\uc9c0 \uc774\uc5b4 \uc77d\uc5b4, 8.0 \uc740 \uadf8 \uc0ac\uc774\uc758 \uae00\uc744 \uc9c0\uc6b0\uace0 8.4 \ub294 MySQL \uc5d0 \uadf8\ub300\ub85c \ubcf4\ub0b4 \ud310\uc5d0 \ub530\ub77c \uc2e4\ud589\ud558\ub294 \uae00\uc774 \uac08\ub9bd\ub2c8\ub2e4 \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // cc_skipped_command_after_emoji
    (
        "/*!99999 😀 \\g */ ALTER TABLE t ADD a INT;\n",
        r#"{"statements":[{"err":["ApplyFailure","\uac74\ub108\ub6f0\ub294 \uc2e4\ud589 \uc8fc\uc11d /*!99999 \uc548\uc758 '\\' \ub294 \ubc1b\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \ub530\uc634\ud45c\u00b7\uc77c\ubc18 \uc8fc\uc11d \ubc16\uc758 '\\' \ub97c \ud074\ub77c\uc774\uc5b8\ud2b8 \uba85\ub839\uc73c\ub85c \uc77d\uc5b4, '\\g'\u00b7'\\G' \ub294 \uac70\uae30\uc11c \ubb38\uc7a5\uc744 \ub04a\uc5b4 \ubcf4\ub0b4\uace0 '\\c' \ub294 \ubc84\ud37c\ub97c \ube44\uc6b0\uba70 '\\.' \uc740 \ud30c\uc77c\uc744 \uc77d\uc5b4 \uc2e4\ud589\ud558\uace0 \ubaa8\ub974\ub294 \uba85\ub839\uc740 \uc624\ub958\ub85c \uba48\ucda5\ub2c8\ub2e4 ('\\N' \ub9cc \uadf8\ub300\ub85c \ub461\ub2c8\ub2e4) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // cc_trailing_hint_command_after_emoji
    (
        "ALTER TABLE t ADD a INT;\n-- 😀\n/*+ 😀 \\. /tmp/x.sql\n*/\n",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":[31,"\ud78c\ud2b8 /*+ \uc548\uc758 '\\' \ub294 \ubc1b\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \ub530\uc634\ud45c\u00b7\uc77c\ubc18 \uc8fc\uc11d \ubc16\uc758 '\\' \ub97c \ud074\ub77c\uc774\uc5b8\ud2b8 \uba85\ub839\uc73c\ub85c \uc77d\uc5b4, '\\g'\u00b7'\\G' \ub294 \uac70\uae30\uc11c \ubb38\uc7a5\uc744 \ub04a\uc5b4 \ubcf4\ub0b4\uace0 '\\c' \ub294 \ubc84\ud37c\ub97c \ube44\uc6b0\uba70 '\\.' \uc740 \ud30c\uc77c\uc744 \uc77d\uc5b4 \uc2e4\ud589\ud558\uace0 \ubaa8\ub974\ub294 \uba85\ub839\uc740 \uc624\ub958\ub85c \uba48\ucda5\ub2c8\ub2e4 ('\\N' \ub9cc \uadf8\ub300\ub85c \ub461\ub2c8\ub2e4) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}"#,
    ),
    // cc_hint_unclosed_command
    (
        "ALTER TABLE t ADD a INT;\n/*+ \\",
        r#"{"split":["LexError","\ub2eb\ud788\uc9c0 \uc54a\uc740 \uc8fc\uc11d (\uc704\uce58 25)"]}"#,
    ),
];
