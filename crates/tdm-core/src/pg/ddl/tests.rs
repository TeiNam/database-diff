//! PG DDL 시험. 시나리오는 `packages/core/test/fixtures/pg-scenarios/<이름>/` 의 base.sql·target.sql(td-export 형식,
//! 끝 표시가 있으면 complete)·renames.json 으로 만든 DDL 을 expected.sql 과 바이트 비교한다 (MySQL ddl/tests.rs 방식).
//! expected.sql 은 `UPDATE_EXPECTED=1` 로 돌릴 때만 다시 쓴다
use std::fs;

use super::generate_pg_ddl;
use crate::ddl::{Kind, Statement, render_ddl, statement_header};
use crate::diff::{Change, Op, RenameMapping};
use crate::pg::diff::{PgSchemaDiff, PgTableDiff, diff_pg_schemas};
use crate::pg::model::{PgColumn, PgConstraint, PgRoutine, PgSchemaModel, PgTable, PgType, PgView};
use crate::pg::parse::parse_pg_dump;

const ROOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packages/core/test/fixtures/pg-scenarios"
);
const SCENARIO_COUNT: usize = 36;
const MANUAL_HEAD: &str = "-- [수동 확인 필요] ";

fn read(name: &str, file: &str) -> Option<String> {
    fs::read_to_string(format!("{ROOT}/{name}/{file}")).ok()
}

fn model(name: &str, file: &str) -> PgSchemaModel {
    let text = read(name, file).unwrap_or_else(|| panic!("{name}/{file} 없음"));
    let parsed = parse_pg_dump(&text);
    assert!(
        parsed.warnings.is_empty(),
        "{name}/{file}: {:#?}",
        parsed.warnings
    );
    parsed.model
}

fn statements(name: &str) -> Vec<Statement> {
    let renames: Vec<RenameMapping> = read(name, "renames.json")
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap_or_default();
    let diff = diff_pg_schemas(
        &model(name, "base.sql"),
        &model(name, "target.sql"),
        &renames,
    );
    // 무시된 매핑은 그것을 시험하는 rename-conflict-* 시나리오에만 있다
    assert_eq!(
        !diff.ignored_renames.is_empty(),
        name.starts_with("rename-conflict-"),
        "{name}: {:?}",
        diff.ignored_renames
    );
    generate_pg_ddl(&diff)
}

fn find<'a>(stmts: &'a [Statement], sql: &str) -> &'a Statement {
    (stmts.iter())
        .find(|st| st.body.sql.contains(sql))
        .unwrap_or_else(|| panic!("{sql} 없음: {stmts:#?}"))
}

fn is_manual(st: &Statement) -> bool {
    st.body.comment && st.body.sql.starts_with(MANUAL_HEAD)
}

#[test]
fn pg_scenarios_match_expected_sql() {
    let mut names: Vec<String> = fs::read_dir(ROOT)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), SCENARIO_COUNT, "{names:?}");
    let update = std::env::var("UPDATE_EXPECTED").is_ok_and(|v| v == "1");
    let failed: Vec<&String> = (names.iter())
        .filter(|name| {
            let ddl = render_ddl(&statements(name), false);
            if update {
                fs::write(format!("{ROOT}/{name}/expected.sql"), &ddl).unwrap();
            }
            read(name, "expected.sql").as_deref() != Some(ddl.as_str())
        })
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

/// 끝 표시 없는 TARGET 에서는 없어진 컬럼의 DROP 이 수동 확인 + evidenceHold, 끝 표시가 있으면 실행 문장이다
#[test]
fn absence_drop_waits_for_complete_target() {
    let held = statements("drop-column-held");
    let st = find(&held, "DROP COLUMN \"c\"");
    assert!(is_manual(st), "{st:#?}");
    assert_eq!(st.evidence_hold, Some(true));
    assert!(
        st.body
            .sql
            .contains("TARGET 이 완전한 덤프인지 확인할 수 없음: td-export 0.1.59 이하"),
        "{}",
        st.body.sql
    );
    let complete = statements("drop-column-complete");
    let st = find(&complete, "DROP COLUMN \"c\"");
    assert_eq!(st.body.sql, "ALTER TABLE \"s\".\"t\" DROP COLUMN \"c\"");
    assert!(!st.body.comment && st.evidence_hold.is_none());
    assert_eq!(
        (st.object.as_str(), st.kind, st.op),
        ("t", Kind::Table, Op::Modify)
    );
}

