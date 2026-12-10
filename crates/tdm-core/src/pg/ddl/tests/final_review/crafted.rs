//! 최종 리뷰 B-C1: 꾸민 원문·조작한 모델의 글로 끼운 문장·절·제약은 실행 문장이 되지 않는다
use super::*;
use crate::parse_dump::ParseWarningCode;
use crate::pg::model::PgPartition;

/// 최종 리뷰 B-C1: 모델을 직접 꾸민 경우다(`.tdm` 가져오기는 원문을 다시 읽은 모델과 다르면 거부한다 — 이 시험은 그 뒤의 가드를 본다). 모델 글 칸(뷰 본문·컬럼 기본값·CHECK·타입 정의)에 끼운 여분의 문장은
/// 출력기가 그 객체에 내는 문장이 아니므로 그 객체의 문장 묶음 전체가 수동이다 — 어느 것도 실행 문장으로 `DROP TABLE` 을 내지 않는다
#[test]
fn injected_statements_in_model_text_never_execute() {
    let name = "view-change-recreates-dependents";
    let target = model(name, "target.sql");
    let views = (target.views.iter().cloned())
        .map(|v| match v.name.as_str() {
            "v1" => PgView {
                body: " SELECT 1 AS a;\nDROP TABLE s.t".to_owned(),
                ..v
            },
            _ => v,
        })
        .collect();
    let forged = PgSchemaModel { views, ..target };
    let stmts = generate_pg_ddl(&diff_pg_schemas(&model(name, "base.sql"), &forged, &[]));
    assert!(executable(&stmts).is_empty(), "{stmts:#?}");

    let base = dump("");
    let target = dump(
        "/* Extensions, Types, Sequences & Functions */\nCREATE TYPE \"s\".\"e\" AS ENUM ('a');\n\n/* Table : n */\nCREATE TABLE \"s\".\"n\" (\n    \"c\" integer DEFAULT 0\n);\nCOMMENT ON TABLE \"s\".\"n\" IS 'n';\n\n\n/* Table : k */\nCREATE TABLE \"s\".\"k\" (\n    \"c\" integer,\n    CONSTRAINT \"k_c_check\" CHECK ((c > 0))\n);\nCOMMENT ON TABLE \"s\".\"k\" IS 'k';\n\n\n",
    );
    let forge = |t: PgTable| match t.name.as_str() {
        "n" => {
            let columns = (t.columns.iter().cloned())
                .map(|c| PgColumn {
                    default: Some("0); DROP TABLE s.t; CREATE TABLE s.x (y int".to_owned()),
                    ..c
                })
                .collect();
            PgTable { columns, ..t }
        }
        _ => {
            let constraints = (t.constraints.iter().cloned())
                .map(|c| PgConstraint {
                    def: "CHECK ((c > 0)); DROP TABLE s.t; SELECT (1)".to_owned(),
                    ..c
                })
                .collect();
            PgTable { constraints, ..t }
        }
    };
    let types = (target.types.iter().cloned())
        .map(|t| PgType {
            def: format!("{}; DROP TABLE s.t", t.def),
            ..t
        })
        .collect();
    let forged = PgSchemaModel {
        tables: target.tables.iter().cloned().map(forge).collect(),
        types,
        ..target
    };
    let stmts = generate_pg_ddl(&diff_pg_schemas(&base, &forged, &[]));
    assert!(executable(&stmts).is_empty(), "{stmts:#?}");
    assert_eq!(stmts.len(), 5, "{stmts:#?}");
    // 끼운 문장이 든 문장은 안전 검사 사유, 같은 객체의 나머지는 묶음 사유다
    let reason = |sql: &str| {
        find(&stmts, sql)
            .body
            .sql
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    assert!(reason("DEFAULT 0); DROP TABLE").contains("안전하게 실행할 수 없는 글"));
    assert!(reason("COMMENT ON TABLE \"s\".\"n\"").contains("함께 실행해야 하는 묶음"));
}

/// 최종 리뷰 B-C1 (하위 파티션): 새 하위 파티션의 경계 글에 끼운 문장은 PARTITION OF 문장 안에 남아 수동이고, 같은 하위 파티션의
/// 다른 문장(코멘트 등)도 한 묶음이라 수동이다
#[test]
fn injected_partition_bound_holds_the_new_partition() {
    let table = |parts: &str| {
        dump(&format!(
            "/* Table : ev */\nCREATE TABLE \"s\".\"ev\" (\n    \"id\" integer NOT NULL,\n    \"ts\" date NOT NULL\n) PARTITION BY RANGE (ts);\n{parts}\n\n"
        ))
    };
    let one = "CREATE TABLE \"s\".\"ev_1\" PARTITION OF \"s\".\"ev\" FOR VALUES FROM ('2026-01-01') TO ('2026-02-01');";
    let two = "CREATE TABLE \"s\".\"ev_2\" PARTITION OF \"s\".\"ev\" FOR VALUES FROM ('2026-02-01') TO ('2026-03-01');\nCOMMENT ON TABLE \"s\".\"ev_2\" IS '2월';";
    let target = table(&format!("{one}\n{two}"));
    let tables = (target.tables.iter().cloned())
        .map(|t| {
            let partitions = (t.partitions.iter().cloned())
                .map(|p| match p.name.as_str() {
                    "ev_2" => PgPartition {
                        bound: format!("{}; DROP TABLE s.t; --", p.bound),
                        ..p
                    },
                    _ => p,
                })
                .collect();
            PgTable { partitions, ..t }
        })
        .collect();
    let forged = PgSchemaModel { tables, ..target };
    let s = generate_pg_ddl(&diff_pg_schemas(&table(one), &forged, &[]));
    assert!(executable(&s).is_empty(), "{s:#?}");
    assert!(
        is_manual(find(&s, "COMMENT ON TABLE \"s\".\"ev_2\"")),
        "{s:#?}"
    );
}

/// 최종 리뷰 B-C1 (3차): 원문을 꾸민 덤프는 업로드와 `.tdm` 대조를 모두 지난다. 파서가 원문 그대로 둔 글(Foreign Keys 섹션의 CHECK·FK·
/// 미룬 기본값, 컬럼 타입)로 끼운 ALTER 절은 가드가 수동으로 돌린다 (R1 `,`, R2 USING). identity 옵션 글은 아래 4차 시험이 본다
#[test]
fn crafted_dump_clauses_never_execute() {
    let identity = "GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1)";
    let tables = |identity: &str, a: &str| {
        format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" integer NOT NULL {identity},\n    \"a\" {a},\n    \"b\" integer\n);\n\n\n/* Table : u */\nCREATE TABLE \"s\".\"u\" (\n    \"id\" integer NOT NULL,\n    CONSTRAINT \"u_pkey\" PRIMARY KEY (id)\n);\n\n\n"
        )
    };
    let base = dump(&tables(identity, "bigint"));
    let foreign_keys = |line: &str| format!("/* Foreign Keys */\n{line}\n\n");
    let crafted = [
        foreign_keys(
            "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_c\" CHECK (true), DROP COLUMN \"a\" CASCADE;",
        ),
        foreign_keys(
            "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_fk\" FOREIGN KEY (id) REFERENCES s.u(id), DROP COLUMN \"a\";",
        ),
    ]
    .map(|fk| dump(&format!("{}{fk}", tables(identity, "bigint"))));
    // 미룬 기본값의 `, DROP COLUMN` 과 타입 글의 `using null` 은 5차부터 파서가 막는다 (crafted_column_fragments_never_execute)
    for target in crafted {
        let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
        let run = executable(&s);
        let injected = ["DROP COLUMN \"a\""];
        assert!(
            !run.iter()
                .any(|sql| injected.iter().any(|i| sql.contains(i))),
            "{s:#?}"
        );
        let held = (s.iter()).find(|st| injected.iter().any(|i| st.body.sql.contains(i)));
        let first = held.and_then(|st| st.body.sql.lines().next());
        assert_eq!(
            first,
            Some("-- [수동 확인 필요] 안전하게 실행할 수 없는 글이 들어 있습니다"),
            "{s:#?}"
        );
    }
}

