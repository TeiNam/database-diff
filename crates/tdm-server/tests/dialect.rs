//! PostgreSQL 지원 Task 8 — dialect 배관: 011 마이그레이션, 응답의 `dialect` 키(PG 일 때만), 받지 않는 PG 정의서와 dialect 가 섞이는 요청의 400,
//! `.tdm` 의 dialect 왕복. PG 정의서 저장은 아직 막혀 있어(다음 단계) PG Database·버전은 MySQL 정의서를 올린 뒤 dialect 열을 직접 바꿔 만든다
mod common;
#[path = "golden/replay.rs"]
mod replay;
// transfer_import 시험의 고정물을 함께 쓴다 (안 쓰는 도우미가 있다)
#[allow(dead_code)]
#[path = "transfer_import/support.rs"]
mod support;

use std::fs;
use std::path::Path;

use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_core::dialect::{Dialect, DumpKind, rejection};
use tdm_server::app::ApiError;
use tdm_server::db::connection::open_db;
use tdm_server::repos::catalog::{ensure_database, get_tree};
use tdm_server::services::ingest::{IngestInput, ingest};
use tdm_server::services::transfer::crypto::decrypt_bundle;
use tdm_server::services::transfer::import::{ImportOptions, import_bundle};
use tempfile::TempDir;

use common::{LoggedIn, Res, dms_fixture, insert_user, int, logged_in_app, strings};

const PG_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/pg/td-export-0.1.59/pg17/v1"
);
const PG_SQL: &str = "public(127.0.0.1_55417@shop).sql";
const PG_MD: &str = "public(127.0.0.1_55417@shop).md";
const PG_CROSS_SCHEMA: &str = "sales(127.0.0.1_55417@shop).cross-schema-fk.sql";
/// td-export 0.1.44–0.1.52 PG 헤더: SET 이 두 줄이고 라벨이 `Types & Sequences` 다
const PG_LEGACY: &str = "/* Database : public */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\n\n/* Types & Sequences */\nCREATE SEQUENCE \"public\".\"s\";\n";
const PG_NOT_YET: &str = "PostgreSQL 정의서 저장은 다음 단계에서 켭니다";
const PG_DATABASE: &str =
    "이 Database 는 PostgreSQL 입니다 — MySQL 정의서는 다른 Database 에 올리세요";
const MYSQL_DATABASE: &str =
    "이 Database 는 MySQL 입니다 — PostgreSQL 정의서는 다른 Database 에 올리세요";
const CROSS_DIFF: &str = "MySQL 버전과 PostgreSQL 버전은 비교할 수 없습니다";
const ALTER_MYSQL_ONLY: &str = "ALTER 적용은 MySQL 버전에서만 할 수 있습니다";
const DMS_MYSQL_ONLY: &str = "DMS 전환 매핑은 MySQL 스키마에서만 쓸 수 있습니다";
const INVALID: &str = "입력값이 올바르지 않습니다";

fn pg_text(name: &str) -> String {
    fs::read_to_string(Path::new(PG_DIR).join(name)).unwrap()
}

/// 정의서를 그 Database·Schema 에 admin(id 1) 으로 올린 버전 id
fn put(conn: &Connection, database_name: &str, schema_name: &str, text: &str) -> i64 {
    let filename = format!("{schema_name}.sql");
    let input = IngestInput {
        database_name,
        schema_name,
        filename: &filename,
        text,
        user_id: 1,
        ..IngestInput::default()
    };
    ingest(conn, &input).unwrap().version_id
}

/// 거부된 업로드의 (상태, 문구)
fn rejected(conn: &Connection, database_name: &str, filename: &str, text: &str) -> (u16, String) {
    let input = IngestInput {
        database_name,
        schema_name: "public",
        filename,
        text,
        user_id: 1,
        ..IngestInput::default()
    };
    match ingest(conn, &input) {
        Err(ApiError::App(e)) => (e.status.as_u16(), e.message),
        other => panic!("AppError 여야 한다: {:?}", other.map(|r| r.status)),
    }
}

