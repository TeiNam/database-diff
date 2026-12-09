//! transfer-export.test.ts: 고른 Database 만 담고, 매핑은 논리 키 ref 로 옮기고, 세션·비밀번호 해시는 담지 않는다
mod common;

use std::fs;

use axum::http::StatusCode;
use common::{PASSWORD, all, dms_fixture, insert_user, int, matches, strings};
use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_core::diff::RenameMapping;
use tdm_server::app::ApiError;
use tdm_server::auth::password::hash_password;
use tdm_server::auth::session::create_session;
use tdm_server::db::connection::{Db, open_db};
use tdm_server::json_body::parse_json;
use tdm_server::repos::migrations::delete_migration;
use tdm_server::repos::renames::replace_renames;
use tdm_server::repos::versions::{VersionMeta, get_version_meta};
use tdm_server::services::ingest::{IngestInput, ingest};
use tdm_server::services::migration_service::{MigrationUpload, upload_migration};
use tdm_server::services::transfer::export::export_databases;
use tdm_server::services::transfer::format::{
    COPIED_TABLES, EXCLUDED_TABLES, MappingRef, REF_TABLES, mapping_ref_schema,
};
use tdm_server::services::transfer::refs::collect_mapping_refs;
use tdm_server::time::{iso_from_ms, now_ms};
use tdm_server::validate::safe_parse;
use tempfile::TempDir;

/// 내보낸 파일을 임시 파일로 써서 연 것. 연결을 먼저 닫고 폴더를 지운다 (필드 순서)
struct Opened {
    file: Connection,
    _dir: TempDir,
}

fn open_export(data: &[u8]) -> Opened {
    let dir = TempDir::with_prefix("tdm-export-test-").unwrap();
    let path = dir.path().join("out.tdm");
    fs::write(&path, data).unwrap();
    Opened {
        file: Connection::open(&path).unwrap(),
        _dir: dir,
    }
}

/// 받는 쪽(openBundle)과 같은 검증 스키마로 읽은 ref (zod 출력)
fn refs_of(file: &Connection) -> Value {
    let payloads = strings(file, "SELECT payload FROM transfer_refs ORDER BY id", []);
    let schema = mapping_ref_schema();
    payloads
        .iter()
        .map(|p| safe_parse(&schema, Some(&parse_json(p).unwrap().value)).unwrap())
        .collect()
}

fn count(conn: &Connection, table: &str) -> i64 {
    int(conn, &format!("SELECT count(*) AS n FROM {table}"))
}

fn refs_json(refs: &[MappingRef]) -> Value {
    refs.iter().map(MappingRef::to_json).collect()
}

fn renames(value: Value) -> Vec<RenameMapping> {
    serde_json::from_value(value).unwrap()
}

/// 서버 로컬 시각 (`new Date(2026, 11, 8, 9, 30)`). SQLite 의 utc 변환자가 로컬 시각을 UTC 로 바꾼다
fn local_ms(local: &str) -> i64 {
    let conn = Connection::open_in_memory().unwrap();
    conn.query_row(
        "SELECT CAST(strftime('%s', ?, 'utc') AS INTEGER) * 1000",
        [local],
        |row| row.get(0),
    )
    .unwrap()
}

/// Database A·B(As-Is legacy), C(To-Be newapp). 버전은 모두 admin(id 1)이 올렸다. viewer 는 아무것도 올리지 않았고, 두 계정 모두 세션이 있다
struct Setup {
    db: Db,
    a: VersionMeta,
    b: VersionMeta,
    c: VersionMeta,
}

fn put(conn: &Connection, database_name: &str, schema_name: &str, file: &str) -> VersionMeta {
    let text = dms_fixture(file);
    let input = IngestInput {
        database_name,
        schema_name,
        filename: file,
        text: &text,
        user_id: 1,
        ..IngestInput::default()
    };
    let id = ingest(conn, &input).unwrap().version_id;
    get_version_meta(conn, id).unwrap()
}

/// DMS 매핑을 올리고 그 메타 (`.migration`)
fn upload(conn: &Connection, from: &VersionMeta, to: &VersionMeta) -> Value {
    let source = dms_fixture("mapping.json");
    let input = MigrationUpload {
        from_schema_id: from.schema_id,
        to_schema_id: to.schema_id,
        filename: "mapping.json",
        source: &source,
        user_id: 1,
        ..MigrationUpload::default()
    };
    upload_migration(conn, &input).unwrap()["migration"].clone()
}

fn uid(conn: &Connection, name: &str) -> String {
    strings(conn, "SELECT uid FROM databases WHERE name = ?", [name]).remove(0)
}

fn setup() -> Setup {
    let db = open_db(":memory:").unwrap();
    let (a, b, c) = {
        let conn = db.lock();
        insert_user(&conn, "admin", &hash_password(PASSWORD), "admin");
        let viewer = insert_user(&conn, "viewer", &hash_password(PASSWORD), "viewer");
        create_session(&conn, 1, 60_000, now_ms()).unwrap();
        create_session(&conn, viewer, 60_000, now_ms()).unwrap();
        (
            put(&conn, "A", "legacy", "as-is.sql"),
            put(&conn, "B", "legacy", "as-is.sql"),
            put(&conn, "C", "newapp", "to-be.sql"),
        )
    };
    Setup { db, a, b, c }
}

