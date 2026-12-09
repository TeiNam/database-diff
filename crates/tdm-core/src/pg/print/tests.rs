//! 손으로 만든 모델을 출력해 td-export 0.1.59 원문(PG18 v2)과 바이트 비교한다.
//! 원문에 없는 절은 td-export 소스의 시험 기대값(형식 명세 §2.3–§2.6)으로 확인한다
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::*;
use crate::pg::key::{object_key, routine_name};

const SALES: &str = include_str!(
    "../../../../../testdata/pg/td-export-0.1.59/pg18/v2/sales(127.0.0.1_55418@shop).sql"
);
const PUBLIC: &str = include_str!(
    "../../../../../testdata/pg/td-export-0.1.59/pg18/v2/public(127.0.0.1_55418@shop).sql"
);

fn from_json<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// base 에 fields 의 키를 덮어쓴다
fn merged(base: Value, fields: Value) -> Value {
    match (base, fields) {
        (Value::Object(mut base), Value::Object(fields)) => {
            base.extend(fields);
            Value::Object(base)
        }
        (_, fields) => fields,
    }
}

/// 빈 목록·기본값을 채운 테이블
fn table(fields: Value) -> PgTable {
    let base = json!({
        "kind": "table", "relkind": "ordinary", "columns": [], "constraints": [],
        "indexes": [], "partitions": [], "fidelity": "full"
    });
    from_json(merged(base, fields))
}

fn view(fields: Value) -> PgView {
    let base = json!({ "indexes": [], "columnComments": [], "fidelity": "full" });
    from_json(merged(base, fields))
}

fn partition(fields: Value) -> Value {
    merged(json!({ "columnOptions": [], "constraints": [] }), fields)
}

/// 처음 나오는 `after` 뒤부터 그다음 `before` 앞까지
fn between<'a>(text: &'a str, after: &str, before: &str) -> &'a str {
    let start = text.find(after).unwrap() + after.len();
    let len = text[start..].find(before).unwrap();
    &text[start..start + len]
}

/// `from` 부터 그 뒤 처음 나오는 `to` 까지 (둘 다 포함)
fn span<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let start = text.find(from).unwrap();
    let len = text[start..].find(to).unwrap() + to.len();
    &text[start..start + len]
}

/// `/* Table : {name} */` 블록의 문장들 (라벨 줄과 끝 빈 줄은 뺀다)
fn block(name: &str) -> &'static str {
    between(SALES, &format!("/* Table : {name} */\n"), "\n\n\n")
}

/// `/* Foreign Keys */` 섹션에서 그 테이블의 문장
fn foreign_keys(table: &str) -> Vec<String> {
    let prefix = format!("ALTER TABLE \"sales\".\"{table}\" ");
    between(SALES, "/* Foreign Keys */\n", "\n\n")
        .lines()
        .filter(|line| line.starts_with(&prefix))
        .map(str::to_owned)
        .collect()
}

/// `/* Extensions, Types, Sequences & Functions */` 섹션의 문장들
fn preamble(text: &str) -> &str {
    between(
        text,
        "/* Extensions, Types, Sequences & Functions */\n",
        "\n\n",
    )
}

fn lines(lines: &[&str]) -> String {
    lines.join("\n")
}

fn sequence(name: &str, start: &str, owned_by: Option<Value>) -> Value {
    let mut sequence = json!({
        "kind": "sequence", "name": name, "dataType": "bigint", "start": start,
        "increment": "1", "min": "1", "max": "9223372036854775807", "cache": "1",
        "cycle": false, "fidelity": "full"
    });
    if let Some(owned_by) = owned_by {
        sequence["ownedBy"] = owned_by;
    }
    sequence
}

fn sales_sequences() -> Vec<PgSequence> {
    vec![
        from_json(sequence("order_no_seq", "100000", None)),
        from_json(sequence(
            "orders_order_id_seq",
            "1",
            Some(json!({ "table": "orders", "column": "order_id" })),
        )),
    ]
}

fn sales_types() -> Vec<PgType> {
    vec![
        from_json(json!({
            "kind": "type", "name": "order_status", "typeKind": "enum",
            "labels": ["pending", "paid", "shipped", "cancelled", "refunded"],
            "def": "CREATE TYPE \"sales\".\"order_status\" AS ENUM ('pending', 'paid', 'shipped', 'cancelled', 'refunded')",
            "extra": [], "fidelity": "full"
        })),
        from_json(json!({
            "kind": "type", "name": "money_amount", "typeKind": "domain",
            "def": "CREATE DOMAIN \"sales\".\"money_amount\" AS numeric(12,2) CONSTRAINT \"chk_money_amount_nonneg\" CHECK ((VALUE >= (0)::numeric))",
            "extra": [], "fidelity": "full"
        })),
    ]
}

