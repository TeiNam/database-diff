//! transfer-refs.test.ts: 매핑(rename·DMS)을 논리 키 ref 로 옮기고, 받은 ref 를 대상 id 로 다시 잇는다
mod common;

use std::fs;

use common::{all, dms_fixture, insert_user};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use tdm_core::diff::RenameMapping;
use tdm_server::app::ApiError;
use tdm_server::db::connection::{Db, open_db, with_tx};
use tdm_server::repos::migrations::{delete_migration, get_migration_source, list_migrations};
use tdm_server::repos::renames::{list_renames, replace_renames};
use tdm_server::services::ingest::{IngestInput, ingest};
use tdm_server::services::migration_service::{MigrationUpload, upload_migration};
use tdm_server::services::transfer::bundle::open_bundle;
use tdm_server::services::transfer::export::export_databases;
use tdm_server::services::transfer::format::{MappingRef, MigrationPair, REF_TABLES};
use tdm_server::services::transfer::merge::{MergeIds, SchemaStatus, merge_database};
use tdm_server::services::transfer::refs::{RefReport, apply_mapping_refs, collect_mapping_refs};
use tdm_server::time::now_ms;
use tempfile::TempDir;

fn mapping() -> String {
    dms_fixture("mapping.json")
}

/// 원문(sha256)만 다른 매핑
fn other_mapping() -> String {
    format!("{}\n", mapping())
}

fn renames(value: Value) -> Vec<RenameMapping> {
    serde_json::from_value(value).unwrap()
}

// Database 마다 Schema 가 하나다 (A: legacy, B·C: newapp). 이름으로 찾는다
fn db_id_of(conn: &Connection, db_name: &str) -> i64 {
    conn.query_row("SELECT id FROM databases WHERE name = ?", [db_name], |r| {
        r.get(0)
    })
    .unwrap()
}

fn schema_id_of(conn: &Connection, db_name: &str) -> i64 {
    conn.query_row(
        "SELECT id FROM schemas WHERE database_id = ?",
        [db_id_of(conn, db_name)],
        |r| r.get(0),
    )
    .unwrap()
}

fn version_id_of(conn: &Connection, db_name: &str, version_no: i64) -> i64 {
    conn.query_row(
        "SELECT id FROM schema_versions WHERE schema_id = ? AND version_no = ?",
        (schema_id_of(conn, db_name), version_no),
        |r| r.get(0),
    )
    .unwrap()
}

/// DMS 매핑을 올리고 그 메타 (`.migration`)
fn upload(conn: &Connection, from: &str, to: &str, source: &str) -> Value {
    let input = MigrationUpload {
        from_schema_id: schema_id_of(conn, from),
        to_schema_id: schema_id_of(conn, to),
        filename: "mapping.json",
        source,
        user_id: 1,
        ..MigrationUpload::default()
    };
    upload_migration(conn, &input).unwrap()["migration"].clone()
}

/// 고른 Database 에 걸린 매핑을 논리 키로 본다 — 인스턴스마다 다른 id 없이 원본과 대상을 비교한다
fn refs_of(conn: &Connection, db_names: &[&str]) -> Value {
    let ids: Vec<i64> = db_names.iter().map(|n| db_id_of(conn, n)).collect();
    refs_json(&collect_mapping_refs(conn, &ids).unwrap())
}

fn refs_json(refs: &[MappingRef]) -> Value {
    refs.iter().map(MappingRef::to_json).collect()
}