// describe('Database 내보내기')

/// 고른 Database 만 담고 application_id·형식 번호를 넣는다
#[test]
fn exports_only_chosen_databases_with_application_id_and_format() {
    let s = setup();
    let conn = s.db.lock();
    let now = local_ms("2026-12-08 09:30");
    let data = export_databases(&conn, &[s.a.database_id, s.b.database_id], now)
        .unwrap()
        .data;
    let opened = open_export(&data);
    let file = &opened.file;
    assert_eq!(int(file, "PRAGMA application_id"), 0x5444_4d31);
    assert_eq!(
        int(file, "PRAGMA user_version"),
        int(&conn, "PRAGMA user_version")
    );
    assert_eq!(
        all(file, "SELECT key, value FROM transfer_meta ORDER BY key"),
        json!([
            {"key": "exportedAt", "value": iso_from_ms(now)},
            {"key": "format", "value": "1"},
        ])
    );
    let databases = all(file, "SELECT name, uid FROM databases ORDER BY name");
    let names: Vec<&Value> = databases
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["name"])
        .collect();
    assert_eq!(names, [&json!("A"), &json!("B")]);
    assert_eq!(
        databases,
        all(
            &conn,
            "SELECT name, uid FROM databases WHERE name IN ('A', 'B') ORDER BY name"
        )
    );
    assert_eq!(all(file, "PRAGMA foreign_key_check"), json!([]));
}

/// 세션과 비밀번호 해시를 담지 않는다
#[test]
fn excludes_sessions_and_password_hashes() {
    let s = setup();
    let conn = s.db.lock();
    let hashes = strings(&conn, "SELECT password_hash FROM users", []);
    let data = export_databases(&conn, &[s.a.database_id], now_ms())
        .unwrap()
        .data;
    let opened = open_export(&data);
    let file = &opened.file;
    assert_eq!(count(file, "sessions"), 0);
    assert_eq!(
        all(file, "SELECT username, password_hash, role FROM users"),
        json!([{"username": "admin", "password_hash": "", "role": "viewer"}])
    );
    assert_eq!(
        all(
            file,
            "SELECT id FROM users WHERE id NOT IN (SELECT uploaded_by FROM schema_versions)"
        ),
        json!([])
    );
    // 지운 값이 빈 페이지에도 남지 않는다 (VACUUM). 원본은 바뀌지 않는다
    let leaked: Vec<&String> = hashes
        .iter()
        .filter(|h| data.windows(h.len()).any(|w| w == h.as_bytes()))
        .collect();
    assert!(leaked.is_empty(), "{leaked:?}");
    assert_eq!(count(&conn, "sessions"), 2);
    assert_eq!(
        strings(&conn, "SELECT password_hash FROM users", []),
        hashes
    );
}

/// 다른 Database 로 가는 DMS 매핑은 논리 키 ref 로 담는다
#[test]
fn cross_database_dms_mapping_becomes_a_logical_key_ref() {
    let s = setup();
    let conn = s.db.lock();
    let migration = upload(&conn, &s.a, &s.c);
    let data = export_databases(&conn, &[s.c.database_id], now_ms())
        .unwrap()
        .data;
    let opened = open_export(&data);
    let file = &opened.file;
    assert_eq!(
        refs_of(file),
        json!([{
            "kind": "migration_pair",
            "from": {"dbUid": uid(&conn, "A"), "dbName": "A", "schemaName": "legacy"},
            "to": {"dbUid": uid(&conn, "C"), "dbName": "C", "schemaName": "newapp"},
            "nextRevision": 2,
            "revisions": [{
                "revision": 1, "filename": "mapping.json", "ruleCount": migration["ruleCount"], "note": null,
                "uploadedBy": "admin", "uploadedAt": migration["uploadedAt"], "source": dms_fixture("mapping.json"),
            }],
        }])
    );
    assert_eq!(count(file, "migration_mappings"), 0);
    assert_eq!(count(file, "migration_pairs"), 0);
}

