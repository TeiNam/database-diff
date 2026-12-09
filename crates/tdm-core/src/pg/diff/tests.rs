//! PG 스키마 비교 시험. fixture 는 td-export 0.1.59 실제 출력(testdata/pg, v1→v2 변경은 scripts/v2-migration.sql)이고,
//! 작은 경우는 그 모양대로 쓴 덤프 글이다
use serde_json::{Value, json};

use super::*;
use crate::pg::evidence::pg_target_evidence;
use crate::pg::parse::parse_pg_dump;
use crate::rename_check::MAPPING_CONFLICT;

/// `(서버, 판, 스키마, 덤프 글)` — `testdata/pg/td-export-0.1.59/pg{서버}/{판}/{스키마}(127.0.0.1_554{서버}@shop).sql`
macro_rules! fixture {
    ($server:literal, $version:literal, $schema:literal) => {
        (
            $server,
            $version,
            $schema,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../testdata/pg/td-export-0.1.59/pg",
                $server,
                "/",
                $version,
                "/",
                $schema,
                "(127.0.0.1_554",
                $server,
                "@shop).sql"
            )),
        )
    };
}

const FIXTURES: [(&str, &str, &str, &str); 12] = [
    fixture!("13", "v1", "public"),
    fixture!("13", "v1", "sales"),
    fixture!("13", "v2", "public"),
    fixture!("13", "v2", "sales"),
    fixture!("17", "v1", "public"),
    fixture!("17", "v1", "sales"),
    fixture!("17", "v2", "public"),
    fixture!("17", "v2", "sales"),
    fixture!("18", "v1", "public"),
    fixture!("18", "v1", "sales"),
    fixture!("18", "v2", "public"),
    fixture!("18", "v2", "sales"),
];

const SERVERS: [&str; 3] = ["13", "17", "18"];

fn model(text: &str) -> PgSchemaModel {
    let parsed = parse_pg_dump(text);
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    parsed.model
}

fn fixture_model(server: &str, version: &str, schema: &str) -> PgSchemaModel {
    let (.., text) = FIXTURES
        .iter()
        .find(|(s, v, n, _)| (*s, *v, *n) == (server, version, schema))
        .unwrap();
    model(text)
}

fn mappings(value: Value) -> Vec<RenameMapping> {
    serde_json::from_value(value).unwrap()
}

/// v1→v2 public 의 정방향 rename (v2-migration.sql 6·7)
fn public_renames() -> Vec<RenameMapping> {
    mappings(json!([
        { "kind": "table", "from": "wishlists", "to": "favorites" },
        { "kind": "column", "table": "customers", "from": "full_name", "to": "display_name" }
    ]))
}

/// `op [옛 이름 -> ]이름[ [fields]]`
fn line(op: Op, old_name: Option<&str>, name: &str, fields: &[String]) -> String {
    let op = serde_json::to_value(op).unwrap();
    let old = old_name.map(|o| format!("{o} -> ")).unwrap_or_default();
    let fields = if fields.is_empty() {
        String::new()
    } else {
        format!(" [{}]", fields.join(", "))
    };
    format!("{} {old}{name}{fields}", op.as_str().unwrap())
}

fn ops<T>(changes: &[Change<T>]) -> Vec<String> {
    let lines = changes.iter();
    lines
        .map(|c| line(c.op, c.old_name.as_deref(), &c.name, &c.fields))
        .collect()
}

fn table_ops(diff: &PgSchemaDiff) -> Vec<String> {
    let lines = diff.tables.iter();
    lines
        .map(|t| line(t.op, t.old_name.as_deref(), &t.name, &t.fields))
        .collect()
}

fn table<'a>(diff: &'a PgSchemaDiff, name: &str) -> &'a PgTableDiff {
    diff.tables.iter().find(|t| t.name == name).unwrap()
}

