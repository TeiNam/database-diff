//! TS 탐침이 찍은 표 (/tmp/rust-core-t12/probe 의 gen.ts·risk.ts·os.ts — 스크립트는 TS 테스트·조사 원문 그대로, 값은 TS 하네스 결과)
pub(super) const DC_BOTH_READ: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT;\n/* 프로시저 추가 */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/**/\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/* a */ /* b */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/* a */\n/* b */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/* a\n b */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n-- y\n/* x */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n# y\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n-- y\n   \nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n\n-- y\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n   \n/* x */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/* x */   \nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n\t\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/* x */;\n-- y\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/** x */;\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
];
pub(super) const DC_BOTH_READ_HEAD: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT;  -- y\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT; /* x */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n/* x */\nDELIMITER $$\n-- y\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() SELECT 1",
            "ALTER TABLE t ADD b INT",
        ],
    ),
];
pub(super) const DC_ARG_ACCEPTED: &[(&str, &[&str])] = &[
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER $$$$$$$$$$$$$$$\nALTER TABLE t ADD b INT$$$$$$$$$$$$$$$\nDELIMITER ;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "ALTER TABLE t ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER 한글한글한\nALTER TABLE t ADD b INT한글한글한\nDELIMITER ;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "ALTER TABLE t ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER                                                                                                                                                                                                                                                    $$\nALTER TABLE t ADD b INT$$\nDELIMITER ;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "ALTER TABLE t ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER $$ -- xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\nALTER TABLE t ADD b INT$$\nDELIMITER ;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "ALTER TABLE t ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER\t;;\nALTER TABLE t ADD b INT;;\nDELIMITER ;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "ALTER TABLE t ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER '$$\nALTER TABLE t ADD b INT$$\nDELIMITER ;\nALTER TABLE t ADD c INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "ALTER TABLE t ADD b INT",
            "ALTER TABLE t ADD c INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\ndelimiter ;;\nCREATE PROCEDURE p() BEGIN SELECT 1; END;;\ndelimiter ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ;; -- \\G\nCREATE PROCEDURE p() BEGIN SELECT 1; END;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\n   DELIMITER ;;\nCREATE PROCEDURE p() BEGIN SELECT 1; END;;\n\tDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER ';;'\nCREATE PROCEDURE p() BEGIN SELECT 1; END;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n",
        &[
            "ALTER TABLE t ADD a INT",
            "CREATE PROCEDURE p() BEGIN SELECT 1; END",
            "ALTER TABLE t ADD b INT",
        ],
    ),
    (
        "ALTER TABLE t ADD a INT;\nDELIMITER\nALTER TABLE t ADD b INT;\n",
        &["ALTER TABLE t ADD a INT", "ALTER TABLE t ADD b INT"],
    ),
];
pub(super) const DC_RISK: &[(&str, &str)] = &[
    // dc_command_at_start
    (
        "DELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"CREATE PROCEDURE p() SELECT 1"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_indented_at_start
    (
        "  DELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"CREATE PROCEDURE p() SELECT 1"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_after_newline_at_start
    (
        "\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"CREATE PROCEDURE p() SELECT 1"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_nbsp_before_command
    (
        "ALTER TABLE t ADD a INT;\n\u{A0}\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 2)\uc758 \ub530\uc634\ud45c\u00b7\uc8fc\uc11d \ubc16\uc5d0 ASCII \uac00 \uc544\ub2cc \uacf5\ubc31(U+00A0)\uc774 \uc788\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \uc774 \uae00\uc790\ub97c \uacf5\ubc31\uc73c\ub85c \ubcf4\uc9c0 \uc54a\uc544 \uadf8 \uae00\uc744 \ubb38\uc7a5\uc73c\ub85c \ubcf4\ub0b4 MySQL \uc774 1064 \ub85c \uba48\ucd94\uac70\ub098, \ub4a4\uc758 DELIMITER \uc904\uc744 \uba85\ub839\uc73c\ub85c \uc77d\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 (\ubcf4\ud1b5 \uacf5\ubc31\uc774\uc5c8\ub2e4\uba74 \uadf8 \uae00\ub85c \ubc14\uafd4 \ub123\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD b INT"}}],"hidden":null}"#,
    ),
    // dc_mixed_case_word
    (
        "DeLiMiTeR ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"CREATE PROCEDURE p() SELECT 1"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_dotless_word
    (
        "delımiter ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 1)\uc758 DELIMITER \uc904\uc740 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\uac00 \ub2e4\ub974\uac8c \uc77d\uc2b5\ub2c8\ub2e4 \u2014 \uccab \ub0b1\ub9d0(\uacf5\ubc31\u00b7\ud0ed \uc55e\uae4c\uc9c0)\uc774 DELIMITER \uc778 \uc904\ub9cc \uba85\ub839\uc73c\ub85c \uc77d\uc5b4, 'DELIMITER;;' \ucc98\ub7fc \uad6c\ubd84\uc790\ub97c \ubd99\uc5ec \uc4f0\uac70\ub098 \uacf5\ubc31\u00b7\ud0ed\uc774 \uc544\ub2cc \uae00\uc790\ub85c \ub744\uc6b4 \uc904\uc740 \ubb38\uc7a5\uc758 \uae00\ub85c \ubcf4\ub0c5\ub2c8\ub2e4 (DELIMITER \uc640 \uad6c\ubd84\uc790 \uc0ac\uc774\uc5d0 \uacf5\ubc31\uc744 \ub450\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_emoji_12_bytes
    (
        "DELIMITER 😀😀😀\nCREATE PROCEDURE p() SELECT 1😀😀😀\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"CREATE PROCEDURE p() SELECT 1"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_emoji_16_bytes
    (
        "DELIMITER 😀😀😀😀\nCREATE PROCEDURE p() SELECT 1😀😀😀😀\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 1)\uc758 DELIMITER \uc904\uc740 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\uac00 \ub2e4\ub974\uac8c \uc77d\uc2b5\ub2c8\ub2e4 \u2014 \uad6c\ubd84\uc790\uc758 \uc55e 15\ubc14\uc774\ud2b8\ub9cc \uc368, 15\ubc14\uc774\ud2b8\ub97c \ub118\ub294 \uad6c\ubd84\uc790\ub97c (\uae00\uc790 \uac00\uc6b4\ub370\uc11c\ub3c4) \uc790\ub985\ub2c8\ub2e4 \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_emoji_cut
    (
        "DELIMITER                                                                                                                                                                                                                                                😀😀\nCREATE PROCEDURE p() SELECT 1😀😀\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 1)\uc758 DELIMITER \uc904\uc740 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\uac00 \ub2e4\ub974\uac8c \uc77d\uc2b5\ub2c8\ub2e4 \u2014 \uc904\uc758 \uc55e 255\ubc14\uc774\ud2b8\ub9cc \uc77d\uc5b4, \uc904 \ucc98\uc74c\ubd80\ud130 255\ubc14\uc774\ud2b8 \ub4a4\uae4c\uc9c0 \uc774\uc5b4\uc9c0\ub294 \uad6c\ubd84\uc790\ub97c \uc790\ub985\ub2c8\ub2e4 \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_emoji_255
    (
        "DELIMITER                                                                                                                                                                                                                                              😀😀\nCREATE PROCEDURE p() SELECT 1😀😀\nDELIMITER ;\nALTER TABLE t ADD a INT;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"CREATE PROCEDURE p() SELECT 1"}},{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}}],"hidden":null}"#,
    ),
    // dc_block_after_emoji
    (
        "ALTER TABLE t ADD `😀` INT;\n/* 😀 2024/01 */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD `\ud83d\ude00` INT"}},{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 2)\uc758 '*'\u00b7'/' \uac00 \ub4e0 \ube14\ub85d \uc8fc\uc11d \ub4a4\uc5d0 \uad6c\ubd84\uc790 \uc5c6\uc774 \ub454 DELIMITER \uc904\uc740 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\uc758 \ud310\uc5d0 \ub530\ub77c \uba85\ub839\uc73c\ub85c \uc77d\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 \u2014 8.0 \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \uc8fc\uc11d\uc744 \uc9c0\uc6b0\uace0 \uba85\ub839\uc73c\ub85c \uc77d\ub294\ub370, 8.4 \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \uc8fc\uc11d\uc744 \ub0a8\uaca8 \ub450\uace0 \uadf8 \uc55e\uc774 \uacf5\ubc31\uacfc '*'\u00b7'/' \uac00 \uc5c6\ub294 \ube14\ub85d \uc8fc\uc11d\ubfd0\uc77c \ub54c\ub9cc \uba85\ub839\uc73c\ub85c \uc77d\uc5b4 DELIMITER \uc904\uc744 \uadf8 \uc8fc\uc11d\uacfc \ud568\uaed8 \ubb38\uc7a5\uc73c\ub85c \ubcf4\ub0b4 1064 \uc785\ub2c8\ub2e4 (\uc8fc\uc11d \ub4a4\uc5d0 ';' \ub97c \ub450\uac70\ub098 \uc8fc\uc11d\uc744 DELIMITER \uc904 \ub4a4\ub85c \uc62e\uaca8 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // dc_line_after_emoji_block
    (
        "ALTER TABLE t ADD `😀` INT;\n/* 😀 */\n-- 한\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD `\ud83d\ude00` INT"}},{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 3)\uc758 \uacf5\ubc31\u00b7\ube14\ub85d \uc8fc\uc11d \ub2e4\uc74c\uc758 \uc904 \uc8fc\uc11d \ub4a4\uc5d0 \uad6c\ubd84\uc790 \uc5c6\uc774 \ub454 DELIMITER \uc904\uc740 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\uc758 \ud310\uc5d0 \ub530\ub77c \uba85\ub839\uc73c\ub85c \uc77d\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 \u2014 8.0 \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \uc8fc\uc11d\uc744 \uc9c0\uc6b0\uace0 \uba85\ub839\uc73c\ub85c \uc77d\ub294\ub370, 8.4 \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \ubc84\ud37c\uac00 \ube44\uc5c8\uc744 \ub54c\uc758 \uc904 \uc8fc\uc11d\ub9cc \ub530\ub85c \ubcf4\ub0b4\uace0 \uacf5\ubc31\u00b7\ube14\ub85d \uc8fc\uc11d \ub4a4\uc758 \uac83\uc740 \ubc84\ud37c\uc5d0 \ub0a8\uaca8 DELIMITER \uc904\uc744 \ubb38\uc7a5\uc73c\ub85c \ubcf4\ub0b4 1064 \uc785\ub2c8\ub2e4 (\uc904 \uc8fc\uc11d \uc55e\uc758 \uacf5\ubc31\u00b7\ube14\ub85d \uc8fc\uc11d\uc744 \uc9c0\uc6b0\uac70\ub098 \uc8fc\uc11d\uc744 DELIMITER \uc904 \ub4a4\ub85c \uc62e\uaca8 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // dc_dash_at_end_of_slice
    (
        "ALTER TABLE t ADD a INT;\n--\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"ok":{"leading":[],"skipped":[],"executed":"CREATE PROCEDURE p() SELECT 1"}}],"hidden":null}"#,
    ),
    // dc_dash_control
    (
        "ALTER TABLE t ADD a INT;\n--\u{1}x\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 2)\uc758 \uae00 \ub4a4\uc5d0 \uad6c\ubd84\uc790 \uc5c6\uc774 \ub454 DELIMITER \uc904\uc740 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\uc758 \ud310\uc5d0 \ub530\ub77c \uba85\ub839\uc73c\ub85c \uc77d\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4 \u2014 mysql \ud074\ub77c\uc774\uc5b8\ud2b8\ub294 \uadf8 \uae00\uc744 \ubc84\ud37c\uc5d0 \ub0a8\uaca8 DELIMITER \uc904\uc744 \ubb38\uc7a5\uc73c\ub85c \ubcf4\ub0c5\ub2c8\ub2e4 (\uc8fc\uc11d \ub4a4\uc5d0 ';' \ub97c \ub450\uc5b4 \uc8fc\uc138\uc694) \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
    // dc_long_mark_digits
    (
        "ALTER TABLE t ADD a INT;\n/*!1234567890123456789012345678901234567890 */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;",
        r#"{"statements":[{"ok":{"leading":[],"skipped":[],"executed":"ALTER TABLE t ADD a INT"}},{"err":["ApplyFailure","\uc55e \ubb38\uc7a5 \ub4a4(\uc904 2)\uc758 \uc2e4\ud589 \uc8fc\uc11d /*!1234567890123456789012345678901234567890 \uc758 \ubc84\uc804 \ubc88\ud638\uac00 \ub2e4\uc12f \uc790\ub9ac\uac00 \uc544\ub2d9\ub2c8\ub2e4 \u2014 MySQL \uc740 \ub2e4\uc12f \uc790\ub9ac\ubcf4\ub2e4 \uc9e7\uc740 \uc22b\uc790\ub97c \uc2e4\ud589\ud560 \uae00\ub85c \uc77d\uace0, \uc5ec\uc12f \uc790\ub9ac\ub294 8.0 \uacfc 8.4 \uac00 \ub2e4\ub974\uac8c \uc77d\uc2b5\ub2c8\ub2e4 \u2014 td-export \ub85c \ub2e4\uc2dc \ubf51\uc544 \uc62c\ub824 \uc8fc\uc138\uc694"]}],"hidden":null}"#,
    ),
];