/// rename 매핑은 버전 쌍별 rename_set ref 로 담는다
#[test]
fn rename_mappings_become_rename_set_refs_per_version_pair() {
    let s = setup();
    let conn = s.db.lock();
    let v2 = put(&conn, "A", "legacy", "to-be.sql");
    let saved = renames(json!([
        {"kind": "table", "from": "tb_cust", "to": "customer"},
        {"kind": "column", "table": "customer", "from": "cust_nm", "to": "name"},
    ]));
    replace_renames(&conn, s.a.id, v2.id, &saved, 1).unwrap();
    replace_renames(&conn, v2.id, s.a.id, &[], 1).unwrap(); // 빈 매핑으로 저장한 쌍
    let data = export_databases(&conn, &[s.a.database_id], now_ms())
        .unwrap()
        .data;
    let opened = open_export(&data);
    let file = &opened.file;
    let key = |version_no: i64| json!({"dbUid": uid(&conn, "A"), "dbName": "A", "schemaName": "legacy", "versionNo": version_no});
    assert_eq!(
        refs_of(file),
        json!([
            {
                "kind": "rename_set", "base": key(1), "target": key(2), "mappings": [
                    {"kind": "table", "tableName": null, "oldName": "tb_cust", "newName": "customer", "createdBy": "admin"},
                    {"kind": "column", "tableName": "customer", "oldName": "cust_nm", "newName": "name", "createdBy": "admin"},
                ],
            },
            {"kind": "rename_set", "base": key(2), "target": key(1), "mappings": []},
        ])
    );
    assert_eq!(count(file, "rename_mappings"), 0);
    assert_eq!(count(file, "rename_mapping_sets"), 0);
}

/// 매핑 행만 있는 쌍과 pair·set 행만 있는 쌍을 모두 담는다 (다음 리비전은 pair 행 값, 없으면 max+1)
#[test]
fn collects_pairs_with_only_mapping_rows_and_pairs_with_only_pair_or_set_rows() {
    let s = setup();
    let conn = s.db.lock();
    upload(&conn, &s.a, &s.c);
    let id = |m: Value| m["id"].as_i64().unwrap();
    delete_migration(&conn, id(upload(&conn, &s.a, &s.c))).unwrap(); // A→C: r1 만 남고 다음 번호는 3
    delete_migration(&conn, id(upload(&conn, &s.b, &s.c))).unwrap(); // B→C: 리비전 없이 pair 행만 남는다
    let collected = |ids: &[i64]| refs_json(&collect_mapping_refs(&conn, ids).unwrap());
    let refs = collected(&[s.c.database_id]);
    let expected = json!([
        {"kind": "migration_pair", "from": {"dbName": "A"}, "nextRevision": 3, "revisions": [{"revision": 1}]},
        {"kind": "migration_pair", "from": {"dbName": "B"}, "nextRevision": 2, "revisions": []},
    ]);
    assert!(matches(&refs, &expected), "{refs:#}");
    let refs = collected(&[s.b.database_id]);
    let expected = json!([{"from": {"dbName": "B"}, "to": {"dbName": "C"}}]);
    assert!(matches(&refs, &expected), "{refs:#}");

    conn.execute("DELETE FROM migration_pairs", []).unwrap();
    let v2 = put(&conn, "A", "legacy", "to-be.sql");
    let saved = renames(json!([{"kind": "table", "from": "tb_cust", "to": "customer"}]));
    replace_renames(&conn, s.a.id, v2.id, &saved, 1).unwrap();
    conn.execute("DELETE FROM rename_mapping_sets", []).unwrap();
    let refs = collected(&[s.a.database_id]);
    let expected = json!([
        {"kind": "rename_set", "base": {"versionNo": 1}, "target": {"versionNo": 2}, "mappings": [{"oldName": "tb_cust"}]},
        {"kind": "migration_pair", "from": {"dbName": "A"}, "nextRevision": 2, "revisions": [{"revision": 1}]},
    ]);
    assert!(matches(&refs, &expected), "{refs:#}");
}

/// 파일 이름: Database 하나면 그 이름, 여럿이면 `tdm-{n}db`, 뒤에 서버 로컬 시각
#[test]
fn file_name() {
    let s = setup();
    let conn = s.db.lock();
    let now = local_ms("2026-12-08 09:30"); // 서버 로컬 시각
    let filename = |ids: &[i64]| export_databases(&conn, ids, now).unwrap().filename;
    assert_eq!(filename(&[s.a.database_id]), "A-20261208-0930.tdm");
    assert_eq!(
        filename(&[s.a.database_id, s.b.database_id]),
        "tdm-2db-20261208-0930.tdm"
    );
}

/// 없는 Database id 는 404 (고른 것이 없으면 400)
#[test]
fn missing_database_id_is_404() {
    let s = setup();
    let conn = s.db.lock();
    let status = |ids: &[i64]| match export_databases(&conn, ids, now_ms()) {
        Err(ApiError::App(err)) => err.status,
        other => panic!("AppError 가 아닙니다: {:?}", other.map(|e| e.filename)),
    };
    assert_eq!(status(&[s.a.database_id, 9999]), StatusCode::NOT_FOUND);
    assert_eq!(status(&[]), StatusCode::BAD_REQUEST);
}

/// 테이블 분류가 앱 DB 테이블 전체와 같다
#[test]
fn table_classification_matches_every_app_table() {
    let app = open_db(":memory:").unwrap();
    let tables = strings(
        &app.lock(),
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        [],
    );
    let mut classified: Vec<&str> = [COPIED_TABLES, REF_TABLES, EXCLUDED_TABLES].concat();
    classified.sort_unstable();
    assert_eq!(tables, classified);
}