/// 최종 리뷰 B-C1 (5차): 꾸민 원문의 컬럼 타입·기본값·생성식 글(미룬 기본값 포함)이 제약·절을 더하면 그 테이블은 읽지 못한
/// 테이블이다 — 컬럼 더하기(있는 테이블)·새 테이블·기본값 바꾸기 어느 쪽에서도 그 테이블 문장은 모두 수동이고 끼운 글이 실행
/// 문장에 없다. 6차: 숫자 뒤 `.`(`1. references …`)도 같다
#[test]
fn crafted_column_fragments_never_execute() {
    let u = "/* Table : u */\nCREATE TABLE \"s\".\"u\" (\n    \"id\" integer NOT NULL,\n    CONSTRAINT \"u_pkey\" PRIMARY KEY (id)\n);\n\n\n";
    let t = |a: &str, c: Option<&str>, foreign_keys: &str| {
        let c = c.map_or(String::new(), |c| format!(",\n    \"c\" {c}"));
        format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" {a},\n    \"b\" integer{c}\n);\n\n\n{u}{foreign_keys}"
        )
    };
    let foreign_keys = |sql: &str| format!("/* Foreign Keys */\n{sql}\n\n");
    // BASE: c 가 없다(ADD COLUMN) · t 가 없다(CREATE TABLE) · c 가 기본값 없이 있다(SET DEFAULT)
    let bases = [
        dump(&t("bigint", None, "")),
        dump(u),
        dump(&t("bigint", Some("integer"), "")),
    ];
    let crafted = [
        (
            t(
                "bigint",
                Some("integer references s.u on delete cascade"),
                "",
            ),
            "references s.u",
        ),
        (
            t("bigint", Some("integer check (false)"), ""),
            "check (false)",
        ),
        (
            t(
                "bigint",
                Some("integer DEFAULT 1 REFERENCES s.u ON DELETE CASCADE"),
                "",
            ),
            "references s.u",
        ),
        (
            t("bigint", Some("integer DEFAULT 1 CHECK (false)"), ""),
            "check (false)",
        ),
        (
            t(
                "bigint",
                Some("integer GENERATED ALWAYS AS (b REFERENCES s.u) STORED"),
                "",
            ),
            "references s.u",
        ),
        (
            t(
                "bigint",
                Some("integer"),
                &foreign_keys(
                    "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"c\" SET DEFAULT 1 REFERENCES s.u ON DELETE CASCADE;",
                ),
            ),
            "references s.u",
        ),
        // 3차 시험에서 옮긴 두 경우 (가드가 막던 것을 이제 파서가 먼저 막는다)
        (
            t(
                "bigint",
                None,
                &foreign_keys(
                    "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1, DROP COLUMN \"a\";",
                ),
            ),
            "drop column \"a\"",
        ),
        (t("integer using null", None, ""), "using null"),
        // 6차: 숫자 뒤 `.` 은 숫자 상수 `1.` 의 끝이다 (컬럼 기본값과 미룬 기본값)
        (
            t(
                "bigint",
                Some("integer DEFAULT 1. references s.u on delete cascade"),
                "",
            ),
            "references s.u",
        ),
        (
            t("bigint", Some("integer DEFAULT 1.check (false)"), ""),
            "check (false)",
        ),
        (
            t("bigint", Some("integer DEFAULT 1./**/unique"), ""),
            "unique",
        ),
        (
            t("bigint", Some("integer DEFAULT 1. primary key"), ""),
            "primary key",
        ),
        (
            t("bigint", Some("integer DEFAULT .5 check (true)"), ""),
            "check (true)",
        ),
        (
            t("bigint", Some("integer DEFAULT 1e5 references s.u"), ""),
            "references s.u",
        ),
        (
            t(
                "bigint",
                Some("integer"),
                &foreign_keys(
                    "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"c\" SET DEFAULT 1. references s.u on delete cascade;",
                ),
            ),
            "references s.u",
        ),
    ];
    for (text, injected) in crafted {
        let parsed = parse_pg_dump(&format!("{HEAD}{text}{TRAILER}"));
        let codes: Vec<_> = (parsed.warnings.iter())
            .map(|w| (w.code, w.object.as_str()))
            .collect();
        assert_eq!(codes, [(ParseWarningCode::ParseError, "t")], "{text}");
        for base in &bases {
            let s = generate_pg_ddl(&diff_pg_schemas(base, &parsed.model, &[]));
            let run = executable(&s);
            assert!(
                !run.iter().any(|sql| sql.to_lowercase().contains(injected)),
                "{text}: {s:#?}"
            );
            let t_statements: Vec<_> = s.iter().filter(|st| st.object == "t").collect();
            assert!(!t_statements.is_empty(), "{text}: {s:#?}");
            assert!(
                t_statements.iter().all(|st| st.body.comment),
                "{text}: {s:#?}"
            );
        }
    }
}