/// 대상의 매핑 표 전체 (아무것도 쓰지 않았는지 확인)
fn snapshot(conn: &Connection) -> Value {
    REF_TABLES
        .iter()
        .map(|t| {
            (
                t.to_string(),
                all(conn, &format!("SELECT * FROM {t} ORDER BY rowid")),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// 같은 이름 계정이 없으면 가져온 사람(root) — Task 6 의 userIdFor 를 흉내 낸다
fn by_name(tgt: &Connection, username: &str) -> rusqlite::Result<i64> {
    let id = tgt
        .query_row("SELECT id FROM users WHERE username = ?", [username], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(id.unwrap_or(1))
}

/// 원본 Database A(As-Is legacy)·B·C(To-Be newapp), 모두 admin 이 올렸다. 대상 계정: root(id 1, 가져온 사람)·admin(id 2).
/// 대상에는 같은 Schema 이름을 가진 다른 Database 를 먼저 올려 id 가 원본과 어긋나고, uid 를 보지 않으면 엉뚱한 Schema 에 붙게 한다
struct Ctx {
    src: Db,
    tgt: Db,
}

fn put(conn: &Connection, database_name: &str, schema_name: &str, file: &str) {
    let text = dms_fixture(file);
    let input = IngestInput {
        database_name,
        schema_name,
        filename: file,
        text: &text,
        user_id: 1,
        ..IngestInput::default()
    };
    ingest(conn, &input).unwrap();
}

fn setup() -> Ctx {
    let src = open_db(":memory:").unwrap();
    let tgt = open_db(":memory:").unwrap();
    {
        let (s, t) = (src.lock(), tgt.lock());
        insert_user(&s, "admin", "h", "admin");
        insert_user(&t, "root", "h", "admin");
        insert_user(&t, "admin", "h", "admin");
        put(&t, "other", "newapp", "to-be.sql");
        put(&s, "A", "legacy", "as-is.sql");
        put(&s, "B", "newapp", "to-be.sql");
        put(&s, "C", "newapp", "to-be.sql");
    }
    Ctx { src, tgt }
}

impl Ctx {
    /// Task 6 을 흉내 낸다: 고른 Database 를 내보내 대상의 같은 uid Database 에 이어 붙이고(없으면 만든다) 파일의 ref 를 돌려준다
    fn transfer(&self, db_names: &[&str]) -> Vec<MappingRef> {
        let data = {
            let s = self.src.lock();
            let ids: Vec<i64> = db_names.iter().map(|n| db_id_of(&s, n)).collect();
            export_databases(&s, &ids, now_ms()).unwrap().data
        };
        let dir = TempDir::with_prefix("tdm-refs-test-").unwrap();
        let path = dir.path().join("in.tdm");
        fs::write(&path, data).unwrap();
        let bundle = open_bundle(&path).unwrap();
        let t = self.tgt.lock();
        let mut stmt = bundle
            .conn
            .prepare("SELECT id, uid, name, created_at FROM databases ORDER BY id")
            .unwrap();
        let databases: Vec<(i64, String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for (bundle_db_id, uid, name, created_at) in databases {
            let found: Option<i64> = t
                .query_row("SELECT id FROM databases WHERE uid = ?", [&uid], |r| {
                    r.get(0)
                })
                .optional()
                .unwrap();
            let target_db_id = found.unwrap_or_else(|| {
                t.execute(
                    "INSERT INTO databases (uid, name, created_at) VALUES (?, ?, ?)",
                    (&uid, &name, &created_at),
                )
                .unwrap();
                t.last_insert_rowid()
            });
            let ids = MergeIds {
                bundle_db_id,
                target_db_id,
            };
            let mut user_id_for = |username: &str| by_name(&t, username);
            let reports = with_tx(&t, || -> Result<_, ApiError> {
                merge_database(&t, &bundle.conn, ids, &mut user_id_for)
            })
            .unwrap();
            assert!(
                reports.iter().all(|r| r.status != SchemaStatus::Rejected),
                "병합 거부: {reports:?}"
            );
        }
        drop(stmt);
        bundle.refs.clone()
    }

    /// 호출자(Task 6)처럼 트랜잭션 안에서 적용한다 — apply_mapping_refs 가 트랜잭션을 열면 중첩 BEGIN 으로 실패한다
    fn apply(&self, refs: &[MappingRef]) -> RefReport {
        let t = self.tgt.lock();
        let mut user_id_for = |username: &str| by_name(&t, username);
        with_tx(&t, || -> Result<_, ApiError> {
            apply_mapping_refs(&t, refs, &mut user_id_for)
        })
        .unwrap()
    }
}

fn added(n: usize) -> RefReport {
    RefReport {
        added: n,
        ..RefReport::default()
    }
}

fn dms_of(conn: &Connection, from: &str, to: &str) -> Vec<(i64, String)> {
    list_migrations(conn, schema_id_of(conn, from), schema_id_of(conn, to))
        .unwrap()
        .iter()
        .map(|m| (m.revision, get_migration_source(conn, m.id).unwrap().text))
        .collect()
}

// describe('매핑 ref 적용')

/// 같은 파일 안 Database 끼리의 DMS 매핑이 이어진다
#[test]
fn dms_mapping_between_databases_in_the_same_file_is_relinked() {
    let ctx = setup();
    upload(&ctx.src.lock(), "A", "B", &mapping());
    assert_eq!(ctx.apply(&ctx.transfer(&["A", "B"])), added(1));
    let t = ctx.tgt.lock();
    assert_eq!(dms_of(&t, "A", "B"), [(1, mapping())]);
    // 리비전 번호·올린 사람·시각·다음 번호까지 원본과 같다
    assert_eq!(
        refs_of(&t, &["A", "B"]),
        refs_of(&ctx.src.lock(), &["A", "B"])
    );
}

/// 대상 리비전 뒤의 새 리비전만 붙인다
#[test]
fn only_revisions_after_the_target_are_appended() {
    let ctx = setup();
    upload(&ctx.src.lock(), "A", "B", &mapping());
    ctx.apply(&ctx.transfer(&["A", "B"]));
    upload(&ctx.src.lock(), "A", "B", &other_mapping());
    assert_eq!(ctx.apply(&ctx.transfer(&["A", "B"])), added(1));
    assert_eq!(
        refs_of(&ctx.tgt.lock(), &["A", "B"]),
        refs_of(&ctx.src.lock(), &["A", "B"])
    );
}

/// 하나만 가져와도 대상에 상대가 있으면 다시 잇는다
#[test]
fn single_database_relinks_when_the_counterpart_exists() {
    let ctx = setup();
    ctx.apply(&ctx.transfer(&["A"]));
    upload(&ctx.src.lock(), "A", "C", &mapping());
    assert_eq!(ctx.apply(&ctx.transfer(&["C"])), added(1));
    assert_eq!(
        refs_of(&ctx.tgt.lock(), &["A", "C"]),
        refs_of(&ctx.src.lock(), &["A", "C"])
    );
}

/// 상대가 없으면 매핑만 빠진다
#[test]
fn mappings_are_dropped_without_the_counterpart() {
    let ctx = setup();
    {
        let s = ctx.src.lock();
        upload(&s, "A", "C", &mapping());
        let saved = renames(json!([{"kind": "table", "from": "tb_cust", "to": "customer"}]));
        replace_renames(
            &s,
            version_id_of(&s, "A", 1),
            version_id_of(&s, "C", 1),
            &saved,
            1,
        )
        .unwrap();
    }
    let expected = RefReport {
        dropped: vec![
            "`A › legacy v1` ↔ `C › newapp v1` rename 매핑".into(),
            "`A › legacy` → `C › newapp` DMS 매핑".into(),
        ],
        ..RefReport::default()
    };
    assert_eq!(ctx.apply(&ctx.transfer(&["C"])), expected);
    let t = ctx.tgt.lock();
    version_id_of(&t, "C", 1); // Database 는 가져왔다
    let rows: Vec<Value> = snapshot(&t)
        .as_object()
        .unwrap()
        .values()
        .flat_map(|rows| rows.as_array().unwrap().clone())
        .collect();
    assert_eq!(rows, Vec::<Value>::new());
}

/// rename 매핑: 대상에 set 이 없을 때만 받는다
#[test]
fn rename_set_is_taken_only_when_the_target_has_none() {
    let ctx = setup();
    {
        let s = ctx.src.lock();
        let text = dms_fixture("to-be.sql");
        let input = IngestInput {
            database_name: "A",
            schema_name: "legacy",
            filename: "to-be.sql",
            text: &text,
            user_id: 1,
            ..IngestInput::default()
        };
        ingest(&s, &input).unwrap(); // A v2
    }
    ctx.apply(&ctx.transfer(&["A"])); // 대상에 v1·v2 가 생겼고 그 쌍의 set 은 없다
    let saved = renames(json!([
        {"kind": "table", "from": "tb_cust", "to": "customer"},
        {"kind": "column", "table": "customer", "from": "cust_nm", "to": "name"},
    ]));
    {
        let s = ctx.src.lock();
        replace_renames(
            &s,
            version_id_of(&s, "A", 1),
            version_id_of(&s, "A", 2),
            &saved,
            1,
        )
        .unwrap();
    }
    let refs = ctx.transfer(&["A"]);
    assert_eq!(ctx.apply(&refs), added(1));
    assert_eq!(
        refs_of(&ctx.tgt.lock(), &["A"]),
        refs_of(&ctx.src.lock(), &["A"])
    );

    let (v1, v2) = {
        let t = ctx.tgt.lock();
        (version_id_of(&t, "A", 1), version_id_of(&t, "A", 2))
    };
    let reversed: Vec<RenameMapping> = saved.iter().rev().cloned().collect();
    replace_renames(&ctx.tgt.lock(), v1, v2, &reversed, 1).unwrap(); // 순서·만든 사람(root)만 다르면 같은 매핑이다
    assert_eq!(ctx.apply(&refs), RefReport::default());
    replace_renames(&ctx.tgt.lock(), v1, v2, &[], 1).unwrap(); // 대상은 빈 목록으로 저장했다
    let warned = RefReport {
        warnings: vec![
            "`A › legacy v1` ↔ `A › legacy v2` 의 rename 매핑이 서로 달라 이 서버의 것을 유지했습니다"
                .into(),
        ],
        ..RefReport::default()
    };
    assert_eq!(ctx.apply(&refs), warned);
    assert_eq!(list_renames(&ctx.tgt.lock(), v1, v2).unwrap(), []);
}

/// DMS 이력이 갈라지면 거부한다
#[test]
fn diverged_dms_history_is_rejected() {
    let ctx = setup();
    ctx.apply(&ctx.transfer(&["A", "C"]));
    upload(&ctx.tgt.lock(), "A", "C", &mapping()); // 대상 r1 (원문 X)
    upload(&ctx.src.lock(), "A", "C", &other_mapping()); // 파일 r1 (원문 Y)
    let before = snapshot(&ctx.tgt.lock());
    let refs = ctx.transfer(&["A", "C"]);
    let expected = RefReport {
        rejections: vec!["`A › legacy` → `C › newapp` DMS 매핑 이력이 갈라졌습니다".into()],
        ..RefReport::default()
    };
    assert_eq!(ctx.apply(&refs), expected);
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
}

/// DMS 리비전도 지운 번호를 되살리지 않는다
#[test]
fn deleted_dms_revision_numbers_are_not_resurrected() {
    let ctx = setup();
    upload(&ctx.src.lock(), "A", "C", &mapping());
    upload(&ctx.src.lock(), "A", "C", &other_mapping());
    let refs = ctx.transfer(&["A", "C"]);
    ctx.apply(&refs);
    {
        let t = ctx.tgt.lock();
        let r2 = list_migrations(&t, schema_id_of(&t, "A"), schema_id_of(&t, "C")).unwrap()[0].id; // 최신이 먼저 온다
        delete_migration(&t, r2).unwrap();
    }
    let before = snapshot(&ctx.tgt.lock());
    let rejected = RefReport {
        rejections: vec![
            "`A › legacy` → `C › newapp` DMS 매핑에서 지운 리비전 r2 을 되살리지 않습니다".into(),
        ],
        ..RefReport::default()
    };
    assert_eq!(ctx.apply(&refs), rejected);
    // 파일의 리비전 배열 순서가 바뀌어도 같은 판정이다
    let reversed: Vec<MappingRef> = refs
        .iter()
        .cloned()
        .map(|r| match r {
            MappingRef::MigrationPair(p) => MappingRef::MigrationPair(MigrationPair {
                revisions: p.revisions.iter().rev().cloned().collect(),
                ..p
            }),
            other => other,
        })
        .collect();
    assert_eq!(ctx.apply(&reversed), rejected);
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
}

/// DMS 파일이 뒤처졌으면 아무것도 붙이지 않고 거부하지 않는다
#[test]
fn stale_dms_file_appends_nothing_and_is_not_rejected() {
    let ctx = setup();
    upload(&ctx.src.lock(), "A", "C", &mapping());
    let old = ctx.transfer(&["A", "C"]);
    assert_eq!(ctx.apply(&old), added(1));
    assert_eq!(ctx.apply(&old), RefReport::default()); // 같은 파일
    upload(&ctx.tgt.lock(), "A", "C", &other_mapping()); // 대상에만 올린 r2
    let before = snapshot(&ctx.tgt.lock());
    assert_eq!(ctx.apply(&old), RefReport::default());
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
}

/// 리비전을 모두 지운 쌍도 다음 번호를 옮긴다
#[test]
fn pairs_without_revisions_carry_the_next_number() {
    let ctx = setup();
    {
        let s = ctx.src.lock();
        let id = upload(&s, "A", "C", &mapping())["id"].as_i64().unwrap();
        delete_migration(&s, id).unwrap(); // 원본에는 pair 행(다음 번호 2)만 남는다
    }
    assert_eq!(ctx.apply(&ctx.transfer(&["A", "C"])), added(1));
    assert_eq!(
        refs_of(&ctx.tgt.lock(), &["A", "C"]),
        refs_of(&ctx.src.lock(), &["A", "C"])
    );
    assert_eq!(upload(&ctx.tgt.lock(), "A", "C", &mapping())["revision"], 2);
}