/// 따옴표 밖 `\` 가 든 기본값은 수동이고, 같은 타입 변경 묶음(DROP DEFAULT·TYPE·SET DEFAULT)도 수동이다. 묶음 밖 문장은 그대로 실행한다
#[test]
fn backslash_default_holds_its_bundle() {
    let stmts = statements("guard-backslash-in-default");
    for sql in ["DROP DEFAULT", "TYPE bigint", "SET DEFAULT 0 \\! echo x"] {
        let st = find(&stmts, sql);
        assert!(is_manual(st), "{sql}: {st:#?}");
    }
    let add = find(&stmts, "ADD COLUMN \"memo\" text");
    assert!(!add.body.comment, "{add:#?}");
}

#[test]
fn routine_statement_turns_off_body_check() {
    let stmts = statements("function-body-replace");
    let st = find(&stmts, "CREATE OR REPLACE FUNCTION s.f(p integer)");
    assert!(
        st.body
            .sql
            .starts_with("SET check_function_bodies = false;\nCREATE OR REPLACE FUNCTION"),
        "{}",
        st.body.sql
    );
    assert_eq!((st.kind, st.op), (Kind::Function, Op::Modify));
    assert_eq!(st.object, "f(integer)");
}

/// MV 를 만들 때마다(새것·재생성) 인덱스·코멘트 뒤에 따로 된 REFRESH 문장을 낸다
#[test]
fn materialized_views_are_refreshed_after_create() {
    let stmts = statements("mv-recreate-refreshes");
    let refresh = (stmts.iter())
        .filter(|st| st.body.sql.starts_with("REFRESH MATERIALIZED VIEW"))
        .map(|st| (st.object.as_str(), st.kind, st.op))
        .collect::<Vec<_>>();
    assert_eq!(
        refresh,
        [
            ("m", Kind::MaterializedView, Op::Modify),
            ("m2", Kind::MaterializedView, Op::Modify)
        ]
    );
    let at = |sql: &str| stmts.iter().position(|st| st.body.sql.starts_with(sql));
    assert!(at("COMMENT ON MATERIALIZED VIEW") < at("REFRESH MATERIALIZED VIEW \"s\".\"m\""));
}

/// FK 문장은 참조 테이블을 fk_drops·fk_adds 로, 뷰 생성 문장은 읽는 같은 스키마 테이블·뷰를 reads 로 싣는다
#[test]
fn card_metadata_names_referenced_objects() {
    let fk = statements("fk-on-delete-change");
    let drop = find(&fk, "DROP CONSTRAINT \"c_p_id_fkey\"");
    assert_eq!(drop.fk_drops.as_deref(), Some(&["p".to_owned()][..]));
    let add = find(&fk, "ADD CONSTRAINT \"c_p_id_fkey\"");
    assert_eq!(add.fk_adds.as_deref(), Some(&["p".to_owned()][..]));
    let views = statements("view-change-recreates-dependents");
    let create = find(&views, "CREATE VIEW \"s\".\"v2\"");
    assert_eq!(create.reads.as_deref(), Some(&["v1".to_owned()][..]));
}

/// 머리 주석과 JSON 의 PG 종류 글자 (MySQL 종류는 그대로)
#[test]
fn pg_kinds_have_snake_case_names() {
    let kinds = [
        (Kind::Table, "table"),
        (Kind::View, "view"),
        (Kind::Function, "function"),
        (Kind::Procedure, "procedure"),
        (Kind::MaterializedView, "materialized_view"),
        (Kind::Sequence, "sequence"),
        (Kind::Type, "type"),
        (Kind::Extension, "extension"),
    ];
    for (kind, text) in kinds {
        assert_eq!(serde_json::to_value(kind).unwrap(), text);
        assert_eq!(kind.as_str(), text);
        assert_eq!(serde_json::from_value::<Kind>(text.into()).unwrap(), kind);
    }
    assert_eq!(
        statement_header(Op::Modify, Kind::MaterializedView, "m"),
        "-- [~] MATERIALIZED VIEW m"
    );
}