/// 최종 리뷰 B-C1 (7차): 예약어는 `.` 뒤·숫자 뒤에서도 낱말이다 — PG16+ 는 밑줄 숫자 `1_0.` 을 숫자 상수 하나로 읽어 그 뒤
/// 낱말이 키워드다. 컬럼 더하기·새 테이블·기본값 바꾸기, 미룬 기본값, 외부 테이블의 컬럼 더하기·새로 만들기 어느 길에서도 그
/// 객체 문장은 모두 수동이고 끼운 글이 실행 문장에 없다. 인용한 예약어와 unreserved 낱말은 두 길 모두 실행 문장이다
#[test]
fn reserved_words_after_a_dot_never_execute() {
    let u = "/* Table : u */\nCREATE TABLE \"s\".\"u\" (\n    \"id\" integer NOT NULL,\n    CONSTRAINT \"u_pkey\" PRIMARY KEY (id)\n);\n\n\n";
    let column = |c: Option<&str>| c.map_or(String::new(), |c| format!(",\n    \"c\" {c}"));
    let t = |c: Option<&str>, foreign_keys: &str| {
        let c = column(c);
        format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"b\" integer{c}\n);\n\n\n{u}{foreign_keys}"
        )
    };
    let f = |c: Option<&str>| {
        let c = column(c);
        format!(
            "/* Table : f */\nCREATE FOREIGN TABLE \"s\".\"f\" (\n    \"b\" integer{c}\n) SERVER \"rs\" OPTIONS (\"table_name\" 'f');\n\n\n{u}"
        )
    };
    // BASE: t 에 c 가 없다(ADD COLUMN) · t 가 없다(CREATE TABLE) · c 가 기본값 없이 있다(SET DEFAULT) / f 도 같다
    let table_bases = [dump(&t(None, "")), dump(u), dump(&t(Some("integer"), ""))];
    let foreign_bases = [dump(&f(None)), dump(u)];
    let held = |text: &str, object: &str, injected: &str, bases: &[PgSchemaModel]| {
        let parsed = parse_pg_dump(&format!("{HEAD}{text}{TRAILER}"));
        let codes: Vec<_> = (parsed.warnings.iter())
            .map(|w| (w.code, w.object.as_str()))
            .collect();
        assert_eq!(codes, [(ParseWarningCode::ParseError, object)], "{text}");
        for base in bases {
            let s = generate_pg_ddl(&diff_pg_schemas(base, &parsed.model, &[]));
            assert!(
                !executable(&s)
                    .iter()
                    .any(|sql| sql.to_lowercase().contains(injected)),
                "{text}: {s:#?}"
            );
            let statements: Vec<_> = s.iter().filter(|st| st.object == object).collect();
            assert!(!statements.is_empty(), "{text}: {s:#?}");
            assert!(
                statements.iter().all(|st| st.body.comment),
                "{text}: {s:#?}"
            );
        }
    };
    for (c, injected) in [
        (
            "integer DEFAULT 1_0. references s.u on delete cascade",
            "references s.u",
        ),
        ("integer DEFAULT 0_1. primary key", "primary key"),
        ("integer DEFAULT -1_0. check (true)", "check (true)"),
        ("integer DEFAULT 1_0./**/unique", "unique"),
        ("integer DEFAULT 1. references s.u", "references s.u"),
        ("integer DEFAULT s.references", "s.references"),
        ("s.check", "s.check"),
        // 괄호 종류가 맞지 않는 미룬 기본값 (psql 은 `(`·`)` 만 세어 뒤 문장을 이 문장에 붙인다)
        ("integer DEFAULT (1]", "(1]"),
    ] {
        held(&t(Some(c), ""), "t", injected, &table_bases);
        held(&f(Some(c)), "f", injected, &foreign_bases);
        if let Some(default) = c.strip_prefix("integer DEFAULT ") {
            let sql = format!("ALTER TABLE \"s\".\"t\" ALTER COLUMN \"c\" SET DEFAULT {default};");
            let deferred = t(Some("integer"), &format!("/* Foreign Keys */\n{sql}\n\n"));
            held(&deferred, "t", injected, &table_bases);
        }
    }
    for c in [
        "\"s\".\"unique\" DEFAULT s.\"check\"()",
        "s.cascade DEFAULT s.generated()",
        "s.exclude DEFAULT s.exclude()",
    ] {
        let added = format!(" ADD COLUMN \"c\" {c}");
        let created = format!("\n    \"c\" {c}\n)");
        for (text, base) in [
            (t(Some(c), ""), &table_bases[0]),
            (f(Some(c)), &foreign_bases[0]),
        ] {
            let s = generate_pg_ddl(&diff_pg_schemas(base, &dump(&text), &[]));
            assert!(
                executable(&s).iter().any(|sql| sql.ends_with(&added)),
                "{c}: {s:#?}"
            );
        }
        for text in [t(Some(c), ""), f(Some(c))] {
            let s = generate_pg_ddl(&diff_pg_schemas(&dump(u), &dump(&text), &[]));
            assert!(
                executable(&s).iter().any(|sql| sql.contains(&created)),
                "{c}: {s:#?}"
            );
        }
    }
}