/// PG 정의서 저장은 다음 단계에서 켜므로 행을 바꿔 PG Database 를 만든다
fn make_pg(conn: &Connection, database_name: &str) {
    conn.execute(
        "UPDATE databases SET dialect = 'postgresql' WHERE name = ?",
        [database_name],
    )
    .unwrap();
}

fn dialects(conn: &Connection) -> Vec<String> {
    strings(
        conn,
        "SELECT name || ':' || dialect FROM databases ORDER BY name",
        [],
    )
}

fn schema_id_of(conn: &Connection, version_id: i64) -> i64 {
    conn.query_row(
        "SELECT schema_id FROM schema_versions WHERE id = ?",
        [version_id],
        |r| r.get(0),
    )
    .unwrap()
}

async fn get(s: &LoggedIn, url: &str) -> Res {
    s.t.inject("GET", url).logged_in(&s.viewer).send().await
}

async fn send(s: &LoggedIn, method: &str, url: &str, body: Value) -> Res {
    s.t.inject(method, url)
        .logged_in(&s.admin)
        .json(body)
        .send()
        .await
}

/// 업로드 하나의 파일별 결과
async fn upload(s: &LoggedIn, database_name: &str, filename: &str, text: &str) -> Value {
    let meta =
        json!([{"filename": filename, "databaseName": database_name, "schemaName": "public"}]);
    let res =
        s.t.inject("POST", "/api/uploads")
            .logged_in(&s.admin)
            .multipart(
                &[("meta", &meta.to_string())],
                &[(filename, text.as_bytes())],
            )
            .send()
            .await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()["results"][0].clone()
}

fn error_of(res: &Res) -> (u16, Value) {
    (res.status, res.json()["error"].clone())
}

/// MySQL 버전 하나(Database `my`)와 PG 로 바꾼 버전 하나(Database `pg`): (my, pg)
async fn mixed() -> (LoggedIn, i64, i64) {
    let s = logged_in_app().await;
    let (my, pg) = {
        let conn = s.t.ctx.db.lock();
        let my = put(&conn, "my", "legacy", &dms_fixture("as-is.sql"));
        let pg = put(&conn, "pg", "newapp", &dms_fixture("to-be.sql"));
        make_pg(&conn, "pg");
        (my, pg)
    };
    (s, my, pg)
}

/// 옛 v10 DB(골든 G1)를 열면 Database 는 모두 mysql 이고, objects 는 id 를 지킨 채 PG 객체 종류를 받는다
#[test]
fn migration_011_adds_dialect_default_mysql() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("tdm.db");
    fs::copy(replay::golden_path("g1-tdm.sqlite"), &path).unwrap();
    let g1 = replay::g1_original();
    assert_eq!(int(&g1, "PRAGMA user_version"), 10);
    let objects_sql = "SELECT id || ':' || schema_id || ':' || kind || ':' || name || ':' || next_revision_no FROM objects ORDER BY id";
    let objects = strings(&g1, objects_sql, []);
    let database_count = int(&g1, "SELECT count(*) FROM databases");
    assert!(database_count > 1 && objects.len() > 1);

    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(int(&conn, "PRAGMA user_version"), 11);
    assert_eq!(
        strings(&conn, "SELECT DISTINCT dialect FROM databases", []),
        ["mysql"]
    );
    assert_eq!(int(&conn, "SELECT count(*) FROM databases"), database_count);
    assert_eq!(strings(&conn, objects_sql, []), objects);
    assert!(
        !conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );

    let schema_id = int(&conn, "SELECT min(id) FROM schemas");
    for kind in ["materialized_view", "sequence", "type", "extension"] {
        conn.execute(
            "INSERT INTO objects (schema_id, kind, name) VALUES (?, ?, 'pg_object')",
            (schema_id, kind),
        )
        .unwrap();
    }
    let bad_kind = conn.execute(
        "INSERT INTO objects (schema_id, kind, name) VALUES (?, 'trigger', 'x')",
        [schema_id],
    );
    assert!(bad_kind.is_err());
    assert!(
        conn.execute("UPDATE databases SET dialect = 'oracle'", [])
            .is_err()
    );
    conn.execute(
        "INSERT INTO databases (uid, name, created_at) VALUES (lower(hex(randomblob(16))), 'new', '2026-12-10T00:00:00.000Z')",
        [],
    )
    .unwrap();
    assert_eq!(
        strings(
            &conn,
            "SELECT dialect FROM databases WHERE name = 'new'",
            []
        ),
        ["mysql"]
    );
}