/// PG18 `NOT NULL … NO INHERIT` 변경(T5 의 컬럼 필드 `notNullNoInherit`)은 자동으로 만들지 않는다
#[test]
fn no_inherit_change_is_manual() {
    let base = model("not-null-set-and-drop", "base.sql");
    let target = model("not-null-set-and-drop", "target.sql");
    let diff = diff_pg_schemas(&base, &target, &[]);
    let table = (base.tables.first()).unwrap();
    let column = (table.columns.iter()).find(|c| c.name == "a").unwrap();
    let change = Change {
        op: Op::Modify,
        name: column.name.clone(),
        old_name: None,
        from: Some(column.clone()),
        to: Some(crate::pg::model::PgColumn {
            not_null_no_inherit: true,
            ..column.clone()
        }),
        fields: vec!["notNullNoInherit".to_owned()],
    };
    let tables = vec![PgTableDiff {
        op: Op::Modify,
        name: table.name.clone(),
        old_name: None,
        from: Some(table.clone()),
        to: Some(table.clone()),
        fields: vec![],
        columns: vec![change],
        constraints: vec![],
        indexes: vec![],
        partitions: vec![],
    }];
    let stmts = generate_pg_ddl(&PgSchemaDiff { tables, ..diff });
    let held: Vec<&Statement> = stmts.iter().filter(|st| is_manual(st)).collect();
    assert_eq!(held.len(), 1, "{stmts:#?}");
    assert!(
        held[0]
            .body
            .sql
            .contains("NOT NULL 의 NO INHERIT 변경은 자동으로 만들지 않습니다"),
        "{:#?}",
        held[0]
    );
    assert_eq!(held[0].object, "t");
}

fn position(stmts: &[Statement], sql: &str) -> usize {
    (stmts.iter())
        .position(|st| st.body.sql.contains(sql))
        .unwrap_or_else(|| panic!("{sql} 없음: {stmts:#?}"))
}

/// 일반 컬럼 → 생성 컬럼은 컬럼을 지워야 해서 값을 잃으므로 수동이다 (수정 1차 I1)
#[test]
fn plain_to_generated_column_is_manual() {
    let stmts = statements("generated-from-plain-manual");
    assert_eq!(stmts.len(), 1, "{stmts:#?}");
    assert!(is_manual(&stmts[0]), "{stmts:#?}");
    assert!(
        (stmts[0].body.sql).contains(
            "일반 컬럼을 생성 컬럼으로 바꾸려면 컬럼을 지우고 다시 만들어야 해 지금 값이 사라집니다"
        ),
        "{}",
        stmts[0].body.sql
    );
}

/// PG 가 받아들이는 순서 (수정 1차 I2·I3)
#[test]
fn statements_come_in_an_order_pg_accepts() {
    // 소유를 먼저 풀어야 DROP COLUMN 이 시퀀스를 함께 지우지 않는다
    let s = statements("sequence-owner-moves");
    assert!(position(&s, "OWNED BY NONE") < position(&s, "DROP COLUMN \"old_id\""));
    assert!(position(&s, "ADD COLUMN \"id2\"") < position(&s, "OWNED BY \"s\".\"t\".\"id2\""));
    // 맨 앞 새 라벨은 남아 있는 첫 라벨 앞에 둔다
    let s = statements("enum-add-front-values");
    assert!(position(&s, "ADD VALUE 'w' BEFORE 'a'") < position(&s, "ADD VALUE 'v' AFTER 'w'"));
    // 새 생성식이 쓰는 컬럼을 먼저 더한다
    let s = statements("generated-uses-new-column");
    assert!(position(&s, "ADD COLUMN \"c\"") < position(&s, "DROP COLUMN \"total\""));
    // identity 컬럼의 DROP NOT NULL 은 거부되므로 DROP IDENTITY 가 먼저다
    let s = statements("identity-drop-allows-null");
    assert!(position(&s, "DROP IDENTITY") < position(&s, "DROP NOT NULL"));
}

/// 끝 표시가 없으면 가드 전에 이미 수동인 부재 기반 문장(확장 지우기)에도 evidenceHold 를 단다 (수정 1차 M1)
#[test]
fn held_absence_drop_keeps_evidence_flag() {
    let text = read("extension-add", "target.sql").unwrap();
    let target = parse_pg_dump(&text.replace("/* PostgreSQL database dump complete */", ""));
    let diff = diff_pg_schemas(&model("extension-add", "base.sql"), &target.model, &[]);
    let stmts = generate_pg_ddl(&diff);
    let st = find(&stmts, "DROP EXTENSION \"pg_trgm\"");
    assert!(is_manual(st), "{st:#?}");
    assert_eq!(st.evidence_hold, Some(true), "{st:#?}");
}

/// 원문을 다 읽지 못한 루틴은 안전 검사가 아니라 그 이유로 수동이다 (수정 1차 M2)
#[test]
fn unread_routine_shows_why() {
    let name = "function-body-replace";
    let diff = diff_pg_schemas(&model(name, "base.sql"), &model(name, "target.sql"), &[]);
    let unread = |r: PgRoutine| PgRoutine {
        parse_error: Some("x".to_owned()),
        raw_ddl: Some(r.def.clone()),
        ..r
    };
    let routines = (diff.routines.iter())
        .map(|c| Change {
            to: c.to.clone().map(unread),
            ..c.clone()
        })
        .collect();
    let stmts = generate_pg_ddl(&PgSchemaDiff { routines, ..diff });
    let st = find(&stmts, "CREATE OR REPLACE FUNCTION s.f(p integer)");
    assert!(is_manual(st), "{st:#?}");
    assert!(
        st.body
            .sql
            .contains("td-export 원문을 모델로 다 읽지 못한 객체"),
        "{}",
        st.body.sql
    );
}

