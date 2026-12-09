//! transfer_import 시험의 고정물·도우미 (파일을 800줄 아래로 나눈다)
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_core::diff::RenameMapping;
use tdm_server::app::ApiError;
use tdm_server::db::connection::{Db, open_db};
use tdm_server::json_body::parse_json;
use tdm_server::repos::catalog::get_tree;
use tdm_server::repos::migrations::{get_migration_source, list_migrations};
use tdm_server::repos::versions::{list_versions, load_version};
use tdm_server::services::ingest::{IngestInput, ingest};
use tdm_server::services::migration_service::{MigrationUpload, upload_migration};
use tdm_server::services::transfer::export::export_databases;
use tdm_server::services::transfer::format::MappingRef;
use tdm_server::services::transfer::import::{
    ImportChoice, ImportOptions, ImportReport, choices_from_json, import_bundle,
    import_choices_schema,
};
use tdm_server::services::transfer::refs::collect_mapping_refs;
use tdm_server::time::now_ms;
use tdm_server::validate::safe_parse;
use tempfile::TempDir;

use crate::common::{all, dms_fixture, insert_user, strings};

pub const BLOCKED: &str = "가져오지 못했습니다 — 미리보기에서 사유를 확인하세요";
pub const ALTER: &str = "ALTER TABLE customer ADD COLUMN memo TEXT;";

pub fn as_is() -> String {
    dms_fixture("as-is.sql")
}

pub fn to_be() -> String {
    dms_fixture("to-be.sql")
}

pub fn mapping() -> String {
    dms_fixture("mapping.json")
}

/// 원문(sha256)만 다른 매핑
pub fn other_mapping() -> String {
    format!("{}\n", mapping())
}

/// 고객 테이블 주석만 바꾼 As-Is — 같은 Schema 에 서로 다른 버전을 만든다
pub fn variant(n: u32) -> String {
    as_is().replacen("COMMENT='고객'", &format!("COMMENT='고객 {n}'"), 1)
}

/// ALTER(`ADD COLUMN memo`)를 적용한 To-Be — derive_version 이 그 결과로 저장한다
pub fn to_be_with_memo() -> String {
    to_be().replacen(
        "  `email` varchar(100) DEFAULT NULL,\n",
        "  `email` varchar(100) DEFAULT NULL,\n  `memo` text,\n",
        1,
    )
}

/// Database 마다 Schema 가 하나다 (A: legacy, C: newapp)
pub fn schema_of(db_name: &str) -> &'static str {
    if db_name == "C" { "newapp" } else { "legacy" }
}

pub fn db_id_of(conn: &Connection, db_name: &str) -> i64 {
    conn.query_row("SELECT id FROM databases WHERE name = ?", [db_name], |r| {
        r.get(0)
    })
    .unwrap()
}

pub fn uid_of(conn: &Connection, db_name: &str) -> String {
    strings(conn, "SELECT uid FROM databases WHERE name = ?", [db_name]).remove(0)
}

pub fn schema_id_of(conn: &Connection, db_name: &str) -> i64 {
    conn.query_row(
        "SELECT id FROM schemas WHERE database_id = ?",
        [db_id_of(conn, db_name)],
        |r| r.get(0),
    )
    .unwrap()
}

pub fn version_id_of(conn: &Connection, db_name: &str, version_no: i64) -> i64 {
    conn.query_row(
        "SELECT id FROM schema_versions WHERE schema_id = ? AND version_no = ?",
        (schema_id_of(conn, db_name), version_no),
        |r| r.get(0),
    )
    .unwrap()
}

pub fn put_as(conn: &Connection, db_name: &str, text: &str, user_id: i64) {
    let schema_name = schema_of(db_name);
    let filename = format!("{schema_name}.sql");
    let input = IngestInput {
        database_name: db_name,
        schema_name,
        filename: &filename,
        text,
        user_id,
        ..IngestInput::default()
    };
    ingest(conn, &input).unwrap();
}

