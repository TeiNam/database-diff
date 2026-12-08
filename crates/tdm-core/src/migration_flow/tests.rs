//! migration_flow.rs 의 단위 테스트 (TS migration-flow.test.ts 의 경우와 조사 §2.5 위험)
use serde_json::{Value, json};

use super::*;
use crate::dms_mapping::{DmsSelection, ParseDmsOptions, parse_dms_mapping};

type Columns<'a> = &'a [(&'a str, &'a str)];

/// 이름·타입만 담은 모델 (나머지 필드는 비운다)
fn model(tables: &[(&str, Columns)]) -> SchemaModel {
    let tables: Vec<Value> = tables
            .iter()
            .map(|(name, columns)| {
                let columns: Vec<Value> = columns
                    .iter()
                    .map(|(name, r#type)| json!({ "name": name, "type": r#type, "nullable": false, "invisible": false, "autoIncrement": false }))
                    .collect();
                json!({ "kind": "table", "name": name, "columns": columns, "indexes": [], "foreignKeys": [], "checks": [], "options": [], "fidelity": "full" })
            })
            .collect();
    serde_json::from_value(json!({ "name": "s", "tables": tables, "views": [] })).unwrap()
}

// 룰 없는 매핑 (selection 이 비어 있으면 모든 테이블이 대상)
fn no_rules() -> DmsMapping {
    DmsMapping {
        from_schema: "legacy".into(),
        to_schema: None,
        selection: DmsSelection {
            include: vec![],
            exclude: vec![],
        },
        tables: vec![],
        columns: vec![],
        removed_columns: vec![],
        rule_count: 0.0,
    }
}

fn table_rule(rule_id: &str, from: &str, to: &str) -> DmsTableRename {
    DmsTableRename {
        rule_id: rule_id.into(),
        from: from.into(),
        to: to.into(),
    }
}

fn column_rule(rule_id: &str, table: &str, from: &str, to: &str) -> DmsColumnRename {
    DmsColumnRename {
        rule_id: rule_id.into(),
        table: table.into(),
        from: from.into(),
        to: to.into(),
    }
}

/// packages/core/test/fixtures/dms 의 as-is.sql·to-be.sql(이름·타입) 과 mapping.json
fn fixture() -> (SchemaModel, SchemaModel, DmsMapping) {
    let as_is = model(&[
        (
            "tb_cust",
            &[
                ("cust_id", "bigint unsigned"),
                ("cust_nm", "varchar(50)"),
                ("old_addr", "varchar(200)"),
                ("tmp_flag", "char(1)"),
            ],
        ),
        (
            "tb_prm",
            &[
                ("prm_id", "bigint unsigned"),
                ("prm_nm", "varchar(100)"),
                ("max_dc_cnt", "int"),
                ("reg_dt", "datetime"),
            ],
        ),
        (
            "tb_prm_cnd",
            &[
                ("cnd_seq", "int unsigned"),
                ("prm_id", "bigint unsigned"),
                ("cnd_val", "varchar(500)"),
                ("use_yn", "char(1)"),
            ],
        ),
        ("tb_tmp_bak", &[("id", "int")]),
    ]);
    let to_be = model(&[
        (
            "audit_log",
            &[("id", "bigint unsigned"), ("message", "varchar(255)")],
        ),
        (
            "customer",
            &[
                ("customer_id", "bigint unsigned"),
                ("customer_name", "varchar(50)"),
                ("email", "varchar(100)"),
            ],
        ),
        (
            "promotion",
            &[
                ("promotion_id", "bigint unsigned"),
                ("promotion_name", "varchar(100)"),
                ("created_at", "datetime"),
            ],
        ),
        (
            "promotion_condition",
            &[
                ("condition_seq", "int unsigned"),
                ("promotion_id", "bigint unsigned"),
                ("condition_value", "varchar(1000)"),
                ("use_yn", "char(1)"),
            ],
        ),
    ]);
    let text = include_str!("../../../../packages/core/test/fixtures/dms/mapping.json");
    let mapping = parse_dms_mapping(text, &ParseDmsOptions::default())
        .unwrap()
        .mapping;
    (as_is, to_be, mapping)
}

fn table_rows(flow: &MigrationFlow) -> Vec<(Option<&str>, Option<&str>, TableFlowStatus, bool)> {
    flow.tables
        .iter()
        .map(|t| (t.as_is.as_deref(), t.to_be.as_deref(), t.status, t.renamed))
        .collect()
}

fn column_rows_of(row: &TableFlow) -> Vec<(Option<&str>, Option<&str>, ColumnFlowStatus)> {
    row.columns
        .iter()
        .map(|c| (c.as_is.as_deref(), c.to_be.as_deref(), c.status))
        .collect()
}

fn renames(flow: &MigrationFlow, direction: RenameDirection) -> Value {
    serde_json::to_value(flow_rename_mappings(flow, direction).unwrap()).unwrap()
}

// --- migration-flow.test.ts 의 내부 함수(toRenameMappings·toReverseRenameMappings) 경우 ---

/// TS(toRenameMappings): '테이블 rename 과, To-Be 테이블명을 쓴 컬럼 rename (양쪽 모델에 있는 것만)'
#[test]
fn forward_renames_tables_and_columns_with_to_be_table() {
    let (as_is, to_be, mapping) = fixture();
    let flow = build_migration_flow(&as_is, &to_be, &mapping);
    assert_eq!(
        renames(&flow, RenameDirection::Forward),
        json!([
            { "kind": "table", "from": "tb_cust", "to": "customer" },
            { "kind": "column", "table": "customer", "from": "cust_id", "to": "customer_id" },
            { "kind": "column", "table": "customer", "from": "cust_nm", "to": "customer_name" },
            { "kind": "table", "from": "tb_prm", "to": "promotion" },
            { "kind": "column", "table": "promotion", "from": "prm_id", "to": "promotion_id" },
            { "kind": "column", "table": "promotion", "from": "prm_nm", "to": "promotion_name" },
            { "kind": "column", "table": "promotion", "from": "reg_dt", "to": "created_at" },
            { "kind": "table", "from": "tb_prm_cnd", "to": "promotion_condition" },
            { "kind": "column", "table": "promotion_condition", "from": "cnd_seq", "to": "condition_seq" },
            { "kind": "column", "table": "promotion_condition", "from": "prm_id", "to": "promotion_id" },
            { "kind": "column", "table": "promotion_condition", "from": "cnd_val", "to": "condition_value" },
        ])
    );
}

/// TS(toReverseRenameMappings): '정방향 rename 을 뒤집고, 컬럼 매핑의 table 은 역방향 TARGET(As-Is) 테이블명이다'
#[test]
fn reverse_flips_forward_and_uses_as_is_table() {
    let (as_is, to_be, mapping) = fixture();
    let flow = build_migration_flow(&as_is, &to_be, &mapping);
    assert_eq!(
        renames(&flow, RenameDirection::Reverse),
        json!([
            { "kind": "table", "from": "customer", "to": "tb_cust" },
            { "kind": "column", "table": "tb_cust", "from": "customer_id", "to": "cust_id" },
            { "kind": "column", "table": "tb_cust", "from": "customer_name", "to": "cust_nm" },
            { "kind": "table", "from": "promotion", "to": "tb_prm" },
            { "kind": "column", "table": "tb_prm", "from": "promotion_id", "to": "prm_id" },
            { "kind": "column", "table": "tb_prm", "from": "promotion_name", "to": "prm_nm" },
            { "kind": "column", "table": "tb_prm", "from": "created_at", "to": "reg_dt" },
            { "kind": "table", "from": "promotion_condition", "to": "tb_prm_cnd" },
            { "kind": "column", "table": "tb_prm_cnd", "from": "condition_seq", "to": "cnd_seq" },
            { "kind": "column", "table": "tb_prm_cnd", "from": "promotion_id", "to": "prm_id" },
            { "kind": "column", "table": "tb_prm_cnd", "from": "condition_value", "to": "cnd_val" },
        ])
    );
}

/// TS: '전환 표는 ok/same 이지만 rename 매핑은 실제 표기 차이를 낸다'
#[test]
fn case_only_names_pair_but_renames_keep_spelling() {
    let base = model(&[("Orders", &[("id", "int"), ("REG_DT", "int")])]);
    let target = model(&[("orders", &[("id", "int"), ("reg_dt", "int")])]);
    let flow = build_migration_flow(&base, &target, &no_rules());
    assert_eq!(
        table_rows(&flow),
        [(Some("Orders"), Some("orders"), TableFlowStatus::Ok, false)]
    );
    assert_eq!(
        column_rows_of(&flow.tables[0]),
        [
            (Some("id"), Some("id"), ColumnFlowStatus::Same),
            (Some("REG_DT"), Some("reg_dt"), ColumnFlowStatus::Same)
        ]
    );
    assert_eq!(
        renames(&flow, RenameDirection::Forward),
        json!([
            { "kind": "table", "from": "Orders", "to": "orders" },
            { "kind": "column", "table": "orders", "from": "REG_DT", "to": "reg_dt" },
        ])
    );
}

// --- 위험 (조사 §2.5·§5.2) ---

/// 픽스처 전환 표: 행 순서(As-Is → missing-source → unmapped-target)와 컬럼 행 순서
#[test]
fn fixture_rows_follow_ts_order() {
    let (as_is, to_be, mapping) = fixture();
    let flow = build_migration_flow(&as_is, &to_be, &mapping);
    assert_eq!(
        table_rows(&flow),
        [
            (Some("tb_cust"), Some("customer"), TableFlowStatus::Ok, true),
            (Some("tb_prm"), Some("promotion"), TableFlowStatus::Ok, true),
            (
                Some("tb_prm_cnd"),
                Some("promotion_condition"),
                TableFlowStatus::Ok,
                true
            ),
            (Some("tb_tmp_bak"), None, TableFlowStatus::Excluded, false),
            (
                None,
                Some("audit_log"),
                TableFlowStatus::UnmappedTarget,
                false
            ),
        ]
    );
    assert_eq!(
        column_rows_of(&flow.tables[0]),
        [
            (
                Some("cust_id"),
                Some("customer_id"),
                ColumnFlowStatus::Renamed
            ),
            (
                Some("cust_nm"),
                Some("customer_name"),
                ColumnFlowStatus::Renamed
            ),
            (Some("old_addr"), None, ColumnFlowStatus::Removed),
            (Some("tmp_flag"), None, ColumnFlowStatus::Dropped),
            (
                Some("CUST_GRD"),
                Some("customer_grade"),
                ColumnFlowStatus::Missing
            ),
            (None, Some("email"), ColumnFlowStatus::Added),
        ]
    );
    let condition = &flow.tables[2].columns[2];
    assert_eq!(
        (
            condition.as_is_type.as_deref(),
            condition.to_be_type.as_deref()
        ),
        (Some("varchar(500)"), Some("varchar(1000)"))
    );
    assert_eq!(
        (flow.from_schema.as_str(), flow.to_schema.as_deref()),
        ("legacy", Some("newapp"))
    );
}

/// Object.fromEntries: totals 의 키는 상태 목록 순이다. inScope·verified 도 같다
#[test]
fn totals_keys_follow_status_lists() {
    let (as_is, to_be, mapping) = fixture();
    let totals =
        serde_json::to_value(build_migration_flow(&as_is, &to_be, &mapping).totals).unwrap();
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&totals), ["tables", "columns", "inScope", "verified"]);
    assert_eq!(
        keys(&totals["tables"]),
        [
            "ok",
            "conflict",
            "missing-target",
            "missing-source",
            "excluded",
            "unmapped-target"
        ]
    );
    assert_eq!(
        keys(&totals["columns"]),
        [
            "renamed", "same", "conflict", "removed", "added", "dropped", "missing"
        ]
    );
    assert_eq!(
        totals,
        json!({
            "tables": { "ok": 3.0, "conflict": 0.0, "missing-target": 0.0, "missing-source": 0.0, "excluded": 1.0, "unmapped-target": 1.0 },
            "columns": { "renamed": 8.0, "same": 1.0, "conflict": 0.0, "removed": 2.0, "added": 1.0, "dropped": 1.0, "missing": 1.0 },
            "inScope": 3.0,
            "verified": 2.0,
        })
    );
}