fn sales_routines() -> Vec<PgRoutine> {
    vec![
        from_json(json!({
            "kind": "function", "name": "fn_order_total(bigint)", "fname": "fn_order_total",
            "args": "p_order_id bigint", "returns": "numeric",
            "def": span(SALES, "CREATE OR REPLACE FUNCTION", "\n$function$"),
            "fidelity": "full"
        })),
        from_json(json!({
            "kind": "procedure", "name": "sp_cancel_order(bigint, text)",
            "fname": "sp_cancel_order",
            "args": "IN p_order_id bigint, IN p_reason text DEFAULT NULL::text",
            "def": span(SALES, "CREATE OR REPLACE PROCEDURE", "\n$procedure$"),
            "fidelity": "full"
        })),
    ]
}

fn orders() -> PgTable {
    let index = |name: &str, using: &str| {
        let def = format!("CREATE INDEX {name} ON sales.orders USING {using}");
        json!({ "name": name, "table": "orders", "def": def })
    };
    table(json!({
        "name": "orders",
        "columns": [
            { "name": "order_id", "type": "bigint", "notNull": true,
              "default": "nextval('sales.orders_order_id_seq'::regclass)" },
            { "name": "order_no", "type": "bigint", "notNull": true,
              "default": "nextval('sales.order_no_seq'::regclass)",
              "comment": "주문 번호 (sales.order_no_seq)" },
            { "name": "customer_id", "type": "bigint", "notNull": true },
            { "name": "status", "type": "sales.order_status", "notNull": true,
              "default": "'pending'::sales.order_status" },
            { "name": "currency", "type": "character(3)", "notNull": true,
              "default": "'KRW'::bpchar" },
            { "name": "total_amount", "type": "sales.money_amount", "notNull": true, "default": "0" },
            { "name": "discount_rate", "type": "numeric(5,4)", "notNull": true, "default": "0" },
            { "name": "ordered_at", "type": "timestamp with time zone", "notNull": true,
              "default": "now()" },
            { "name": "expires_on", "type": "date", "notNull": true,
              "default": "(CURRENT_DATE + 30)", "comment": "결제 기한 (주문일 + 30일)" },
            { "name": "delivery_window", "type": "interval", "notNull": false },
            { "name": "preferred_time", "type": "time without time zone", "notNull": false },
            { "name": "memo", "type": "text", "notNull": false },
            { "name": "metadata", "type": "jsonb", "notNull": false }
        ],
        "constraints": [
            { "name": "orders_pkey", "kind": "primary", "def": "PRIMARY KEY (order_id)" },
            { "name": "uq_orders_order_no", "kind": "unique", "def": "UNIQUE (order_no)" },
            { "name": "orders_discount_rate_check", "kind": "check",
              "def": "CHECK (((discount_rate >= (0)::numeric) AND (discount_rate <= (1)::numeric)))" }
        ],
        "indexes": [
            index("ix_orders_customer_ordered", "btree (customer_id, ordered_at DESC)"),
            index(
                "ix_orders_pending",
                "btree (ordered_at) WHERE (status = 'pending'::sales.order_status)"
            ),
            index("ix_orders_metadata", "gin (metadata jsonb_path_ops)")
        ],
        "comment": "주문 헤더"
    }))
}

fn payments() -> PgTable {
    table(json!({
        "name": "payments",
        "columns": [
            { "name": "payment_id", "type": "uuid", "notNull": true, "default": "gen_random_uuid()" },
            { "name": "order_id", "type": "bigint", "notNull": true },
            { "name": "refund_of_payment_id", "type": "uuid", "notNull": false },
            { "name": "amount", "type": "sales.money_amount", "notNull": true },
            { "name": "method", "type": "character varying(20)", "notNull": true },
            { "name": "paid_at", "type": "timestamp with time zone", "notNull": false },
            { "name": "raw_response", "type": "jsonb", "notNull": false },
            { "name": "approved_by_ip", "type": "inet", "notNull": false }
        ],
        "constraints": [
            { "name": "payments_pkey", "kind": "primary", "def": "PRIMARY KEY (payment_id)" },
            { "name": "payments_order_id_fkey", "kind": "foreign", "deferred": true,
              "def": "FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE RESTRICT" },
            { "name": "payments_refund_of_payment_id_fkey", "kind": "foreign", "deferred": true,
              "def": "FOREIGN KEY (refund_of_payment_id) REFERENCES sales.payments(payment_id) DEFERRABLE INITIALLY DEFERRED" }
        ],
        "comment": "결제 내역"
    }))
}