/// 테이블 안의 변경 모두 (`column: …`, `constraint: …`, `index: …`, `partition: …`)
fn inner(t: &PgTableDiff) -> Vec<String> {
    let tagged = |tag: &'static str, lines: Vec<String>| {
        lines.into_iter().map(move |l| format!("{tag}: {l}"))
    };
    tagged("column", ops(&t.columns))
        .chain(tagged("constraint", ops(&t.constraints)))
        .chain(tagged("index", ops(&t.indexes)))
        .chain(tagged("partition", ops(&t.partitions)))
        .collect()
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

#[test]
fn same_dump_diff_is_empty() {
    for (server, version, schema, text) in FIXTURES {
        let m = model(text);
        let d = diff_pg_schemas(&m, &m, &[]);
        assert!(is_empty(&d), "pg{server} {version} {schema}: {d:#?}");
        assert!(d.rename_candidates.is_empty() && d.ignored_renames.is_empty());
    }
}

#[test]
fn pg17_and_pg18_v1_are_equal() {
    for schema in ["public", "sales"] {
        let d = diff_pg_schemas(
            &fixture_model("17", "v1", schema),
            &fixture_model("18", "v1", schema),
            &[],
        );
        assert!(is_empty(&d), "{schema}: {d:#?}");
    }
}

/// PG13·17·18 모두 같다. PG18 v2 는 이름이 바뀐 테이블·컬럼의 NOT NULL 에 옛 기본 이름을 적지만 실효 이름이 같다
#[test]
fn v1_to_v2_public_changes() {
    for server in SERVERS {
        let at = format!("pg{server}");
        let target = fixture_model(server, "v2", "public");
        let d = diff_pg_schemas(
            &fixture_model(server, "v1", "public"),
            &target,
            &public_renames(),
        );
        assert_eq!(
            table_ops(&d),
            [
                "modify categories",
                "modify customers [comment]",
                "drop legacy_notes",
                "modify products",
                "rename wishlists -> favorites"
            ],
            "{at}"
        );
        assert_eq!(
            inner(table(&d, "customers")),
            [
                "column: rename full_name -> display_name",
                "column: modify phone [type, comment]",
                "column: modify country_code [notNull]",
                "column: add marketing_opt_in",
                // customers_full_name_check 는 컬럼 rename 을 반영하면 같다
                "constraint: drop chk_customers_birth_date",
                "index: drop ix_customers_signup_date",
                "index: add ix_customers_created_at",
            ],
            "{at}"
        );
        assert_eq!(
            inner(table(&d, "products")),
            [
                "column: modify description [notNull]",
                "column: modify stock_qty [type]",
                "column: drop weight_grams",
                "constraint: drop products_public_id_key",
                "constraint: add chk_products_cost_nonneg",
                // 이름만 다른 인덱스는 이름 바꾸기 하나다
                "index: rename ix_products_category_incl -> ix_products_category_covering",
            ],
            "{at}"
        );
        assert_eq!(
            inner(table(&d, "categories")),
            [
                "column: modify sort_order [default]",
                "constraint: add uq_categories_parent_name"
            ],
            "{at}"
        );
        assert!(inner(table(&d, "favorites")).is_empty(), "{at}");
        let legacy = table(&d, "legacy_notes");
        assert!(legacy.from.is_some() && legacy.to.is_none(), "{at}");
        assert_eq!(
            ops(&d.routines),
            ["modify fn_product_display_name(character varying, character varying) [def]"],
            "{at}"
        );
        assert!(d.views.is_empty() && d.sequences.is_empty(), "{at}");
        assert!(d.types.is_empty() && d.extensions.is_empty(), "{at}");
        // 매핑으로 처리돼 후보가 없다
        assert!(d.rename_candidates.is_empty(), "{at}");
        assert!(d.ignored_renames.is_empty(), "{at}");
        assert_eq!(d.target_evidence, pg_target_evidence(&target), "{at}");
        let json = serde_json::to_value(&d).unwrap();
        assert_eq!(json["dialect"], "postgresql", "{at}");
        assert_eq!(json["schema"], "public", "{at}");
        assert_eq!(json["tables"][4]["oldName"], "wishlists", "{at}");
        for key in ["renameCandidates", "ignoredRenames", "targetEvidence"] {
            assert!(json.get(key).is_some(), "{at}: {key}");
        }
    }
}