/// MySQL Database·버전의 응답에는 dialect 키가 없다 (지금 응답 그대로)
#[tokio::test]
async fn tree_and_meta_have_no_dialect_key_for_mysql() {
    let s = logged_in_app().await;
    let (a, b) = {
        let conn = s.t.ctx.db.lock();
        let a = put(&conn, "db", "legacy", &dms_fixture("as-is.sql"));
        let b = put(&conn, "db", "newapp", &dms_fixture("to-be.sql"));
        (a, b)
    };
    let tree = get(&s, "/api/tree").await.json();
    assert_eq!(tree[0]["name"], "db");
    assert!(tree[0].get("dialect").is_none(), "{tree}");
    let detail = get(&s, &format!("/api/versions/{a}")).await.json();
    assert!(detail["version"].get("dialect").is_none(), "{detail}");
    let schema_id = &detail["version"]["schemaId"];
    let list = get(&s, &format!("/api/schemas/{schema_id}/versions"))
        .await
        .json();
    assert!(list[0].get("dialect").is_none(), "{list}");
    let diff = get(&s, &format!("/api/diff?base={a}&target={b}")).await;
    assert_eq!(diff.status, 200, "{}", diff.text());
    let diff = diff.json();
    assert!(diff["base"].get("dialect").is_none() && diff["target"].get("dialect").is_none());
    let created = send(&s, "POST", "/api/databases", json!({"name": "new"})).await;
    assert_eq!(created.status, 201);
    assert!(created.json().get("dialect").is_none());
}

/// PG Database(행을 직접 바꿔 만든다)는 트리·버전 메타에 `dialect: "postgresql"` 이 붙는다
#[tokio::test]
async fn pg_dialect_database_shows_dialect() {
    let (s, my, pg) = mixed().await;
    let tree = get(&s, "/api/tree").await.json();
    let names: Vec<(&Value, Option<&Value>)> = tree
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (&d["name"], d.get("dialect")))
        .collect();
    assert_eq!(
        names,
        [
            (&json!("my"), None),
            (&json!("pg"), Some(&json!("postgresql")))
        ]
    );
    let detail = get(&s, &format!("/api/versions/{pg}")).await.json();
    assert_eq!(detail["version"]["dialect"], "postgresql");
    let schema_id = schema_id_of(&s.t.ctx.db.lock(), pg);
    let list = get(&s, &format!("/api/schemas/{schema_id}/versions"))
        .await
        .json();
    assert_eq!(list[0]["dialect"], "postgresql");
    let mysql = get(&s, &format!("/api/versions/{my}")).await.json();
    assert!(mysql["version"].get("dialect").is_none());
}

/// 0.1.53 이하 PG SQL·cross-schema FK 파일·PG Markdown 은 400 과 그 이유로 거부하고 아무것도 만들지 않는다
#[tokio::test]
async fn rejects_legacy_cross_schema_and_markdown_pg_files() {
    let s = logged_in_app().await;
    let cases = [
        (
            PG_CROSS_SCHEMA,
            pg_text(PG_CROSS_SCHEMA),
            DumpKind::PgCrossSchema,
        ),
        (PG_MD, pg_text(PG_MD), DumpKind::PgMarkdown),
        (PG_SQL, PG_LEGACY.to_owned(), DumpKind::PgLegacy),
    ];
    for (filename, text, kind) in &cases {
        let message = rejection(*kind).unwrap();
        let got = rejected(&s.t.ctx.db.lock(), "pg-shop", filename, text);
        assert_eq!(got, (400, message.to_owned()), "{filename}");
        let result = upload(&s, "pg-shop", filename, text).await;
        assert_eq!(
            (&result["status"], &result["message"]),
            (&json!("error"), &json!(message)),
            "{filename}"
        );
    }
    assert_eq!(s.t.count("SELECT count(*) FROM databases"), 0);
}

