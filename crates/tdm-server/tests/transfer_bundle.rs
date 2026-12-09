//! transfer-bundle.test.ts: 받은 .tdm(평문 SQLite)은 신뢰할 수 없는 입력이라 열 때 형식·버전·일관성·ref 를 모두 검증한다.
//! 끝의 두 경우는 TS 대응이 없다: 받은 파일 연결의 안전 설정, 잘못된 UTF-8 을 node:sqlite 처럼 U+FFFD 로 읽기 (carry §7)
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use common::{dms_fixture, insert_user, int, strings};
use rusqlite::Connection;
use rusqlite::config::DbConfig;
use serde_json::{Value, json};
use tdm_server::db::connection::{close_db, open_db};
use tdm_server::errors::AppError;
use tdm_server::repos::versions::{VersionMeta, get_version_meta};
use tdm_server::services::ingest::{IngestInput, ingest, sha256};
use tdm_server::services::migration_service::{MigrationUpload, upload_migration};
use tdm_server::services::transfer::bundle::{Bundle, open_bundle};
use tdm_server::services::transfer::export::export_databases;
use tdm_server::services::transfer::format::MappingRef;
use tdm_server::services::transfer::import::{ImportOptions, import_bundle};
use tdm_server::time::now_ms;
use tdm_server::well_formed::LONE_SURROGATE_MESSAGE;
use tempfile::TempDir;

/// A 의 uid 를 고정한다 — 고쳐 넣은 ref 가 파일 속 Database 에 닿아야 ref 불변식 테스트가 그 불변식만 본다
const A_UID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B_UID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NOT_TDM: &str = "내보내기 파일(.tdm)이 아닙니다";
const BAD_REF: &str = "내보내기 파일의 매핑 정보가 올바르지 않습니다";
/// 가져오기는 이 해시로 이력을 맞대고 리비전을 재사용하므로 파일이 준 값을 내용과 대조한다
const TAMPERED: &str =
    "내보내기 파일의 내용이 해시와 맞지 않습니다 — 손상되었거나 수정된 파일입니다";
const STRUCTURE: &str = "내보내기 파일의 표 구조가 이 앱과 다릅니다";
/// JSON 에 넣을 짝 없는 서로게이트 이스케이프 자리 (Rust 문자열은 서로게이트를 담지 못해 JSON 텍스트에서 바꾼다)
const LONE: &str = "@@LONE@@";
/// objects 를 v4~v10 모양으로 다시 만드는 마이그레이션 (같은 행을 옮긴다)
const V4_OBJECTS: &str = include_str!("../migrations/004_routines.sql");

/// 임시 폴더의 `in.tdm`
struct Tmp {
    path: PathBuf,
    _dir: TempDir,
}

fn tmp_file(data: &[u8]) -> Tmp {
    let dir = TempDir::with_prefix("tdm-bundle-test-").unwrap();
    let path = dir.path().join("in.tdm");
    fs::write(&path, data).unwrap();
    Tmp { path, _dir: dir }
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
    get_version_meta(conn, ingest(conn, &input).unwrap().version_id).unwrap()
}

/// Database A(legacy)·C(newapp) 와 둘 사이의 DMS 매핑 하나. A 와 C 를 내보낸 파일
fn exported() -> Vec<u8> {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    insert_user(&conn, "admin", "h", "admin");
    let a = put(&conn, "A", "legacy", "as-is.sql");
    let c = put(&conn, "C", "newapp", "to-be.sql");
    conn.execute(
        "UPDATE databases SET uid = ? WHERE id = ?",
        (A_UID, a.database_id),
    )
    .unwrap();
    let source = dms_fixture("mapping.json");
    let upload = MigrationUpload {
        from_schema_id: a.schema_id,
        to_schema_id: c.schema_id,
        filename: "mapping.json",
        source: &source,
        user_id: 1,
        ..MigrationUpload::default()
    };
    upload_migration(&conn, &upload).unwrap();
    export_databases(&conn, &[a.database_id, c.database_id], now_ms())
        .unwrap()
        .data
}