/// 최종 리뷰 B-C1 (5차) 음성 대조: 정상 타입·기본값·생성식·이름 있는 NOT NULL 컬럼은 컬럼 더하기와 새 테이블 모두 실행 문장이다
#[test]
fn legitimate_column_fragments_stay_executable() {
    let t = |c: Option<&str>| {
        let c = c.map_or(String::new(), |c| format!(",\n    \"c\" {c}"));
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    \"b\" integer{c}\n);\n\n\n"
        ))
    };
    for c in [
        "character varying(20) DEFAULT 'none'::character varying",
        "timestamp(3) with time zone DEFAULT CURRENT_TIMESTAMP",
        "interval day to second(3)",
        "integer[] DEFAULT ARRAY[1, 2]",
        "boolean DEFAULT NOT false",
        "integer DEFAULT NULL::integer",
        "integer GENERATED ALWAYS AS ((a + b)) STORED",
        "integer CONSTRAINT \"t_c_not_null\" NOT NULL DEFAULT 0",
        // 6차: 비예약어 EXCLUDE·GENERATED (한정 이름, 생성식의 컬럼 이름)
        "s.exclude DEFAULT s.exclude()",
        "boolean GENERATED ALWAYS AS (generated) STORED",
        "integer GENERATED ALWAYS AS (CASE\n    WHEN exclude THEN 1\n    ELSE 0\nEND) STORED",
        // 7차: 인용한 예약어와 unreserved CASCADE·GENERATED
        "\"s\".\"unique\" DEFAULT s.\"check\"()",
        "s.cascade DEFAULT s.generated()",
    ] {
        let target = t(Some(c));
        let add = generate_pg_ddl(&diff_pg_schemas(&t(None), &target, &[]));
        let column = format!("ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" {c}");
        assert!(executable(&add).contains(&column.as_str()), "{c}: {add:#?}");
        let create = generate_pg_ddl(&diff_pg_schemas(&dump(""), &target, &[]));
        let line = format!("\n    \"c\" {c}\n)");
        assert!(
            (executable(&create).iter()).any(|sql| sql.ends_with(&line)),
            "{c}: {create:#?}"
        );
    }
}