#[test]
fn v1_to_v2_sales_changes() {
    for server in SERVERS {
        let at = format!("pg{server}");
        let d = diff_pg_schemas(
            &fixture_model(server, "v1", "sales"),
            &fixture_model(server, "v2", "sales"),
            &[],
        );
        assert_eq!(
            table_ops(&d),
            [
                "modify order_events",
                "modify orders",
                "modify payments",
                "add shipments"
            ],
            "{at}"
        );
        assert_eq!(
            inner(table(&d, "order_events")),
            [
                // 새 하위 파티션과, PG 가 부모 인덱스를 따라 그 파티션에 만든 인덱스
                "index: add order_events_2027_01_order_id_occurred_at_idx",
                "partition: add order_events_2027_01",
            ],
            "{at}"
        );
        assert_eq!(
            inner(table(&d, "orders")),
            ["column: modify currency [default]"],
            "{at}"
        );
        assert_eq!(
            inner(table(&d, "payments")),
            ["constraint: modify payments_order_id_fkey [def]"],
            "{at}"
        );
        assert_eq!(ops(&d.types), ["modify order_status [labels]"], "{at}");
        assert_eq!(ops(&d.views), ["modify v_order_summary [body]"], "{at}");
        assert!(d.routines.is_empty() && d.sequences.is_empty(), "{at}");
        assert!(
            d.extensions.is_empty() && d.rename_candidates.is_empty(),
            "{at}"
        );
    }
}

#[test]
fn rename_candidates_without_mapping() {
    for server in SERVERS {
        let d = diff_pg_schemas(
            &fixture_model(server, "v1", "public"),
            &fixture_model(server, "v2", "public"),
            &[],
        );
        assert_eq!(
            serde_json::to_value(&d.rename_candidates).unwrap(),
            json!([
                { "kind": "table", "from": "wishlists", "to": "favorites" },
                // marketing_opt_in 은 타입이 달라 full_name 의 후보가 아니다
                { "kind": "column", "table": "customers", "from": "full_name", "to": "display_name" }
            ]),
            "pg{server}"
        );
    }
}

#[test]
fn mixed_case_tables_are_distinct() {
    let table = |name: &str, ty: &str| {
        let create = format!("CREATE TABLE \"s\".\"{name}\" (\n    \"id\" {ty} NOT NULL\n);");
        block(name, &[&create])
    };
    let base = model(&dump(
        &(table("Orders", "integer") + &table("orders", "integer")),
    ));
    let target = model(&dump(
        &(table("Orders", "bigint") + &table("orders", "integer")),
    ));
    let d = diff_pg_schemas(&base, &target, &[]);
    assert_eq!(table_ops(&d), ["modify Orders"]);
    assert_eq!(inner(&d.tables[0]), ["column: modify id [type]"]);
    // 대소문자만 다른 원본 두 개의 rename 은 충돌이 아니다 (MySQL 은 소문자로 접어 일대다 매핑 충돌로 본다)
    let renamed = model(&dump(
        &(table("Sales", "integer") + &table("archive", "integer")),
    ));
    let maps = mappings(json!([
        { "kind": "table", "from": "Orders", "to": "Sales" },
        { "kind": "table", "from": "orders", "to": "archive" }
    ]));
    let d = diff_pg_schemas(&base, &renamed, &maps);
    assert_eq!(
        table_ops(&d),
        ["rename Orders -> Sales", "rename orders -> archive"]
    );
    assert!(d.ignored_renames.is_empty(), "{:#?}", d.ignored_renames);
}

