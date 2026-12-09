//! normalize-mysql.test.ts 이식 (가운데): 컬럼·테이블 문자셋·콜레이션·RETURNS
use super::*;

#[test]
fn column_charset_inherits_the_table() {
    assert_eq!(
        column_charset("varchar(10)", &written(None, None), &t()).unwrap(),
        written(None, Some("utf8mb4_general_ci"))
    );
    assert_eq!(
        column_charset(
            "varchar(10)",
            &written(None, None),
            &table("utf8mb4", "utf8mb4_0900_ai_ci")
        )
        .unwrap(),
        written(None, None)
    );
    assert_eq!(
        column_charset("varchar(10)", &written(Some("latin1"), None), &t()).unwrap(),
        written(Some("latin1"), Some("latin1_swedish_ci"))
    );
    assert_eq!(
        column_charset("varchar(10)", &written(Some("utf8mb4"), None), &t()).unwrap(),
        written(Some("utf8mb4"), Some("utf8mb4_0900_ai_ci"))
    );
    assert_eq!(
        column_charset("varchar(10)", &written(None, Some("utf8mb4_bin")), &t()).unwrap(),
        written(Some("utf8mb4"), Some("utf8mb4_bin"))
    );
    assert_eq!(
        column_charset(
            "varchar(10)",
            &written(None, Some("utf8mb4_general_ci")),
            &t()
        )
        .unwrap(),
        written(Some("utf8mb4"), Some("utf8mb4_general_ci"))
    );
    assert_eq!(
        column_charset("text", &written(Some("utf8"), None), &t()).unwrap(),
        written(Some("utf8mb3"), Some("utf8mb3_general_ci"))
    );
    // 빈 문자열은 쓰지 않은 것이다 (JS 참거짓)
    assert_eq!(
        column_charset("varchar(10)", &written(Some(""), Some("")), &t()).unwrap(),
        written(None, Some("utf8mb4_general_ci"))
    );
    assert_eq!(
        column_charset("int", &written(Some(""), None), &t()).unwrap(),
        written(None, None)
    );
}

/// 실측 모양 (SHOW CREATE 가 찍은 컬럼 줄을 덤프 파서로 읽은 값 — /tmp 탐침에서 TS parseCreateTable 로 뽑았다)
#[test]
fn column_charset_matches_what_mysql_prints() {
    let t1 = table("utf8mb4", "utf8mb4_0900_ai_ci");
    let t2 = table("utf8mb4", "utf8mb4_unicode_ci");
    let t3 = table("latin1", "latin1_swedish_ci");
    let t4 = table("latin1", "latin1_bin");
    let t5 = table("utf8mb4", "utf8mb4_bin");
    let both = |cs: &str, co: &str| written(Some(cs), Some(co));
    for (name, given, table, expected) in [
        ("T1", written(None, None), &t1, written(None, None)),
        (
            "T2",
            written(None, None),
            &t2,
            written(None, Some("utf8mb4_unicode_ci")),
        ),
        ("T3", written(None, None), &t3, written(None, None)),
        (
            "T4",
            written(None, None),
            &t4,
            written(None, Some("latin1_bin")),
        ),
        (
            "T5",
            written(None, None),
            &t5,
            written(None, Some("utf8mb4_bin")),
        ),
        (
            "T1",
            written(Some("utf8mb4"), None),
            &t1,
            both("utf8mb4", "utf8mb4_0900_ai_ci"),
        ),
        (
            "T3",
            written(Some("latin1"), None),
            &t3,
            both("latin1", "latin1_swedish_ci"),
        ),
        (
            "T1",
            written(Some("latin1"), None),
            &t1,
            both("latin1", "latin1_swedish_ci"),
        ),
        (
            "T2",
            written(Some("latin1"), None),
            &t2,
            both("latin1", "latin1_swedish_ci"),
        ),
        (
            "T4",
            written(Some("latin1"), None),
            &t4,
            both("latin1", "latin1_swedish_ci"),
        ),
        (
            "T2",
            written(Some("utf8mb4"), None),
            &t2,
            both("utf8mb4", "utf8mb4_0900_ai_ci"),
        ),
        (
            "T5",
            written(Some("utf8mb4"), None),
            &t5,
            both("utf8mb4", "utf8mb4_0900_ai_ci"),
        ),
        (
            "T1",
            written(None, Some("utf8mb4_0900_ai_ci")),
            &t1,
            both("utf8mb4", "utf8mb4_0900_ai_ci"),
        ),
        (
            "T2",
            written(None, Some("utf8mb4_0900_ai_ci")),
            &t2,
            both("utf8mb4", "utf8mb4_0900_ai_ci"),
        ),
        (
            "T3",
            written(None, Some("latin1_swedish_ci")),
            &t3,
            both("latin1", "latin1_swedish_ci"),
        ),
        (
            "T2",
            written(None, Some("utf8mb4_unicode_ci")),
            &t2,
            both("utf8mb4", "utf8mb4_unicode_ci"),
        ),
        (
            "T4",
            written(None, Some("latin1_bin")),
            &t4,
            both("latin1", "latin1_bin"),
        ),
        (
            "T1",
            both("utf8mb4", "utf8mb4_unicode_ci"),
            &t1,
            both("utf8mb4", "utf8mb4_unicode_ci"),
        ),
        (
            "T1",
            both("latin1", "latin1_bin"),
            &t1,
            both("latin1", "latin1_bin"),
        ),
        (
            "T1",
            written(None, Some("latin1_swedish_ci")),
            &t1,
            both("latin1", "latin1_swedish_ci"),
        ),
        (
            "T1",
            written(Some("ascii"), None),
            &t1,
            both("ascii", "ascii_general_ci"),
        ),
        (
            "T1",
            written(None, Some("utf8_general_ci")),
            &t1,
            both("utf8mb3", "utf8mb3_general_ci"),
        ),
    ] {
        for ty in ["varchar(10)", "text", "enum('a','b')", "char(3)"] {
            assert_eq!(
                column_charset(ty, &given, table).unwrap(),
                expected,
                "{name} {given:?} {ty}"
            );
        }
    }
}