/// 내보낸 파일을 고쳐서 임시 파일로 쓴다
fn tweaked(edit: impl FnOnce(&Connection)) -> Tmp {
    let tmp = tmp_file(&exported());
    let file = Connection::open(&tmp.path).unwrap();
    edit(&file);
    file.close().unwrap();
    tmp
}

/// 표를 DDL 원문의 from 을 to 로 바꿔 다시 만든다: 새 표로 행을 옮기고 이름을 바꾼 뒤, 표와 함께 지워진 이름 있는 인덱스를 다시 만든다
fn rebuilt<'a>(table: &'a str, from: &'a str, to: &'a str) -> impl FnOnce(&Connection) + 'a {
    move |file| {
        let sql = strings(
            file,
            "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?",
            [table],
        )
        .remove(0);
        assert!(sql.contains(from), "{table} 의 DDL 에 `{from}` 이 없습니다");
        let indexes = strings(
            file,
            "SELECT sql FROM sqlite_schema WHERE type = 'index' AND tbl_name = ? AND sql IS NOT NULL",
            [table],
        );
        file.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
        let ddl = sql.replacen(from, to, 1).replacen(
            &format!("CREATE TABLE {table}"),
            &format!("CREATE TABLE {table}_new"),
            1,
        );
        file.execute_batch(&ddl).unwrap();
        file.execute_batch(&format!(
            "INSERT INTO {table}_new SELECT * FROM {table}; DROP TABLE {table}; ALTER TABLE {table}_new RENAME TO {table}"
        ))
        .unwrap();
        for index in indexes {
            file.execute_batch(&index).unwrap();
        }
    }
}

fn opened(path: &Path) -> Bundle {
    open_bundle(path).unwrap_or_else(|e| panic!("열려야 한다: {}", e.message))
}

fn rejected(path: &Path) -> AppError {
    match open_bundle(path) {
        Err(err) => err,
        Ok(bundle) => panic!("거부해야 한다 (ref {}개)", bundle.refs.len()),
    }
}

/// `toThrow(msg)`: 400 이고 문구에 msg 가 들어 있다
fn assert_rejects(path: &Path, msg: &str) {
    let err = rejected(path);
    assert_eq!(err.status, StatusCode::BAD_REQUEST, "{}", err.message);
    assert!(err.message.contains(msg), "{}", err.message);
}

/// `toThrow(objectContaining({status: 400, message}))`
fn assert_rejects_exactly(path: &Path, msg: &str) {
    let err = rejected(path);
    assert_eq!(
        (err.status, err.message.as_str()),
        (StatusCode::BAD_REQUEST, msg)
    );
}

fn refs_json(refs: &[MappingRef]) -> Value {
    refs.iter().map(MappingRef::to_json).collect()
}

fn pair_ref() -> Value {
    json!({
        "kind": "migration_pair",
        "from": {"dbUid": A_UID, "dbName": "A", "schemaName": "legacy"},
        "to": {"dbUid": B_UID, "dbName": "B", "schemaName": "newapp"},
        "nextRevision": 2,
        "revisions": [{"revision": 1, "filename": "m.json", "ruleCount": 1, "note": null, "uploadedBy": "admin", "uploadedAt": "2026-01-01T00:00:00.000Z", "source": "{\"rules\":[]}"}],
    })
}

/// 첫 ref 의 payload 를 바꾼다. [`LONE`] 은 `\ud800` 이스케이프가 된다
fn set_ref(payload: &Value) -> impl FnOnce(&Connection) {
    let text = payload.to_string().replace(LONE, r"\ud800");
    move |file| {
        file.execute(
            "UPDATE transfer_refs SET payload = ? WHERE id = (SELECT min(id) FROM transfer_refs)",
            [text],
        )
        .unwrap();
    }
}