/// nameIndex: 정확히 같은 이름을 먼저, 없으면 소문자(Unicode toLowerCase)로 찾는다
#[test]
fn name_index_prefers_exact_name_then_lowercase() {
    let base = model(&[("T1", &[]), ("t1", &[]), ("ÉTÉ", &[])]);
    let target = model(&[("x", &[]), ("T1", &[]), ("été", &[])]);
    let mapping = DmsMapping {
        tables: vec![table_rule("1", "t1", "x")],
        ..no_rules()
    };
    assert_eq!(
        table_rows(&build_migration_flow(&base, &target, &mapping)),
        [
            (Some("T1"), Some("T1"), TableFlowStatus::Ok, false),
            (Some("t1"), Some("x"), TableFlowStatus::Ok, true),
            (Some("ÉTÉ"), Some("été"), TableFlowStatus::Ok, false),
        ]
    );
}

/// 객체 동일성 Map·Set 은 배열 위치다: 같은 이름이 여럿이면 앞의 것만 룰·짝을 받고, 짝이 되지 않은 TARGET 은 unmapped-target 이다
#[test]
fn identity_keys_become_array_positions() {
    let base = model(&[("a", &[("c", "int"), ("c", "int")]), ("a", &[])]);
    let target = model(&[("b", &[("c", "int")]), ("b", &[])]);
    let mapping = DmsMapping {
        tables: vec![table_rule("1", "a", "b")],
        removed_columns: vec![DmsRemovedColumn {
            rule_id: "2".into(),
            table: "a".into(),
            column: "c".into(),
        }],
        ..no_rules()
    };
    let flow = build_migration_flow(&base, &target, &mapping);
    assert_eq!(
        table_rows(&flow),
        [
            (Some("a"), Some("b"), TableFlowStatus::Ok, true),
            (Some("a"), None, TableFlowStatus::MissingTarget, false),
            (None, Some("b"), TableFlowStatus::UnmappedTarget, false),
        ]
    );
    assert_eq!(
        column_rows_of(&flow.tables[0]),
        [
            (Some("c"), None, ColumnFlowStatus::Removed),
            (Some("c"), Some("c"), ColumnFlowStatus::Same)
        ]
    );
}

