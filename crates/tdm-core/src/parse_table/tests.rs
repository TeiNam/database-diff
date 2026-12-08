//! parse-table.ts 테스트: 옮긴 TS 테스트(parse-table·print·injection)와 조사 §5.2 위험 테스트. 기대값은 TS 탐침 출력이다
use super::*;
use crate::model::{ColumnFormat, ColumnStorage, Generated};
use crate::normalize::normalize_ddl;
use crate::print::print_table;

const FIXTURE: &str = include_str!("../../../../packages/core/test/fixtures/parse-table.sql");
/// injection-fixtures.ts 의 INJ·sqlTable 기본 꼬리
const INJ: &str = "DROP TABLE precious; -- ";
const TAIL: &str = "ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci";

fn fixture() -> Table {
    parse_create_table(FIXTURE).unwrap()
}

fn col<'t>(t: &'t Table, name: &str) -> &'t Column {
    t.columns.iter().find(|c| c.name == name).unwrap()
}

fn idx<'t>(t: &'t Table, name: &str) -> &'t Index {
    t.indexes.iter().find(|i| i.name == name).unwrap()
}

fn part(column: &str, length: Option<f64>, desc: bool) -> IndexPart {
    IndexPart {
        column: Some(column.into()),
        expr: None,
        length,
        desc,
    }
}

fn option(key: &str, value: &str) -> TableOption {
    TableOption {
        key: key.into(),
        value: value.into(),
    }
}

fn err(ddl: &str) -> (&'static str, String) {
    let e = parse_create_table(ddl).unwrap_err();
    (e.kind, e.message)
}

/// injection-fixtures.ts sqlTable
fn sql_table(cols: &str, tail: &str) -> String {
    format!("CREATE TABLE `t` (\n  `id` int NOT NULL,\n{cols},\n  PRIMARY KEY (`id`)\n) {tail}")
}

/// 위험 테스트의 짧은 테이블 (탐침과 같은 꼴)
fn tbl(cols: &str, tail: &str) -> String {
    format!("CREATE TABLE `t` (\n  {cols}\n) {tail}")
}

/// parse-table.test.ts '이름과 순서를 유지한다'
#[test]
fn keeps_column_names_and_order() {
    let t = fixture();
    assert_eq!(t.name, "chat_history");
    let names: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "id",
            "conv",
            "n",
            "flag",
            "kind",
            "b",
            "create_at",
            "update_at"
        ]
    );
}