/// 그대로인(diff 에 없는) 테이블의 FK 가 바뀌는 키를 참조하면 1단계에서 지우고 11단계에서 다시 더한다 (§8.1-1, T6b).
/// 덤프가 어긋나 TARGET 에 참조 키가 없으면 다시 더하는 문장과 그 묶음은 수동이다
#[test]
fn fk_of_unchanged_table_is_dropped_before_its_key_changes() {
    let name = "fk-from-unchanged-table-rekeyed";
    let s = statements(name);
    let drop = find(
        &s,
        "ALTER TABLE \"s\".\"c\" DROP CONSTRAINT \"c_code_fkey\"",
    );
    let add = find(&s, "ALTER TABLE \"s\".\"c\" ADD CONSTRAINT \"c_code_fkey\"");
    for st in [drop, add] {
        assert!(!st.body.comment, "{st:#?}");
        assert_eq!(
            (st.object.as_str(), st.kind, st.op),
            ("c", Kind::Table, Op::Modify)
        );
    }
    assert_eq!(drop.fk_drops.as_deref(), Some(&["p".to_owned()][..]));
    assert_eq!(add.fk_adds.as_deref(), Some(&["p".to_owned()][..]));
    let key = position(&s, "DROP CONSTRAINT \"p_code_key\"");
    assert!(position(&s, "DROP CONSTRAINT \"c_code_fkey\"") < key);
    assert!(key < position(&s, "ADD CONSTRAINT \"c_code_fkey\""));
    let text = read(name, "target.sql").unwrap();
    let broken = parse_pg_dump(&text.replace("PRIMARY KEY (code)", "PRIMARY KEY (id)"));
    let diff = diff_pg_schemas(&model(name, "base.sql"), &broken.model, &[]);
    let stmts = generate_pg_ddl(&diff);
    for sql in [
        "DROP CONSTRAINT \"c_code_fkey\"",
        "ADD CONSTRAINT \"c_code_fkey\"",
    ] {
        assert!(is_manual(find(&stmts, sql)), "{sql}: {stmts:#?}");
    }
    assert!(
        find(&stmts, "ADD CONSTRAINT \"c_code_fkey\"")
            .body
            .sql
            .contains("참조하는 키가 TARGET 에 없어"),
        "{stmts:#?}"
    );
}

/// 실행 문장(수동 확인이 아닌 것)의 SQL
fn executable(stmts: &[Statement]) -> Vec<&str> {
    (stmts.iter())
        .filter(|st| !st.body.comment)
        .map(|st| st.body.sql.as_str())
        .collect()
}

/// 머리 SET 다섯 줄 + 섹션들 + 끝 표시 (td-export 형식, complete)
fn dump(sections: &str) -> PgSchemaModel {
    unfinished_dump(&format!(
        "{sections}/* PostgreSQL database dump complete */\n"
    ))
}

/// 끝 표시가 없는 덤프 (증거 unknown)
fn unfinished_dump(sections: &str) -> PgSchemaModel {
    let text = format!(
        "/* Database : s */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\nSET search_path = '';\nSET check_function_bodies = false;\nCREATE SCHEMA IF NOT EXISTS \"s\";\n\n{sections}"
    );
    let parsed = parse_pg_dump(&text);
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    parsed.model
}

/// 최종 리뷰 B-C1: PG `.tdm` 가져오기는 모델을 다시 파싱하지 않는다. 모델 글 칸(뷰 본문·컬럼 기본값·CHECK·타입 정의)에 끼운 여분의 문장은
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