fn with_revision(edit: Value) -> Value {
    let mut payload = pair_ref();
    if let (Some(revision), Value::Object(edit)) = (payload["revisions"][0].as_object_mut(), edit) {
        revision.extend(edit);
    }
    payload
}

// describe('받은 .tdm 파일 열기')

/// 내보낸 파일을 열고 ref 를 읽는다
#[test]
fn opens_an_exported_file_and_reads_refs() {
    let tmp = tweaked(|_| {});
    let b = opened(&tmp.path);
    assert_eq!(b.refs.len(), 1);
    assert_eq!(int(&b.conn, "SELECT count(*) AS n FROM databases"), 2);
}

/// application_id 가 다른 SQLite 파일은 거부한다
#[test]
fn rejects_sqlite_files_with_another_application_id() {
    let dir = TempDir::with_prefix("tdm-bundle-test-").unwrap();
    let path = dir.path().join("app.db");
    close_db(open_db(&path).unwrap()).unwrap();
    assert_rejects(&path, NOT_TDM);
}

/// SQLite 가 아닌 파일은 거부한다
#[test]
fn rejects_files_that_are_not_sqlite() {
    let tmp = tmp_file(b"hello");
    assert_rejects(&tmp.path, NOT_TDM);
}

/// 없는 경로는 파일을 만들지 않고 거부한다
#[test]
fn missing_path_is_rejected_without_creating_a_file() {
    let path = std::env::temp_dir().join(format!("tdm-missing-{}.tdm", now_ms()));
    assert_rejects(&path, NOT_TDM);
    assert!(!path.exists());
}

/// 앱보다 새 버전 파일은 거부한다
#[test]
fn rejects_files_from_a_newer_app() {
    let tmp = tweaked(|f| f.execute_batch("PRAGMA user_version = 99").unwrap());
    assert_rejects(&tmp.path, "앱을 새 버전으로 올리세요");
}

/// 형식 번호가 다르면 거부한다
#[test]
fn rejects_another_format_number() {
    let tmp = tweaked(|f| {
        f.execute(
            "UPDATE transfer_meta SET value = '2' WHERE key = 'format'",
            [],
        )
        .unwrap();
    });
    assert_rejects(&tmp.path, "지원하지 않는 내보내기 형식");
}