#[test]
fn overloaded_functions_pair_by_signature() {
    let routine = |args: &str, body: &str| {
        format!(
            "CREATE OR REPLACE FUNCTION s.f({args})\n RETURNS integer\n LANGUAGE sql\nAS $function$ {body} $function$;"
        )
    };
    let section = |routines: &[String]| {
        format!(
            "/* Extensions, Types, Sequences & Functions */\n{}\n\n",
            routines.join("\n")
        )
    };
    let base = model(&dump(&section(&[
        routine("a integer", "SELECT 1"),
        routine("a text", "SELECT 1"),
    ])));
    let target = model(&dump(&section(&[routine("a text", "SELECT 2")])));
    let d = diff_pg_schemas(&base, &target, &[]);
    assert_eq!(
        ops(&d.routines),
        ["drop f(integer)", "modify f(text) [def]"]
    );
}

#[test]
fn pg18_not_null_effective_name() {
    let table = |column: &str| {
        let create = format!("CREATE TABLE \"s\".\"t\" (\n    {column}\n);");
        model(&dump(&block("t", &[&create])))
    };
    let column = |m: &PgSchemaModel| m.tables[0].columns[0].clone();
    let base = table("\"c\" integer NOT NULL");
    let named = table("\"c\" integer CONSTRAINT \"t_c_not_null\" NOT NULL");
    assert!(is_empty(&diff_pg_schemas(&base, &named, &[])));
    for m in [&base, &named] {
        assert_eq!(
            effective_not_null_name("t", &column(m)).as_deref(),
            Some("t_c_not_null")
        );
    }
    assert_eq!(
        effective_not_null_name("t", &column(&table("\"c\" integer"))),
        None
    );
    // 기본 이름이 아닌 이름으로 바뀌면 변경이다
    let other = table("\"c\" integer CONSTRAINT \"t_c_nn\" NOT NULL");
    let d = diff_pg_schemas(&base, &other, &[]);
    assert_eq!(inner(&d.tables[0]), ["column: modify c [notNullName]"]);
}

/// PG18 `NOT NULL NO INHERIT` 를 켜고 끄는 것은 양쪽 다 NOT NULL 일 때 변경이다
#[test]
fn pg18_not_null_no_inherit_is_compared() {
    let table = |column: &str| {
        let create = format!("CREATE TABLE \"s\".\"t\" (\n    {column}\n);");
        model(&dump(&block("t", &[&create])))
    };
    let no_inherit = table("\"c\" integer NOT NULL NO INHERIT");
    let d = diff_pg_schemas(&table("\"c\" integer NOT NULL"), &no_inherit, &[]);
    assert_eq!(inner(&d.tables[0]), ["column: modify c [notNullNoInherit]"]);
    // NULL 허용에서 바뀌면 notNull 하나다
    let d = diff_pg_schemas(&table("\"c\" integer"), &no_inherit, &[]);
    assert_eq!(inner(&d.tables[0]), ["column: modify c [notNull]"]);
}

/// 테이블 `t` 하나짜리 BASE·TARGET (블록 문장들) 과 `t` 의 컬럼 rename `(from, to)` 로 낸 diff
fn renamed_columns(base: &[&str], target: &[&str], renames: &[(&str, &str)]) -> PgSchemaDiff {
    let model_of = |statements: &[&str]| model(&dump(&block("t", statements)));
    let maps = renames
        .iter()
        .map(|(from, to)| json!({ "kind": "column", "table": "t", "from": from, "to": to }));
    diff_pg_schemas(
        &model_of(base),
        &model_of(target),
        &mappings(Value::Array(maps.collect())),
    )
}