/// 최종 리뷰 B-I1 (§8.4): 끝 표시가 있어도(complete) 이름 충돌·매핑 충돌로 무시된 컬럼 매핑의 테이블 문장은 수동이다 —
/// 사용자가 "a 는 b 로 갔다"고 한 값을 DROP COLUMN 이 지우지 않게 한다. 사유 글은 MySQL ddl_guard 와 같다
#[test]
fn ignored_rename_mapping_holds_its_table() {
    let stmts = statements("rename-conflict-holds-table");
    assert!(executable(&stmts).is_empty(), "{stmts:#?}");
    let t = find(&stmts, "ALTER TABLE \"s\".\"t\" DROP COLUMN \"a\"");
    assert!(t.evidence_hold.is_none(), "{t:#?}");
    assert!(
        (t.body.sql).starts_with(
            "-- [수동 확인 필요] t: 컬럼 rename 이름 충돌 — 값 대응을 확인해 직접 작성하세요"
        ),
        "{}",
        t.body.sql
    );
    assert_eq!(
        t.body.notes.as_deref(),
        Some(&["컬럼 rename a→b 이 다른 컬럼 이름과 겹쳐 적용하지 못했습니다".to_owned()][..])
    );
    for sql in ["DROP COLUMN \"c\"", "ADD COLUMN \"b\" integer"] {
        let u = find(&stmts, sql);
        assert!(
            (u.body.sql).starts_with("-- [수동 확인 필요] u: 컬럼 rename 매핑 충돌"),
            "{}",
            u.body.sql
        );
        assert_eq!(u.body.notes.as_ref().map(Vec::len), Some(2), "{u:#?}");
    }
}

/// 최종 리뷰 B-I2: 매핑으로 이름을 바꾼 인덱스의 정의(열·UNIQUE)가 다르면 4단계 RENAME 뒤 8단계에서 새 이름으로 지우고
/// TARGET 정의로 다시 만든다 (MySQL 과 같다). 지우기와 만들기는 한 묶음이다
#[test]
fn renamed_index_with_new_definition_is_recreated() {
    let s = statements("index-rename-redefined");
    assert!(position(&s, "RENAME TO \"ix_new\"") < position(&s, "DROP INDEX \"s\".\"ix_new\""));
    assert!(position(&s, "DROP INDEX \"s\".\"ix_new\"") < position(&s, "CREATE INDEX ix_new"));
    assert!(position(&s, "RENAME TO \"ux_b\"") < position(&s, "DROP INDEX \"s\".\"ux_b\""));
    assert!(position(&s, "DROP INDEX \"s\".\"ux_b\"") < position(&s, "CREATE UNIQUE INDEX ux_b"));
    assert!(executable(&s).len() == s.len(), "{s:#?}");
}

/// 최종 리뷰 B-M7: `'…'` 안에 `\` 가 든 실행 문장(정규식 CHECK 등)은 standard_conforming_strings = off 세션에서 문장 경계가 달라지므로
/// `SET standard_conforming_strings = on;` 머리를 붙여 실행 문장으로 둔다. 루틴 문장은 두 머리다. E'…'·달러 인용·주석 안의 `\` 는 머리가 없다
#[test]
fn backslash_in_standard_string_gets_scs_head() {
    let table = |check: &str| {
        format!("/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"code\" text{check}\n);\n\n\n")
    };
    let routine = |config: &str| {
        format!(
            "/* Extensions, Types, Sequences & Functions */\nCREATE OR REPLACE FUNCTION s.f()\n RETURNS text\n LANGUAGE sql\n{config}AS $function$ SELECT 'a\\b' $function$;\n\n"
        )
    };
    let base = dump(&format!("{}{}", routine(""), table("")));
    let target = dump(&format!(
        "{}{}",
        routine(" SET search_path TO 'a\\b'\n"),
        table(
            ",\n    CONSTRAINT \"t_code_check\" CHECK ((code ~ '^\\d+$'::text)),\n    CONSTRAINT \"t_e_check\" CHECK ((code <> E'\\\\x'::text))"
        )
    ));
    let stmts = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
    assert!(executable(&stmts).len() == stmts.len(), "{stmts:#?}");
    let check = find(&stmts, "t_code_check");
    assert_eq!(
        check.body.sql,
        "SET standard_conforming_strings = on;\nALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_code_check\" CHECK ((code ~ '^\\d+$'::text))"
    );
    assert!(
        find(&stmts, "t_e_check")
            .body
            .sql
            .starts_with("ALTER TABLE")
    );
    let f = find(&stmts, "CREATE OR REPLACE FUNCTION s.f()");
    assert!(
        f.body.sql.starts_with(
            "SET standard_conforming_strings = on;\nSET check_function_bodies = false;\nCREATE OR REPLACE FUNCTION"
        ),
        "{}",
        f.body.sql
    );
}

/// 최종 리뷰 B-M5b: 함수·프로시저를 지우고 다시 만들면 EXECUTE 권한이 처음 상태(PUBLIC 에 EXECUTE)로 돌아간다 — 뷰처럼 알린다
#[test]
fn routine_drop_and_create_warns_about_execute_privileges() {
    let s = statements("function-return-change-drops-first");
    let drop = find(&s, "DROP FUNCTION");
    let notes = drop.body.notes.clone().unwrap_or_default();
    assert!(
        notes.iter().any(|n| n.contains("EXECUTE 권한")),
        "{drop:#?}"
    );
}