/// ref JSON 이 스키마와 다르면 거부한다
#[test]
fn rejects_refs_that_do_not_match_the_schema() {
    let tmp = tweaked(|f| {
        f.execute(r#"UPDATE transfer_refs SET payload = '{"kind":"x"}'"#, [])
            .unwrap();
    });
    assert_rejects(&tmp.path, BAD_REF);
}

/// JSON 이 아닌 ref 도 거부한다
#[test]
fn rejects_refs_that_are_not_json() {
    let tmp = tweaked(|f| {
        f.execute("UPDATE transfer_refs SET payload = 'not json'", [])
            .unwrap();
    });
    assert_rejects(&tmp.path, BAD_REF);
}

/// 모델·근거·ref·매핑 원문 JSON 에 짝 없는 서로게이트가 있으면 거부한다.
/// 파일 속 JSON 은 가져온 뒤 core 에 들어간다. `\ud800` 같은 이스케이프는 JSON 을 읽으면 짝 없는 서로게이트가 된다
#[test]
fn rejects_lone_surrogates_in_model_evidence_ref_and_mapping_source_json() {
    let model = tweaked(|f| {
        let (id, model_json): (i64, String) = f
            .query_row(
                "SELECT id, model_json FROM object_revisions LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let json = model_json.replacen(r#""name":""#, r#""name":"\ud800"#, 1);
        assert_ne!(json, model_json);
        // 해시를 맞춰도 거부한다
        f.execute(
            "UPDATE object_revisions SET model_json = ?, content_hash = ? WHERE id = ?",
            (&json, sha256(&json), id),
        )
        .unwrap();
    });
    assert_rejects(&model.path, LONE_SURROGATE_MESSAGE);
    let evidence = tweaked(|f| {
        let changed = f
            .execute(
                r#"UPDATE schema_version_evidence SET evidence_json = '{"x":"\udc00",' || substr(evidence_json, 2)"#,
                [],
            )
            .unwrap();
        assert!(changed > 0);
    });
    assert_rejects(&evidence.path, LONE_SURROGATE_MESSAGE);
    let note = tweaked(set_ref(&with_revision(json!({"note": format!("n{LONE}")}))));
    assert_rejects(&note.path, LONE_SURROGATE_MESSAGE);
    let source = tweaked(set_ref(&with_revision(
        json!({"source": r#"{"x":"\ud800"}"#}),
    )));
    assert_rejects(&source.path, LONE_SURROGATE_MESSAGE);
    // 매핑 원문은 parseDmsMapping 처럼 BOM 을 떼고 읽는다 (BOM 이 붙은 정상 원문은 받는다)
    let bom = tweaked(set_ref(&with_revision(
        json!({"source": "\u{FEFF}{\"rules\":[],\"x\":\"😀\"}"}),
    )));
    assert_eq!(opened(&bom.path).refs.len(), 1);
}

/// (f) 해시를 맞춰도 객체 모델로 읽을 수 없는 model_json 은 거부한다. 받으면 그 버전의 상세·비교가 500 이다 (TS 대응 없음)
#[test]
fn rejects_model_json_that_is_not_an_object_model() {
    for json in ["null", r#"{"kind":"table"}"#] {
        let tmp = tweaked(|f| {
            f.execute(
                "UPDATE object_revisions SET model_json = ?, content_hash = ? WHERE id = (SELECT min(id) FROM object_revisions)",
                (json, sha256(json)),
            )
            .unwrap();
        });
        assert_rejects_exactly(
            &tmp.path,
            &format!("{NOT_TDM} (객체 모델로 읽을 수 없는 값이 있습니다)"),
        );
    }
}

/// (g) 매핑 revision 원문은 업로드처럼 DMS 매핑으로 풀려야 한다. 받으면 그 쌍의 diff·전환 흐름이 500 이다 (TS 대응 없음)
#[test]
fn rejects_mapping_sources_that_are_not_dms_mappings() {
    let tmp = tweaked(set_ref(&with_revision(json!({"source": "{}"}))));
    assert_rejects_exactly(&tmp.path, BAD_REF);
    let tmp = tweaked(set_ref(&pair_ref()));
    assert_eq!(opened(&tmp.path).refs.len(), 1);
}

/// Database 식별값 형식이 틀리면 거부한다
#[test]
fn rejects_malformed_database_uids() {
    let tmp = tweaked(|f| {
        f.execute(
            "UPDATE databases SET uid = 'not-a-uid' WHERE name = 'C'",
            [],
        )
        .unwrap();
    });
    assert_rejects(
        &tmp.path,
        "내보내기 파일의 Database 식별값이 올바르지 않습니다",
    );
}

/// 파일 속 Database 와 무관한 매핑이 있으면 거부한다
#[test]
fn rejects_refs_unrelated_to_the_databases_in_the_file() {
    let mut payload = pair_ref();
    payload["from"]["dbUid"] = "d".repeat(32).into(); // to(B) 도 파일에 없다
    let tmp = tweaked(set_ref(&payload));
    assert_rejects(&tmp.path, BAD_REF);
}

/// Database 가 없으면 거부한다
#[test]
fn rejects_files_without_databases() {
    let tmp = tweaked(|f| {
        f.execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM databases")
            .unwrap();
    });
    assert_rejects(&tmp.path, "Database");
}

/// 뷰가 있는 파일은 거부한다
#[test]
fn rejects_files_with_views() {
    let tmp = tweaked(|f| f.execute_batch("CREATE VIEW v AS SELECT 1").unwrap());
    assert_rejects(
        &tmp.path,
        "허용되지 않는 스키마 객체(뷰·트리거·가상 테이블)",
    );
}

/// 트리거가 있는 파일은 거부한다
#[test]
fn rejects_files_with_triggers() {
    let tmp = tweaked(|f| {
        f.execute_batch("CREATE TRIGGER t AFTER INSERT ON transfer_meta BEGIN SELECT 1; END")
            .unwrap();
    });
    assert_rejects(
        &tmp.path,
        "허용되지 않는 스키마 객체(뷰·트리거·가상 테이블)",
    );
}

/// 표 구조가 다른 파일은 거부한다
#[test]
fn rejects_files_with_another_table_structure() {
    let tmp = tweaked(|f| {
        f.execute_batch("ALTER TABLE databases ADD COLUMN extra TEXT")
            .unwrap();
    });
    assert_rejects(&tmp.path, STRUCTURE);
}

/// 열은 같고 제약만 뺀 표 — 가져오기(merge)가 기대는 UNIQUE·FK 가 없으면 받지 않는다 (it.each)
#[test]
fn rejects_files_rebuilt_without_unique_or_foreign_keys() {
    let cases = [
        (
            "UNIQUE 를 뺀 databases",
            "databases",
            "name TEXT NOT NULL UNIQUE",
            "name TEXT NOT NULL",
        ),
        (
            "외래 키를 뺀 schemas",
            "schemas",
            "database_id INTEGER NOT NULL REFERENCES databases(id) ON DELETE CASCADE",
            "database_id INTEGER NOT NULL",
        ),
    ];
    for (label, table, from, to) in cases {
        let tmp = tweaked(rebuilt(table, from, to));
        let err = rejected(&tmp.path);
        assert_eq!(
            (err.status, err.message.as_str()),
            (StatusCode::BAD_REQUEST, STRUCTURE),
            "{label}"
        );
    }
}

/// 예전 user_version 파일은 마이그레이션해서 받고, uid 가 없던 Database 는 새 uid 를 받는다
#[test]
fn migrates_older_files_and_gives_new_uids_to_databases_without_one() {
    // 010 이전 모습: uid 열이 없다. ref 는 uid 로 Database 를 가리키므로 비운다.
    // 011 도 되돌린다: dialect 열을 지우고 004 를 다시 돌려 objects 를 v4 모양(PG 종류 없는 CHECK)으로 만든다
    let tmp = tweaked(|f| {
        f.execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM transfer_refs; DROP INDEX ux_databases_uid; ALTER TABLE databases DROP COLUMN uid; ALTER TABLE databases DROP COLUMN dialect")
            .unwrap();
        f.execute_batch(V4_OBJECTS).unwrap();
        f.execute_batch("PRAGMA user_version = 9").unwrap();
    });
    let target = open_db(":memory:").unwrap();
    let conn = target.lock();
    let importer = insert_user(&conn, "root", "h", "admin");
    let opts = ImportOptions {
        importer_id: importer,
        ..ImportOptions::default()
    };
    let report = import_bundle(&conn, &tmp.path, &opts, &mut |_| {}).unwrap();
    let summary: Vec<(String, &str, &str)> = report
        .databases
        .iter()
        .map(|d| (d.name.clone(), d.mode.as_str(), d.status.as_str()))
        .collect();
    assert_eq!(
        summary,
        [
            ("A".to_owned(), "create", "ok"),
            ("C".to_owned(), "create", "ok")
        ]
    );
    let uids = strings(&conn, "SELECT uid FROM databases ORDER BY name", []);
    assert_eq!(uids.len(), 2);
    assert!(
        uids.iter()
            .all(|u| u.len() == 32 && u.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))),
        "{uids:?}"
    );
    assert!(!uids.iter().any(|u| u == A_UID)); // 원본 A 의 uid 가 아니라 마이그레이션이 새로 매긴 값이다
    assert_ne!(uids[0], uids[1]);
}

/// 페이지가 깨진 파일은 무결성 검사로 거부한다
#[test]
fn rejects_files_with_broken_pages_by_integrity_check() {
    let tmp = tmp_file(&exported());
    let (page_size, page_count) = {
        let file = Connection::open(&tmp.path).unwrap();
        (
            int(&file, "PRAGMA page_size"),
            int(&file, "PRAGMA page_count"),
        )
    };
    // 0부터 센 가운데 페이지 — 첫 페이지(머리글)가 아니다. 머리글은 그대로 두어 application_id 검사는 통과하고 integrity_check 가 잡는다
    let middle = usize::try_from(page_count / 2).unwrap();
    let size = usize::try_from(page_size).unwrap();
    let mut data = fs::read(&tmp.path).unwrap();
    data[middle * size..(middle + 1) * size].fill(0xff);
    fs::write(&tmp.path, data).unwrap();
    assert_rejects_exactly(&tmp.path, "내보내기 파일이 손상되었습니다");
}

const FAKE_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// 원문 해시가 맞지 않으면 거부한다
#[test]
fn rejects_mismatched_source_hashes() {
    let tmp = tweaked(|f| {
        f.execute(
            "UPDATE schema_versions SET source_sha256 = ? WHERE id = (SELECT min(id) FROM schema_versions)",
            [FAKE_HASH],
        )
        .unwrap();
    });
    assert_rejects(&tmp.path, TAMPERED);
}

/// 리비전 해시가 맞지 않으면 거부한다
#[test]
fn rejects_mismatched_revision_hashes() {
    let tmp = tweaked(|f| {
        f.execute(
            "UPDATE object_revisions SET content_hash = ? WHERE id = (SELECT min(id) FROM object_revisions)",
            [FAKE_HASH],
        )
        .unwrap();
    });
    assert_rejects(&tmp.path, TAMPERED);
}

/// 원문이 없는 버전은 거부한다
#[test]
fn rejects_versions_without_source() {
    let tmp = tweaked(|f| {
        f.execute_batch("DELETE FROM schema_version_sources WHERE version_id = (SELECT min(id) FROM schema_versions)")
            .unwrap();
    });
    assert_rejects(&tmp.path, TAMPERED);
}

/// 일관성이 깨진 파일은 외래 키 검사로 거부한다
#[test]
fn rejects_inconsistent_files_by_foreign_key_check() {
    let tmp = tweaked(|f| {
        f.execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM databases WHERE id = (SELECT min(id) FROM databases)")
            .unwrap();
    });
    rejected(&tmp.path);
    let file = Connection::open(&tmp.path).unwrap();
    let violations: i64 = file
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(violations > 0);
}

/// 받은 파일 연결은 node:sqlite 기본값처럼 defensive·큰따옴표 문자열 금지이고, trusted_schema 를 끈다 (TS 대응 없음)
#[test]
fn bundle_connection_is_defensive_with_untrusted_schema() {
    let tmp = tweaked(|_| {});
    let b = opened(&tmp.path);
    assert!(
        b.conn
            .db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE)
            .unwrap()
    );
    assert!(!b.conn.db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML).unwrap());
    assert!(!b.conn.db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL).unwrap());
    assert_eq!(int(&b.conn, "PRAGMA trusted_schema"), 0);
}

