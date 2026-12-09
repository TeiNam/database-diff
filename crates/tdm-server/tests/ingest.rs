//! ingest.test.ts. 끝의 골든 G1 경우는 TS 대응이 없다(Node 가 저장한 해시·JSON 과 바이트까지 같은지 본다, H6·H8·H29)
mod common;

use std::fs;

use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_core::ddl::generate_ddl;
use tdm_core::dialect::Dialect;
use tdm_core::diff::diff_schemas;
use tdm_core::js::js_trim_start;
use tdm_core::model::{EvidenceLevel, SchemaModel};
use tdm_core::parse_dump::ParseWarningCode;
use tdm_core::suggest::SourceFormat;
use tdm_server::app::ApiError;
use tdm_server::db::connection::{Db, open_db};
use tdm_server::repos::evidence::evidence_json;
use tdm_server::repos::versions::{delete_version, get_source, list_versions, load_version};
use tdm_server::services::ingest::{
    IngestInput, IngestResult, IngestStatus, ingest, model_hash, parse_source, sha256,
};

use common::{SAMPLE_MD, SAMPLE_SQL, insert_user, int, sample_text};

fn sql() -> String {
    sample_text(SAMPLE_SQL)
}

fn sql_v2() -> String {
    // JS 의 문자열 replace 는 첫 자리만 바꾼다
    sql().replacen(
        "`feature` varchar(50) NOT NULL",
        "`feature` varchar(80) NOT NULL",
        1,
    )
}

fn count(db: &Db, table: &str) -> i64 {
    int(&db.lock(), &format!("SELECT COUNT(*) AS n FROM {table}"))
}

/// beforeEach: 메모리 DB 와 admin
struct Fresh {
    db: Db,
    user_id: i64,
}

fn fresh() -> Fresh {
    let db = open_db(":memory:").unwrap();
    let user_id = insert_user(&db.lock(), "admin", "h", "admin");
    Fresh { db, user_id }
}

impl Fresh {
    /// `upload(filename, text, schemaName = 'sample-app')`: Database 는 10.0.0.15
    fn upload(&self, filename: &str, text: &str) -> Result<IngestResult, ApiError> {
        let input = IngestInput {
            database_name: "10.0.0.15",
            schema_name: "sample-app",
            filename,
            text,
            user_id: self.user_id,
            ..IngestInput::default()
        };
        ingest(&self.db.lock(), &input)
    }

    fn ok(&self, filename: &str, text: &str) -> IngestResult {
        self.upload(filename, text).expect("업로드")
    }

    /// `loadVersion(db, id).model` 을 core 모델로
    fn model(&self, id: i64) -> SchemaModel {
        let detail = load_version(&self.db.lock(), id).unwrap();
        serde_json::from_value(detail.model).unwrap()
    }
}

/// `expect(() => …).toThrow(message)`: 사용자 오류 문구에 message 가 들어 있다
fn assert_throws(result: Result<IngestResult, ApiError>, message: &str) {
    match result {
        Err(ApiError::App(e)) => assert!(e.message.contains(message), "{}", e.message),
        other => panic!("AppError 가 아닙니다: {other:?}"),
    }
}

fn codes(r: &IngestResult) -> Vec<ParseWarningCode> {
    r.warnings.iter().map(|w| w.code).collect()
}

/// JS `text.slice(0, text.indexOf(marker) + extra)`: 더하는 길이는 UTF-16 코드 단위다
fn cut_after(text: &str, marker: &str, extra: usize) -> String {
    let start = text.find(marker).unwrap();
    let mut end = start;
    let mut units = 0;
    for c in text[start..].chars() {
        if units >= extra {
            break;
        }
        units += c.len_utf16();
        end += c.len_utf8();
    }
    assert_eq!(units, extra, "서로게이트 쌍 가운데서 자르지 않는다");
    text[..end].to_owned()
}