fn renames(json: &str) -> Vec<RenameMapping> {
    serde_json::from_str(json).unwrap()
}

/// 최종 리뷰 B-M1: 4단계가 컬럼 이름을 먼저 바꾸므로 생성식을 다시 만드는 DROP COLUMN 은 TARGET 이름이다
#[test]
fn regenerated_column_drops_by_its_new_name() {
    let table = |name: &str, expr: &str| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    \"{name}\" integer GENERATED ALWAYS AS ({expr}) STORED\n);\n\n\n"
        ))
    };
    let mapping = renames(r#"[{"kind":"column","table":"t","from":"total","to":"sum"}]"#);
    let diff = diff_pg_schemas(
        &table("total", "(a * 2)"),
        &table("sum", "(a * 3)"),
        &mapping,
    );
    assert!(
        diff.ignored_renames.is_empty(),
        "{:?}",
        diff.ignored_renames
    );
    let s = generate_pg_ddl(&diff);
    let rename = position(&s, "RENAME COLUMN \"total\" TO \"sum\"");
    assert!(rename < position(&s, "DROP COLUMN \"sum\""), "{s:#?}");
    assert!(
        !(s.iter()).any(|st| st.body.sql.contains("DROP COLUMN \"total\"")),
        "{s:#?}"
    );
}

/// 최종 리뷰 B-M10a: 증거가 complete 가 아니라 이름이 다른 옛 PK·UNIQUE 의 DROP 이 수동이면 같은 테이블의 새 키 ADD 도 수동이다
/// (옛 PK 가 남은 채 새 PK 를 더하면 `multiple primary keys` 로 실패한다). complete 면 둘 다 실행 문장이다
#[test]
fn held_key_drop_holds_its_replacement() {
    let table = |key: &str| {
        format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer NOT NULL,\n    \"b\" integer NOT NULL,\n    {key}\n);\n\n\n"
        )
    };
    let pairs = [
        ("t_pkey", "PRIMARY KEY (a)", "t_pk", "PRIMARY KEY (a, b)"),
        ("uq_a", "UNIQUE (a)", "uq_ab", "UNIQUE (a, b)"),
    ];
    for (old, old_def, new, new_def) in pairs {
        let base = dump(&table(&format!("CONSTRAINT \"{old}\" {old_def}")));
        let key = table(&format!("CONSTRAINT \"{new}\" {new_def}"));
        let drop = format!("DROP CONSTRAINT \"{old}\"");
        let add = format!("ADD CONSTRAINT \"{new}\"");
        let held = generate_pg_ddl(&diff_pg_schemas(&base, &unfinished_dump(&key), &[]));
        for sql in [&drop, &add] {
            assert!(is_manual(find(&held, sql)), "{sql}: {held:#?}");
        }
        let complete = generate_pg_ddl(&diff_pg_schemas(&base, &dump(&key), &[]));
        assert_eq!(executable(&complete).len(), 2, "{complete:#?}");
    }
}

/// 최종 리뷰 B-M10b: 없어진 뷰의 DROP VIEW 가 수동이면 그 뷰가 읽는 테이블의 컬럼 타입 변경·컬럼 지우기도 수동이다
/// (뷰가 남아 있으면 PG 가 `used by a view or rule`·`other objects depend on it` 로 거부한다)
#[test]
fn held_view_drop_holds_column_changes_it_blocks() {
    let table =
        |columns: &str| format!("/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n{columns}\n);\n\n\n");
    let view = "/* Table : v */\nCREATE VIEW \"s\".\"v\" AS\n SELECT a,\n    b\n   FROM s.t;\n\n\n";
    let base = dump(&format!(
        "{}{view}",
        table("    \"a\" integer,\n    \"b\" integer")
    ));
    let retyped = table("    \"a\" bigint,\n    \"b\" integer");
    // 끝 표시가 없으면 DROP VIEW 가 증거 가드로 수동이다
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &unfinished_dump(&retyped), &[]));
    for sql in ["DROP VIEW \"s\".\"v\"", "TYPE bigint"] {
        assert!(is_manual(find(&s, sql)), "{sql}: {s:#?}");
    }
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &dump(&retyped), &[]));
    assert_eq!(executable(&s).len(), 2, "{s:#?}");
    // BASE 뷰를 다 읽지 못해 DROP VIEW 가 수동이면 complete 여도 DROP COLUMN 이 수동이다
    let unread = PgSchemaModel {
        views: (base.views.iter().cloned())
            .map(|v| PgView {
                parse_error: Some("x".to_owned()),
                raw_ddl: Some(format!("CREATE VIEW \"s\".\"v\" AS{};", v.body)),
                body: String::new(),
                ..v
            })
            .collect(),
        ..base.clone()
    };
    let narrowed = dump(&table("    \"a\" integer"));
    let s = generate_pg_ddl(&diff_pg_schemas(&unread, &narrowed, &[]));
    for sql in ["DROP VIEW \"s\".\"v\"", "DROP COLUMN \"b\""] {
        assert!(is_manual(find(&s, sql)), "{sql}: {s:#?}");
    }
}

