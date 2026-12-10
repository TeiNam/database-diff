//! td-export 0.1.59 실제 출력(testdata/pg)과 그 모양대로 만든 글로 파서·완전성 판정을 시험한다.
//! 경고가 없으면 모든 객체의 출력기 결과가 원문과 바이트 단위로 같다는 뜻이다
use serde_json::{Value, json};

use super::*;
use crate::model::{EvidenceLevel, SchemaEvidence, UNIDENTIFIED_NAME};
use crate::parse_dump::{ParseWarningCode, ParseWarningKind};
use crate::pg::evidence::{PG_NO_TRAILER, pg_target_evidence};

mod completeness;

const TRAILER: &str = "/* PostgreSQL database dump complete */";

fn fixture(server: &str, version: &str, schema: &str) -> String {
    let path = format!(
        "{}/../../testdata/pg/td-export-0.1.59/pg{server}/{version}/{schema}(127.0.0.1_554{server}@shop).sql",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn sales() -> String {
    fixture("18", "v2", "sales")
}

/// 스키마 `s` 의 td-export 헤더 + 본문
fn dump(body: &str) -> String {
    format!(
        "/* Database : s */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\n\
         SET search_path = '';\nSET check_function_bodies = false;\nCREATE SCHEMA IF NOT EXISTS \"s\";\n\n{body}"
    )
}

/// `/* Table : x */` 블록 (끝 빈 줄 두 개)
fn block(name: &str, statements: &[&str]) -> String {
    format!("/* Table : {name} */\n{}\n\n\n", statements.join("\n"))
}

fn evidence(parsed: &PgParsedDump) -> SchemaEvidence {
    parsed.model.evidence.clone().unwrap()
}

fn codes(parsed: &PgParsedDump) -> Vec<(ParseWarningCode, ParseWarningKind, String, f64)> {
    let w = parsed.warnings.iter();
    w.map(|w| (w.code, w.kind, w.object.clone(), w.line))
        .collect()
}

fn names<T>(list: &[T], name: impl Fn(&T) -> &str) -> Vec<&str> {
    list.iter().map(name).collect()
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

#[test]
fn parses_all_fixtures_cleanly() {
    for server in ["13", "17", "18"] {
        for version in ["v1", "v2"] {
            for schema in ["public", "sales"] {
                let parsed = parse_pg_dump(&fixture(server, version, schema));
                let at = format!("pg{server} {version} {schema}");
                assert!(parsed.warnings.is_empty(), "{at}: {:#?}", parsed.warnings);
                assert_eq!(parsed.model.name, schema, "{at}");
                let e = evidence(&parsed);
                assert_eq!(e.level, EvidenceLevel::Unknown, "{at}");
                assert_eq!(e.reason.as_deref(), Some(PG_NO_TRAILER), "{at}");
                assert_eq!(pg_target_evidence(&parsed.model), e, "{at}");
            }
        }
    }
}

#[test]
fn pg18_v2_sales_object_counts() {
    let m = parse_pg_dump(&sales()).model;
    assert_eq!(m.dialect, PgDialect::Postgresql);
    assert_eq!(
        names(&m.tables, |t| &t.name),
        [
            "order_events",
            "order_items",
            "orders",
            "payments",
            "shipments"
        ]
    );
    let views: Vec<_> = m.views.iter().map(|v| (v.name.as_str(), v.kind)).collect();
    assert_eq!(
        views,
        [
            ("mv_daily_sales", PgViewKind::MaterializedView),
            ("v_order_summary", PgViewKind::View)
        ]
    );
    let routines: Vec<_> = m
        .routines
        .iter()
        .map(|r| (r.name.as_str(), r.kind))
        .collect();
    assert_eq!(
        routines,
        [
            ("fn_order_total(bigint)", PgRoutineKind::Function),
            ("sp_cancel_order(bigint, text)", PgRoutineKind::Procedure)
        ]
    );
    assert_eq!(m.routines[0].returns.as_deref(), Some("numeric"));
    assert_eq!(m.routines[1].returns, None);
    assert!(!m.routines[0].after_tables);
    assert_eq!(
        names(&m.sequences, |s| &s.name),
        ["order_no_seq", "orders_order_id_seq"]
    );
    let status = &m.types[0];
    assert_eq!(
        (status.name.as_str(), status.type_kind),
        ("order_status", PgTypeVariant::Enum)
    );
    assert_eq!(
        status.labels.as_deref(),
        Some(&["pending", "paid", "shipped", "cancelled", "refunded"].map(String::from)[..])
    );
    assert_eq!(
        (m.types[1].name.as_str(), m.types[1].type_kind),
        ("money_amount", PgTypeVariant::Domain)
    );
    assert_eq!(m.types.len(), 2);

    let table = |name: &str| m.tables.iter().find(|t| t.name == name).unwrap();
    let events = table("order_events");
    assert_eq!(events.relkind, PgRelkind::Partitioned);
    assert_eq!(events.partition_by.as_deref(), Some("RANGE (occurred_at)"));
    assert_eq!(events.partitions.len(), 3);
    assert_eq!(events.partitions[0].of, "order_events");
    let constraint = |t: &PgTable, name: &str| {
        let c = t.constraints.iter().find(|c| c.name == name).unwrap();
        (c.kind, c.deferred)
    };
    assert_eq!(
        constraint(table("orders"), "uq_orders_order_no"),
        (PgConstraintKind::Unique, false)
    );
    let payments = table("payments");
    for fk in [
        "payments_order_id_fkey",
        "payments_refund_of_payment_id_fkey",
    ] {
        assert_eq!(
            constraint(payments, fk),
            (PgConstraintKind::Foreign, true),
            "{fk}"
        );
    }
    let sequence = |name: &str| m.sequences.iter().find(|s| s.name == name).unwrap();
    assert_eq!(sequence("order_no_seq").owned_by, None);
    assert_eq!(
        sequence("orders_order_id_seq").owned_by,
        Some(PgOwnedBy {
            table: "orders".into(),
            column: "order_id".into()
        })
    );
    let mv = &m.views[0];
    assert_eq!(names(&mv.indexes, |i| &i.name), ["ux_mv_daily_sales_date"]);
    assert_eq!(mv.comment.as_deref(), Some("일별 매출 집계"));
}

#[test]
fn function_overloads_get_distinct_names() {
    let routine = |head: &str, returns: &str| {
        format!(
            "CREATE OR REPLACE FUNCTION {head}\n RETURNS {returns}\n LANGUAGE sql\nAS $function$ SELECT NULL $function$;"
        )
    };
    let body = [
        "/* Extensions, Types, Sequences & Functions */".to_owned(),
        routine("s.f(a integer)", "integer"),
        routine("s.f(a text)", "text"),
        routine("s.g(a integer, OUT b text)", "text"),
        routine(
            "s.h(double precision, character varying, VARIADIC xs integer[], INOUT \"Y\" timestamp with time zone DEFAULT now())",
            "TABLE(a integer)",
        ),
        "CREATE OR REPLACE PROCEDURE s.p(IN a bigint, OUT b text)\n LANGUAGE sql\nAS $procedure$ SELECT NULL $procedure$;".to_owned(),
    ];
    let parsed = parse_pg_dump(&dump(&format!("{}\n\n", body.join("\n"))));
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    let m = parsed.model;
    assert_eq!(
        names(&m.routines, |r| &r.name),
        [
            "f(integer)",
            "f(text)",
            "g(integer)",
            "h(double precision, character varying, integer[], timestamp with time zone)",
            "p(bigint)"
        ]
    );
    assert_eq!(names(&m.routines, |r| &r.fname), ["f", "f", "g", "h", "p"]);
    assert_eq!(m.routines[2].args, "a integer, OUT b text");
    assert_eq!(m.routines[3].returns.as_deref(), Some("TABLE(a integer)"));
    assert_eq!(m.routines[4].kind, PgRoutineKind::Procedure);
}

#[test]
fn mixed_case_names_are_kept() {
    let create =
        |name: &str| format!("CREATE TABLE \"s\".\"{name}\" (\n    \"id\" integer NOT NULL\n);");
    let body = block("Orders", &[&create("Orders")]) + &block("orders", &[&create("orders")]);
    let parsed = parse_pg_dump(&dump(&body));
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    assert_eq!(
        names(&parsed.model.tables, |t| &t.name),
        ["Orders", "orders"]
    );
}

/// 확장 타입의 typmod(PostGIS `geometry(Point,4326)`)는 괄호 안에 대문자 단어가 있어도 타입 글이다.
/// 괄호 밖의 대문자 단어는 td-export 가 쓰지 않는 절이라 읽지 못한다
#[test]
fn extension_typmods_stay_in_the_column_type() {
    let create = |column: &str| format!("CREATE TABLE \"s\".\"t\" (\n    {column}\n);");
    let geometry = "\"geom\" public.geometry(Point,4326) NOT NULL";
    let parsed = parse_pg_dump(&dump(&block("t", &[&create(geometry)])));
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    let c = &parsed.model.tables[0].columns[0];
    assert_eq!(
        (c.r#type.as_str(), c.not_null),
        ("public.geometry(Point,4326)", true)
    );
    let unknown_clause = parse_pg_dump(&dump(&block("t", &[&create("\"a\" integer UNIQUE")])));
    assert_eq!(
        codes(&unknown_clause),
        [(
            ParseWarningCode::ParseError,
            ParseWarningKind::Table,
            "t".into(),
            9.0
        )]
    );
}

#[test]
fn pg18_not_null_name_and_deferred_default() {
    let body = block(
        "t",
        &["CREATE TABLE \"s\".\"t\" (\n    \"c\" integer CONSTRAINT \"x_c_nn\" NOT NULL\n);"],
    ) + "/* Foreign Keys */\nALTER TABLE \"s\".\"t\" ALTER COLUMN \"c\" SET DEFAULT nextval('o.q'::regclass);\n\n";
    let parsed = parse_pg_dump(&dump(&body));
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    let c = &parsed.model.tables[0].columns[0];
    assert_eq!(c.not_null_name.as_deref(), Some("x_c_nn"));
    assert!(c.not_null);
    assert_eq!(c.default.as_deref(), Some("nextval('o.q'::regclass)"));
    assert!(c.default_deferred);
}

/// T3 출력기 시험의 기대 글(형식 명세 §2.3–§2.6)을 덤프로 엮어 읽는다: 경고 없이 읽히고 필드가 제자리에 들어간다
#[test]
fn parses_every_statement_variant() {
    let body = [
        "/* Extensions, Types, Sequences & Functions */",
        "CREATE SCHEMA IF NOT EXISTS \"ext\";",
        "CREATE EXTENSION IF NOT EXISTS \"postgis\" WITH SCHEMA \"ext\" CASCADE;",
        "CREATE EXTENSION IF NOT EXISTS \"citext\" WITH SCHEMA \"public\" CASCADE;",
        "CREATE SEQUENCE \"s\".\"c\" AS integer START WITH 1000 INCREMENT BY 10 MINVALUE 1 MAXVALUE 2147483647 CACHE 1 CYCLE;",
        "CREATE DOMAIN \"s\".\"n\" AS integer CONSTRAINT \"pos\" CHECK ((VALUE > 0));",
        "ALTER DOMAIN \"s\".\"n\" ADD CONSTRAINT \"small\" CHECK ((VALUE < 100)) NOT VALID;",
        "CREATE TYPE \"s\".\"price_range\" AS RANGE (SUBTYPE = numeric, MULTIRANGE_TYPE_NAME = \"s\".\"price_multirange\");",
        "CREATE TYPE \"s\".\"addr\" AS (\"street\" text, \"zip\" character varying(10));",
        "CREATE TYPE \"s\".\"empty\" AS ENUM ();",
        "",
        "/* Table : ft */",
        "CREATE FOREIGN TABLE \"s\".\"ft\" (",
        "    \"id\" integer NOT NULL",
        ") SERVER \"rsrv\" OPTIONS (\"schema_name\" 'public', \"table_name\" 'it''s');",
        "ALTER FOREIGN TABLE \"s\".\"ft\" ALTER COLUMN \"id\" OPTIONS (\"column_name\" 'remote id');",
        "COMMENT ON FOREIGN TABLE \"s\".\"ft\" IS 'it''s';",
        "COMMENT ON COLUMN \"s\".\"ft\".\"id\" IS '원격 ID",
        "둘째 줄';",
        "",
        "",
        "/* Table : logs */",
        "CREATE TABLE \"s\".\"logs\" (",
        "    \"id\" integer NOT NULL,",
        "    \"region\" text NOT NULL",
        ") PARTITION BY LIST (region);",
        "CREATE TABLE \"s\".\"logs_eu\" PARTITION OF \"s\".\"logs\" FOR VALUES IN ('eu') PARTITION BY RANGE (id);",
        "ALTER TABLE \"s\".\"logs_eu\" ADD CONSTRAINT \"logs_eu_id_check\" CHECK ((id > 0));",
        "COMMENT ON TABLE \"s\".\"logs_eu\" IS '유럽';",
        "CREATE FOREIGN TABLE \"s\".\"logs_us\" PARTITION OF \"s\".\"logs\" FOR VALUES IN ('us') SERVER \"rs\" OPTIONS (\"table_name\" 'logs_us');",
        "ALTER FOREIGN TABLE \"s\".\"logs_us\" ALTER COLUMN \"id\" OPTIONS (\"column_name\" 'remote id');",
        "COMMENT ON FOREIGN TABLE \"s\".\"logs_us\" IS '미국';",
        "CREATE TABLE \"s\".\"logs_eu_1\" PARTITION OF \"s\".\"logs_eu\" FOR VALUES FROM (1) TO (100);",
        "CREATE INDEX logs_eu_1_id_idx ON s.logs_eu_1 USING btree (id);",
        "CREATE INDEX logs_id_idx ON s.logs USING btree (id);",
        "",
        "",
        "/* Table : t */",
        "CREATE TABLE \"s\".\"t\" (",
        "    \"a\" integer NOT NULL,",
        "    \"b\" integer CONSTRAINT \"b_must\" NOT NULL,",
        "    \"c\" integer NOT NULL NO INHERIT,",
        "    \"d\" integer CONSTRAINT \"d \"\"nn\"\"\" NOT NULL NO INHERIT,",
        "    \"e\" integer,",
        "    \"k\" bigint NOT NULL GENERATED BY DEFAULT AS IDENTITY,",
        "    \"i\" bigint NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_i_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1),",
        "    \"v\" integer GENERATED ALWAYS AS ((a * 2)) VIRTUAL,",
        "    \"g\" numeric(14,2) GENERATED ALWAYS AS (((a)::numeric * 2.5)) STORED,",
        "    \"o\" bigint NOT NULL,",
        "    \"note\" text COLLATE pg_catalog.\"C\" NOT NULL DEFAULT 'x'::text,",
        "    \"at\" timestamp(3) with time zone DEFAULT now(),",
        "    \"serial\" integer NOT NULL DEFAULT nextval('s.c'::regclass),",
        "    CONSTRAINT \"t_pkey\" PRIMARY KEY (a),",
        "    CONSTRAINT \"room_no_overlap\" EXCLUDE USING gist (during WITH &&)",
        ");",
        "ALTER SEQUENCE \"s\".\"c\" OWNED BY \"s\".\"t\".\"serial\";",
        "COMMENT ON COLUMN \"s\".\"t\".\"a\" IS 'A';",
        "",
        "",
        "/* Functions using table row types */",
        "CREATE OR REPLACE FUNCTION s.all_t()",
        " RETURNS SETOF s.t",
        " LANGUAGE sql",
        "BEGIN ATOMIC",
        " SELECT t.a FROM s.t;",
        "END;",
        "",
        "/* Table : chk */",
        "CREATE VIEW \"s\".\"chk\" WITH (security_barrier=true) AS",
        " SELECT id FROM s.base WHERE (n > 0)",
        "WITH CASCADED CHECK OPTION;",
        "COMMENT ON VIEW \"s\".\"chk\" IS '검사';",
        "COMMENT ON COLUMN \"s\".\"chk\".\"id\" IS 'it''s id';",
        "",
        "",
        "/* Table : mv */",
        "CREATE MATERIALIZED VIEW \"s\".\"mv\" WITH (fillfactor=50) AS",
        " SELECT t.a",
        "   FROM s.t",
        "WITH NO DATA;",
        "CREATE UNIQUE INDEX mv_a ON s.mv USING btree (a);",
        "",
        "",
        "/* Foreign Keys */",
        "ALTER TABLE \"s\".\"logs_eu_1\" ADD CONSTRAINT \"logs_eu_1_id_fkey\" FOREIGN KEY (id) REFERENCES s.ref(id);",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"o\" SET DEFAULT nextval('s.other_id_seq'::regclass);",
        "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"ck_nv\" CHECK ((a > 0)) NOT VALID;",
        "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"e_nn\" NOT NULL e NOT VALID;",
        "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"fk_ne\" FOREIGN KEY (a) REFERENCES s.base(id) ON DELETE CASCADE NOT ENFORCED;",
        "",
        TRAILER,
        "",
    ];
    let parsed = parse_pg_dump(&dump(&body.join("\n")));
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    let m = parsed.model;
    assert_eq!(evidence_level(&m), EvidenceLevel::Complete);

    assert_eq!(
        to_json(&m.extensions),
        json!([
            { "kind": "extension", "name": "postgis", "schema": "ext", "fidelity": "full" },
            { "kind": "extension", "name": "citext", "schema": "public", "fidelity": "full" }
        ])
    );
    let seq = &m.sequences[0];
    assert_eq!(
        (
            seq.data_type.as_deref(),
            seq.start.as_str(),
            seq.increment.as_str(),
            seq.cycle
        ),
        (Some("integer"), "1000", "10", true)
    );
    assert_eq!(
        seq.owned_by,
        Some(PgOwnedBy {
            table: "t".into(),
            column: "serial".into()
        })
    );
    let kinds: Vec<_> = m
        .types
        .iter()
        .map(|t| (t.name.as_str(), t.type_kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("n", PgTypeVariant::Domain),
            ("price_range", PgTypeVariant::Range),
            ("addr", PgTypeVariant::Composite),
            ("empty", PgTypeVariant::Enum)
        ]
    );
    assert_eq!(
        m.types[0].extra,
        ["ALTER DOMAIN \"s\".\"n\" ADD CONSTRAINT \"small\" CHECK ((VALUE < 100)) NOT VALID"]
    );
    assert_eq!(m.types[3].labels, Some(vec![]));
    let all_t = &m.routines[0];
    assert_eq!((all_t.name.as_str(), all_t.after_tables), ("all_t()", true));
    assert!(all_t.def.ends_with("\nEND"));

    let ft = to_json(&m.tables[0]);
    assert_eq!(ft["relkind"], "foreign");
    assert_eq!(ft["server"], "rsrv");
    assert_eq!(
        ft["options"],
        "\"schema_name\" 'public', \"table_name\" 'it''s'"
    );
    assert_eq!(ft["comment"], "it's");
    assert_eq!(
        ft["columns"][0],
        json!({ "name": "id", "type": "integer", "notNull": true,
                "comment": "원격 ID\n둘째 줄", "fdwOptions": "\"column_name\" 'remote id'" })
    );

    let logs = to_json(&m.tables[1]);
    assert_eq!(logs["relkind"], "partitioned");
    assert_eq!(logs["partitionBy"], "LIST (region)");
    assert_eq!(
        logs["partitions"],
        json!([
            { "name": "logs_eu", "of": "logs", "bound": "FOR VALUES IN ('eu')",
              "partitionBy": "RANGE (id)", "columnOptions": [],
              "constraints": [{ "name": "logs_eu_id_check", "kind": "check",
                                "def": "CHECK ((id > 0))" }],
              "comment": "유럽" },
            { "name": "logs_us", "of": "logs", "bound": "FOR VALUES IN ('us')",
              "server": "rs", "options": "\"table_name\" 'logs_us'",
              "columnOptions": [{ "column": "id", "options": "\"column_name\" 'remote id'" }],
              "constraints": [], "comment": "미국" },
            { "name": "logs_eu_1", "of": "logs_eu", "bound": "FOR VALUES FROM (1) TO (100)",
              "columnOptions": [],
              "constraints": [{ "name": "logs_eu_1_id_fkey", "kind": "foreign",
                                "def": "FOREIGN KEY (id) REFERENCES s.ref(id)", "deferred": true }] }
        ])
    );
    assert_eq!(
        logs["indexes"],
        json!([
            { "name": "logs_eu_1_id_idx", "table": "logs_eu_1",
              "def": "CREATE INDEX logs_eu_1_id_idx ON s.logs_eu_1 USING btree (id)" },
            { "name": "logs_id_idx", "table": "logs",
              "def": "CREATE INDEX logs_id_idx ON s.logs USING btree (id)" }
        ])
    );

    let t = to_json(&m.tables[2]);
    assert_eq!(
        t["columns"],
        json!([
            { "name": "a", "type": "integer", "notNull": true, "comment": "A" },
            { "name": "b", "type": "integer", "notNull": true, "notNullName": "b_must" },
            { "name": "c", "type": "integer", "notNull": true, "notNullNoInherit": true },
            { "name": "d", "type": "integer", "notNull": true, "notNullName": "d \"nn\"",
              "notNullNoInherit": true },
            { "name": "e", "type": "integer", "notNull": false },
            { "name": "k", "type": "bigint", "notNull": true, "identity": { "always": false } },
            { "name": "i", "type": "bigint", "notNull": true, "identity": {
                "always": true, "sequenceName": "\"s\".\"t_i_seq\"",
                "options": "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1" } },
            { "name": "v", "type": "integer", "notNull": false,
              "generated": { "expr": "(a * 2)", "stored": false } },
            { "name": "g", "type": "numeric(14,2)", "notNull": false,
              "generated": { "expr": "((a)::numeric * 2.5)", "stored": true } },
            { "name": "o", "type": "bigint", "notNull": true,
              "default": "nextval('s.other_id_seq'::regclass)", "defaultDeferred": true },
            { "name": "note", "type": "text", "collation": "pg_catalog.\"C\"", "notNull": true,
              "default": "'x'::text" },
            { "name": "at", "type": "timestamp(3) with time zone", "notNull": false,
              "default": "now()" },
            { "name": "serial", "type": "integer", "notNull": true,
              "default": "nextval('s.c'::regclass)" }
        ])
    );
    assert_eq!(
        t["constraints"],
        json!([
            { "name": "t_pkey", "kind": "primary", "def": "PRIMARY KEY (a)" },
            { "name": "room_no_overlap", "kind": "exclude",
              "def": "EXCLUDE USING gist (during WITH &&)" },
            { "name": "ck_nv", "kind": "check", "def": "CHECK ((a > 0)) NOT VALID", "deferred": true },
            { "name": "e_nn", "kind": "notnull", "def": "NOT NULL e NOT VALID", "deferred": true },
            { "name": "fk_ne", "kind": "foreign", "deferred": true,
              "def": "FOREIGN KEY (a) REFERENCES s.base(id) ON DELETE CASCADE NOT ENFORCED" }
        ])
    );

    let chk = to_json(&m.views[0]);
    assert_eq!(
        (&chk["options"], &chk["checkOption"], &chk["comment"]),
        (
            &json!("security_barrier=true"),
            &json!("CASCADED"),
            &json!("검사")
        )
    );
    assert_eq!(chk["body"], " SELECT id FROM s.base WHERE (n > 0)");
    assert_eq!(
        chk["columnComments"],
        json!([{ "column": "id", "comment": "it's id" }])
    );
    let mv = &m.views[1];
    assert_eq!(mv.options.as_deref(), Some("fillfactor=50"));
    assert_eq!(mv.body, " SELECT t.a\n   FROM s.t");
    assert_eq!(names(&mv.indexes, |i| &i.table), ["mv"]);
}

fn evidence_level(m: &PgSchemaModel) -> EvidenceLevel {
    m.evidence.as_ref().unwrap().level
}

#[test]
fn extension_schema_line_is_accepted_only_before_its_extension() {
    let preamble = |lines: &[&str]| {
        dump(&format!(
            "/* Extensions, Types, Sequences & Functions */\n{}\n\n",
            lines.join("\n")
        ))
    };
    let ext = "CREATE EXTENSION IF NOT EXISTS \"x\" WITH SCHEMA \"ext\" CASCADE;";
    let ok = parse_pg_dump(&preamble(&["CREATE SCHEMA IF NOT EXISTS \"ext\";", ext]));
    assert!(ok.warnings.is_empty(), "{:#?}", ok.warnings);
    assert_eq!(ok.model.extensions[0].schema, "ext");
    // 파일 스키마의 CREATE SCHEMA 는 어디서든 받는다
    let again = parse_pg_dump(&preamble(&["CREATE SCHEMA IF NOT EXISTS \"s\";"]));
    assert!(again.warnings.is_empty(), "{:#?}", again.warnings);
    for lines in [
        // 확장이 뒤따르지 않는다
        &["CREATE SCHEMA IF NOT EXISTS \"ext\";"][..],
        // 뒤따르는 확장의 스키마가 다르다
        &["CREATE SCHEMA IF NOT EXISTS \"other\";", ext],
        // public·pg_* 에는 td-export 가 CREATE SCHEMA 를 쓰지 않는다
        &[
            "CREATE SCHEMA IF NOT EXISTS \"public\";",
            "CREATE EXTENSION IF NOT EXISTS \"x\" WITH SCHEMA \"public\" CASCADE;",
        ],
    ] {
        let parsed = parse_pg_dump(&preamble(lines));
        let line = 9.0; // 섹션 라벨 다음 줄
        assert_eq!(
            codes(&parsed),
            [(
                ParseWarningCode::NonSchema,
                ParseWarningKind::Schema,
                "s".into(),
                line
            )],
            "{lines:?}"
        );
    }
}

#[test]
fn duplicate_keys_keep_the_first() {
    let create = |column: &str| format!("CREATE TABLE \"s\".\"t\" (\n    \"{column}\" integer\n);");
    let broken = "CREATE TABLE (\n    \"x\" integer\n);";
    let body = block("t", &[&create("a")])
        + &block("t", &[&create("b")])
        + &block("x", &[broken])
        + &block("y", &[broken]);
    let parsed = parse_pg_dump(&dump(&body));
    let m = &parsed.model;
    assert_eq!(names(&m.tables, |t| &t.name), ["t", UNIDENTIFIED_NAME]);
    assert_eq!(m.tables[0].columns[0].name, "a");
    let warned: Vec<_> = codes(&parsed)
        .into_iter()
        .map(|(code, kind, object, line)| (code, kind, object, line as usize))
        .collect();
    let table = |object: &str, line| {
        (
            ParseWarningCode::ParseError,
            ParseWarningKind::Table,
            object.to_owned(),
            line,
        )
    };
    // 둘째 `t`, 첫 식별 불가 객체(파싱 실패), 둘째 식별 불가 객체(중복)의 CREATE 줄
    assert_eq!(
        warned,
        [
            table("t", 15),
            table(UNIDENTIFIED_NAME, 21),
            table(UNIDENTIFIED_NAME, 27)
        ]
    );
    // 원문 판정은 unknown 이지만 식별 불가 파싱 실패가 있어 TARGET 으로는 incomplete
    assert_eq!(evidence_level(m), EvidenceLevel::Unknown);
    assert_eq!(pg_target_evidence(m).level, EvidenceLevel::Incomplete);
}

#[test]
fn unreadable_objects_keep_raw_ddl() {
    let create = "CREATE TABLE \"s\".\"bad\" (\n    \"a\" integer WEIRD\n);";
    let comment = "COMMENT ON TABLE \"s\".\"bad\" IS 'x';";
    let body = block("bad", &[create, comment])
        + "/* Extensions, Types, Sequences & Functions */\nCREATE SEQUENCE \"s\".\"q\" AS bigint START WITH x;\n\n";
    let parsed = parse_pg_dump(&dump(&body));
    let m = &parsed.model;
    let bad = &m.tables[0];
    assert_eq!(bad.name, "bad");
    assert!(bad.parse_error.is_some() && bad.columns.is_empty());
    assert_eq!(
        bad.raw_ddl.as_deref(),
        Some(format!("{create}\n{comment}").as_str())
    );
    let q = &m.sequences[0];
    assert_eq!(
        (q.name.as_str(), q.raw_ddl.as_deref()),
        (
            "q",
            Some("CREATE SEQUENCE \"s\".\"q\" AS bigint START WITH x;")
        )
    );
    assert!(q.parse_error.is_some());
    assert_eq!(
        codes(&parsed),
        [
            (
                ParseWarningCode::ParseError,
                ParseWarningKind::Table,
                "bad".into(),
                9.0
            ),
            (
                ParseWarningCode::ParseError,
                ParseWarningKind::Sequence,
                "q".into(),
                16.0
            )
        ]
    );
    // 이름을 아는 파싱 실패는 증거를 바꾸지 않는다 (객체는 원문으로 남는다)
    assert_eq!(pg_target_evidence(m).level, EvidenceLevel::Unknown);
    // 출력기는 원문을 그대로 낸다
    assert_eq!(
        crate::pg::print::print_object(m, "table", "bad").as_deref(),
        bad.raw_ddl.as_deref()
    );
}

/// 최종 리뷰 B-C1 (4차): PG 시퀀스 타입은 smallint·integer·bigint 뿐이다. 그 밖의 `AS` 글(끼운 RESTART·OWNED BY 등)은 읽지 못한
/// 시퀀스(원문 그대로, ParseError)라 그 시퀀스의 DDL 이 모두 수동이 된다
#[test]
fn sequence_type_is_one_of_the_integer_types() {
    let sequence = |data_type: &str| {
        let sql = format!(
            "CREATE SEQUENCE \"s\".\"q\" AS {data_type} START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1;"
        );
        let body = format!("/* Extensions, Types, Sequences & Functions */\n{sql}\n\n");
        let parsed = parse_pg_dump(&dump(&body));
        (sql, parsed.model.sequences[0].clone(), codes(&parsed))
    };
    for data_type in [
        "integer RESTART WITH 1",
        "integer CYCLE OWNED BY \"s\".\"t\".\"b\"",
        "integer\tRESTART",
        "text",
    ] {
        let (sql, q, codes) = sequence(data_type);
        assert!(q.parse_error.is_some(), "{data_type:?}: {q:#?}");
        assert_eq!(q.raw_ddl.as_deref(), Some(sql.as_str()));
        let [(code, kind, name, _)] = codes.as_slice() else {
            panic!("{codes:?}")
        };
        assert_eq!(
            (*code, *kind, name.as_str()),
            (
                ParseWarningCode::ParseError,
                ParseWarningKind::Sequence,
                "q"
            )
        );
    }
    for data_type in ["smallint", "integer", "bigint"] {
        let (_, q, codes) = sequence(data_type);
        assert!(codes.is_empty(), "{codes:?}");
        assert_eq!(q.data_type.as_deref(), Some(data_type));
    }
}

/// 최종 리뷰 B-C1 (5차): 컬럼 줄의 타입·기본값·생성식 글과 Foreign Keys 섹션의 미룬 기본값 글은 괄호·인용 밖에서 제약·절 낱말,
/// `,`, 맞지 않는 괄호를 쓸 수 없다 — 꾸민 원문이 ADD COLUMN·CREATE TABLE 에 제약을 더한다. 그런 테이블은 읽지 못한
/// 테이블(ParseError)이라 그 DDL 이 모두 수동이다
#[test]
fn column_fragments_cannot_add_clauses() {
    let table = |line: &str, foreign_keys: &str| {
        let body = format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    {line}\n);\n\n\n{foreign_keys}"
        );
        parse_pg_dump(&dump(&body))
    };
    let foreign_keys = |sql: &str| format!("/* Foreign Keys */\n{sql}\n\n");
    let assert_unread = |parsed: &PgParsedDump, case: &str| {
        assert!(parsed.model.tables[0].parse_error.is_some(), "{case}");
        let t = (ParseWarningCode::ParseError, ParseWarningKind::Table, "t");
        let codes = codes(parsed);
        assert!(
            (codes.iter()).any(|(code, kind, name, _)| (*code, *kind, name.as_str()) == t),
            "{case}: {codes:?}"
        );
    };
    for line in [
        // 타입 글: td-export 의 절 낱말은 대문자라 소문자 절은 타입 글에 남는다
        "\"c\" integer references s.u on delete cascade",
        "\"c\" integer check (false)",
        "\"c\" integer default 1",
        "\"c\" integer not null",
        "\"c\" integer null",
        "\"c\" integer constraint k unique",
        "\"c\" integer primary key",
        "\"c\" integer unique",
        "\"c\" integer exclude",
        "\"c\" integer generated always as identity",
        "\"c\" text collate \"C\"",
        "\"c\" integer using null",
        "\"c\" integer on delete cascade",
        "\"c\" integer cascade",
        // 기본값 글: 컬럼 줄 끝까지다
        "\"c\" integer DEFAULT 1 REFERENCES s.u ON DELETE CASCADE",
        "\"c\" integer DEFAULT 1 references s.u",
        "\"c\" integer DEFAULT 1 CHECK (false)",
        "\"c\" integer DEFAULT 1 CONSTRAINT \"k\" UNIQUE",
        "\"c\" integer DEFAULT 1 PRIMARY KEY",
        "\"c\" integer DEFAULT 1 GENERATED ALWAYS AS IDENTITY",
        // 생성식 글: 괄호 안 글의 맨 위
        "\"c\" integer GENERATED ALWAYS AS (a REFERENCES s.u) STORED",
        "\"c\" integer GENERATED ALWAYS AS (a check (false)) STORED",
        "\"c\" integer GENERATED ALWAYS AS (a, b) STORED",
    ] {
        assert_unread(&table(line, ""), line);
    }
    for sql in [
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1 REFERENCES s.u ON DELETE CASCADE;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1 UNIQUE;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1, DROP COLUMN \"a\";",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT (1;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1);",
    ] {
        assert_unread(&table("\"b\" integer", &foreign_keys(sql)), sql);
    }
    // 원문 경로로는 컬럼 항목·생성식 괄호가 늘 짝이 맞고 항목 사이 `,` 에서 나뉘므로, 그 검사는 글로 직접 본다
    for text in [
        "integer, \"x\" integer",
        "integer)",
        "numeric(10",
        "a) STORED, \"x\" integer",
    ] {
        assert!(
            relation::adds_clause(text, &relation::TYPE_CLAUSES),
            "{text}"
        );
        assert!(
            relation::adds_clause(text, &relation::EXPR_CLAUSES),
            "{text}"
        );
    }
}

/// 최종 리뷰 B-C1 (5차) 음성 대조: format_type 의 정상 타입 글과 pg_get_expr 의 정상 기본값·생성식 글은 그대로 읽힌다
#[test]
fn legitimate_column_fragments_stay_readable() {
    let table = |line: &str, foreign_keys: &str| {
        let body = format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    {line}\n);\n\n\n{foreign_keys}"
        );
        parse_pg_dump(&dump(&body))
    };
    for (data_type, default) in [
        ("character varying(20)", None),
        ("numeric(10,2)", None),
        ("timestamp(3) with time zone", None),
        ("time without time zone", None),
        ("interval day to second(3)", None),
        ("interval year to month", None),
        ("integer[]", None),
        ("\"s\".\"my type\"", None),
        ("bit varying(5)", None),
        ("double precision", None),
        ("public.geometry(Point,4326)", None),
        // 한정 이름의 `.` 뒤 낱말은 이름이다 (인용하지 않는 비예약어)
        ("s.cascade", None),
        ("bigint", Some("nextval('s.q'::regclass)")),
        ("integer", Some("NULL::integer")),
        ("integer[]", Some("ARRAY[1, 2]")),
        ("jsonb", Some("'{}'::jsonb")),
        ("boolean", Some("NOT false")),
        ("timestamp with time zone", Some("CURRENT_TIMESTAMP")),
        ("text", Some("('a'::text || 'b'::text)")),
        ("text", Some("'a'::text COLLATE \"C\"")),
        ("text", Some("'references, check'::text")),
    ] {
        let line = match default {
            Some(d) => format!("\"c\" {data_type} DEFAULT {d}"),
            None => format!("\"c\" {data_type}"),
        };
        let parsed = table(&line, "");
        assert!(parsed.warnings.is_empty(), "{line}: {:?}", codes(&parsed));
        let c = &parsed.model.tables[0].columns[1];
        assert_eq!(
            (c.r#type.as_str(), c.default.as_deref()),
            (data_type, default)
        );
    }
    let parsed = table(
        "\"c\" integer GENERATED ALWAYS AS (((a + 1) * 2)) STORED",
        "",
    );
    assert!(parsed.warnings.is_empty(), "{:?}", codes(&parsed));
    let deferred = "/* Foreign Keys */\nALTER TABLE \"s\".\"t\" ALTER COLUMN \"c\" SET DEFAULT nextval('s.q'::regclass);\n\n";
    let parsed = table("\"c\" bigint", deferred);
    assert!(parsed.warnings.is_empty(), "{:?}", codes(&parsed));
    let c = &parsed.model.tables[0].columns[1];
    assert_eq!(c.default.as_deref(), Some("nextval('s.q'::regclass)"));
}

#[test]
fn unrepresentable_statements_surface_as_round_trip() {
    let statements = [
        "CREATE TABLE \"s\".\"p\" (\n    \"a\" integer\n) PARTITION BY LIST (a);",
        "CREATE TABLE \"s\".\"p1\" PARTITION OF \"s\".\"p\" FOR VALUES IN (1);",
        // 하위 파티션의 컬럼 코멘트는 모델에 자리가 없다
        "COMMENT ON COLUMN \"s\".\"p1\".\"a\" IS 'x';",
    ];
    let parsed = parse_pg_dump(&dump(&block("p", &statements)));
    assert_eq!(
        codes(&parsed),
        [(
            ParseWarningCode::RoundTrip,
            ParseWarningKind::Table,
            "p".into(),
            9.0
        )]
    );
    let p = &parsed.model.tables[0];
    assert_eq!(p.parse_error, None);
    assert_eq!(p.raw_ddl.as_deref(), Some(statements.join("\n").as_str()));
    assert_eq!(p.partitions.len(), 1);
    // 어느 객체의 문장인지 모르는 문장은 비스키마 문장이다
    let orphan = dump(
        "/* Foreign Keys */\nALTER TABLE \"s\".\"nowhere\" ADD CONSTRAINT \"f\" FOREIGN KEY (a) REFERENCES s.t(a);\n\n",
    );
    let parsed = parse_pg_dump(&orphan);
    assert_eq!(
        codes(&parsed),
        [(
            ParseWarningCode::NonSchema,
            ParseWarningKind::Schema,
            "s".into(),
            9.0
        )]
    );
}

/// 모델에 자리가 있는데 읽지 못한 딸린 문장은 RoundTrip 으로 숨기지 않는다. 숨기면 parseError 만 보는 하류가 그 정의를
/// 없는 것으로 보고 Complete 아래 DROP 을 낸다. 그 객체를 읽지 못한 것으로 두고 그 줄에 ParseError 를 낸다
#[test]
fn unreadable_attached_statements_fail_their_object() {
    let table = "CREATE TABLE \"s\".\"t\" (\n    \"a\" integer\n) PARTITION BY LIST (a);";
    let view = "CREATE VIEW \"s\".\"v\" AS\n SELECT 1;";
    let cases = [
        // FOREIGN 과 KEY 사이 빈칸 둘 — 제약 모양이 아니다
        (
            table,
            "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_a_fkey\" FOREIGN  KEY (a) REFERENCES s.u(a);",
        ),
        // 경계가 없는 하위 파티션
        (table, "CREATE TABLE \"s\".\"t1\" PARTITION OF \"s\".\"t\";"),
        // 없는 컬럼의 코멘트
        (table, "COMMENT ON COLUMN \"s\".\"t\".\"zz\" IS 'x';"),
        // 문자열이 아닌 코멘트
        (view, "COMMENT ON VIEW \"s\".\"v\" IS x;"),
    ];
    for (create, statement) in cases {
        let (kind, list, name) = match create == view {
            true => (ParseWarningKind::View, "views", "v"),
            false => (ParseWarningKind::Table, "tables", "t"),
        };
        let body =
            block(name, &[create]) + &format!("/* Foreign Keys */\n{statement}\n\n{TRAILER}\n");
        let text = dump(&body);
        let parsed = parse_pg_dump(&text);
        let line = text[..text.find(statement).unwrap()].lines().count() + 1;
        let warned = (ParseWarningCode::ParseError, kind, name.into(), line as f64);
        assert_eq!(codes(&parsed), [warned], "{statement}");
        let object = &to_json(&parsed.model)[list][0];
        assert!(object["parseError"].is_string(), "{statement}");
        assert_eq!(
            object["rawDdl"],
            format!("{create}\n{statement}"),
            "{statement}"
        );
    }
    // 잘린 ALTER DOMAIN(끝 `;` 없음)도 그 도메인을 읽지 못한 것으로 둔다
    let domain = "CREATE DOMAIN \"s\".\"n\" AS integer;";
    let cut = "ALTER DOMAIN \"s\".\"n\" ADD CONSTRAINT \"x\" CHECK ((VALUE > 0))";
    let preamble = format!("/* Extensions, Types, Sequences & Functions */\n{domain}\n{cut}");
    let parsed = parse_pg_dump(&dump(&preamble));
    assert_eq!(
        codes(&parsed),
        [
            (
                ParseWarningCode::ParseError,
                ParseWarningKind::Type,
                "n".into(),
                10.0
            ),
            (
                ParseWarningCode::Incomplete,
                ParseWarningKind::Schema,
                "s".into(),
                10.0
            )
        ]
    );
    let n = &parsed.model.types[0];
    assert!(n.parse_error.is_some());
    assert_eq!(
        n.raw_ddl.as_deref(),
        Some(format!("{domain}\n{cut}").as_str())
    );
}