/// `/DROP\s+(TABLE|VIEW|COLUMN)/.test(sql)`
fn drops_object(sql: &str) -> bool {
    sql.match_indices("DROP").any(|(i, _)| {
        let rest = &sql[i + "DROP".len()..];
        let after = js_trim_start(rest);
        after.len() < rest.len()
            && ["TABLE", "VIEW", "COLUMN"]
                .iter()
                .any(|k| after.starts_with(k))
    })
}

// describe('ingest')

/// 첫 업로드는 v1, 33개 객체를 리비전 1로 저장한다 — td-export 0.1.15 SQL 은 끝을 확인할 수 없다는 unverified 경고 (15회차 3)
#[test]
fn first_upload_is_v1_with_33_objects_and_unverified_warning() {
    let f = fresh();
    let r = f.ok(SAMPLE_SQL, &sql());
    assert_eq!((r.status, r.version_no), (IngestStatus::Ok, 1));
    assert_eq!(codes(&r), [ParseWarningCode::Unverified]);
    assert!(r.warnings[0].message.contains("0.1.15"));
    assert!(r.warnings[0].message.contains("수동 확인"));
    assert_eq!(count(&f.db, "objects"), 33);
    assert_eq!(count(&f.db, "object_revisions"), 33);
    assert_eq!(count(&f.db, "version_objects"), 33);
}

/// 같은 내용(AUTO_INCREMENT만 다름)은 duplicate
#[test]
fn same_content_differing_only_in_auto_increment_is_duplicate() {
    let f = fresh();
    let first = f.ok(SAMPLE_SQL, &sql());
    let again = f.ok(
        SAMPLE_SQL,
        &sql().replacen("AUTO_INCREMENT=15 ", "AUTO_INCREMENT=999 ", 1),
    );
    assert_eq!(
        (again.status, again.version_no, again.version_id),
        (IngestStatus::Duplicate, 1, first.version_id)
    );
    assert_eq!(count(&f.db, "schema_versions"), 1);
}

/// 변경된 객체만 새 리비전을 만든다
#[test]
fn only_changed_objects_get_new_revisions() {
    let f = fresh();
    f.ok(SAMPLE_SQL, &sql());
    let r = f.ok(SAMPLE_SQL, &sql_v2());
    assert_eq!((r.status, r.version_no), (IngestStatus::Ok, 2));
    assert_eq!(count(&f.db, "object_revisions"), 34);
    let versions = list_versions(&f.db.lock(), 1).unwrap();
    let (v2, v1) = (&versions[0], &versions[1]);
    assert_eq!(
        [
            v2.meta.version_no,
            v2.changed_objects,
            v1.meta.version_no,
            v1.changed_objects
        ],
        [2, 1, 1, 33]
    );
}

/// MD 업로드는 partial 모델로 저장된다
#[test]
fn md_upload_is_stored_as_partial_model() {
    let f = fresh();
    f.ok(SAMPLE_SQL, &sql());
    let r = f.ok(SAMPLE_MD, &sample_text(SAMPLE_MD));
    assert_eq!((r.status, r.version_no), (IngestStatus::Ok, 2));
    let detail = load_version(&f.db.lock(), r.version_id).unwrap();
    let v = &detail.version;
    assert_eq!(
        (
            v.source_format.as_str(),
            v.database_name.as_str(),
            v.schema_name.as_str(),
            v.uploaded_by.as_str()
        ),
        ("md", "10.0.0.15", "sample-app", "admin")
    );
    let tables = detail.model["tables"].as_array().unwrap();
    assert!(tables.iter().all(|t| t["fidelity"] == "partial"));
}

