//! normalize-mysql.test.ts 이식 (뒤쪽): finalizeColumn·실제 콜레이션·BMP·끝 공백·기본 타입
use super::*;

fn finalized(s: &ColumnSpec) -> serde_json::Value {
    serde_json::to_value(
        finalize_column(s, &t()).unwrap_or_else(|e| panic!("{s:?}: {}", e.message)),
    )
    .unwrap()
}

fn final_error(s: &ColumnSpec) -> String {
    finalize_column(s, &t()).unwrap_err().message
}

#[test]
fn finalize_column_defaults() {
    use serde_json::json;
    assert_eq!(
        finalized(&spec(|s| s.r#type = "int".into())),
        json!({ "name": "c", "type": "int", "nullable": true, "invisible": false, "autoIncrement": false, "default": "NULL" })
    );
    assert_eq!(
        finalized(&spec(|s| s.r#type = "text".into())),
        json!({ "name": "c", "type": "text", "collation": "utf8mb4_general_ci", "nullable": true, "invisible": false, "autoIncrement": false })
    );
    assert_eq!(
        finalized(&spec(|s| s.nullable = Some(false))).get("default"),
        None
    );
    for (ty, default) in [
        ("json", Some("NULL")),
        ("point", Some("NULL")),
        ("geometry", Some("NULL")),
        ("text", None),
        ("longtext", None),
        ("blob", None),
        ("longblob", None),
    ] {
        let c = finalize_column(&spec(|s| s.r#type = ty.into()), &t()).unwrap();
        assert_eq!(c.default.as_deref(), default, "{ty}");
    }
    let json_not_null = finalize_column(
        &spec(|s| {
            s.r#type = "json".into();
            s.nullable = Some(false);
        }),
        &t(),
    )
    .unwrap();
    assert_eq!(json_not_null.default, None);
}

/// td-export 실출력을 TS parseCreateTable 로 읽은 컬럼 (탐침 값)
#[test]
fn finalize_column_matches_the_dump_model() {
    let show_create: Vec<Column> = serde_json::from_str(r#"[
        {"name":"n","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"default":"NULL"},
        {"name":"j","type":"json","nullable":true,"invisible":false,"autoIncrement":false,"default":"NULL"},
        {"name":"x","type":"text","nullable":true,"invisible":false,"autoIncrement":false,"collation":"utf8mb4_general_ci"}
    ]"#)
    .unwrap();
    let made: Vec<Column> = [("n", "int"), ("j", "json"), ("x", "text")]
        .iter()
        .map(|(name, ty)| {
            finalize_column(
                &spec(|s| {
                    s.name = (*name).into();
                    s.r#type = (*ty).into();
                }),
                &t(),
            )
            .unwrap()
        })
        .collect();
    assert_eq!(made, show_create);
}

#[test]
fn finalize_column_explicit_defaults() {
    let explicit = |ty: &str| {
        finalize_column(
            &spec(|s| {
                s.r#type = ty.into();
                s.default = Some(DefaultSpec::Null);
            }),
            &t(),
        )
        .unwrap()
        .default
    };
    assert_eq!(explicit("text"), None);
    assert_eq!(explicit("blob"), None);
    assert_eq!(explicit("json").as_deref(), Some("NULL"));
    assert_eq!(explicit("point").as_deref(), Some("NULL"));
    assert_eq!(explicit("int").as_deref(), Some("NULL"));
    for ty in ["text", "blob", "json", "point"] {
        let message = final_error(&spec(|s| {
            s.r#type = ty.into();
            s.default = Some(string("x"));
        }));
        assert!(message.contains("1101"), "{ty}");
    }
}

#[test]
fn finalize_column_keys_on_update_and_comment() {
    let c = finalize_column(
        &spec(|s| {
            s.r#type = "int unsigned".into();
            s.primary_key = true;
            s.auto_increment = true;
        }),
        &t(),
    )
    .unwrap();
    assert!(!c.nullable && c.auto_increment && c.default.is_none());
    let c = finalize_column(
        &spec(|s| {
            s.r#type = "datetime".into();
            s.nullable = Some(false);
            s.default = Some(now(None));
            s.on_update = Some(NowSpec::default());
            s.comment = Some(String::new());
        }),
        &t(),
    )
    .unwrap();
    assert_eq!(
        (c.default.as_deref(), c.on_update.as_deref(), c.comment),
        (Some("CURRENT_TIMESTAMP"), Some("CURRENT_TIMESTAMP"), None)
    );
    let c = finalize_column(
        &spec(|s| {
            s.comment = Some("메모".into());
            s.srid = Some(4326.0);
            s.storage = Some(crate::model::ColumnStorage::Disk);
            s.column_format = Some(crate::model::ColumnFormat::Fixed);
            s.invisible = true;
        }),
        &t(),
    )
    .unwrap();
    assert_eq!(c.comment.as_deref(), Some("메모"));
    assert_eq!(c.srid, crate::js::StoredNum::Num(4326.0));
    assert_eq!(
        (c.storage, c.column_format, c.invisible),
        (
            Some(crate::model::ColumnStorage::Disk),
            Some(crate::model::ColumnFormat::Fixed),
            true
        )
    );
    let on_update = |ty: &str| {
        final_error(&spec(|s| {
            s.r#type = ty.into();
            s.on_update = Some(NowSpec::default());
        }))
    };
    assert_eq!(
        on_update("int"),
        "컬럼 `c` 의 ON UPDATE CURRENT_TIMESTAMP 은 DATETIME·TIMESTAMP 에만 쓸 수 있습니다 (MySQL 1294)"
    );
    assert!(on_update("datetime(3)").contains("(MySQL 1294)"));
    let default_now = |ty: &str| {
        final_error(&spec(|s| {
            s.r#type = ty.into();
            s.default = Some(now(None));
        }))
    };
    assert!(default_now("int").contains("(MySQL 1067)"));
    assert!(default_now("datetime(3)").contains("(MySQL 1067)"));
}

#[test]
fn finalize_column_auto_increment() {
    let plain = |s: &mut ColumnSpec| s.auto_increment = true;
    let expected = serde_json::json!({ "name": "c", "type": "int", "nullable": false, "invisible": false, "autoIncrement": true });
    assert_eq!(finalized(&spec(plain)), expected);
    assert_eq!(
        finalized(&spec(|s| {
            plain(s);
            s.nullable = Some(true);
        }))["nullable"],
        false
    );
    assert_eq!(
        finalized(&spec(|s| {
            plain(s);
            s.default = Some(DefaultSpec::Null);
        })),
        expected
    );
    assert_eq!(
        finalized(&spec(|s| {
            plain(s);
            s.nullable = Some(false);
            s.default = Some(DefaultSpec::Null);
        }))
        .get("default"),
        None
    );
    assert_eq!(
        finalized(&spec(|s| {
            plain(s);
            s.nullable = Some(true);
            s.default = Some(DefaultSpec::Null);
        }))["nullable"],
        false
    );
    for ty in ["float", "double", "float(7,4)", "double unsigned"] {
        let message = final_error(&spec(|s| {
            s.r#type = ty.into();
            s.auto_increment = true;
        }));
        assert!(
            message.contains("(MySQL 8.4 1063 — 8.0 은 받지만 1차에서는 8.4 규칙을 따릅니다)"),
            "{message}"
        );
        assert!(
            final_error(&spec(|s| {
                s.r#type = ty.into();
                s.auto_increment = true;
                s.nullable = Some(false);
            }))
            .contains("8.4 1063")
        );
        assert_eq!(
            finalize_column(&spec(|s| s.r#type = ty.into()), &t())
                .unwrap()
                .r#type,
            ty
        );
    }
    for ty in ["tinyint", "smallint", "mediumint", "int", "bigint unsigned"] {
        let c = finalize_column(
            &spec(|s| {
                s.r#type = ty.into();
                s.auto_increment = true;
            }),
            &t(),
        )
        .unwrap();
        assert!(c.auto_increment && !c.nullable);
    }
    assert!(
        final_error(&spec(|s| {
            s.r#type = "decimal(10,0)".into();
            s.auto_increment = true;
        }))
        .contains("(MySQL 1063)")
    );
    assert_eq!(
        final_error(&spec(|s| {
            s.primary_key = true;
            s.nullable = Some(true);
        })),
        "PRIMARY KEY 컬럼 `c` 은 NULL 일 수 없습니다 (MySQL 1171)"
    );
    assert!(
        final_error(&spec(|s| {
            s.r#type = "varchar(1)".into();
            s.auto_increment = true;
        }))
        .contains("1063")
    );
    assert!(
        final_error(&spec(|s| {
            s.auto_increment = true;
            s.default = Some(number("1"));
        }))
        .contains("1067")
    );
}

/// VARCHAR·VARBINARY 는 65535 바이트까지 (utf8mb4 는 글자당 4바이트)
#[test]
fn finalize_column_varchar_bytes() {
    assert!(finalize_column(&spec(|s| s.r#type = "varchar(16383)".into()), &t()).is_ok());
    assert_eq!(
        final_error(&spec(|s| s.r#type = "varchar(16384)".into())),
        format!(
            "컬럼 `c` 의 varchar(16384) 은 65536 바이트로 65535 바이트를 넘습니다 — 엄격 SQL_MODE 의 MySQL 은 1074 로 거부하고, 엄격하지 않은 세션은 TEXT·BLOB 계열로 바꿔 받습니다 — {RE_EXPORT}"
        )
    );
    assert!(
        finalize_column(
            &spec(|s| {
                s.r#type = "varchar(65535)".into();
                s.charset = Some("latin1".into());
            }),
            &t()
        )
        .is_ok()
    );
    assert!(finalize_column(&spec(|s| s.r#type = "varbinary(65535)".into()), &t()).is_ok());
    assert!(final_error(&spec(|s| s.r#type = "varbinary(65536)".into())).contains("65536 바이트"));
    assert_eq!(
        column_maxlen(&with_collation("varchar(1)", "utf8_general_ci"), &t()),
        3.0
    );
    assert_eq!(column_maxlen(&col("int", true), &t()), 1.0);
    assert_eq!(
        column_maxlen(&col("varchar(1)", true), &table("latin1", "latin1_bin")),
        1.0
    );
}

#[test]
fn effective_collation_of_columns() {
    assert_eq!(effective_collation(&col("int", true), &t()).unwrap(), "");
    assert_eq!(
        effective_collation(&col("varchar(1)", true), &t()).unwrap(),
        "utf8mb4_general_ci"
    );
    assert_eq!(
        effective_collation(&with_collation("varchar(1)", "latin1_bin"), &t()).unwrap(),
        "latin1_bin"
    );
    let charset_only = Column {
        charset: Some("utf8".into()),
        ..col("text", true)
    };
    assert_eq!(
        effective_collation(&charset_only, &t()).unwrap(),
        "utf8mb3_general_ci"
    );
}

/// 위험(NON_BMP /u :340): 4바이트 글자(U+10000 이상)만 거부한다
#[test]
fn bmp_text_only() {
    assert!(assert_bmp_text("한글 \u{FFFF}", "COMMENT").is_ok());
    assert_eq!(
        assert_bmp_text("a\u{1F600}", "COMMENT")
            .unwrap_err()
            .message,
        format!(
            "COMMENT에 4바이트 문자(이모지 등)가 있습니다 — MySQL 이 SHOW CREATE 에서 '?' 나 16진수로 바꿔 찍어 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        )
    );
    assert!(assert_bmp_text("\u{10000}", "x").is_err());
    assert!(assert_bmp_text("\u{10FFFF}", "x").is_err());
}

/// MySQL 은 ENUM·SET 값 끝의 공백(U+0020)만 지운다
#[test]
fn trailing_spaces() {
    for (input, out) in [
        ("", ""),
        ("a", "a"),
        ("a  ", "a"),
        ("   ", ""),
        (" a ", " a"),
        ("a b  ", "a b"),
        ("a\t", "a\t"),
        ("a \t ", "a \t"),
        ("a\n ", "a\n"),
        ("a\u{a0}", "a\u{a0}"),
        ("a\u{3000} ", "a\u{3000}"),
    ] {
        assert_eq!(trim_trailing_spaces(input), out, "{input:?}");
    }
    let gap = " ".repeat(200_000);
    let started = Instant::now();
    assert_eq!(
        normalize_user_type(&format!("ENUM('a{gap}b')")).unwrap(),
        format!("enum('a{gap}b')")
    );
    assert_eq!(
        normalize_user_type(&format!("SET('a{gap}b ')")).unwrap(),
        format!("set('a{gap}b')")
    );
    assert!(
        normalize_default(
            &string(&format!("a{gap}b")),
            &col("enum('a','b')", true),
            &t()
        )
        .is_err()
    );
    assert!(started.elapsed().as_millis() < 500);
    assert_eq!(
        norm(&string("B   "), &col("enum('a','b')", true), &t()).as_deref(),
        Some("'b'")
    );
    assert!(
        refused(&string("b\t"), &col("enum('a','b')", true), &t())
            .message
            .contains("ENUM 값이 아닙니다")
    );
}

#[test]
fn base_type_and_members() {
    assert_eq!(base_type("varchar(10)"), "varchar");
    assert_eq!(base_type("int unsigned"), "int");
    assert_eq!(base_type("(x)"), "");
    assert_eq!(base_type("가나"), "");
    assert_eq!(enum_members("enum('a','it''s')").unwrap(), ["a", "it's"]);
    assert_eq!(enum_members("set()").unwrap(), Vec::<String>::new());
}