/// 최종 리뷰 B-M11: relkind·partitionBy 수동 알림이 나온 테이블은 다른 문장(새 하위 파티션 등)도 수동이다
/// (일반 테이블에 `PARTITION OF` 를 하면 `is not partitioned` 로 실패한다)
#[test]
fn table_level_manual_change_holds_the_whole_table() {
    let table = "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" integer NOT NULL,\n    \"d\" date NOT NULL\n)";
    let base = dump(&format!("{table};\n\n\n"));
    let target = dump(&format!(
        "{table} PARTITION BY RANGE (d);\nCREATE TABLE \"s\".\"t_1\" PARTITION OF \"s\".\"t\" FOR VALUES FROM ('2026-01-01') TO ('2026-02-01');\nCREATE INDEX ix_t_d ON s.t USING btree (d);\n\n\n"
    ));
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
    assert!(executable(&s).is_empty(), "{s:#?}");
    for sql in ["PARTITION OF \"s\".\"t\"", "CREATE INDEX ix_t_d"] {
        assert!(is_manual(find(&s, sql)), "{sql}: {s:#?}");
    }
}

/// 최종 리뷰 B-M13: 생성 컬럼이 쓰는 컬럼의 타입 변경은 PG 가 `used by a generated column` 로 거부하므로 수동이다 (같은 타입 변경 묶음도)
#[test]
fn retype_of_column_used_by_generated_column_is_manual() {
    let table = |ty: &str| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" {ty} DEFAULT 0,\n    \"g\" bigint GENERATED ALWAYS AS ((a * 2)) STORED\n);\n\n\n"
        ))
    };
    let s = generate_pg_ddl(&diff_pg_schemas(&table("integer"), &table("bigint"), &[]));
    assert!(executable(&s).is_empty(), "{s:#?}");
    let st = find(&s, "TYPE bigint");
    assert!(st.body.sql.contains("생성 컬럼이 쓰는 컬럼이라"), "{st:#?}");
}

/// 최종 리뷰 B-M9: DEFAULT 없는 NOT NULL 컬럼 더하기(identity·생성 컬럼 아님)에는 행이 있는 테이블에서 실패한다는 알림을 단다
#[test]
fn not_null_column_without_default_warns() {
    let table = |extra: &str| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" integer NOT NULL{extra}\n);\n\n\n"
        ))
    };
    let target = table(concat!(
        ",\n    \"a\" integer NOT NULL",
        ",\n    \"b\" integer NOT NULL DEFAULT 0",
        ",\n    \"c\" bigint NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_c_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1)",
        ",\n    \"d\" integer NOT NULL GENERATED ALWAYS AS ((id * 2)) STORED",
        ",\n    \"e\" integer"
    ));
    let s = generate_pg_ddl(&diff_pg_schemas(&table(""), &target, &[]));
    let notes = |column: &str| {
        find(&s, &format!("ADD COLUMN \"{column}\""))
            .body
            .notes
            .clone()
    };
    let warned = notes("a").unwrap_or_default();
    assert!(
        warned.iter().any(|n| n.contains("행이 있는 테이블")),
        "{warned:?}"
    );
    for column in ["b", "c", "d", "e"] {
        assert_eq!(notes(column), None, "{column}");
    }
}