/// ref 의 잘못된 UTF-8 바이트는 node:sqlite 처럼 U+FFFD 로 읽는다 (carry §7, TS 대응 없음)
#[test]
fn reads_invalid_utf8_in_refs_as_replacement_characters() {
    let tmp = tweaked(|f| {
        let payload =
            with_revision(json!({"source": "{\"rules\":[],\"x\":\"@\"}", "filename": "@.json"}))
                .to_string()
                .replace('@', "\u{1}");
        let bytes = payload.replace('\u{1}', "\u{0}").into_bytes();
        // U+0001 자리를 잘못된 UTF-8 바이트(0xFF)로 바꿔 TEXT 로 넣는다
        let bytes: Vec<u8> = bytes
            .into_iter()
            .map(|b| if b == 0 { 0xff } else { b })
            .collect();
        f.execute(
            "UPDATE transfer_refs SET payload = CAST(? AS TEXT) WHERE id = (SELECT min(id) FROM transfer_refs)",
            [bytes],
        )
        .unwrap();
    });
    let b = opened(&tmp.path);
    let refs = refs_json(&b.refs);
    assert_eq!(
        refs[0]["revisions"][0]["source"],
        json!("{\"rules\":[],\"x\":\"\u{FFFD}\"}")
    );
    assert_eq!(refs[0]["revisions"][0]["filename"], json!("\u{FFFD}.json"));
}