/// loadVersion·getSource
#[test]
fn load_version_and_get_source() {
    let f = fresh();
    let r = f.ok(SAMPLE_SQL, &sql());
    let detail = load_version(&f.db.lock(), r.version_id).unwrap();
    assert_eq!(detail.model["name"], "sample-app");
    assert_eq!(detail.model["tables"].as_array().unwrap().len(), 33);
    let log = detail
        .objects
        .iter()
        .find(|o| o.name == "ai_usage_log")
        .unwrap();
    assert_eq!((log.kind.as_str(), log.revision_no), ("table", 1));
    let source = get_source(&f.db.lock(), r.version_id).unwrap();
    assert_eq!(
        (source.filename, source.text),
        (SAMPLE_SQL.to_owned(), sql())
    );
}

/// 버전 삭제는 고아 리비전을 정리하고 다른 버전은 그대로 둔다
#[test]
fn deleting_a_version_removes_orphan_revisions_only() {
    let f = fresh();
    f.ok(SAMPLE_SQL, &sql());
    let v2 = f.ok(SAMPLE_SQL, &sql_v2());
    delete_version(&f.db.lock(), v2.version_id).unwrap();
    assert_eq!(count(&f.db, "object_revisions"), 33);
    assert_eq!(count(&f.db, "objects"), 33);
    let numbers: Vec<i64> = list_versions(&f.db.lock(), 1)
        .unwrap()
        .iter()
        .map(|v| v.meta.version_no)
        .collect();
    assert_eq!(numbers, [1]);
    match load_version(&f.db.lock(), 999) {
        Err(ApiError::App(e)) => assert_eq!(e.message, "버전을 찾을 수 없습니다"),
        other => panic!("{other:?}"),
    }
}

/// 입력 오류
#[test]
fn input_errors() {
    let f = fresh();
    assert_throws(f.upload("a.xlsx", "x"), "지원하지 않는 파일 형식");
    assert_throws(
        f.upload("empty.sql", "SET NAMES utf8mb4;"),
        "테이블이나 뷰를 찾지 못했습니다",
    );
    // 비스키마 검사가 객체 0개 검사보다 먼저다 (15회차)
    assert_throws(f.upload("empty.md", ""), "스키마 정의서가 아닙니다");
    assert_throws(
        f.upload(
            "dup.sql",
            "CREATE TABLE `a` (\n  `x` int\n);\nCREATE TABLE `a` (\n  `y` int\n);",
        ),
        "같은 이름의 객체",
    );
}

/// 식별할 수 없는 문장·스키마 정의가 아닌 문장이 있으면 거부한다 (13회차 1, 15회차: 첫 단어로 판정)
#[test]
fn rejects_unidentified_and_non_schema_statements() {
    let f = fresh();
    assert_throws(
        f.upload("junk.sql", "This is not a schema dump"),
        "스키마 정의가 아닌",
    );
    assert_throws(
        f.upload("show.sql", "SHOW CREATE TABLE a;\n"),
        "스키마 정의가 아닌",
    );
    assert_throws(
        f.upload("broken.sql", "CREATE TABLE oops (;\n"),
        "식별할 수 없는 문장",
    );
    // 정상 객체와 섞여 있어도 거부한다 (불완전한 TARGET 으로 기존 객체를 삭제하지 않도록)
    assert_throws(
        f.upload(
            "mixed.sql",
            "CREATE TABLE `a` (\n  `x` int\n);\nThis is not a schema dump;",
        ),
        "줄 4",
    );
    assert_eq!(count(&f.db, "schema_versions"), 0);
}

/// td-export 헤더만 있는 빈 스키마는 저장하고 객체 0개 경고를 남긴다 (13회차 1)
#[test]
fn header_only_td_export_dump_is_stored_with_empty_schema_warning() {
    let f = fresh();
    // td-export 는 객체가 없어도 트레일러를 낸다 (트레일러가 없으면 끊긴 파일 — 14회차 1)
    let r = f.ok(
        "empty.sql",
        "/* Database : x */\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\n",
    );
    assert_eq!((r.status, r.version_no), (IngestStatus::Ok, 1));
    assert_eq!(codes(&r), [ParseWarningCode::EmptySchema]);
    assert!(r.warnings[0].message.contains("객체가 0개"));
}