/// td-export 0.1.54+ PG SQL 은 알아보지만 저장은 다음 단계에서 켠다 (지금은 400)
#[tokio::test]
async fn pg_sql_upload_waits_for_the_next_step() {
    let s = logged_in_app().await;
    let text = pg_text(PG_SQL);
    let got = rejected(&s.t.ctx.db.lock(), "pg-shop", PG_SQL, &text);
    assert_eq!(got, (400, PG_NOT_YET.to_owned()));
    let result = upload(&s, "pg-shop", PG_SQL, &text).await;
    assert_eq!(result["message"], PG_NOT_YET);
    assert_eq!(s.t.count("SELECT count(*) FROM databases"), 0);
}

/// POST 로 만든 PG Database 에 MySQL 정의서를 올리면 400 이고 버전·Schema 를 만들지 않는다.
/// 반대쪽(MySQL Database 에 PG 정의서)은 PG 저장을 켜기 전이라 ensure_database 로 본다
#[tokio::test]
async fn rejects_dialect_mismatch_upload() {
    let s = logged_in_app().await;
    let body = json!({"name": "pg", "dialect": "postgresql"});
    let created = send(&s, "POST", "/api/databases", body).await;
    assert_eq!(created.status, 201, "{}", created.text());
    let created = created.json();
    assert_eq!(created["dialect"], "postgresql");
    let result = upload(&s, "pg", "as-is.sql", &dms_fixture("as-is.sql")).await;
    assert_eq!(
        (&result["status"], &result["message"]),
        (&json!("error"), &json!(PG_DATABASE))
    );
    assert_eq!(s.t.count("SELECT count(*) FROM schemas"), 0);
    assert_eq!(s.t.count("SELECT count(*) FROM schema_versions"), 0);

    let conn = s.t.ctx.db.lock();
    put(&conn, "my", "legacy", &dms_fixture("as-is.sql"));
    let mismatch = match ensure_database(&conn, "my", Dialect::Postgresql) {
        Err(ApiError::App(e)) => (e.status.as_u16(), e.message),
        other => panic!("AppError 여야 한다: {:?}", other.map_err(|e| e.to_string())),
    };
    assert_eq!(mismatch, (400, MYSQL_DATABASE.to_owned()));
    let pg_id = ensure_database(&conn, "pg", Dialect::Postgresql).unwrap();
    assert_eq!(json!(pg_id), created["id"]);
    assert_eq!(dialects(&conn), ["my:mysql", "pg:postgresql"]);
}

/// MySQL 버전과 PG 버전은 비교하지 않고, 이름 바꾸기도 저장하지 않는다 (어느 쪽이 BASE 든)
#[tokio::test]
async fn rejects_cross_dialect_diff() {
    let (s, my, pg) = mixed().await;
    for (base, target) in [(my, pg), (pg, my)] {
        let diff = get(&s, &format!("/api/diff?base={base}&target={target}")).await;
        assert_eq!(error_of(&diff), (400, json!(CROSS_DIFF)));
        let body = json!({"base": base, "target": target, "renames": []});
        let saved = send(&s, "PUT", "/api/diff/renames", body).await;
        assert_eq!(error_of(&saved), (400, json!(CROSS_DIFF)));
    }
    assert_eq!(s.t.count("SELECT count(*) FROM rename_mapping_sets"), 0);
    let same = get(&s, &format!("/api/diff?base={my}&target={my}")).await;
    assert_eq!(same.status, 200, "{}", same.text());
}