// describe('ref 불변식')

fn version_key() -> Value {
    json!({"dbUid": A_UID, "dbName": "A", "schemaName": "legacy", "versionNo": 1})
}

fn table_rename() -> Value {
    json!({"kind": "table", "tableName": null, "oldName": "tb_cust", "newName": "customer", "createdBy": "admin"})
}

fn rename_set(mappings: Value) -> Value {
    let mut target = version_key();
    target["versionNo"] = 2.into();
    json!({"kind": "rename_set", "base": version_key(), "target": target, "mappings": mappings})
}

/// rename_set 의 base 와 target 이 같은 버전이면 거부한다
#[test]
fn rejects_rename_sets_whose_base_and_target_are_the_same_version() {
    let mut target = version_key();
    target["dbName"] = "renamed".into();
    let payload =
        json!({"kind": "rename_set", "base": version_key(), "target": target, "mappings": []});
    let tmp = tweaked(set_ref(&payload));
    assert_rejects(&tmp.path, BAD_REF);
}

/// rename_set 안에 같은 매핑이 두 번 있으면 거부한다 — ux_renames 처럼 (kind, tableName, oldName) 으로 본다 (newName 만 달라도 같은 매핑이다)
#[test]
fn rejects_rename_sets_with_the_same_mapping_twice() {
    let mut client = table_rename();
    client["newName"] = "client".into();
    let tmp = tweaked(set_ref(&rename_set(json!([table_rename(), client]))));
    assert_rejects(&tmp.path, BAD_REF);
}