#[test]
fn column_charset_refusals() {
    let t1 = table("utf8mb4", "utf8mb4_0900_ai_ci");
    assert!(
        column_charset("varchar(10)", &written(Some("binary"), None), &t1)
            .unwrap_err()
            .message
            .contains(RE_EXPORT)
    );
    assert!(
        column_charset("varchar(10)", &written(None, Some("binary")), &t1)
            .unwrap_err()
            .message
            .contains(RE_EXPORT)
    );
    assert_eq!(
        column_charset("int", &written(Some("utf8mb4"), None), &t())
            .unwrap_err()
            .message,
        "문자열이 아닌 타입에는 CHARACTER SET·COLLATE 를 쓸 수 없습니다: int"
    );
    assert!(
        column_charset(
            "varchar(1)",
            &written(Some("latin1"), Some("utf8mb4_bin")),
            &t()
        )
        .unwrap_err()
        .message
        .contains("1253")
    );
    assert!(
        column_charset("varchar(1)", &written(Some("klingon"), None), &t())
            .unwrap_err()
            .message
            .contains("1115")
    );
    // 기본 문자셋이 binary 인 테이블의 문자열 타입은 MySQL 이 바꾼다 (ENUM·SET 은 그대로)
    let binary = table("binary", "binary");
    assert!(
        column_charset("varchar(10)", &written(None, None), &binary)
            .unwrap_err()
            .message
            .contains(RE_EXPORT)
    );
    assert_eq!(
        column_charset("enum('a')", &written(None, None), &binary).unwrap(),
        written(None, None)
    );
    for name in PROTOTYPE_KEYS {
        assert_eq!(canonical_charset(name).unwrap_err().kind, "ApplyFailure");
        assert_eq!(canonical_collation(name).unwrap_err().kind, "ApplyFailure");
        assert!(column_charset("varchar(10)", &written(Some(name), None), &t()).is_err());
        assert!(column_charset("varchar(10)", &written(None, Some(name)), &t()).is_err());
        let option = |key: &str| {
            vec![TableOption {
                key: key.into(),
                value: name.into(),
            }]
        };
        assert_eq!(
            table_charset(&option("DEFAULT CHARSET"), &t())
                .unwrap_err()
                .kind,
            "ApplyFailure"
        );
        assert_eq!(
            table_charset(&option("COLLATE"), &t()).unwrap_err().kind,
            "ApplyFailure"
        );
    }
}