/// PG 버전에는 ALTER 적용(미리보기·지문이 맞는 저장)·기본값 제안이, PG 스키마에는 DMS 매핑 올리기·전환 흐름이 400 이다
#[tokio::test]
async fn rejects_alter_and_dms_for_pg() {
    let s = logged_in_app().await;
    let (my, pg) = {
        let conn = s.t.ctx.db.lock();
        let my = put(&conn, "my", "legacy", &dms_fixture("as-is.sql"));
        (my, put(&conn, "pg", "newapp", &dms_fixture("to-be.sql")))
    };
    let alter_url = format!("/api/versions/{pg}/alter");
    let script = support::ALTER;
    // 지문은 MySQL 일 때 받은 미리보기의 것 — 지문이 맞아도 dialect 로 거부한다
    let preview = send(
        &s,
        "POST",
        &alter_url,
        json!({"script": script, "dryRun": true}),
    )
    .await;
    assert_eq!(preview.status, 200, "{}", preview.text());
    let base = preview.json()["base"].clone();
    make_pg(&s.t.ctx.db.lock(), "pg");
    for body in [
        json!({"script": script, "dryRun": true}),
        json!({"script": script, "expectedBase": base}),
    ] {
        let res = send(&s, "POST", &alter_url, body).await;
        assert_eq!(error_of(&res), (400, json!(ALTER_MYSQL_ONLY)));
    }
    let defaults = get(&s, &format!("/api/versions/{pg}/alter-defaults")).await;
    assert_eq!(error_of(&defaults), (400, json!(ALTER_MYSQL_ONLY)));

    let (my_schema, pg_schema) = {
        let conn = s.t.ctx.db.lock();
        (schema_id_of(&conn, my), schema_id_of(&conn, pg))
    };
    for (from, to) in [(my_schema, pg_schema), (pg_schema, my_schema)] {
        let body = json!({"fromSchemaId": from, "toSchemaId": to, "filename": "mapping.json", "source": dms_fixture("mapping.json")});
        let res = send(&s, "POST", "/api/migrations", body).await;
        assert_eq!(error_of(&res), (400, json!(DMS_MYSQL_ONLY)));
    }
    for (base, target) in [(my, pg), (pg, my)] {
        let flow = get(
            &s,
            &format!("/api/migration-flow?base={base}&target={target}"),
        )
        .await;
        assert_eq!(error_of(&flow), (400, json!(DMS_MYSQL_ONLY)));
    }
    assert_eq!(s.t.count("SELECT count(*) FROM schema_versions"), 2);
    assert_eq!(s.t.count("SELECT count(*) FROM migration_mappings"), 0);
}

/// dialect 는 만들 때만 정한다: POST 는 선택 dialect(기본 mysql, 그 밖의 값은 400), PATCH 는 dialect 를 버린다
#[tokio::test]
async fn patch_ignores_dialect() {
    let s = logged_in_app().await;
    let bad = send(
        &s,
        "POST",
        "/api/databases",
        json!({"name": "x", "dialect": "oracle"}),
    )
    .await;
    assert_eq!(error_of(&bad), (400, json!(INVALID)));
    let my = send(&s, "POST", "/api/databases", json!({"name": "a"}))
        .await
        .json();
    let pg = send(
        &s,
        "POST",
        "/api/databases",
        json!({"name": "p", "dialect": "postgresql"}),
    )
    .await;
    assert_eq!(pg.status, 201);
    let pg = pg.json();
    assert_eq!(pg["dialect"], "postgresql");

    let my_url = format!("/api/databases/{}", my["id"]);
    let body = json!({"description": "설명", "dialect": "postgresql"});
    let patched = send(&s, "PATCH", &my_url, body).await;
    assert_eq!(patched.status, 200);
    assert_eq!(patched.json()["description"], "설명");
    assert!(patched.json().get("dialect").is_none());
    let only = send(&s, "PATCH", &my_url, json!({"dialect": "postgresql"})).await;
    assert_eq!(
        only.json(),
        json!({"error": INVALID, "details": [{"path": "", "message": "변경할 항목이 없습니다"}]})
    );
    let pg_url = format!("/api/databases/{}", pg["id"]);
    let renamed = send(
        &s,
        "PATCH",
        &pg_url,
        json!({"name": "p2", "dialect": "mysql"}),
    )
    .await;
    assert_eq!(
        (&renamed.json()["name"], &renamed.json()["dialect"]),
        (&json!("p2"), &json!("postgresql"))
    );
    assert_eq!(dialects(&s.t.ctx.db.lock()), ["a:mysql", "p2:postgresql"]);
}