fn mv_daily_sales() -> PgView {
    view(json!({
        "kind": "materialized_view", "name": "mv_daily_sales",
        "body": between(
            SALES,
            "CREATE MATERIALIZED VIEW \"sales\".\"mv_daily_sales\" AS\n",
            "\nWITH NO DATA;"
        ),
        "indexes": [{
            "name": "ux_mv_daily_sales_date", "table": "mv_daily_sales",
            "def": "CREATE UNIQUE INDEX ux_mv_daily_sales_date ON sales.mv_daily_sales USING btree (sales_date)"
        }],
        "comment": "일별 매출 집계"
    }))
}

fn v_order_summary() -> PgView {
    view(json!({
        "kind": "view", "name": "v_order_summary",
        "body": between(SALES, "CREATE VIEW \"sales\".\"v_order_summary\" AS\n", ";\n")
    }))
}

#[test]
fn prints_partitioned_table_block() {
    let child = |name: &str, from: &str, to: &str| {
        let bound = format!("FOR VALUES FROM ('{from} 00:00:00+00') TO ('{to} 00:00:00+00')");
        partition(json!({ "name": name, "of": "order_events", "bound": bound }))
    };
    let index = |name: &str, on: &str| {
        let def =
            format!("CREATE INDEX {name} ON sales.{on} USING btree (order_id, occurred_at DESC)");
        json!({ "name": name, "table": on, "def": def })
    };
    let t = table(json!({
        "name": "order_events", "relkind": "partitioned",
        "columns": [
            { "name": "event_id", "type": "uuid", "notNull": true, "default": "gen_random_uuid()" },
            { "name": "order_id", "type": "bigint", "notNull": true },
            { "name": "occurred_at", "type": "timestamp with time zone", "notNull": true },
            { "name": "event_type", "type": "character varying(30)", "notNull": true },
            { "name": "payload", "type": "jsonb", "notNull": false }
        ],
        "constraints": [
            { "name": "order_events_pkey", "kind": "primary",
              "def": "PRIMARY KEY (event_id, occurred_at)" },
            { "name": "order_events_order_id_fkey", "kind": "foreign", "deferred": true,
              "def": "FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE CASCADE" }
        ],
        "partitionBy": "RANGE (occurred_at)",
        "partitions": [
            child("order_events_2026_11", "2026-11-01", "2026-12-01"),
            child("order_events_2026_12", "2026-12-01", "2027-01-01"),
            child("order_events_2027_01", "2027-01-01", "2027-02-01")
        ],
        "indexes": [
            index("order_events_2026_11_order_id_occurred_at_idx", "order_events_2026_11"),
            index("order_events_2026_12_order_id_occurred_at_idx", "order_events_2026_12"),
            index("order_events_2027_01_order_id_occurred_at_idx", "order_events_2027_01"),
            index("ix_order_events_order", "order_events")
        ],
        "comment": "주문 이벤트 (월별 파티션)"
    }));
    let (main, fks) = print_table_blocks("sales", &t, &sales_sequences());
    assert_eq!(main, block("order_events"));
    assert_eq!(fks, foreign_keys("order_events"));
}

#[test]
fn prints_table_with_owned_sequence_and_comments() {
    let (main, fks) = print_table_blocks("sales", &orders(), &sales_sequences());
    assert_eq!(main, block("orders"));
    assert!(fks.is_empty(), "{fks:?}");
}