pub fn put(conn: &Connection, db_name: &str, text: &str) {
    put_as(conn, db_name, text, 1);
}

/// A→C DMS 매핑을 올리고 그 메타 (`.migration`)
pub fn upload_dms(conn: &Connection, source: &str) -> Value {
    let input = MigrationUpload {
        from_schema_id: schema_id_of(conn, "A"),
        to_schema_id: schema_id_of(conn, "C"),
        filename: "mapping.json",
        source,
        user_id: 1,
        ..MigrationUpload::default()
    };
    upload_migration(conn, &input).unwrap()["migration"].clone()
}

/// A→C DMS 리비전 (번호, 원문)
pub fn dms_of(conn: &Connection) -> Vec<(i64, String)> {
    list_migrations(conn, schema_id_of(conn, "A"), schema_id_of(conn, "C"))
        .unwrap()
        .iter()
        .map(|m| (m.revision, get_migration_source(conn, m.id).unwrap().text))
        .collect()
}

pub fn renames(value: Value) -> Vec<RenameMapping> {
    serde_json::from_value(value).unwrap()
}

pub fn created(schema_name: &str, added_versions: Value) -> Value {
    json!({"schemaName": schema_name, "status": "created", "addedVersions": added_versions})
}

/// 대상의 모든 행 (아무것도 바뀌지 않았는지 확인)
pub fn dump(conn: &Connection) -> Value {
    let tables = strings(
        conn,
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        [],
    );
    tables
        .into_iter()
        .map(|t| {
            let rows = all(conn, &format!("SELECT * FROM {t} ORDER BY rowid"));
            (t, rows)
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

pub fn one(conn: &Connection, sql: &str, id: i64) -> Value {
    let rows = all(conn, &sql.replace('?', &id.to_string()));
    rows.as_array()
        .and_then(|r| r.first())
        .cloned()
        .unwrap_or(Value::Null)
}

pub fn without(mut value: Value, keys: &[&str]) -> Value {
    if let Value::Object(map) = &mut value {
        for key in keys {
            map.remove(*key);
        }
    }
    value
}

/// 고른 Database 들의 인스턴스마다 다른 id 를 뺀 모습: 트리·uid, 버전 목록·객체·증거·파생, 매핑
pub fn picture(conn: &Connection, db_names: &[&str]) -> Value {
    let tree: Vec<Value> = get_tree(conn)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| db_names.contains(&d["name"].as_str().unwrap()))
        .cloned()
        .collect();
    let databases: Vec<Value> = tree
        .iter()
        .map(|d| {
            let schemas: Vec<Value> = d["schemas"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| {
                    let latest = &s["latestVersion"];
                    json!([s["name"], latest.get("versionNo"), latest.get("uploadedAt")])
                })
                .collect();
            let mut entry = without(d.clone(), &["id", "schemas"]);
            entry["uid"] = uid_of(conn, d["name"].as_str().unwrap()).into();
            entry["schemas"] = schemas.into();
            entry
        })
        .collect();
    let versions: Vec<Value> = tree
        .iter()
        .flat_map(|d| d["schemas"].as_array().unwrap().clone())
        .map(|s| {
            let list = list_versions(conn, s["id"].as_i64().unwrap()).unwrap();
            list.iter()
                .map(|v| {
                    let id = v.meta.id;
                    let objects: Vec<Value> = load_version(conn, id)
                        .unwrap()
                        .objects
                        .iter()
                        .map(|o| json!({"kind": o.kind, "name": o.name, "revisionNo": o.revision_no}))
                        .collect();
                    json!({
                        "meta": without(v.to_json(), &["id", "schemaId", "databaseId"]),
                        "objects": objects,
                        "evidence": one(conn, "SELECT level, evidence_json, judged_by, judge_rev, stale_reason FROM schema_version_evidence WHERE version_id = ?", id),
                        "derivation": one(conn, "SELECT base_version_id IS NOT NULL AS linked, base_version_no, script, statement_count, default_charset, default_collation FROM schema_version_derivations WHERE version_id = ?", id),
                    })
                })
                .collect::<Value>()
        })
        .collect();
    let ids: Vec<i64> = tree.iter().map(|d| d["id"].as_i64().unwrap()).collect();
    let refs: Vec<Value> = collect_mapping_refs(conn, &ids)
        .unwrap()
        .iter()
        .map(MappingRef::to_json)
        .collect();
    json!({"databases": databases, "versions": versions, "refs": refs})
}

/// 내보낸 임시 `.tdm` 파일
pub struct Tmp {
    pub path: PathBuf,
    _dir: TempDir,
}

/// 원본(내보내는 쪽) A(As-Is legacy v1)·C(To-Be newapp v1), admin 이 올렸다. 대상 계정: root(id 1, 가져온 사람)·admin(id 2)
pub struct Ctx {
    pub src: Db,
    pub tgt: Db,
}

pub fn setup() -> Ctx {
    let src = open_db(":memory:").unwrap();
    let tgt = open_db(":memory:").unwrap();
    {
        let (s, t) = (src.lock(), tgt.lock());
        insert_user(&s, "admin", "h", "admin");
        insert_user(&t, "root", "h", "admin");
        insert_user(&t, "admin", "h", "admin");
        put(&s, "A", &as_is());
        put(&s, "C", &to_be());
    }
    Ctx { src, tgt }
}

/// 선택 JSON 을 라우트처럼 zod 로 읽는다
pub fn choices(value: Value) -> HashMap<String, ImportChoice> {
    let parsed = parse_json(&value.to_string()).unwrap().value;
    choices_from_json(&safe_parse(&import_choices_schema(), Some(&parsed)).unwrap())
}

pub fn report_json(report: &ImportReport) -> Value {
    report.to_json()
}

impl Ctx {
    /// 고른 Database 를 임시 .tdm 파일로 내보낸다 (접두어는 라우트의 'tdm-import-' 정리 검사와 겹치지 않게 한다)
    pub fn exported(&self, db_names: &[&str]) -> Tmp {
        let s = self.src.lock();
        let ids: Vec<i64> = db_names.iter().map(|n| db_id_of(&s, n)).collect();
        let data = export_databases(&s, &ids, now_ms()).unwrap().data;
        let dir = TempDir::with_prefix("tdm-test-import-").unwrap();
        let path = dir.path().join("in.tdm");
        fs::write(&path, data).unwrap();
        Tmp { path, _dir: dir }
    }

    pub fn run(
        &self,
        path: &Path,
        choices: HashMap<String, ImportChoice>,
        dry_run: bool,
    ) -> Result<ImportReport, ApiError> {
        let opts = ImportOptions {
            choices,
            importer_id: 1,
            dry_run,
        };
        import_bundle(&self.tgt.lock(), path, &opts, &mut |_| {})
    }

    pub fn import_file(&self, path: &Path, choices: HashMap<String, ImportChoice>) -> Value {
        report_json(&self.run(path, choices, false).unwrap())
    }

    pub fn preview(&self, path: &Path, choices: HashMap<String, ImportChoice>) -> Value {
        report_json(&self.run(path, choices, true).unwrap())
    }

    /// 적용이 거부될 때의 오류 (상태, 문구, details)
    pub fn import_err(
        &self,
        path: &Path,
        choices: HashMap<String, ImportChoice>,
    ) -> (StatusCode, String, Value) {
        self.run_err(path, choices, false)
    }

    pub fn run_err(
        &self,
        path: &Path,
        choices: HashMap<String, ImportChoice>,
        dry_run: bool,
    ) -> (StatusCode, String, Value) {
        match self.run(path, choices, dry_run) {
            Err(ApiError::App(e)) => (
                e.status,
                e.message,
                e.extra.get("details").cloned().unwrap_or(Value::Null),
            ),
            other => panic!("AppError 여야 한다: {:?}", other.map(|r| r.to_json())),
        }
    }
}

pub fn none() -> HashMap<String, ImportChoice> {
    HashMap::new()
}