/// 최종 리뷰 B-M8: numeric scale·시간 정밀도가 줄면 값이 조용히 반올림된다는 알림을 단다. 늘리기와 길이 typmod 좁히기(대입 캐스트가
/// 오류로 멈춘다)에는 달지 않는다
#[test]
fn narrowing_scale_or_precision_warns_about_rounding() {
    let pairs = [
        ("numeric(12,2)", "numeric(12,0)", true),
        ("numeric", "numeric(10,2)", true),
        ("numeric(12,2)[]", "numeric(12,1)[]", true),
        (
            "timestamp(6) without time zone",
            "timestamp(0) without time zone",
            true,
        ),
        ("time with time zone", "time(3) with time zone", true),
        ("interval", "interval(0)", true),
        ("numeric(12,0)", "numeric(12,2)", false),
        ("numeric(12,2)", "numeric(8,2)", false),
        (
            "timestamp(0) without time zone",
            "timestamp without time zone",
            false,
        ),
        ("character varying(20)", "character varying(10)", false),
    ];
    let table = |types: Vec<&str>| {
        let columns: Vec<String> = (types.iter().enumerate())
            .map(|(i, ty)| format!("    \"c{i}\" {ty}"))
            .collect();
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n{}\n);\n\n\n",
            columns.join(",\n")
        ))
    };
    let base = table(pairs.iter().map(|p| p.0).collect());
    let target = table(pairs.iter().map(|p| p.1).collect());
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
    for (i, (from, to, rounds)) in pairs.iter().enumerate() {
        let st = find(&s, &format!("ALTER COLUMN \"c{i}\" TYPE"));
        let notes = st.body.notes.clone().unwrap_or_default();
        let warned = notes.iter().any(|n| n.contains("반올림"));
        assert_eq!(warned, *rounds, "{from} → {to}: {notes:?}");
    }
}

/// 최종 리뷰 B-M6: identity 시퀀스 이름만 다르면(따로 만든 두 DB) 사유가 "읽지 못함" 이 아니라 이름이 다르다는 것이다
#[test]
fn identity_sequence_rename_says_names_differ() {
    let table = |seq: &str| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" bigint NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"{seq}\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1)\n);\n\n\n"
        ))
    };
    let s = generate_pg_ddl(&diff_pg_schemas(
        &table("a_id_seq"),
        &table("t_id_seq"),
        &[],
    ));
    let [st] = s.as_slice() else { panic!("{s:#?}") };
    assert!(is_manual(st), "{st:#?}");
    assert!(
        st.body
            .sql
            .contains("identity 시퀀스 이름이 BASE 와 다릅니다"),
        "{st:#?}"
    );
    let notes = st.body.notes.clone().unwrap_or_default();
    assert!(
        notes.contains(&"시퀀스 \"s\".\"a_id_seq\" → \"s\".\"t_id_seq\"".to_owned()),
        "{notes:?}"
    );
}

/// 타입 섹션 하나 (CREATE 문장들)
fn types_section(statements: &[&str]) -> String {
    format!(
        "/* Extensions, Types, Sequences & Functions */\n{}\n\n",
        statements.join("\n")
    )
}

/// 최종 리뷰 C-M1·B-M3a: 같은 스키마 타입끼리 참조(composite 속성·배열 원소·domain 기반·range subtype)가 있으면 새 타입은 쓰이는
/// 쪽을 먼저 만들고(서버는 PG 객체를 처음 저장한 순서로 넘긴다), 없어진 타입은 쓰는 쪽을 먼저 지운다
#[test]
fn types_follow_their_dependencies() {
    let b = "CREATE TYPE \"s\".\"b\" AS (\"x\" s.c, \"y\" s.d[]);";
    let d = "CREATE DOMAIN \"s\".\"d\" AS s.e;";
    let r = "CREATE TYPE \"s\".\"r\" AS RANGE (SUBTYPE = s.d2, MULTIRANGE_TYPE_NAME = \"s\".\"r_multirange\");";
    let c = "CREATE TYPE \"s\".\"c\" AS ENUM ('k');";
    let e = "CREATE TYPE \"s\".\"e\" AS ENUM ('k');";
    let d2 = "CREATE DOMAIN \"s\".\"d2\" AS integer;";
    let none = dump("");
    let scrambled = dump(&types_section(&[b, d, r, c, e, d2]));
    let s = generate_pg_ddl(&diff_pg_schemas(&none, &scrambled, &[]));
    let made = |name: &str| position(&s, &format!("\"s\".\"{name}\" AS"));
    for (used, user) in [("c", "b"), ("d", "b"), ("e", "d"), ("d2", "r")] {
        assert!(made(used) < made(user), "{used} → {user}: {s:#?}");
    }
    let ordered = dump(&types_section(&[c, e, d, d2, r, b]));
    let s = generate_pg_ddl(&diff_pg_schemas(&ordered, &none, &[]));
    let dropped = |name: &str| position(&s, &format!(" \"s\".\"{name}\""));
    for (used, user) in [("c", "b"), ("d", "b"), ("e", "d"), ("d2", "r")] {
        assert!(dropped(user) < dropped(used), "{user} → {used}: {s:#?}");
    }
}