/// `::` 뒤 여러 단어 타입(`timestamp with time zone`, `interval year to month`)과 `EXTRACT(year FROM …)` 의 필드는
/// 식별자가 아니다 — 이름이 `time`·`year` 인 컬럼을 rename 해도 그 단어는 그대로다 (글은 PG18 출력 그대로)
#[test]
fn renames_skip_cast_types_and_extract_fields() {
    let since = "'2024-01-01 00:00:00+00'::timestamp with time zone";
    let until = "'2030-01-01 00:00:00+00'::timestamp(3) with time zone";
    let events = |column: &str| {
        [
            format!(
                "CREATE TABLE \"s\".\"t\" (\n    \"{}\" timestamp with time zone NOT NULL,\n    \
                 CONSTRAINT \"ev_time_check\" CHECK (({column} > {since})),\n    \
                 CONSTRAINT \"ev_time_ms_check\" CHECK (({column} < {until}))\n);",
                column.trim_matches('"')
            ),
            format!(
                "CREATE INDEX ix_ev_recent ON s.t USING btree ({column}) WHERE ({column} > {since});"
            ),
        ]
    };
    let (base, target) = (events("\"time\""), events("occurred_at"));
    let d = renamed_columns(
        &[&base[0], &base[1]],
        &[&target[0], &target[1]],
        &[("time", "occurred_at")],
    );
    assert_eq!(table_ops(&d), ["modify t"]);
    assert_eq!(inner(&d.tables[0]), ["column: rename time -> occurred_at"]);
    let calendar = |column: &str| {
        format!(
            "CREATE TABLE \"s\".\"t\" (\n    \"d\" date NOT NULL,\n    \"{column}\" integer,\n    \"span\" interval,\n    \
             CONSTRAINT \"cal_year_check\" CHECK (((({column})::numeric = EXTRACT(year FROM d)) AND \
             (span < '1 year 2 mons'::interval year to month)))\n);"
        )
    };
    let d = renamed_columns(&[&calendar("year")], &[&calendar("yr")], &[("year", "yr")]);
    assert_eq!(inner(&d.tables[0]), ["column: rename year -> yr"]);
    // 타입은 대문자 키워드에서 끝나므로 그 뒤 컬럼은 바뀐다
    let distinct = |column: &str| {
        format!(
            "CREATE TABLE \"s\".\"t\" (\n    \"{column}\" text,\n    \
             CONSTRAINT \"t_b_check\" CHECK (('x'::text IS DISTINCT FROM {column}))\n);"
        )
    };
    let d = renamed_columns(&[&distinct("b")], &[&distinct("note")], &[("b", "note")]);
    assert_eq!(inner(&d.tables[0]), ["column: rename b -> note"]);
}

/// rename 한 컬럼과 같은 글자의 문자열 리터럴은 그대로다
#[test]
fn renames_keep_string_literals() {
    let create = |id: &str| {
        format!(
            "CREATE TABLE \"s\".\"t\" (\n    \"{id}\" integer,\n    \"x\" text,\n    \
             CONSTRAINT \"t_x_check\" CHECK ((x <> 'id'::text))\n);"
        )
    };
    let d = renamed_columns(&[&create("id")], &[&create("ident")], &[("id", "ident")]);
    assert_eq!(inner(&d.tables[0]), ["column: rename id -> ident"]);
}

/// 생성 컬럼의 식은 rename 을 반영해 견준다
#[test]
fn renames_rewrite_generated_expressions() {
    let create = |qty: &str| {
        format!(
            "CREATE TABLE \"s\".\"t\" (\n    \"{qty}\" integer,\n    \"price\" numeric,\n    \
             \"total\" numeric GENERATED ALWAYS AS ((({qty})::numeric * price)) STORED\n);"
        )
    };
    let d = renamed_columns(
        &[&create("qty")],
        &[&create("quantity")],
        &[("qty", "quantity")],
    );
    assert_eq!(inner(&d.tables[0]), ["column: rename qty -> quantity"]);
}

/// 두 컬럼 이름을 맞바꾸면 제약 글의 두 이름도 함께 맞바뀐다 (한 번에 고친다)
#[test]
fn renames_swap_columns() {
    let create = |int: &str, text: &str| {
        format!(
            "CREATE TABLE \"s\".\"t\" (\n    \"{int}\" integer,\n    \"{text}\" text,\n    \
             CONSTRAINT \"sw_check\" CHECK (({int} > length({text})))\n);"
        )
    };
    let d = renamed_columns(
        &[&create("a", "b")],
        &[&create("b", "a")],
        &[("a", "b"), ("b", "a")],
    );
    assert_eq!(
        inner(&d.tables[0]),
        ["column: rename a -> b", "column: rename b -> a"]
    );
}