#[test]
fn prints_generated_and_identity_columns() {
    let order_items = table(json!({
        "name": "order_items",
        "columns": [
            { "name": "order_id", "type": "bigint", "notNull": true },
            { "name": "line_no", "type": "smallint", "notNull": true },
            { "name": "product_id", "type": "integer", "notNull": true },
            { "name": "quantity", "type": "integer", "notNull": true },
            { "name": "unit_price", "type": "numeric(12,2)", "notNull": true },
            { "name": "line_total", "type": "numeric(14,2)", "notNull": false,
              "generated": { "expr": "((quantity)::numeric * unit_price)", "stored": true },
              "comment": "수량 x 단가 (생성 컬럼)" }
        ],
        "constraints": [
            { "name": "order_items_pkey", "kind": "primary",
              "def": "PRIMARY KEY (order_id, line_no)" },
            { "name": "chk_order_items_unit_price", "kind": "check",
              "def": "CHECK ((unit_price >= (0)::numeric))" },
            { "name": "order_items_quantity_check", "kind": "check",
              "def": "CHECK ((quantity > 0))" },
            { "name": "order_items_order_id_fkey", "kind": "foreign", "deferred": true,
              "def": "FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE CASCADE" }
        ],
        "comment": "주문 상세"
    }));
    let shipments = table(json!({
        "name": "shipments",
        "columns": [
            { "name": "shipment_id", "type": "bigint", "notNull": true,
              "identity": {
                  "always": true,
                  "sequenceName": "\"sales\".\"shipments_shipment_id_seq\"",
                  "options": "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1"
              } },
            { "name": "order_id", "type": "bigint", "notNull": true },
            { "name": "carrier", "type": "character varying(30)", "notNull": true },
            { "name": "tracking_no", "type": "character varying(50)", "notNull": false },
            { "name": "shipped_at", "type": "timestamp with time zone", "notNull": false },
            { "name": "delivered_at", "type": "timestamp with time zone", "notNull": false }
        ],
        "constraints": [
            { "name": "shipments_pkey", "kind": "primary", "def": "PRIMARY KEY (shipment_id)" },
            { "name": "chk_shipments_delivered_after_shipped", "kind": "check",
              "def": "CHECK (((delivered_at IS NULL) OR (delivered_at >= shipped_at)))" },
            { "name": "shipments_order_id_fkey", "kind": "foreign", "deferred": true,
              "def": "FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE CASCADE" }
        ],
        "indexes": [{
            "name": "ix_shipments_order", "table": "shipments",
            "def": "CREATE INDEX ix_shipments_order ON sales.shipments USING btree (order_id)"
        }],
        "comment": "배송 정보"
    }));
    for t in [order_items, shipments] {
        let (main, fks) = print_table_blocks("sales", &t, &sales_sequences());
        assert_eq!(main, block(&t.name));
        assert_eq!(fks, foreign_keys(&t.name));
    }
}

#[test]
fn prints_materialized_view_with_index() {
    assert_eq!(
        print_view("sales", &mv_daily_sales()),
        block("mv_daily_sales")
    );
}

#[test]
fn prints_view() {
    assert_eq!(
        print_view("sales", &v_order_summary()),
        block("v_order_summary")
    );
}