/// 스키마 정의가 아닌 파일은 거부한다 — ALTER 만 든 SQL, 릴리스 노트 MD (14회차 1)
#[test]
fn rejects_alter_only_sql_and_release_notes_md() {
    let f = fresh();
    assert_throws(
        f.upload(
            "alter.sql",
            "ALTER TABLE `ai_usage_log` ADD COLUMN `x` int;\n",
        ),
        "스키마 정의가 아닌",
    );
    assert_throws(
        f.upload("notes.md", "# Release notes\n## Changes\nSome notes\n"),
        "스키마 정의서가 아닙니다",
    );
    assert_eq!(count(&f.db, "schema_versions"), 0);
}

/// 끊긴 파일은 저장하되 incomplete 경고를 남기고, 그 버전을 TARGET 으로 비교하면 파괴적 문장을 실행하지 않는다 (14회차 1)
#[test]
fn truncated_file_is_stored_incomplete_and_blocks_destructive_statements() {
    let f = fresh();
    f.ok(SAMPLE_SQL, &sql());
    let cut = cut_after(&sql(), "CREATE TABLE `chat_history`", 80);
    let r = f.ok(SAMPLE_SQL, &cut);
    assert_eq!(r.status, IngestStatus::Ok);
    assert!(codes(&r).contains(&ParseWarningCode::Incomplete));
    let ids: Vec<i64> = list_versions(&f.db.lock(), 1)
        .unwrap()
        .iter()
        .map(|v| v.meta.id)
        .collect();
    let (target, base) = (f.model(ids[0]), f.model(ids[1]));
    let evidence = target.evidence.clone().unwrap();
    assert_eq!(
        (evidence.level, evidence.objects),
        (EvidenceLevel::Incomplete, vec!["chat_history".to_owned()])
    );
    assert_eq!(
        base.evidence.as_ref().map(|e| e.level),
        Some(EvidenceLevel::Unknown)
    );
    let statements = generate_ddl(&diff_schemas(&base, &target, &[])).unwrap();
    let runnable: Vec<&str> = statements
        .iter()
        .filter(|s| !s.body.comment && drops_object(&s.body.sql))
        .map(|s| s.body.sql.as_str())
        .collect();
    assert_eq!(runnable, Vec::<&str>::new());
}

/// 모델이 같아도 완전성이 다르면 duplicate 로 합치지 않는다 (14회차 1)
#[test]
fn same_model_with_different_evidence_is_not_duplicate() {
    let f = fresh();
    let md = sample_text(SAMPLE_MD);
    // 마지막 Index 줄이 중간에서 끊긴 MD (끝 줄 ' ' 만 없는 MD 는 완결된 줄로 끝나 완전하다 — 15회차)
    let cut = format!("{}(", &md[..md.rfind('(').unwrap()]);
    let first = f.ok(SAMPLE_MD, &cut);
    assert_eq!((first.status, first.version_no), (IngestStatus::Ok, 1));
    let second = f.ok(SAMPLE_MD, &md);
    assert_eq!((second.status, second.version_no), (IngestStatus::Ok, 2));
    let third = f.ok(SAMPLE_MD, &md);
    assert_eq!(
        (third.status, third.version_no),
        (IngestStatus::Duplicate, 2)
    );
}

/// modelHash는 객체 순서에 무관하다 (PG 는 여섯 목록 모두)
#[test]
fn model_hash_ignores_object_order() {
    let t = |name: &str| json!({"kind": "table", "name": name, "columns": [], "indexes": [], "foreignKeys": [], "checks": [], "options": [], "fidelity": "full"});
    let model =
        |tables: Vec<Value>| json!({"name": "s", "tables": tables, "views": [], "routines": []});
    assert_eq!(
        model_hash(Dialect::Mysql, &model(vec![t("a"), t("b")])),
        model_hash(Dialect::Mysql, &model(vec![t("b"), t("a")]))
    );
    let ty = |name: &str| json!({"kind": "type", "name": name, "fidelity": "full"});
    let pg = |types: Vec<Value>| {
        let lists =
            json!({"extensions": [], "sequences": [], "routines": [], "tables": [], "views": []});
        let mut model = json!({"dialect": "postgresql", "name": "s", "types": types});
        model
            .as_object_mut()
            .unwrap()
            .extend(lists.as_object().unwrap().clone());
        model_hash(Dialect::Postgresql, &model)
    };
    assert_eq!(pg(vec![ty("a"), ty("b")]), pg(vec![ty("b"), ty("a")]));
    assert_ne!(pg(vec![ty("a")]), pg(vec![ty("b")]));
}