/// 최종 리뷰 B-C1 (6차): 꾸민 원문의 하위 파티션 경계 앞에 끼운 컬럼·제약 목록(`("id" WITH OPTIONS REFERENCES …, CONSTRAINT …)`)은
/// 부모 테이블을 읽지 못한 것으로 둔다 — 있는 부모에 하위 파티션을 더할 때와 새 파티션 테이블일 때 모두 그 테이블 문장은 수동이고
/// 끼운 FK·CHECK 가 실행 문장에 없다
#[test]
fn crafted_partition_bounds_never_execute() {
    let u = "/* Table : u */\nCREATE TABLE \"s\".\"u\" (\n    \"id\" integer NOT NULL,\n    CONSTRAINT \"u_pkey\" PRIMARY KEY (id)\n);\n\n\n";
    let ev = |parts: &str| {
        format!(
            "/* Table : ev */\nCREATE TABLE \"s\".\"ev\" (\n    \"id\" integer NOT NULL,\n    \"ts\" date NOT NULL\n) PARTITION BY RANGE (ts);\nCREATE TABLE \"s\".\"ev_1\" PARTITION OF \"s\".\"ev\" FOR VALUES FROM ('2026-01-01') TO ('2026-02-01');{parts}\n\n\n{u}"
        )
    };
    let crafted = ev(
        "\nCREATE TABLE \"s\".\"ev_2\" PARTITION OF \"s\".\"ev\" (\"id\" WITH OPTIONS REFERENCES s.u ON DELETE CASCADE, CONSTRAINT \"x\" CHECK (false)) FOR VALUES FROM ('2026-02-01') TO ('2026-03-01');",
    );
    let parsed = parse_pg_dump(&format!("{HEAD}{crafted}{TRAILER}"));
    let codes: Vec<_> = (parsed.warnings.iter())
        .map(|w| (w.code, w.object.as_str()))
        .collect();
    assert_eq!(codes, [(ParseWarningCode::ParseError, "ev")]);
    // BASE: 부모와 첫 하위 파티션이 있다 · 부모가 없다(새 파티션 테이블)
    for base in [dump(&ev("")), dump(u)] {
        let s = generate_pg_ddl(&diff_pg_schemas(&base, &parsed.model, &[]));
        let injected = |sql: &&str| {
            let sql = sql.to_lowercase();
            sql.contains("references s.u") || sql.contains("check (false)")
        };
        assert!(!executable(&s).iter().any(injected), "{s:#?}");
        let ev_statements: Vec<_> = s.iter().filter(|st| st.object == "ev").collect();
        assert!(!ev_statements.is_empty(), "{s:#?}");
        assert!(ev_statements.iter().all(|st| st.body.comment), "{s:#?}");
    }
}