#[test]
fn prints_sequence_enum_domain_routines() {
    let sales: Vec<String> = sales_sequences()
        .iter()
        .map(|s| print_sequence("sales", s))
        .chain(sales_types().iter().map(print_type))
        .chain(sales_routines().iter().map(print_routine))
        .collect();
    assert_eq!(sales.join("\n"), preamble(SALES));

    // public: 확장, int 시퀀스, 복합 타입
    let citext: PgExtension = from_json(json!({
        "kind": "extension", "name": "citext", "schema": "public", "fidelity": "full"
    }));
    let product_seq: PgSequence = from_json(json!({
        "kind": "sequence", "name": "products_product_id_seq", "dataType": "integer",
        "start": "1", "increment": "1", "min": "1", "max": "2147483647", "cache": "1",
        "cycle": false, "ownedBy": { "table": "products", "column": "product_id" },
        "fidelity": "full"
    }));
    let user_status: PgType = from_json(json!({
        "kind": "type", "name": "user_status", "typeKind": "enum",
        "labels": ["active", "suspended", "deleted"],
        "def": "CREATE TYPE \"public\".\"user_status\" AS ENUM ('active', 'suspended', 'deleted')",
        "extra": [], "fidelity": "full"
    }));
    let address: PgType = from_json(json!({
        "kind": "type", "name": "address", "typeKind": "composite",
        "def": "CREATE TYPE \"public\".\"address\" AS (\"street\" text, \"city\" text, \"zip\" character varying(10))",
        "extra": [], "fidelity": "full"
    }));
    let display_name: PgRoutine = from_json(json!({
        "kind": "function",
        "name": "fn_product_display_name(character varying, character varying)",
        "fname": "fn_product_display_name",
        "args": "p_sku character varying, p_name character varying", "returns": "text",
        "def": span(PUBLIC, "CREATE OR REPLACE FUNCTION", "\n$function$"), "fidelity": "full"
    }));
    let public = [
        print_extension(&citext),
        print_sequence("public", &product_seq),
        print_type(&user_status),
        print_type(&address),
        print_routine(&display_name),
    ];
    assert_eq!(public.join("\n"), preamble(PUBLIC));

    // 형식 명세 §2.3 예: CYCLE 시퀀스, NOT VALID CHECK 를 뒤따르는 ALTER DOMAIN 으로 가진 도메인
    let cycle: PgSequence = from_json(json!({
        "kind": "sequence", "name": "s", "dataType": "integer", "start": "1000",
        "increment": "10", "min": "1", "max": "2147483647", "cache": "1", "cycle": true,
        "fidelity": "full"
    }));
    assert_eq!(
        print_sequence("a", &cycle),
        r#"CREATE SEQUENCE "a"."s" AS integer START WITH 1000 INCREMENT BY 10 MINVALUE 1 MAXVALUE 2147483647 CACHE 1 CYCLE;"#
    );
    let domain: PgType = from_json(json!({
        "kind": "type", "name": "n", "typeKind": "domain",
        "def": r#"CREATE DOMAIN "a"."n" AS integer CONSTRAINT "pos" CHECK ((VALUE > 0))"#,
        "extra": [r#"ALTER DOMAIN "a"."n" ADD CONSTRAINT "small" CHECK ((VALUE < 100)) NOT VALID"#],
        "fidelity": "full"
    }));
    assert_eq!(
        print_type(&domain),
        lines(&[
            r#"CREATE DOMAIN "a"."n" AS integer CONSTRAINT "pos" CHECK ((VALUE > 0));"#,
            r#"ALTER DOMAIN "a"."n" ADD CONSTRAINT "small" CHECK ((VALUE < 100)) NOT VALID;"#,
        ])
    );
}

#[test]
fn prints_foreign_key_statements() {
    let (main, fks) = print_table_blocks("sales", &payments(), &sales_sequences());
    assert_eq!(main, block("payments"));
    assert_eq!(fks.len(), 2);
    assert_eq!(fks, foreign_keys("payments"));
}

/// PG18 NOT NULL 이름·NO INHERIT, COLLATE, BY DEFAULT identity, VIRTUAL 생성 컬럼, 미룬 기본값,
/// NOT VALID CHECK·NOT NULL (td-export db_test 의 기대값)
#[test]
fn prints_pg18_not_null_collation_and_deferred_statements() {
    let t = table(json!({
        "name": "t",
        "columns": [
            { "name": "a", "type": "integer", "notNull": true },
            { "name": "b", "type": "integer", "notNull": true, "notNullName": "b_must" },
            { "name": "c", "type": "integer", "notNull": true, "notNullNoInherit": true },
            { "name": "d", "type": "integer", "notNull": true, "notNullName": "d \"nn\"",
              "notNullNoInherit": true },
            { "name": "e", "type": "integer", "notNull": false },
            { "name": "k", "type": "bigint", "notNull": true, "identity": { "always": false } },
            { "name": "v", "type": "integer", "notNull": false,
              "generated": { "expr": "(a * 2)", "stored": false } },
            { "name": "o", "type": "bigint", "notNull": true,
              "default": "nextval('s.other_id_seq'::regclass)", "defaultDeferred": true },
            { "name": "note", "type": "text", "collation": "pg_catalog.\"C\"", "notNull": false }
        ],
        "constraints": [
            { "name": "room_no_overlap", "kind": "exclude",
              "def": "EXCLUDE USING gist (during WITH &&)" },
            { "name": "ck_nv", "kind": "check", "def": "CHECK ((a > 0)) NOT VALID",
              "deferred": true },
            { "name": "e_nn", "kind": "notnull", "def": "NOT NULL e NOT VALID", "deferred": true },
            { "name": "fk_ne", "kind": "foreign", "deferred": true,
              "def": "FOREIGN KEY (a) REFERENCES s.base(id) ON DELETE CASCADE NOT ENFORCED" }
        ]
    }));
    let (main, fks) = print_table_blocks("s", &t, &[]);
    assert_eq!(
        main,
        lines(&[
            r#"CREATE TABLE "s"."t" ("#,
            r#"    "a" integer NOT NULL,"#,
            r#"    "b" integer CONSTRAINT "b_must" NOT NULL,"#,
            r#"    "c" integer NOT NULL NO INHERIT,"#,
            r#"    "d" integer CONSTRAINT "d ""nn""" NOT NULL NO INHERIT,"#,
            r#"    "e" integer,"#,
            r#"    "k" bigint NOT NULL GENERATED BY DEFAULT AS IDENTITY,"#,
            r#"    "v" integer GENERATED ALWAYS AS ((a * 2)) VIRTUAL,"#,
            r#"    "o" bigint NOT NULL,"#,
            r#"    "note" text COLLATE pg_catalog."C","#,
            r#"    CONSTRAINT "room_no_overlap" EXCLUDE USING gist (during WITH &&)"#,
            ");",
        ])
    );
    assert_eq!(
        fks,
        [
            r#"ALTER TABLE "s"."t" ALTER COLUMN "o" SET DEFAULT nextval('s.other_id_seq'::regclass);"#,
            r#"ALTER TABLE "s"."t" ADD CONSTRAINT "ck_nv" CHECK ((a > 0)) NOT VALID;"#,
            r#"ALTER TABLE "s"."t" ADD CONSTRAINT "e_nn" NOT NULL e NOT VALID;"#,
            r#"ALTER TABLE "s"."t" ADD CONSTRAINT "fk_ne" FOREIGN KEY (a) REFERENCES s.base(id) ON DELETE CASCADE NOT ENFORCED;"#,
        ]
    );
    // 항목이 없는 테이블과 `"` 가 든 이름
    let empty = table(json!({ "name": "Odd \"Name\"" }));
    assert_eq!(
        print_table_blocks("s", &empty, &[]).0,
        "CREATE TABLE \"s\".\"Odd \"\"Name\"\"\" (\n\n);"
    );
}

/// 외부 테이블(SERVER·OPTIONS·컬럼 옵션), 하위 파티션의 PARTITION BY·자체 제약·코멘트,
/// 외부 파티션, 하위 파티션 FK (td-export partition.rs·foreign.rs·comment.rs 의 기대값)
#[test]
fn prints_foreign_table_and_partition_variants() {
    let ft = table(json!({
        "name": "ft", "relkind": "foreign",
        "columns": [{ "name": "id", "type": "integer", "notNull": true,
                      "fdwOptions": "\"column_name\" 'remote id'", "comment": "원격 ID\n둘째 줄" }],
        "server": "rsrv",
        "options": "\"schema_name\" 'public', \"table_name\" 'it''s'",
        "comment": "it's"
    }));
    assert_eq!(
        print_table_blocks("s", &ft, &[]),
        (
            lines(&[
                r#"CREATE FOREIGN TABLE "s"."ft" ("#,
                r#"    "id" integer NOT NULL"#,
                r#") SERVER "rsrv" OPTIONS ("schema_name" 'public', "table_name" 'it''s');"#,
                r#"ALTER FOREIGN TABLE "s"."ft" ALTER COLUMN "id" OPTIONS ("column_name" 'remote id');"#,
                r#"COMMENT ON FOREIGN TABLE "s"."ft" IS 'it''s';"#,
                // 리터럴 안의 줄바꿈은 그대로 (형식 명세 §4)
                r#"COMMENT ON COLUMN "s"."ft"."id" IS '원격 ID"#,
                "둘째 줄';",
            ]),
            Vec::new()
        )
    );

    let logs = table(json!({
        "name": "logs", "relkind": "partitioned",
        "columns": [
            { "name": "id", "type": "integer", "notNull": true },
            { "name": "region", "type": "text", "notNull": true }
        ],
        "partitionBy": "LIST (region)",
        "partitions": [
            partition(json!({
                "name": "logs_eu", "of": "logs", "bound": "FOR VALUES IN ('eu')",
                "partitionBy": "RANGE (id)",
                "constraints": [{ "name": "logs_eu_id_check", "kind": "check",
                                  "def": "CHECK ((id > 0))" }],
                "comment": "유럽"
            })),
            partition(json!({
                "name": "logs_us", "of": "logs", "bound": "FOR VALUES IN ('us')",
                "server": "rs", "options": "\"table_name\" 'logs_us'",
                "columnOptions": [{ "column": "id", "options": "\"column_name\" 'remote id'" }],
                "comment": "미국"
            })),
            partition(json!({
                "name": "logs_eu_1", "of": "logs_eu", "bound": "FOR VALUES FROM (1) TO (100)",
                "constraints": [{ "name": "logs_eu_1_id_fkey", "kind": "foreign",
                                  "def": "FOREIGN KEY (id) REFERENCES s.ref(id)",
                                  "deferred": true }]
            }))
        ]
    }));
    assert_eq!(
        print_table_blocks("s", &logs, &[]),
        (
            lines(&[
                r#"CREATE TABLE "s"."logs" ("#,
                r#"    "id" integer NOT NULL,"#,
                r#"    "region" text NOT NULL"#,
                r#") PARTITION BY LIST (region);"#,
                r#"CREATE TABLE "s"."logs_eu" PARTITION OF "s"."logs" FOR VALUES IN ('eu') PARTITION BY RANGE (id);"#,
                r#"ALTER TABLE "s"."logs_eu" ADD CONSTRAINT "logs_eu_id_check" CHECK ((id > 0));"#,
                r#"COMMENT ON TABLE "s"."logs_eu" IS '유럽';"#,
                r#"CREATE FOREIGN TABLE "s"."logs_us" PARTITION OF "s"."logs" FOR VALUES IN ('us') SERVER "rs" OPTIONS ("table_name" 'logs_us');"#,
                r#"ALTER FOREIGN TABLE "s"."logs_us" ALTER COLUMN "id" OPTIONS ("column_name" 'remote id');"#,
                r#"COMMENT ON FOREIGN TABLE "s"."logs_us" IS '미국';"#,
                r#"CREATE TABLE "s"."logs_eu_1" PARTITION OF "s"."logs_eu" FOR VALUES FROM (1) TO (100);"#,
            ]),
            vec![
                r#"ALTER TABLE "s"."logs_eu_1" ADD CONSTRAINT "logs_eu_1_id_fkey" FOREIGN KEY (id) REFERENCES s.ref(id);"#
                    .to_owned()
            ]
        )
    );
}

/// 뷰 옵션·CHECK OPTION·코멘트, MV 옵션 (td-export db_test view_ddl_uses_create_view)
#[test]
fn prints_view_options_and_column_comments() {
    let chk = view(json!({
        "kind": "view", "name": "chk", "options": "security_barrier=true",
        "checkOption": "CASCADED", "body": " SELECT id FROM s2.base WHERE (n > 0)",
        "comment": "검사", "columnComments": [{ "column": "id", "comment": "it's id" }]
    }));
    assert_eq!(
        print_view("s2", &chk),
        lines(&[
            r#"CREATE VIEW "s2"."chk" WITH (security_barrier=true) AS"#,
            " SELECT id FROM s2.base WHERE (n > 0)",
            "WITH CASCADED CHECK OPTION;",
            r#"COMMENT ON VIEW "s2"."chk" IS '검사';"#,
            r#"COMMENT ON COLUMN "s2"."chk"."id" IS 'it''s id';"#,
        ])
    );
    let mv = view(json!({
        "kind": "materialized_view", "name": "mv", "options": "fillfactor=50",
        "body": " SELECT t.id\n   FROM a.t"
    }));
    assert_eq!(
        print_view("a", &mv),
        "CREATE MATERIALIZED VIEW \"a\".\"mv\" WITH (fillfactor=50) AS\n SELECT t.id\n   FROM a.t\nWITH NO DATA;"
    );
}

/// 파싱하지 못한 객체(parseError·rawDdl)는 원문을 그대로 낸다 (MySQL print 와 같은 규칙)
#[test]
fn unparsed_objects_print_raw_ddl() {
    let broken = table(json!({
        "name": "(unknown)", "parseError": "읽지 못함", "rawDdl": "CREATE TABLE \"s\".\"t\" ("
    }));
    assert_eq!(
        print_table_blocks("s", &broken, &[]),
        ("CREATE TABLE \"s\".\"t\" (".to_owned(), Vec::new())
    );
    let v = view(json!({
        "kind": "view", "name": "v", "body": "", "parseError": "x", "rawDdl": "CREATE VIEW x"
    }));
    assert_eq!(print_view("s", &v), "CREATE VIEW x");
    // 왕복 불일치(rawDdl 만 있음)는 모델대로 낸다
    let mismatch = PgView {
        parse_error: None,
        ..v
    };
    assert_eq!(print_view("s", &mismatch), "CREATE VIEW \"s\".\"v\" AS\n;");
}

#[test]
fn object_key_is_case_sensitive() {
    assert_ne!(object_key("table", "Orders"), object_key("table", "orders"));
    assert_eq!(object_key("table", "Orders"), "table:Orders");
    assert_eq!(
        routine_name("sp_cancel_order", &["bigint".into(), "text".into()]),
        "sp_cancel_order(bigint, text)"
    );
    assert_eq!(routine_name("f", &[]), "f()");

    let model = PgSchemaModel {
        tables: vec![
            table(json!({ "name": "Orders" })),
            table(json!({ "name": "orders" })),
        ],
        ..sales_model()
    };
    let printed = print_model(&model);
    assert!(printed["table:Orders"].starts_with("CREATE TABLE \"sales\".\"Orders\" ("));
    assert!(printed["table:orders"].starts_with("CREATE TABLE \"sales\".\"orders\" ("));
    assert_eq!(
        print_object(&model, "table", "Orders"),
        Some(printed["table:Orders"].clone())
    );
}

fn sales_model() -> PgSchemaModel {
    PgSchemaModel {
        dialect: PgDialect::Postgresql,
        name: "sales".into(),
        extensions: vec![from_json(json!({
            "kind": "extension", "name": "citext", "schema": "public", "fidelity": "full"
        }))],
        types: sales_types(),
        sequences: sales_sequences(),
        routines: sales_routines(),
        tables: vec![orders(), payments()],
        views: vec![mv_daily_sales(), v_order_summary()],
        evidence: None,
    }
}

#[test]
fn print_model_and_print_object_agree() {
    let model = sales_model();
    let printed = print_model(&model);
    let keys: Vec<&str> = printed.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "extension:citext",
            "sequence:order_no_seq",
            "sequence:orders_order_id_seq",
            "type:order_status",
            "type:money_amount",
            "function:fn_order_total(bigint)",
            "procedure:sp_cancel_order(bigint, text)",
            "table:orders",
            "table:payments",
            "materialized_view:mv_daily_sales",
            "view:v_order_summary",
        ]
    );
    for (key, text) in &printed {
        let (kind, name) = key.split_once(':').unwrap();
        assert_eq!(
            print_object(&model, kind, name).as_ref(),
            Some(text),
            "{key}"
        );
    }
    // 테이블은 블록 본문 + Foreign Keys 문장들
    let payments = [block("payments").to_owned()]
        .into_iter()
        .chain(foreign_keys("payments"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(printed["table:payments"], payments);
    assert_eq!(printed["table:orders"], block("orders"));
    // 종류가 다르면 없다
    assert_eq!(print_object(&model, "view", "mv_daily_sales"), None);
    assert_eq!(
        print_object(&model, "function", "sp_cancel_order(bigint, text)"),
        None
    );
    assert_eq!(print_object(&model, "index", "ix_orders_pending"), None);
    assert_eq!(print_object(&model, "table", "ORDERS"), None);
}

#[test]
fn model_json_omits_defaults() {
    let model = sales_model();
    let value = serde_json::to_value(&model).unwrap();
    assert_eq!(value["dialect"], "postgresql");
    let text = value.to_string();
    for key in [
        "notNullNoInherit",
        "defaultDeferred",
        "afterTables",
        "notNullName",
        "collation",
        "identity",
        "partitionBy",
        "server",
        "fdwOptions",
        "checkOption",
        "parseError",
        "rawDdl",
        "evidence",
    ] {
        assert!(!text.contains(&format!("\"{key}\"")), "{key}: {text}");
    }
    // deferred 는 참일 때만 쓴다
    let constraints = &value["tables"][1]["constraints"];
    assert_eq!(constraints[0].get("deferred"), None);
    assert_eq!(constraints[1]["deferred"], true);
    assert_eq!(value["views"][0]["kind"], "materialized_view");
    assert_eq!(value["types"][0]["typeKind"], "enum");
    assert_eq!(value["sequences"][1]["ownedBy"]["column"], "order_id");

    // JSON → 모델 → JSON 왕복. 리터럴 kind·dialect 는 그 값만 받는다
    assert_eq!(
        serde_json::from_value::<PgSchemaModel>(value.clone()).unwrap(),
        model
    );
    let mut mysql = value.clone();
    mysql["dialect"] = json!("mysql");
    assert!(serde_json::from_value::<PgSchemaModel>(mysql).is_err());
    let mut table_as_view = value["tables"][0].clone();
    table_as_view["kind"] = json!("view");
    assert!(serde_json::from_value::<PgTable>(table_as_view).is_err());
    let mut bad_relkind = value["tables"][0].clone();
    bad_relkind["relkind"] = json!("view");
    assert!(serde_json::from_value::<PgTable>(bad_relkind).is_err());
}