// 골든 G1 (TS 대응 없음)

const G1: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/golden/g1-tdm.sqlite"
);

/// G1 에 Node 가 저장한 버전 하나: (id, 형식, 원문, 원문 해시, 모델 해시, 근거 JSON, ALTER 파생인가)
type StoredVersion = (i64, String, String, String, String, String, bool);

/// Node 서버가 만든 G1 의 원문을 지금 규칙으로 다시 읽으면, 원문 해시·모델 해시·근거 JSON 과 객체마다 리비전 JSON·내용 해시가
/// Node 가 저장한 값과 바이트까지 같다. ALTER 로 만든 버전의 근거는 기준 버전에서 물려받으므로 원문 판정과 비교하지 않는다
#[test]
fn golden_g1_sources_reingest_to_the_same_hashes_and_json() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("g1.sqlite");
    fs::copy(G1, &path).unwrap();
    let g1 = Connection::open(&path).unwrap();
    let mut stmt = g1
        .prepare(
            "SELECT v.id, v.source_format, s.source_text, v.source_sha256, v.model_hash, e.evidence_json,
                    dv.version_id IS NOT NULL
               FROM schema_versions v JOIN schema_version_sources s ON s.version_id = v.id
               JOIN schema_version_evidence e ON e.version_id = v.id
               LEFT JOIN schema_version_derivations dv ON dv.version_id = v.id ORDER BY v.id",
        )
        .unwrap();
    let versions: Vec<StoredVersion> = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(versions.len(), 8);
    for (id, format, text, source_sha, hash, evidence, derived) in versions {
        let format = if format == "sql" {
            SourceFormat::Sql
        } else {
            SourceFormat::Md
        };
        let parsed = parse_source(Dialect::Mysql, format, &text).unwrap();
        assert_eq!(sha256(&text), source_sha, "버전 {id} 원문 해시");
        let model = parsed.model_json().unwrap();
        assert_eq!(
            model_hash(Dialect::Mysql, &model),
            hash,
            "버전 {id} 모델 해시"
        );
        if !derived {
            assert_eq!(
                evidence_json(parsed.evidence().unwrap()),
                evidence,
                "버전 {id} 근거"
            );
        }
        check_revisions(&g1, id, &model);
    }
}

/// 버전의 객체마다 저장된 model_json 이 새로 읽은 객체의 canonicalJson 과 같고, content_hash 는 그 sha256 이다
fn check_revisions(g1: &Connection, version_id: i64, model: &Value) {
    let mut stmt = g1
        .prepare(
            "SELECT r.model_json, r.content_hash FROM version_objects vo
               JOIN object_revisions r ON r.id = vo.revision_id WHERE vo.version_id = ?",
        )
        .unwrap();
    let stored: Vec<(String, String)> = stmt
        .query_map([version_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let fresh: Vec<String> = ["tables", "views", "routines"]
        .iter()
        .flat_map(|key| model[key].as_array().unwrap())
        .map(tdm_core::canonical::canonical_json)
        .collect();
    assert_eq!(stored.len(), fresh.len(), "버전 {version_id} 객체 수");
    for (json, content_hash) in stored {
        assert!(fresh.contains(&json), "버전 {version_id}: {json}");
        assert_eq!(sha256(&json), content_hash, "버전 {version_id}");
    }
}