/// markConflicts: 짝 맞은 행 가운데 toBe 소문자(Unicode)가 같은 것은 충돌이다. 룰 없이 같은 이름으로 이어진 것도 센다
#[test]
fn same_destination_ignoring_unicode_case_is_conflict() {
    let base = model(&[("ÉTAT", &[("x", "int"), ("y", "int")]), ("old", &[])]);
    let target = model(&[("état", &[("Z", "int")])]);
    let mapping = DmsMapping {
        tables: vec![table_rule("1", "old", "ÉTAT")],
        columns: vec![
            column_rule("2", "ÉTAT", "x", "z"),
            column_rule("3", "état", "y", "Z"),
        ],
        ..no_rules()
    };
    let flow = build_migration_flow(&base, &target, &mapping);
    assert_eq!(
        table_rows(&flow),
        [
            (Some("ÉTAT"), Some("état"), TableFlowStatus::Conflict, false),
            (Some("old"), Some("état"), TableFlowStatus::Conflict, true)
        ]
    );
    assert_eq!(
        column_rows_of(&flow.tables[0]),
        [
            (Some("x"), Some("Z"), ColumnFlowStatus::Conflict),
            (Some("y"), Some("Z"), ColumnFlowStatus::Conflict)
        ]
    );
    assert_eq!((flow.totals.in_scope, flow.totals.verified), (2.0, 0.0));
    // 충돌 테이블은 테이블 매핑만 넘긴다
    assert_eq!(
        renames(&flow, RenameDirection::Forward),
        json!([{ "kind": "table", "from": "ÉTAT", "to": "état" }, { "kind": "table", "from": "old", "to": "état" }])
    );
}