/// PG Database 를 내보내 다시 가져오면 dialect 가 그대로다. 같은 dialect 의 같은 uid 는 이어 붙이기가 된다
#[test]
fn tdm_roundtrip_keeps_dialect() {
    let ctx = support::setup();
    make_pg(&ctx.src.lock(), "A");
    let file = ctx.exported(&["A", "C"]);
    let report = ctx.import_file(&file.path, support::none());
    let statuses: Vec<(&Value, &Value)> = report["databases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (&d["mode"], &d["status"]))
        .collect();
    assert_eq!(statuses, [(&json!("create"), &json!("ok")); 2], "{report}");
    let t = ctx.tgt.lock();
    assert_eq!(dialects(&t), ["A:postgresql", "C:mysql"]);
    let tree = get_tree(&t).unwrap();
    assert_eq!(tree[0]["dialect"], "postgresql");
    assert!(tree[1].get("dialect").is_none());
    drop(t);
    let again = ctx.preview(&file.path, support::none());
    let statuses: Vec<(&Value, &Value)> = again["databases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (&d["mode"], &d["status"]))
        .collect();
    assert_eq!(
        statuses,
        [(&json!("append"), &json!("up-to-date")); 2],
        "{again}"
    );
}

/// 옛 파일(user_version 10, Node 0.1.x 가 내보낸 골든 G4)은 mysql 로 가져온다
#[test]
fn old_tdm_imports_as_mysql() {
    let dir = TempDir::new().unwrap();
    let plain = dir.path().join("g4-single.tdm");
    decrypt_bundle(
        &replay::golden_path("g4-single.tdm"),
        &plain,
        replay::PASSPHRASE,
    )
    .unwrap();
    assert_eq!(
        int(&Connection::open(&plain).unwrap(), "PRAGMA user_version"),
        10
    );
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let opts = ImportOptions {
        importer_id: insert_user(&conn, "root", "h", "admin"),
        ..ImportOptions::default()
    };
    let report = import_bundle(&conn, &plain, &opts, &mut |_| {}).unwrap();
    assert!(report.applied);
    assert_eq!(dialects(&conn), ["고객/A:1 🚀:mysql"]);
    assert!(get_tree(&conn).unwrap()[0].get("dialect").is_none());
}

/// 같은 uid 를 다른 dialect 로 이어 붙이거나 덮어쓰면 그 Database 를 거부하고(기존 거부 보고) 아무것도 쓰지 않는다
#[test]
fn tdm_merge_rejects_dialect_mismatch() {
    let ctx = support::setup();
    let file = ctx.exported(&["A"]);
    ctx.import_file(&file.path, support::none());
    make_pg(&ctx.tgt.lock(), "A");
    let uid = support::uid_of(&ctx.src.lock(), "A");
    let before = support::dump(&ctx.tgt.lock());
    let overwrite = json!({&uid: {"mode": "overwrite", "confirmName": "A"}});
    for (mode, choices) in [("append", json!({})), ("overwrite", overwrite)] {
        let report = json!({
            "databases": [{
                "uid": uid, "name": "A", "targetName": "A", "mode": mode, "status": "rejected", "schemas": [],
                "reason": "dialect 가 다릅니다 (파일 mysql, 이 앱 postgresql)",
            }],
            "dropped": [], "warnings": [], "addedRefs": 0, "applied": false,
        });
        let chosen = support::choices(choices);
        assert_eq!(ctx.preview(&file.path, chosen.clone()), report, "{mode}");
        assert_eq!(
            ctx.import_err(&file.path, chosen),
            (StatusCode::CONFLICT, support::BLOCKED.to_owned(), report),
            "{mode}"
        );
    }
    assert_eq!(support::dump(&ctx.tgt.lock()), before);
}