/// parse-table.test.ts '속성을 해석한다'
#[test]
fn reads_column_attributes() {
    let t = fixture();
    let id = col(&t, "id");
    assert_eq!(
        (
            id.r#type.as_str(),
            id.nullable,
            id.auto_increment,
            id.comment.as_deref()
        ),
        ("int unsigned", false, true, Some("PK"))
    );
    let conv = col(&t, "conv");
    assert_eq!(
        (
            conv.r#type.as_str(),
            conv.charset.as_deref(),
            conv.collation.as_deref(),
            conv.comment.as_deref()
        ),
        (
            "char(18)",
            Some("utf8mb4"),
            Some("utf8mb4_general_ci"),
            Some("대화, 세션")
        )
    );
    let flag = col(&t, "flag");
    assert_eq!(
        (flag.r#type.as_str(), flag.default.as_deref()),
        ("tinyint(1)", Some("'0'"))
    );
    assert_eq!(col(&t, "kind").r#type, "enum('a','b,c')");
    assert_eq!(
        col(&t, "b").generated,
        Some(Generated {
            expr: "(`n` * 2)".into(),
            stored: false
        })
    );
    let up = col(&t, "update_at");
    assert_eq!(
        (
            up.r#type.as_str(),
            up.default.as_deref(),
            up.on_update.as_deref()
        ),
        (
            "datetime(3)",
            Some("CURRENT_TIMESTAMP(3)"),
            Some("CURRENT_TIMESTAMP(3)")
        )
    );
}

/// parse-table.test.ts '정수 표시 폭은 제거한다 (tinyint(1) 제외)'
#[test]
fn drops_integer_display_width_except_tinyint1() {
    let t = fixture();
    let n = col(&t, "n");
    assert_eq!(
        (n.r#type.as_str(), n.nullable, n.default.as_deref()),
        ("int", true, Some("NULL"))
    );
}

/// parse-table.test.ts '인덱스 종류와 순서'
#[test]
fn index_kinds_and_order() {
    let t = fixture();
    let kinds: Vec<(IndexKind, &str)> = t
        .indexes
        .iter()
        .map(|i| (i.kind, i.name.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (IndexKind::Primary, "PRIMARY"),
            (IndexKind::Unique, "uk_conv"),
            (IndexKind::Index, "ix_user"),
            (IndexKind::Index, "ix_fn"),
            (IndexKind::Fulltext, "ft"),
        ]
    );
}

/// parse-table.test.ts '키 파트: prefix, DESC, 함수형, 옵션'
#[test]
fn key_parts_prefix_desc_functional_and_options() {
    let t = fixture();
    assert_eq!(
        idx(&t, "PRIMARY").parts,
        [part("id", None, false), part("create_at", None, false)]
    );
    assert_eq!(idx(&t, "uk_conv").parts, [part("conv", Some(10.0), false)]);
    let user = idx(&t, "ix_user");
    assert_eq!(
        user.parts,
        [part("n", None, false), part("create_at", None, true)]
    );
    assert_eq!(user.comment.as_deref(), Some("idx"));
    let f = idx(&t, "ix_fn");
    assert_eq!(
        f.parts,
        [IndexPart {
            column: None,
            expr: Some("lower(`conv`)".into()),
            length: None,
            desc: false
        }]
    );
    assert!(f.invisible);
    assert_eq!(idx(&t, "ft").parser.as_deref(), Some("ngram"));
}

/// parse-table.test.ts 'FK와 CHECK'
#[test]
fn foreign_keys_and_checks() {
    let t = fixture();
    assert_eq!(
        t.foreign_keys,
        [ForeignKey {
            name: "fk_u".into(),
            columns: vec!["n".into()],
            ref_schema: Some("other".into()),
            ref_table: "users".into(),
            ref_columns: vec!["id".into()],
            on_delete: Some("CASCADE".into()),
            on_update: None,
        }]
    );
    assert_eq!(
        t.checks,
        [Check {
            name: "chk_n".into(),
            expr: "(`n` > 0)".into(),
            enforced: false
        }]
    );
}

/// parse-table.test.ts 'AUTO_INCREMENT를 뺀 옵션을 순서대로 보존한다'
#[test]
fn keeps_options_except_auto_increment_in_order() {
    assert_eq!(
        fixture().options,
        [
            option("ENGINE", "InnoDB"),
            option("DEFAULT CHARSET", "utf8mb4"),
            option("COLLATE", "utf8mb4_general_ci"),
            option("COMMENT", "'AI 챗봇'"),
        ]
    );
}

/// parse-table.test.ts '파티션을 구조화한다'
#[test]
fn structures_partitions() {
    let p = fixture().partition.unwrap();
    assert_eq!(
        (p.version.as_str(), p.method.as_str(), p.expr.as_str()),
        (
            "50100",
            "RANGE",
            "((year(`create_at`) * 100) + month(`create_at`))"
        )
    );
    assert_eq!(
        p.partitions,
        [
            PartitionDef {
                name: "p202510".into(),
                def: "VALUES LESS THAN (202511) COMMENT = '2025년 10월' ENGINE = InnoDB".into()
            },
            PartitionDef {
                name: "pmax".into(),
                def: "VALUES LESS THAN MAXVALUE ENGINE = InnoDB".into()
            },
        ]
    );
    assert!(p.clause.starts_with("PARTITION BY RANGE"));
    assert!(p.clause.ends_with("ENGINE = InnoDB)"));
}

/// parse-table.test.ts '알 수 없는 컬럼 속성은 줄 번호와 함께 실패한다'
#[test]
fn unknown_column_attribute_fails_with_line() {
    assert_eq!(
        err("CREATE TABLE `x` (\n  `a` int NOT NULL FOO\n)"),
        ("ParseError", "알 수 없는 컬럼 속성 'FOO' (줄 2)".into())
    );
}

/// parse-table.test.ts 'binary 기본값의 따옴표 형식 (10회차 5): 파싱 → 출력이 원문과 같고 경고가 없다' (parseSqlDump 부분은 TS 에 남는다)
#[test]
fn binary_default_quoted_forms_round_trip() {
    let ddl = [
        "CREATE TABLE `lit` (",
        "  `id` int NOT NULL,",
        "  `b1` binary(2) DEFAULT '\u{1}\u{2}',",
        "  `b2` binary(2) DEFAULT 'A\\0',",
        "  `b4` varbinary(4) DEFAULT 'A''\\n\\\\',",
        "  `b3` binary(2) DEFAULT 0x00FF,",
        "  PRIMARY KEY (`id`)",
        ") ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci",
    ]
    .join("\n");
    let t = parse_create_table(&ddl).unwrap();
    assert_eq!(t.parse_error, None);
    let defaults: Vec<Option<&str>> = t.columns.iter().map(|c| c.default.as_deref()).collect();
    assert_eq!(
        defaults,
        [
            None,
            Some("'\u{1}\u{2}'"),
            Some("'A\\0'"),
            Some("'A''\\n\\\\'"),
            Some("0x00FF")
        ]
    );
    assert_eq!(print_table(&t, true), ddl);
}

/// print.test.ts '테이블: print(parse(x)) === normalize(x)'
#[test]
fn table_print_of_parse_is_normalized_source() {
    assert_eq!(print_table(&fixture(), true), normalize_ddl(FIXTURE));
}

/// injection.test.ts 'SQL 덤프 주입: 인용된 옵션 값 — %s: parseError' (8가지)
#[test]
fn quoted_option_values_are_parse_errors() {
    let cases = [
        sql_table(
            &format!("  `a` varchar(10) CHARACTER SET 'latin1; {INJ}' DEFAULT NULL"),
            TAIL,
        ),
        sql_table(
            &format!("  `a` varchar(10) COLLATE 'latin1_bin; {INJ}' DEFAULT NULL"),
            TAIL,
        ),
        sql_table(
            "  `a` int DEFAULT NULL",
            &format!("ENGINE=InnoDB DEFAULT CHARSET='utf8mb4; {INJ}'"),
        ),
        sql_table(
            "  `a` int DEFAULT NULL",
            &format!("ENGINE=InnoDB COLLATE='a_b; {INJ}'"),
        ),
        sql_table("  `a` int DEFAULT NULL", &format!("ENGINE='InnoDB; {INJ}'")),
        sql_table(
            &format!("  `a` int DEFAULT NULL,\n  KEY `ix` (`a`) USING 'BTREE; {INJ}'"),
            TAIL,
        ),
        sql_table("  `a` timestamp NULL DEFAULT NULL ON UPDATE x", TAIL),
        sql_table("  `a` int GENERATED ALWAYS AS (1 /* x */) VIRTUAL", TAIL),
    ];
    for ddl in &cases {
        assert!(parse_create_table(ddl).is_err(), "{ddl}");
    }
}

/// injection.test.ts '인용된 다른 테이블 옵션(COMMENT·CONNECTION 등)은 문자열로 다시 인용한다'
#[test]
fn other_quoted_table_options_are_requoted() {
    let ddl = sql_table(
        "  `a` int DEFAULT NULL",
        "ENGINE=InnoDB CONNECTION='x'' y' COMMENT='a\\'b'",
    );
    assert_eq!(
        parse_create_table(&ddl).unwrap().options,
        [
            option("ENGINE", "InnoDB"),
            option("CONNECTION", "'x'' y'"),
            option("COMMENT", "'a''b'"),
        ]
    );
}

/// 판정 4 (조사 §5.2 parse-table :82·:121·:228): `Number(토큰)` 이라 NaN 이 될 수 있다. 문자열 토큰도 JS 공백을 떼고 읽는다
#[test]
fn stored_numbers_follow_js_number() {
    let srid = |v: &str| {
        let ddl = tbl(&format!("`g` point NOT NULL SRID {v}"), "ENGINE=InnoDB");
        parse_create_table(&ddl).unwrap().columns[0].srid
    };
    let is_nan = |n: StoredNum| matches!(n, StoredNum::Num(x) if x.is_nan());
    for v in ["abc", "1.2.3", "'\u{85}7'", "'٣'"] {
        assert!(is_nan(srid(v)), "{v:?}");
    }
    assert_eq!(
        [srid("''"), srid("0x1F"), srid("' 7 '"), srid("'\u{FEFF}7'")],
        [
            StoredNum::Num(0.0),
            StoredNum::Num(31.0),
            StoredNum::Num(7.0),
            StoredNum::Num(7.0)
        ]
    );
    let ddl = tbl(
        "`a` int,\n  KEY `k` (`a`) KEY_BLOCK_SIZE=abc",
        "ENGINE=InnoDB",
    );
    assert!(is_nan(
        parse_create_table(&ddl).unwrap().indexes[0].key_block_size
    ));
    let ddl = tbl(
        "`a` int",
        "ENGINE=InnoDB\n/*!50100 PARTITION BY HASH (`a`)\nPARTITIONS x */",
    );
    let p = parse_create_table(&ddl).unwrap().partition.unwrap();
    assert!(is_nan(p.count));
}

/// 조사 §5.2 parse-table :221 `/\/\*!(\d+)\s*$/`: 파티션 절 바로 앞 실행 주석의 번호. `\s` 는 JS 공백, `\d` 는 ASCII 다
#[test]
fn partition_version_reads_versioned_comment_before_clause() {
    let partition = |tail: &str| {
        parse_create_table(&tbl("`a` int", tail))
            .unwrap()
            .partition
            .unwrap()
    };
    let p = partition("ENGINE=InnoDB\n/*!80000 PARTITION BY HASH (`a`)\nPARTITIONS 2 */");
    assert_eq!(
        (p.version.as_str(), p.clause.as_str(), p.count),
        (
            "80000",
            "PARTITION BY HASH (`a`)\nPARTITIONS 2",
            StoredNum::Num(2.0)
        )
    );
    for (tail, version) in [
        (
            "ENGINE=InnoDB /*!80000\u{3000}PARTITION BY HASH (`a`) */",
            "80000",
        ),
        (
            "ENGINE=InnoDB /*!80000 \u{FEFF} PARTITION BY HASH (`a`) */",
            "80000",
        ),
        (
            "ENGINE=InnoDB /*!80000  \n  PARTITION BY HASH (`a`) */",
            "80000",
        ),
        ("ENGINE=InnoDB /*!80000 */ PARTITION BY HASH (`a`)", "50100"),
        ("ENGINE=InnoDB PARTITION BY HASH (`a`)", "50100"),
    ] {
        assert_eq!(partition(tail).version, version, "{tail:?}");
    }
}

/// 조사 §5.2 parse-table toUpperCase 6곳: 단어는 Unicode 대문자로 견준다 (ſ → S, ı → I, ß → SS, ť → Ť)
#[test]
fn words_compare_by_unicode_uppercase() {
    let parse = |cols: &str, tail: &str| parse_create_table(&tbl(cols, tail));
    let t = parse("`g` point ſrid 4326", "ENGINE=InnoDB").unwrap();
    assert_eq!(
        (t.columns[0].r#type.as_str(), t.columns[0].srid),
        ("point", StoredNum::Num(4326.0))
    );
    let t = parse("`a` int STORAGE dıſk COLUMN_FORMAT fıxed", "ENGINE=InnoDB").unwrap();
    assert_eq!(
        (t.columns[0].storage, t.columns[0].column_format),
        (Some(ColumnStorage::Disk), Some(ColumnFormat::Fixed))
    );
    assert_eq!(
        err(&tbl("`a` int STORAGE straße", "ENGINE=InnoDB")),
        ("ParseError", "DISK|MEMORY 필요 (줄 2)".into())
    );
    let p = parse(
        "`a` int",
        "ENGINE=InnoDB PARTITION BY lınear hash (`a`) PARTITIONS 4",
    )
    .unwrap()
    .partition
    .unwrap();
    assert_eq!(
        (p.clause.as_str(), p.method.as_str(), p.count),
        (
            "PARTITION BY lınear hash (`a`) PARTITIONS 4",
            "LINEAR HASH",
            StoredNum::Num(4.0)
        )
    );
    let t = parse("`a` int", "engıne=InnoDB defaulť charset=utf8mb4").unwrap();
    assert_eq!(
        t.options,
        [
            option("ENGINE", "InnoDB"),
            option("DEFAUL\u{164} CHARSET", "utf8mb4")
        ]
    );
    let t = parse("`a` int,\n  KEY `k` (`a`) USING btree", "ENGINE=InnoDB").unwrap();
    assert_eq!(t.indexes[0].using.as_deref(), Some("BTREE"));
}

/// parseCreateTable catch: 항목·옵션의 UnsafeValueError 는 바깥 커서의 지금 자리를 붙인 ParseError 다. 다른 오류는 그대로다
#[test]
fn unsafe_values_become_parse_errors_at_outer_cursor() {
    let cases = [
        (
            tbl("`a` int DEFAULT (1;2)", "ENGINE=InnoDB"),
            "ParseError",
            "DEFAULT 값이 허용 형식이 아닙니다: \"(1;2)\" (줄 3)",
        ),
        (
            "CREATE TABLE `t` (`a` int DEFAULT (1;2))".into(),
            "ParseError",
            "DEFAULT 값이 허용 형식이 아닙니다: \"(1;2)\" (줄 끝)",
        ),
        (
            "CREATE TABLE `t` (`a` int) ENGINE='x;y'".into(),
            "ParseError",
            "ENGINE 값이 허용 형식이 아닙니다: \"x;y\" (줄 끝)",
        ),
        (
            "CREATE TABLE `t` (`a` int)\nENGINE='x;y' COMMENT='c'".into(),
            "ParseError",
            "ENGINE 값이 허용 형식이 아닙니다: \"x;y\" (줄 2)",
        ),
        (
            "CREATE TABLE 2024_sales (`a` int)".into(),
            "DigitLeadingNameError",
            "식별자 필요 — 숫자로 시작하는 이름(2024_sales)은 백틱(`)으로 감싸 주세요 (줄 1)",
        ),
    ];
    for (ddl, kind, message) in cases {
        assert_eq!(err(&ddl), (kind, message.to_owned()), "{ddl}");
    }
}

/// 항목·옵션·파티션 오류 문구 (TS 탐침 값). 빈 묶음의 커서는 끝에 있다
#[test]
fn item_option_and_partition_errors() {
    let cases = [
        (
            "`a` int,\n  CONSTRAINT `f` FOREIGN KEY (`a` `b`) REFERENCES `p` (`id`)",
            "ENGINE=InnoDB",
            "식별자 목록 필요 (줄 3)",
        ),
        (
            "`a` int,\n  KEY `k` (`a`(١٠))",
            "ENGINE=InnoDB",
            "키 파트 길이가 정수가 아닙니다: ١٠ (줄 끝)",
        ),
        (
            "`a` int",
            "ENGINE=InnoDB X=)",
            "알 수 없는 테이블 옵션 값 ')' (줄 3)",
        ),
        ("`a` int", "ENGINE=", "예상치 못한 끝 (줄 끝)"),
        (
            "`a` int",
            "PARTITION BY RANGE (`a`) (PARTITION p0 VALUES LESS THAN (1), , PARTITION p1 VALUES LESS THAN MAXVALUE)",
            "PARTITION 필요 (줄 끝)",
        ),
        (
            "`a` int,\n  CONSTRAINT `c` UNIQUE (`a`)",
            "ENGINE=InnoDB",
            "알 수 없는 테이블 요소 (줄 3)",
        ),
        (
            "`a` int,\n  UNIQUE `u` (`a`) FOO",
            "ENGINE=InnoDB",
            "알 수 없는 인덱스 옵션 'FOO' (줄 3)",
        ),
        (
            "`a` int,\n  CONSTRAINT `c` CHECK ((`a` > 0)) ENFORCED x",
            "ENGINE=InnoDB",
            "알 수 없는 CHECK 옵션 (줄 3)",
        ),
        (
            "`a` int,\n  KEY `k` (`a` DESC x)",
            "ENGINE=InnoDB",
            "알 수 없는 키 파트 (줄 3)",
        ),
    ];
    for (cols, tail, message) in cases {
        assert_eq!(
            err(&tbl(cols, tail)),
            ("ParseError", message.to_owned()),
            "{cols} {tail}"
        );
    }
}

/// 항목·파티션 읽기 (TS 탐침 값): 끝의 빈 묶음, 빈 참조 스키마(TS 의 참·거짓 판정), 인덱스 옵션, def 없는 파티션, SUBPARTITION
#[test]
fn reads_items_and_partitions() {
    let parse = |cols: &str, tail: &str| parse_create_table(&tbl(cols, tail)).unwrap();
    let t = parse(
        "`a` int,\n  CONSTRAINT `f` FOREIGN KEY (`a`,) REFERENCES `p` (`id`)",
        "ENGINE=InnoDB",
    );
    assert_eq!(
        (
            t.foreign_keys[0].columns.clone(),
            t.foreign_keys[0].ref_schema.clone()
        ),
        (vec!["a".to_owned()], None)
    );
    let t = parse(
        "`a` int,\n  CONSTRAINT `f` FOREIGN KEY (`a`) REFERENCES ``.`p` (`id`) ON UPDATE NO ACTION",
        "ENGINE=InnoDB",
    );
    let fk = &t.foreign_keys[0];
    assert_eq!(
        (
            fk.ref_schema.clone(),
            fk.ref_table.as_str(),
            fk.on_update.as_deref()
        ),
        (None, "p", Some("NO ACTION"))
    );
    let t = parse(
        "`a` int,\n  SPATIAL INDEX `s` (`a`) VISIBLE INVISIBLE WITH PARSER p COMMENT 'x'",
        "ENGINE=InnoDB",
    );
    let s = &t.indexes[0];
    assert_eq!(
        (
            s.kind,
            s.invisible,
            s.parser.as_deref(),
            s.comment.as_deref()
        ),
        (IndexKind::Spatial, true, Some("p"), Some("x"))
    );
    let p = parse(
        "`a` int",
        "PARTITION BY KEY (`a`) (PARTITION p0, PARTITION `p 1`)",
    )
    .partition
    .unwrap();
    assert_eq!(
        p.partitions,
        [
            PartitionDef {
                name: "p0".into(),
                def: String::new()
            },
            PartitionDef {
                name: "p 1".into(),
                def: String::new()
            },
        ]
    );
    let p = parse(
        "`a` int",
        "PARTITION BY RANGE (`a`) SUBPARTITION BY HASH (`a`) SUBPARTITIONS 2 (PARTITION p0 VALUES LESS THAN (1))",
    )
    .partition
    .unwrap();
    assert_eq!(
        (
            p.method.as_str(),
            p.expr.as_str(),
            p.partitions[0].def.as_str()
        ),
        ("RANGE", "`a`", "VALUES LESS THAN (1)")
    );
    let t = parse_create_table("CREATE TEMPORARY TABLE IF NOT EXISTS `t` (`a` int);").unwrap();
    assert_eq!(t.name, "t");
}