/// 콜레이션 이름은 SHOW CREATE 에 따옴표 없이 찍힌다. 이름 전체가 \w+ 가 아니면 1273
#[test]
fn collation_names_must_be_words() {
    for name in [
        "utf8mb4_bin, DROP COLUMN b",
        "utf8mb4_bin;",
        "utf8mb4_bin ",
        "utf8mb4 bin",
        "utf8mb4_`bin`",
        "utf8mb4_bin'",
        "",
    ] {
        assert!(
            canonical_collation(name)
                .unwrap_err()
                .message
                .contains("(MySQL 1273)"),
            "{name:?}"
        );
        if !name.is_empty() {
            assert!(
                column_charset("varchar(10)", &written(None, Some(name)), &t())
                    .unwrap_err()
                    .message
                    .contains("(MySQL 1273)")
            );
            let options = vec![TableOption {
                key: "COLLATE".into(),
                value: name.into(),
            }];
            assert!(
                table_charset(&options, &t())
                    .unwrap_err()
                    .message
                    .contains("(MySQL 1273)")
            );
        }
    }
    assert_eq!(
        canonical_collation("UTF8MB4_0900_AI_CI").unwrap(),
        "utf8mb4_0900_ai_ci"
    );
    assert_eq!(
        canonical_collation("utf8_general_ci").unwrap(),
        "utf8mb3_general_ci"
    );
    assert_eq!(canonical_collation("latin1_bin").unwrap(), "latin1_bin");
    // 위험(\w): 소문자로 바꾼 뒤에 본다 — 켈빈 기호(U+212A)는 ASCII k 가 된다 (JS toLowerCase 와 같다)
    assert_eq!(
        canonical_collation("\u{212A}OI8R_GENERAL_CI").unwrap(),
        "koi8r_general_ci"
    );
    assert_eq!(
        canonical_collation("latin1_bın").unwrap_err().message,
        "알 수 없는 콜레이션입니다: latin1_bın (MySQL 1273)"
    );
    assert_eq!(
        canonical_collation("Nope_ci").unwrap_err().message,
        "알 수 없는 콜레이션입니다: nope_ci (MySQL 1273)"
    );
    assert_eq!(
        canonical_charset("Klingon").unwrap_err().message,
        "알 수 없는 문자셋입니다: Klingon (MySQL 1115)"
    );
    assert_eq!(canonical_charset("UTF8").unwrap(), "utf8mb3");
    assert_eq!(known_primary_collation("koi8u"), Some("koi8u_general_ci"));
    assert_eq!(known_primary_collation("armscii8"), None);
}

#[test]
fn table_charset_reads_options() {
    let option = |key: &str, value: &str| TableOption {
        key: key.into(),
        value: value.into(),
    };
    assert_eq!(
        table_charset(&[option("DEFAULT CHARSET", "latin1")], &t()).unwrap(),
        table("latin1", "latin1_swedish_ci")
    );
    assert_eq!(
        table_charset(
            &[
                option("DEFAULT CHARSET", "utf8mb4"),
                option("COLLATE", "utf8mb4_bin")
            ],
            &t()
        )
        .unwrap(),
        table("utf8mb4", "utf8mb4_bin")
    );
    assert_eq!(table_charset(&[], &t()).unwrap(), t());
    assert_eq!(
        table_charset(&[option("CHARACTER SET", "ascii")], &t()).unwrap(),
        table("ascii", "ascii_general_ci")
    );
    assert_eq!(
        table_charset(&[option("DEFAULT COLLATE", "latin1_bin")], &t()).unwrap(),
        table("latin1", "latin1_bin")
    );
    // 빈 값은 없는 것으로 본다 (JS 참거짓)
    assert_eq!(
        table_charset(&[option("COLLATE", ""), option("CHARSET", "")], &t()).unwrap(),
        t()
    );
}

#[test]
fn routine_returns_adds_the_schema_charset() {
    assert_eq!(routine_returns("INT", "utf8mb4", None).unwrap(), "int");
    assert_eq!(
        routine_returns("VARCHAR(20)", "utf8mb4", None).unwrap(),
        "varchar(20) CHARSET utf8mb4"
    );
    assert_eq!(
        routine_returns("VARCHAR(20) CHARSET latin1", "utf8mb4", None)
            .unwrap_err()
            .kind,
        "ApplyFailure"
    );
    for (charset, collation, suffix) in [
        ("utf8mb4", "utf8mb4_0900_ai_ci", "CHARSET utf8mb4"),
        (
            "utf8mb4",
            "utf8mb4_unicode_ci",
            "CHARSET utf8mb4 COLLATE utf8mb4_unicode_ci",
        ),
        (
            "utf8mb4",
            "utf8mb4_general_ci",
            "CHARSET utf8mb4 COLLATE utf8mb4_general_ci",
        ),
        (
            "utf8mb4",
            "utf8mb4_bin",
            "CHARSET utf8mb4 COLLATE utf8mb4_bin",
        ),
        ("utf8mb3", "utf8mb3_general_ci", "CHARSET utf8mb3"),
        (
            "utf8mb3",
            "utf8mb3_unicode_ci",
            "CHARSET utf8mb3 COLLATE utf8mb3_unicode_ci",
        ),
        ("latin1", "latin1_swedish_ci", "CHARSET latin1"),
        ("latin1", "latin1_bin", "CHARSET latin1 COLLATE latin1_bin"),
        ("ascii", "ascii_general_ci", "CHARSET ascii"),
    ] {
        for (ty, normalized) in [
            ("VARCHAR(5)", "varchar(5)"),
            ("TEXT", "text"),
            ("ENUM('a','b')", "enum('a','b')"),
            ("CHAR(2)", "char(2)"),
        ] {
            assert_eq!(
                routine_returns(ty, charset, Some(collation)).unwrap(),
                format!("{normalized} {suffix}")
            );
        }
        assert_eq!(
            routine_returns("INT", charset, Some(collation)).unwrap(),
            "int"
        );
    }
}