/// 최종 리뷰 B-C1 (6차) 음성 대조: range(여러 컬럼, MINVALUE·MAXVALUE)·list·hash·default 경계의 하위 파티션은 있는 부모에 더할
/// 때와 새 파티션 테이블일 때 모두 실행 문장이다
#[test]
fn legitimate_partition_bounds_stay_executable() {
    let parents = [("r", "RANGE (a, b)"), ("l", "LIST (a)"), ("h", "HASH (a)")];
    let children = [
        (
            "r",
            "r_1",
            "FOR VALUES FROM (MINVALUE, MINVALUE) TO (10, MAXVALUE)",
        ),
        ("r", "r_d", "DEFAULT"),
        ("l", "l_1", "FOR VALUES IN (1, 2)"),
        ("l", "l_d", "DEFAULT"),
        ("h", "h_0", "FOR VALUES WITH (modulus 2, remainder 0)"),
        ("h", "h_1", "FOR VALUES WITH (modulus 2, remainder 1)"),
    ];
    let blocks = |with_children: bool| -> String {
        (parents.iter())
            .map(|(p, key)| {
                let parts: String = (children.iter())
                    .filter(|(of, ..)| with_children && of == p)
                    .map(|(_, c, bound)| {
                        format!("\nCREATE TABLE \"s\".\"{c}\" PARTITION OF \"s\".\"{p}\" {bound};")
                    })
                    .collect();
                format!(
                    "/* Table : {p} */\nCREATE TABLE \"s\".\"{p}\" (\n    \"a\" integer NOT NULL,\n    \"b\" integer NOT NULL\n) PARTITION BY {key};{parts}\n\n\n"
                )
            })
            .collect()
    };
    let target = dump(&blocks(true));
    // BASE: 부모만 있다 · 아무것도 없다(새 파티션 테이블)
    for base in [dump(&blocks(false)), dump("")] {
        let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
        let run = executable(&s);
        for (p, c, bound) in children {
            let sql = format!("CREATE TABLE \"s\".\"{c}\" PARTITION OF \"s\".\"{p}\" {bound}");
            assert!(run.contains(&sql.as_str()), "{sql}: {s:#?}");
        }
    }
}