/// missing-source: 모델에 없는 As-Is 이름(소문자로 한 번)을 include → tables → columns → removedColumns 순으로 낸다
#[test]
fn missing_source_rows_keep_name_order() {
    let base = model(&[("t", &[])]);
    let target = model(&[("u", &[]), ("t", &[])]);
    let mapping = DmsMapping {
        selection: DmsSelection {
            include: vec!["g%".into(), "Gone".into(), "t".into()],
            exclude: vec![],
        },
        tables: vec![table_rule("1", "gone", "u"), table_rule("2", "lost", "v")],
        columns: vec![
            column_rule("3", "LOST", "a", "b"),
            column_rule("4", "nope", "a", "b"),
        ],
        ..no_rules()
    };
    let flow = build_migration_flow(&base, &target, &mapping);
    assert_eq!(
        table_rows(&flow),
        [
            (Some("t"), Some("t"), TableFlowStatus::Ok, false),
            (
                Some("Gone"),
                Some("u"),
                TableFlowStatus::MissingSource,
                false
            ),
            (
                Some("lost"),
                Some("v"),
                TableFlowStatus::MissingSource,
                false
            ),
            (
                Some("nope"),
                Some("nope"),
                TableFlowStatus::MissingSource,
                false
            ),
        ]
    );
}

/// 키 유무: toSchema 는 빈 문자열이면 없고, 룰 없는 missing-target 행의 toBe 도 없다
#[test]
fn absent_keys_match_ts() {
    let base = model(&[("t", &[])]);
    let flow = build_migration_flow(
        &base,
        &model(&[]),
        &DmsMapping {
            to_schema: Some(String::new()),
            ..no_rules()
        },
    );
    let value = serde_json::to_value(&flow).unwrap();
    assert_eq!(value.get("toSchema"), None);
    assert_eq!(
        value["tables"][0],
        json!({ "asIs": "t", "status": "missing-target", "renamed": false, "columns": [] })
    );
}