/// 테이블·컬럼 rename 을 BASE 의 FK 참조(테이블·컬럼)·PRIMARY KEY·CHECK·인덱스·OWNED BY 에 반영하면 TARGET 과 같다.
/// 새 이름은 PG 처럼 인용해 맞춘다 (예약어 `order`, 대문자 `Y`). 정의가 같고 이름만 다른 제약·인덱스는 이름 바꾸기다
#[test]
fn renames_rewrite_dependent_definitions() {
    let sequence = "/* Extensions, Types, Sequences & Functions */\n\
        CREATE SEQUENCE \"s\".\"a_id_seq\" AS integer START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1;\n\n";
    let b = block(
        "b",
        &["CREATE TABLE \"s\".\"b\" (\n    \"a_id\" integer\n);"],
    );
    let fk = |reference: &str| {
        format!(
            "/* Foreign Keys */\nALTER TABLE \"s\".\"b\" ADD CONSTRAINT \"b_a_id_fkey\" FOREIGN KEY (a_id) REFERENCES {reference} ON DELETE CASCADE;\n"
        )
    };
    let a = block(
        "a",
        &[
            "CREATE TABLE \"s\".\"a\" (\n    \"id\" integer NOT NULL DEFAULT nextval('s.a_id_seq'::regclass),\n    \"x\" integer,\n    \
             CONSTRAINT \"a_pkey\" PRIMARY KEY (id),\n    CONSTRAINT \"a_x_check\" CHECK ((x > 0))\n);",
            "CREATE INDEX ix_a_x ON s.a USING btree (x);",
            "ALTER SEQUENCE \"s\".\"a_id_seq\" OWNED BY \"s\".\"a\".\"id\";",
        ],
    );
    let a2 = block(
        "a2",
        &[
            "CREATE TABLE \"s\".\"a2\" (\n    \"order\" integer NOT NULL DEFAULT nextval('s.a_id_seq'::regclass),\n    \"Y\" integer,\n    \
             CONSTRAINT \"a_pkey\" PRIMARY KEY (\"order\"),\n    CONSTRAINT \"a_y_check\" CHECK ((\"Y\" > 0))\n);",
            "CREATE INDEX ix_a_y ON s.a2 USING btree (\"Y\");",
            "ALTER SEQUENCE \"s\".\"a_id_seq\" OWNED BY \"s\".\"a2\".\"order\";",
        ],
    );
    let base = model(&dump(&[sequence, &a, &b, &fk("s.a(id)")].concat()));
    let target = model(&dump(&[sequence, &a2, &b, &fk("s.a2(\"order\")")].concat()));
    let maps = mappings(json!([
        { "kind": "table", "from": "a", "to": "a2" },
        { "kind": "column", "table": "a2", "from": "id", "to": "order" },
        { "kind": "column", "table": "a2", "from": "x", "to": "Y" }
    ]));
    let d = diff_pg_schemas(&base, &target, &maps);
    assert_eq!(table_ops(&d), ["rename a -> a2"]);
    assert_eq!(
        inner(&d.tables[0]),
        [
            "column: rename id -> order",
            "column: rename x -> Y",
            "constraint: rename a_x_check -> a_y_check",
            "index: rename ix_a_x -> ix_a_y",
        ]
    );
    assert!(d.sequences.is_empty(), "{:#?}", d.sequences);
    assert!(d.ignored_renames.is_empty() && d.rename_candidates.is_empty());
}