/// 실행 문장 가운데 생성기가 여기서 내지 않는 RESTART·OWNED BY 가 든 것 (대소문자 무시)
fn restarts_or_owners(stmts: &[Statement]) -> Vec<&str> {
    (executable(stmts).into_iter())
        .filter(|sql| {
            let upper = sql.to_ascii_uppercase();
            upper.contains("RESTART") || upper.contains("OWNED")
        })
        .collect()
}

/// 수동 문장의 사유 (첫 줄 `-- [수동 확인 필요] {사유}`)
fn reasons(stmts: &[Statement]) -> Vec<&str> {
    (stmts.iter())
        .filter(|st| st.body.comment)
        .filter_map(|st| st.body.sql.lines().next()?.strip_prefix(MANUAL_HEAD))
        .collect()
}

/// 최종 리뷰 B-C1 (4차): 꾸민 원문의 identity 옵션 글(탭·줄바꿈으로 나눈 RESTART, 정수 뒤에 붙인 글)은 경고 없이 읽힌다. 생성기는
/// 그 글을 td-export 꼴로 읽지 못하면 그 문장을 수동으로 둔다 — 옵션 바꾸기(SET)·identity 더하기·컬럼 더하기·새 테이블 어느 길도
/// 실행 문장에 RESTART 가 없다
#[test]
fn crafted_identity_options_never_execute() {
    const IDENTITY_REASON: &str =
        "identity 시퀀스 이름·옵션 글을 읽지 못해 자동으로 만들지 않습니다";
    let legit = "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1";
    let table = |columns: &[&str]| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    {}\n);\n\n\n",
            columns.join(",\n    ")
        ))
    };
    let id = |options: &str| {
        format!(
            "\"id\" integer NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" {options})"
        )
    };
    let b = "\"b\" integer";
    for forged in [
        legit.replace("INCREMENT BY 1", "INCREMENT BY 2\tRESTART\tWITH\t1"),
        legit.replace("INCREMENT BY 1", "INCREMENT BY 2\nRESTART\n1"),
        legit.replace("CACHE 1", "CACHE 2\tRESTART"),
        legit.replace("INCREMENT BY 1", "INCREMENT BY 2,DROP\"a\""),
    ] {
        let target = table(&[&id(&forged), b]);
        // BASE: 옵션만 다르다(SET) · identity 가 없다(ADD GENERATED) · 컬럼이 없다(ADD COLUMN) · 테이블이 없다(CREATE TABLE)
        for base in [
            table(&[&id(legit), b]),
            table(&["\"id\" integer NOT NULL", b]),
            table(&[b]),
            dump(""),
        ] {
            let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
            let run = executable(&s);
            let injected = ["RESTART", "DROP\"a\""];
            assert!(
                !run.iter()
                    .any(|sql| injected.iter().any(|i| sql.contains(i))),
                "{forged:?}: {s:#?}"
            );
            assert!(reasons(&s).contains(&IDENTITY_REASON), "{forged:?}: {s:#?}");
        }
    }
}