/// pairedColumns.overlap: rename 대상이 지워질 컬럼과 같거나, 원래 이름이 To-Be 신규 컬럼과 같으면 allowOverlap
#[test]
fn overlapping_renames_allow_overlap() {
    // t(id,a,b) → t(id,a): a 를 지우고 b 를 a 로
    let as_is = model(&[("t", &[("id", "int"), ("a", "int"), ("b", "int")])]);
    let to_be = model(&[("t", &[("id", "int"), ("a", "int")])]);
    let mapping = DmsMapping {
        columns: vec![column_rule("1", "t", "b", "a")],
        removed_columns: vec![DmsRemovedColumn {
            rule_id: "2".into(),
            table: "t".into(),
            column: "a".into(),
        }],
        ..no_rules()
    };
    let flow = build_migration_flow(&as_is, &to_be, &mapping);
    assert_eq!(
        renames(&flow, RenameDirection::Forward),
        json!([{ "kind": "column", "table": "t", "from": "b", "to": "a", "allowOverlap": true }])
    );
    assert_eq!(
        renames(&flow, RenameDirection::Reverse),
        json!([{ "kind": "column", "table": "t", "from": "a", "to": "b", "allowOverlap": true }])
    );
    // b→c 와 새 b: 원래 이름이 To-Be 신규(added) 컬럼과 같다
    let as_is = model(&[("t", &[("id", "int"), ("b", "int")])]);
    let to_be = model(&[("t", &[("id", "int"), ("c", "int"), ("B", "int")])]);
    let mapping = DmsMapping {
        columns: vec![column_rule("1", "t", "b", "c")],
        ..no_rules()
    };
    let flow = build_migration_flow(&as_is, &to_be, &mapping);
    assert_eq!(
        renames(&flow, RenameDirection::Forward),
        json!([{ "kind": "column", "table": "t", "from": "b", "to": "c", "allowOverlap": true }])
    );
}

/// 범위 밖: ok·conflict 행(과 그 짝 맞은 컬럼)에 asIs·toBe 가 없으면 경계 오류다 (TS 는 `!` 로 있다고 본다)
#[test]
fn rows_without_names_are_outside_domain() {
    let flow = |row: Value| -> MigrationFlow {
        let base = model(&[]);
        let mut value =
            serde_json::to_value(build_migration_flow(&base, &base, &no_rules())).unwrap();
        value["tables"] = json!([row]);
        serde_json::from_value(value).unwrap()
    };
    let outside = Err(CoreError::error(
        "core 인자 JSON 을 읽을 수 없습니다: flowRenameMappings: ok·conflict 행과 그 짝 맞은 컬럼에는 asIs·toBe 가 있어야 합니다",
    ));
    let table = flow(json!({ "toBe": "t", "status": "conflict", "renamed": false, "columns": [] }));
    assert_eq!(
        flow_rename_mappings(&table, RenameDirection::Forward),
        outside
    );
    let column = flow(
        json!({ "asIs": "t", "toBe": "t", "status": "ok", "renamed": false, "columns": [{ "asIs": "a", "status": "same" }] }),
    );
    assert_eq!(
        flow_rename_mappings(&column, RenameDirection::Forward),
        outside
    );
    // 그 밖의 행은 보지 않는다
    let excluded = flow(json!({ "status": "excluded", "renamed": false, "columns": [] }));
    assert_eq!(
        flow_rename_mappings(&excluded, RenameDirection::Forward),
        Ok(vec![])
    );
}

/// 선택 인자 direction 은 없거나 null 이면 forward 다
#[test]
fn dispatch_defaults_direction_to_forward() {
    let base = model(&[("Orders", &[])]);
    let target = model(&[("orders", &[])]);
    let flow = dispatch(
        "buildMigrationFlow",
        &[json!(base), json!(target), json!(no_rules())],
    )
    .unwrap()
    .unwrap();
    let forward = dispatch("flowRenameMappings", &[flow.clone(), json!("forward")]);
    assert_eq!(
        dispatch("flowRenameMappings", std::slice::from_ref(&flow)),
        forward
    );
    assert_eq!(
        dispatch("flowRenameMappings", &[flow.clone(), Value::Null]),
        forward
    );
    assert_eq!(
        forward,
        Some(Ok(
            json!([{ "kind": "table", "from": "Orders", "to": "orders" }])
        ))
    );
    assert_eq!(
        dispatch("flowRenameMappings", &[flow, json!("reverse")]),
        Some(Ok(
            json!([{ "kind": "table", "from": "orders", "to": "Orders" }])
        ))
    );
    assert_eq!(dispatch("other", &[]), None);
}