/// 서로 다른 매핑 두 개인 rename_set 은 받는다
#[test]
fn accepts_rename_sets_with_two_different_mappings() {
    let payload = rename_set(json!([
        table_rename(),
        {"kind": "column", "tableName": "customer", "oldName": "cust_nm", "newName": "name", "createdBy": "admin"},
    ]));
    let tmp = tweaked(set_ref(&payload));
    assert_eq!(refs_json(&opened(&tmp.path).refs), json!([payload]));
}

/// migration_pair 의 from 과 to 가 같은 스키마면 거부한다
#[test]
fn rejects_migration_pairs_from_and_to_the_same_schema() {
    let mut payload = pair_ref();
    payload["to"] = payload["from"].clone();
    let tmp = tweaked(set_ref(&payload));
    assert_rejects(&tmp.path, BAD_REF);
}

/// migration_pair 의 revision 번호가 겹치면 거부한다
#[test]
fn rejects_migration_pairs_with_duplicate_revision_numbers() {
    let mut payload = pair_ref();
    let revision = payload["revisions"][0].clone();
    payload["revisions"] = json!([revision.clone(), revision]);
    payload["nextRevision"] = 3.into();
    let tmp = tweaked(set_ref(&payload));
    assert_rejects(&tmp.path, BAD_REF);
}

/// nextRevision 이 revision 번호보다 크지 않으면 거부한다
#[test]
fn rejects_next_revision_not_above_the_revision_numbers() {
    let mut payload = pair_ref();
    payload["nextRevision"] = 1.into();
    let tmp = tweaked(set_ref(&payload));
    assert_rejects(&tmp.path, BAD_REF);
}