/// 최종 리뷰 B-C1 (4차): 꾸민 원문의 시퀀스 `AS` 타입 글(RESTART, OWNED BY)은 이름을 아는 읽기 실패다 — 업로드는 받고 그 시퀀스의
/// 문장은 모두 수동이다. 실행 문장에 RESTART·OWNED BY 가 없고, TARGET 이 컬럼 b 를 지우는 문장은 그대로 실행 문장이다
/// (b 가 q2 를 가진다는 것은 꾸민 글뿐이라 PG 가 q2 를 함께 지우지 않는다)
#[test]
fn crafted_sequence_types_never_execute() {
    let numbers = "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1";
    let text = |types: [&str; 3], columns: &str| {
        let sequences: Vec<String> = (["q", "q2", "q3"].into_iter().zip(types))
            .map(|(name, t)| format!("CREATE SEQUENCE \"s\".\"{name}\" AS {t} {numbers};"))
            .collect();
        format!(
            "{HEAD}/* Extensions, Types, Sequences & Functions */\n{}\n\n/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    {columns}\n);\n\n\n{TRAILER}",
            sequences.join("\n")
        )
    };
    let base = parse_pg_dump(&text(["integer"; 3], "\"a\" integer,\n    \"b\" integer"));
    assert!(base.warnings.is_empty(), "{:#?}", base.warnings);
    let forged = [
        "integer RESTART WITH 1",
        "integer CYCLE OWNED BY \"s\".\"t\".\"b\"",
        "integer\nRESTART\nWITH\n1",
    ];
    let target = parse_pg_dump(&text(forged, "\"a\" integer"));
    let unread: Vec<(ParseWarningCode, &str)> = (target.warnings.iter())
        .map(|w| (w.code, w.object.as_str()))
        .collect();
    let parse_error = ParseWarningCode::ParseError;
    assert_eq!(
        unread,
        [(parse_error, "q"), (parse_error, "q2"), (parse_error, "q3")]
    );
    let s = generate_pg_ddl(&diff_pg_schemas(&base.model, &target.model, &[]));
    assert!(restarts_or_owners(&s).is_empty(), "{s:#?}");
    assert!(!is_manual(find(&s, "DROP COLUMN \"b\"")), "{s:#?}");
    for q in ["q", "q2", "q3"] {
        let st = find(&s, &format!("SEQUENCE \"s\".\"{q}\""));
        assert!(is_manual(st), "{st:#?}");
    }
}

/// 최종 리뷰 B-C1 (4차) 음성 대조: td-export 꼴의 identity·시퀀스 옵션 변경(음수 값, CYCLE, 타입)은 그대로 실행 문장이다
#[test]
fn legitimate_identity_and_sequence_options_stay_executable() {
    let schema = |data_type: &str, increment: &str, options: &str| {
        dump(&format!(
            "/* Extensions, Types, Sequences & Functions */\nCREATE SEQUENCE \"s\".\"q\" AS {data_type} START WITH 1 INCREMENT BY {increment} MINVALUE 1 MAXVALUE 2147483647 CACHE 1;\n\n/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" integer NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" {options})\n);\n\n\n"
        ))
    };
    let base = schema(
        "integer",
        "1",
        "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1",
    );
    let target = schema(
        "bigint",
        "-1",
        "START WITH 1 INCREMENT BY 5 MINVALUE -10 MAXVALUE 2147483647 CACHE 1 CYCLE",
    );
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
    assert_eq!(
        executable(&s),
        [
            "ALTER SEQUENCE \"s\".\"q\" AS bigint INCREMENT BY -1",
            "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"id\" SET INCREMENT BY 5 SET MINVALUE -10 SET CYCLE",
        ],
        "{s:#?}"
    );
}