/// 파티션을 돌려 쓸 때(옛 파티션 삭제·새 파티션 추가) 두 파티션의 같은 모양 인덱스는 ON 대상이 달라 이름 바꾸기가 아니다
#[test]
fn rotated_partition_indexes_are_not_renamed() {
    let events = |part: &str| {
        let create = "CREATE TABLE \"s\".\"ev\" (\n    \"id\" integer NOT NULL,\n    \"ts\" timestamp with time zone NOT NULL\n) PARTITION BY RANGE (ts);";
        let partition = format!(
            "CREATE TABLE \"s\".\"{part}\" PARTITION OF \"s\".\"ev\" FOR VALUES FROM ('2026-01-01 00:00:00+00') TO ('2026-02-01 00:00:00+00');"
        );
        let child_index = format!("CREATE INDEX {part}_ts_idx ON s.{part} USING btree (ts);");
        let index = "CREATE INDEX ix_ev_ts ON s.ev USING btree (ts);";
        model(&dump(&block(
            "ev",
            &[create, &partition, &child_index, index],
        )))
    };
    let d = diff_pg_schemas(&events("ev_1"), &events("ev_2"), &[]);
    assert_eq!(
        inner(table(&d, "ev")),
        [
            "index: drop ev_1_ts_idx",
            "index: add ev_2_ts_idx",
            "partition: drop ev_1",
            "partition: add ev_2"
        ]
    );
}

/// 적용하지 못한 매핑은 MySQL 과 같은 문구로 남고, 충돌한 매핑은 쓰지 않는다
#[test]
fn unapplied_renames_keep_mysql_reasons() {
    let maps = mappings(json!([
        { "kind": "column", "table": "customers", "from": "nope", "to": "display_name" },
        { "kind": "column", "table": "missing", "from": "a", "to": "b" },
        { "kind": "index", "table": "products", "from": "ix_typo", "to": "ix_x" },
        { "kind": "table", "from": "wishlists", "to": "favorites" },
        { "kind": "table", "from": "wishlists", "to": "favs" }
    ]));
    let d = diff_pg_schemas(
        &fixture_model("17", "v1", "public"),
        &fixture_model("17", "v2", "public"),
        &maps,
    );
    let reasons: Vec<&str> = d
        .ignored_renames
        .iter()
        .map(|r| r.reason.as_str())
        .collect();
    assert_eq!(
        reasons,
        [
            "원본 없음",
            "테이블 없음",
            "원본 없음",
            MAPPING_CONFLICT,
            MAPPING_CONFLICT
        ]
    );
    assert_eq!(table_ops(&d)[4..], ["drop wishlists", "add favorites"]);
}

/// 그대로인 테이블의 FK 가 바뀌는 테이블을 참조하면 문맥으로 싣는다 — DDL 이 바뀌는 키 앞에서 그 FK 를 지웠다가 다시 더한다.
/// 변경이 아니므로 `is_empty` 는 이 목록을 보지 않는다
#[test]
fn referencing_foreign_keys_of_unchanged_tables() {
    let c = block(
        "c",
        &["CREATE TABLE \"s\".\"c\" (\n    \"id\" integer NOT NULL,\n    \"code\" text\n);"],
    );
    let p = |key: &str| {
        let create = format!(
            "CREATE TABLE \"s\".\"p\" (\n    \"code\" text NOT NULL,\n    CONSTRAINT \"p_code_key\" {key} (code)\n);"
        );
        block("p", &[&create])
    };
    let fk = "/* Foreign Keys */\nALTER TABLE \"s\".\"c\" ADD CONSTRAINT \"c_code_fkey\" FOREIGN KEY (code) REFERENCES s.p(code);\n";
    let base = model(&dump(&format!("{c}{}{fk}", p("UNIQUE"))));
    let target = model(&dump(&format!("{c}{}{fk}", p("PRIMARY KEY"))));
    let d = diff_pg_schemas(&base, &target, &[]);
    assert_eq!(table_ops(&d), [line(Op::Modify, None, "p", &[])]);
    let refs: Vec<(&str, &str)> = (d.referencing_foreign_keys.iter())
        .map(|r| (r.table.as_str(), r.constraint.name.as_str()))
        .collect();
    assert_eq!(refs, [("c", "c_code_fkey")]);
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(json["referencingForeignKeys"][0]["table"], "c");
    assert!(is_empty(&PgSchemaDiff {
        tables: vec![],
        ..d
    }));
    assert!(
        diff_pg_schemas(&base, &base, &[])
            .referencing_foreign_keys
            .is_empty()
    );
}
