//! 받은 .tdm 파일을 연다 (services/transfer/bundle.ts). 파일은 신뢰할 수 없는 입력이므로 열 때 형식·버전·일관성·ref 를 모두 검증한다
use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write};
use std::path::Path;

use axum::http::StatusCode;
use rusqlite::config::DbConfig;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Map, Value, json};
use tdm_core::dialect::Dialect;
use tdm_core::dms_mapping::{ParseDmsOptions, parse_dms_mapping};
use tdm_core::js::number_to_string;
use tdm_core::model::{Routine, Table, View};
use tdm_core::pg::key::object_key as pg_object_key;
use tdm_core::pg::model::{PgExtension, PgRoutine, PgSequence, PgTable, PgType, PgView};

use crate::db::connection::{DbError, latest_migration_version, migrate};
use crate::errors::AppError;
use crate::json_body::parse_json;
use crate::repos::catalog::dialect_at;
use crate::services::ingest::{pg_stored_objects, sha256};
use crate::validate::safe_parse;
use crate::well_formed::LONE_SURROGATE_MESSAGE;

use super::format::{
    MappingRef, TRANSFER_APP_ID, TRANSFER_FORMAT, is_database_uid, lossy_text, mapping_ref_schema,
};
use super::schema_file::SchemaRow;
use super::schema_gate::{self, Verdict};

/// 열어 검증한 파일. 연결은 drop 할 때 닫힌다
pub struct Bundle {
    pub conn: Connection,
    pub refs: Vec<MappingRef>,
}

const NOT_TDM: &str = "내보내기 파일(.tdm)이 아닙니다";
const TAMPERED: &str =
    "내보내기 파일의 내용이 해시와 맞지 않습니다 — 손상되었거나 수정된 파일입니다";
const BAD_REFS: &str = "내보내기 파일의 매핑 정보가 올바르지 않습니다";
const STRUCTURE: &str = "내보내기 파일의 표 구조가 이 앱과 다릅니다";
const FORBIDDEN: &str =
    "내보내기 파일에 허용되지 않는 스키마 객체(뷰·트리거·가상 테이블)가 있습니다";
const NOT_MODEL: &str = "객체 모델로 읽을 수 없는 값이 있습니다";
const PG_MODEL_MISMATCH: &str =
    "가져온 파일의 PostgreSQL 모델이 원문과 다릅니다 — 내보낸 그대로의 .tdm 을 쓰세요";
/// PG 버전과 그 스키마 이름·원문·Database 이름 (?1 = postgresql)
const PG_VERSIONS_SQL: &str = "
    SELECT v.id, v.version_no, s.name, src.source_text, d.name FROM schema_versions v
      JOIN schemas s ON s.id = v.schema_id JOIN databases d ON d.id = s.database_id
      LEFT JOIN schema_version_sources src ON src.version_id = v.id
     WHERE d.dialect = ? ORDER BY v.id";
/// 버전에 든 객체의 키 열과 리비전 모델
const VERSION_MODELS_SQL: &str = "
    SELECT o.kind, o.name, r.model_json FROM version_objects vo
      JOIN objects o ON o.id = vo.object_id JOIN object_revisions r ON r.id = vo.revision_id
     WHERE vo.version_id = ?";
/// 객체 모델은 그 Database 의 dialect·객체 kind 와 함께 본다 (foreign_key_check 를 지나 모든 리비전이 Database 에 닿는다)
const MODELS_SQL: &str = "
    SELECT r.model_json, d.dialect, o.kind FROM object_revisions r
      JOIN objects o ON o.id = r.object_id JOIN schemas s ON s.id = o.schema_id JOIN databases d ON d.id = s.database_id";
/// SQLite 기본 캐시(SQLITE_DEFAULT_CACHE_SIZE, 약 2 MiB). 스키마를 읽을 때 머리글 48의 값이 캐시 한도가 되는 것을 덮는다.
/// 이 PRAGMA 도 스키마를 읽으므로 게이트 연결에서는 게이트 뒤에 쓴다 (그 앞에 읽는 페이지는 게이트 상한으로 묶인다)
const DEFAULT_CACHE_SIZE: &str = "PRAGMA cache_size = -2000";

/// 검증 실패. `Other` 는 Node 의 그 밖의 예외(`${NOT_TDM} (${e.message})`) 자리다 — 문구는 계약이 아니다 (판정 S2)
enum Fail {
    App(AppError),
    Other(String),
}

impl From<AppError> for Fail {
    fn from(err: AppError) -> Self {
        Fail::App(err)
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(err: rusqlite::Error) -> Self {
        Fail::Other(err.to_string())
    }
}

impl From<DbError> for Fail {
    fn from(err: DbError) -> Self {
        Fail::Other(err.to_string())
    }
}

impl From<io::Error> for Fail {
    fn from(err: io::Error) -> Self {
        Fail::Other(err.to_string())
    }
}

fn bad(message: &str) -> Fail {
    Fail::App(AppError::new(StatusCode::BAD_REQUEST, message))
}

/// `openBundle`: 실패하면 연결을 닫고 400 이다
pub fn open_bundle(path: &Path) -> Result<Bundle, AppError> {
    // 없는 경로를 새 파일로 만들지 않는다 (아래 열기도 CREATE 없이 연다)
    if !path.exists() {
        return Err(AppError::new(StatusCode::BAD_REQUEST, NOT_TDM));
    }
    open_verified(path).map_err(|fail| match fail {
        Fail::App(err) => err,
        Fail::Other(message) => {
            AppError::new(StatusCode::BAD_REQUEST, format!("{NOT_TDM} ({message})"))
        }
    })
}

/// 파일을 스키마 검사용 연결로 연 뒤, 통계를 비운 파일을 다시 열어 나머지를 검증한다.
/// 꾸민 통계로 정한 행 추정값은 연결이 들고 있으므로(같은 연결의 ANALYZE 로는 지워지지 않는다) 다시 열어야 기본 계획이 된다.
/// 통계 DELETE 는 받은 파일에 쓰는 첫 일이라, 그 전에 빈 페이지 목록·ptrmap 까지 integrity_check 로 보고, 그 뒤에는 다시 판정한다
fn open_verified(path: &Path) -> Result<Bundle, Fail> {
    let gate = open_untrusted(path)?;
    if int(&gate, "PRAGMA application_id")? != TRANSFER_APP_ID {
        return Err(bad(NOT_TDM));
    }
    let reference = check_schema(&gate, path)?;
    gate.execute_batch(DEFAULT_CACHE_SIZE)?;
    check_integrity(&gate)?;
    clear_stats(&gate)?;
    gate.close().map_err(|(_, err)| err)?;
    // 다시 연 연결은 첫 PRAGMA 에서 스키마(통계 포함)를 읽으므로, 쓴 뒤의 파일을 그 전에 바이트로 판정한다
    allowed(schema_gate::judge_file(path, &reference)?)?;
    let conn = open_untrusted(path)?;
    conn.execute_batch(DEFAULT_CACHE_SIZE)?;
    let refs = verify(&conn)?;
    Ok(Bundle { conn, refs })
}

fn open_untrusted(path: &Path) -> Result<Connection, Fail> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    // node:sqlite 기본값처럼 큰따옴표 문자열 금지·defensive (carry §1). trusted_schema=OFF 는 스키마 객체(뷰·트리거·생성 열 등) 안에서
    // 안전하지 않은 함수·가상 테이블을 못 쓰게 할 뿐이다. 뷰·트리거 자체는 check_schema 가 따로 거부한다
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.execute_batch("PRAGMA trusted_schema = OFF")?;
    Ok(conn)
}

/// 게이트는 통계 표의 DDL 과 크기만 본다. 내용(행 추정값)은 꾸밀 수 있어 받은 사본에서 비운다.
/// SQLite 처럼 이름만 대소문자 없이 본다 (type 은 게이트가 'table' 로 고정한다)
fn clear_stats(conn: &Connection) -> Result<(), Fail> {
    for table in ["sqlite_stat1", "sqlite_stat4"] {
        let exists = conn
            .prepare("SELECT 1 FROM sqlite_schema WHERE name = ? COLLATE NOCASE")?
            .exists([table])?;
        if exists {
            conn.execute_batch(&format!("DELETE FROM {table}"))?;
        }
    }
    Ok(())
}

fn int(conn: &Connection, sql: &str) -> rusqlite::Result<i64> {
    conn.query_row(sql, [], |row| row.get(0))
}

/// 계획에 기대지 않고, 평가하는 CHECK 도 게이트를 지난 기준 스키마의 것뿐이다
fn check_integrity(conn: &Connection) -> Result<(), Fail> {
    let integrity = conn.query_row("PRAGMA integrity_check", [], |row| {
        Ok(lossy_text(row.get_ref(0)?))
    })?;
    if integrity.as_deref() != Some("ok") {
        return Err(bad("내보내기 파일이 손상되었습니다"));
    }
    Ok(())
}

/// 파일은 게이트 연결의 integrity_check 를 지난 뒤 SQLite 자신의 통계 DELETE 로만 바뀌었고, 스키마는 바이트로 다시 판정했다
fn verify(conn: &Connection) -> Result<Vec<MappingRef>, Fail> {
    // 형식 번호는 스키마 버전과 무관하므로 모르는 형식은 마이그레이션 전에 거른다
    check_format(conn)?;

    conn.execute_batch("PRAGMA foreign_keys = ON")?;
    // 옛 버전 파일은 앱 스키마로 올린다 (근거 재판정은 대상에 붙인 뒤 가져오기에서)
    migrate(conn, None)?;
    if !same_structure(conn)? {
        return Err(bad(STRUCTURE));
    }
    verify_hashes(conn)?;

    // uid 는 가져올 때 대상과 짝짓는 키라 이 앱이 만드는 형식만 받는다
    let uids = column_texts(conn, "SELECT uid FROM databases")?;
    if uids.is_empty() {
        return Err(bad("내보내기 파일에 Database 가 없습니다"));
    }
    if !uids
        .iter()
        .all(|uid| uid.as_deref().is_some_and(is_database_uid))
    {
        return Err(bad("내보내기 파일의 Database 식별값이 올바르지 않습니다"));
    }
    if conn.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(bad("내보내기 파일의 데이터 관계가 올바르지 않습니다"));
    }

    let (refs, has_lone_surrogate) = read_refs(conn)?;
    // 내보내기는 고른 Database 에 걸린 매핑만 담는다 — 파일 속 Database 와 닿지 않는 ref 는 받지 않는다
    let in_file: HashSet<&str> = uids.iter().flatten().map(String::as_str).collect();
    if !refs
        .iter()
        .all(|r| r.db_uids().iter().any(|uid| in_file.contains(uid)))
    {
        return Err(bad(BAD_REFS));
    }
    verify_well_formed(conn, &refs, has_lone_surrogate)?;
    // 해시·관계·모델 모양을 본 뒤 원문을 다시 읽는다 (가장 비싼 검사라 마지막)
    verify_pg_models(conn)?;
    Ok(refs)
}

/// 가져올 PG 버전마다 저장된 객체 모델과 스키마 이름이, 그 버전 원문(schema_version_sources)을 지금 PG 파서로 읽은 것과 같아야 한다 —
/// 업로드와 같은 신뢰다. PG DDL 은 모델의 원문 글 칸(타입·인덱스·루틴 def, 기본값·CHECK 등)을 그대로 실으므로 꾸민 모델은 실행 문장을
/// 낼 수 있다 (최종 리뷰 B-C1, core 가드는 겹 방어다). 객체 키(kind, name)와 canonical JSON 으로 견주고 객체 순서·증거는 보지 않는다.
/// MySQL 버전은 보지 않는다. 어느 버전·객체가 다른지는 서버 stderr 에만 남긴다.
/// shortcut: 지금 PG 파서로 다시 읽어 견주므로, PG 파서가 바뀌어 PG_JUDGE_REV 를 올리면 옛 .tdm 의 PG 버전은 저장 모델과 달라 거부된다 — 그때 이 규칙을 다시 정한다
fn verify_pg_models(conn: &Connection) -> Result<(), Fail> {
    let mut stmt = conn.prepare(PG_VERSIONS_SQL)?;
    let mut rows = stmt.query([Dialect::Postgresql.as_str()])?;
    while let Some(row) = rows.next()? {
        let (id, version_no, schema): (i64, i64, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let source = lossy_text(row.get_ref(3)?).unwrap_or_default();
        if let Some(object) = pg_model_difference(conn, id, &schema, &source)? {
            let database = lossy_text(row.get_ref(4)?).unwrap_or_default();
            let _ = writeln!(
                io::stderr(),
                "가져오기 거부: PostgreSQL {database:?}/{schema:?} v{version_no}(파일의 버전 {id})의 {object:?} 가 원문을 다시 읽은 모델과 다릅니다"
            );
            return Err(bad(PG_MODEL_MISMATCH));
        }
    }
    Ok(())
}

/// 원문을 다시 읽은 모델과 다른 첫 객체 키. 스키마 이름이 다르면 `schema:{원문 이름}` 이다
fn pg_model_difference(
    conn: &Connection,
    version_id: i64,
    schema: &str,
    source: &str,
) -> Result<Option<String>, Fail> {
    let (name, parsed) = pg_stored_objects(source).map_err(|e| Fail::Other(e.to_string()))?;
    if name != schema {
        return Ok(Some(format!("schema:{name}")));
    }
    let mut stmt = conn.prepare(VERSION_MODELS_SQL)?;
    let stored = stmt.query_map([version_id], |row| {
        let (kind, name): (String, String) = (row.get(0)?, row.get(1)?);
        let json = lossy_text(row.get_ref(2)?).unwrap_or_default();
        Ok((pg_object_key(&kind, &name), json))
    })?;
    Ok(first_difference(
        parsed,
        stored.collect::<rusqlite::Result<_>>()?,
    ))
}

/// 두 (키, JSON) 목록이 순서와 무관하게 다르면 처음 다른 키. 한쪽에서 키가 겹치면 그 키다 (업로드는 같은 이름의 객체를 받지 않는다)
fn first_difference(
    parsed: Vec<(String, String)>,
    stored: Vec<(String, String)>,
) -> Option<String> {
    let (expected, stored) = match (by_key(parsed), by_key(stored)) {
        (Ok(expected), Ok(stored)) => (expected, stored),
        (Err(key), _) | (_, Err(key)) => return Some(key),
    };
    (expected.keys().chain(stored.keys()))
        .find(|k| expected.get(*k) != stored.get(*k))
        .cloned()
}

/// 키 → JSON. 키가 겹치면 그 키
fn by_key(pairs: Vec<(String, String)>) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for (key, json) in pairs {
        if map.contains_key(&key) {
            return Err(key);
        }
        map.insert(key, json);
    }
    Ok(map)
}

/// 행을 읽거나 스키마 식을 평가하기 전에 스키마만 본다. 여기까지 연결이 부른 PRAGMA(application_id·user_version 등)는 스키마를 읽지 않는다.
/// SQLite 는 스키마를 읽을 때 통계 표를 질의하므로 파일 바이트에서 먼저 보고, SQLite 가 읽은 스키마도 한 번 더 맞춘다
fn check_schema(conn: &Connection, path: &Path) -> Result<Vec<SchemaRow>, Fail> {
    let version = int(conn, "PRAGMA user_version")?;
    if version > i64::from(latest_migration_version()) {
        return Err(bad(
            "이 파일은 더 새 버전의 앱에서 내보냈습니다 — 앱을 새 버전으로 올리세요",
        ));
    }
    let version = u32::try_from(version).map_err(|_| bad(STRUCTURE))?;
    let reference = schema_gate::reference_rows(version)?;
    allowed(schema_gate::judge_file(path, &reference)?)?;
    allowed(schema_gate::judge(
        &schema_gate::schema_rows(conn)?,
        &reference,
    ))?;
    Ok(reference)
}

fn allowed(verdict: Verdict) -> Result<(), Fail> {
    match verdict {
        Verdict::Same => Ok(()),
        Verdict::Forbidden => Err(bad(FORBIDDEN)),
        Verdict::Different => Err(bad(STRUCTURE)),
    }
}

/// transfer_meta 의 format 은 문자열 "1" 만 받는다. 다른 값은 JS 템플릿 문자열처럼 적는다 (`${format ?? '없음'}`)
fn check_format(conn: &Connection) -> Result<(), Fail> {
    let format = conn
        .query_row(
            "SELECT value FROM transfer_meta WHERE key = 'format'",
            [],
            |row| {
                let value = row.get_ref(0)?;
                let is_text = matches!(value, ValueRef::Text(_));
                Ok(js_template(value).map(|shown| (is_text, shown)))
            },
        )
        .optional()?
        .flatten();
    match format {
        Some((true, shown)) if shown == TRANSFER_FORMAT.to_string() => Ok(()),
        other => {
            let shown = other.map_or_else(|| "없음".to_owned(), |(_, shown)| shown);
            Err(bad(&format!("지원하지 않는 내보내기 형식입니다 ({shown})")))
        }
    }
}

/// `${value}` (NULL 은 None). node:sqlite 는 BLOB 을 Uint8Array 로 주고 템플릿은 바이트를 쉼표로 잇는다
fn js_template(value: ValueRef<'_>) -> Option<String> {
    match value {
        ValueRef::Null => None,
        ValueRef::Integer(n) => Some(n.to_string()),
        ValueRef::Real(x) => Some(number_to_string(x)),
        ValueRef::Text(_) => lossy_text(value),
        ValueRef::Blob(bytes) => Some(
            bytes
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(","),
        ),
    }
}

/// 첫 열을 TEXT 로 (TEXT 가 아니면 None)
fn column_texts(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<Option<String>>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| Ok(lossy_text(row.get_ref(0)?)))?;
    rows.collect()
}

/// 가져오기는 원문 해시로 이력을 맞대고 리비전 해시로 리비전을 재사용하므로, 파일이 준 해시를 내용으로 다시 계산해 대조한다 (model_hash 는 보지 않는다).
/// 원문이 없는(문자열이 아닌) 버전도 대조할 수 없어 거부한다. 원문·모델이 클 수 있어 한 행씩 읽는다
fn verify_hashes(conn: &Connection) -> Result<(), Fail> {
    let checks = [
        "SELECT s.source_text, v.source_sha256 FROM schema_versions v LEFT JOIN schema_version_sources s ON s.version_id = v.id",
        "SELECT model_json, content_hash FROM object_revisions",
    ];
    for sql in checks {
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (content, hash) = (lossy_text(row.get_ref(0)?), lossy_text(row.get_ref(1)?));
            let matched = matches!((content, hash), (Some(c), Some(h)) if sha256(&c) == h);
            if !matched {
                return Err(bad(TAMPERED));
            }
        }
    }
    Ok(())
}

/// transfer_refs 를 id 순으로 읽어 검증한다. 짝 없는 서로게이트 이스케이프가 있었는지도 돌려준다 (거부는 verify_well_formed 차례에)
fn read_refs(conn: &Connection) -> Result<(Vec<MappingRef>, bool), Fail> {
    let schema = mapping_ref_schema();
    let mut stmt = conn.prepare("SELECT payload FROM transfer_refs ORDER BY id")?;
    let mut rows = stmt.query([])?;
    let mut refs = Vec::new();
    let mut has_lone_surrogate = false;
    while let Some(row) = rows.next()? {
        let payload = lossy_text(row.get_ref(0)?).ok_or_else(|| bad(BAD_REFS))?;
        let parsed = parse_json(&payload).map_err(|_| bad(BAD_REFS))?;
        let value = safe_parse(&schema, Some(&parsed.value)).map_err(|_| bad(BAD_REFS))?;
        refs.push(MappingRef::from_json(&value).ok_or_else(|| bad(BAD_REFS))?);
        has_lone_surrogate |= parsed.has_lone_surrogate;
    }
    Ok((refs, has_lone_surrogate))
}

/// JSON 텍스트를 읽어 짝 없는 서로게이트가 있는지. JSON 이 아니면 Node 의 SyntaxError 처럼 '내보내기 파일이 아닙니다'로 거부한다
fn is_lone(json: &str) -> Result<bool, Fail> {
    parse_json(json)
        .map(|parsed| parsed.has_lone_surrogate)
        .map_err(|_| Fail::Other("JSON 이 아닌 값이 있습니다".to_owned()))
}

/// 가져온 모델·근거·매핑 원문은 뒤에 JSON 으로 읽혀 core 에 들어간다. 그 JSON 이 짝 없는 서로게이트(`\ud800` 같은 이스케이프)를 담고 있으면 받지 않는다.
/// 매핑 원문은 parseDmsMapping 처럼 앞의 BOM 을 떼고 읽는다.
/// ref 는 payload 텍스트 전체를 본다 — Node 는 zod 가 남긴 값만 보므로 모르는 키·겹친 키에만 든 이스케이프도 여기서는 거부한다 (닫힌 쪽).
/// 모델은 버전 상세가, 매핑 원문은 diff·전환 흐름이 다시 풀므로 그 타입·파서로 풀리지 않으면 받지 않는다 (받으면 그때 500 이다)
fn verify_well_formed(
    conn: &Connection,
    refs: &[MappingRef],
    refs_have_lone_surrogate: bool,
) -> Result<(), Fail> {
    let lone = || bad(LONE_SURROGATE_MESSAGE);
    if refs_have_lone_surrogate {
        return Err(lone());
    }
    let sources = refs.iter().flat_map(|r| match r {
        MappingRef::MigrationPair(p) => p.revisions.as_slice(),
        MappingRef::RenameSet(_) => &[][..],
    });
    for revision in sources {
        let source = revision
            .source
            .strip_prefix('\u{FEFF}')
            .unwrap_or(&revision.source);
        if is_lone(source)? {
            return Err(lone());
        }
        // 기본 옵션으로 풀리면 parse_stored 도 풀린다 (from 스키마가 없으면 그쪽도 기본 옵션으로 다시 푼다)
        if parse_dms_mapping(&revision.source, &ParseDmsOptions::default()).is_err() {
            return Err(bad(BAD_REFS));
        }
    }
    for (sql, is_model) in [
        (MODELS_SQL, true),
        (
            "SELECT evidence_json AS json FROM schema_version_evidence",
            false,
        ),
    ] {
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            // TEXT 가 아닌 값은 STRICT 가 아닌 꾸민 표에서만 나온다. 해시 검사를 지난 모델은 TEXT 다
            let Some(json) = lossy_text(row.get_ref(0)?) else {
                continue;
            };
            if is_lone(&json)? {
                return Err(lone());
            }
            if is_model && !is_object_model(&json, dialect_at(row, 1)?, &row.get::<_, String>(2)?) {
                return Err(Fail::Other(NOT_MODEL.to_owned()));
            }
        }
    }
    Ok(())
}

/// `load_version` 이 나눈 그대로 core 타입으로 풀리는지. MySQL 은 JSON 의 kind 로 `schema_model` 의 타입을 본다 (null·kind 없는 값은 Routine 으로
/// 풀다 실패한다). PG 는 객체 행의 kind 로 `pg_schema_model` 의 타입을 본다
fn is_object_model(json: &str, dialect: Dialect, kind: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return false;
    };
    match dialect {
        Dialect::Mysql => match value.get("kind").and_then(Value::as_str) {
            Some("table") => serde_json::from_value::<Table>(value).is_ok(),
            Some("view") => serde_json::from_value::<View>(value).is_ok(),
            _ => serde_json::from_value::<Routine>(value).is_ok(),
        },
        Dialect::Postgresql => is_pg_object_model(value, kind),
    }
}

fn is_pg_object_model(value: Value, kind: &str) -> bool {
    match kind {
        "table" => serde_json::from_value::<PgTable>(value).is_ok(),
        "view" | "materialized_view" => serde_json::from_value::<PgView>(value).is_ok(),
        "function" | "procedure" => serde_json::from_value::<PgRoutine>(value).is_ok(),
        "sequence" => serde_json::from_value::<PgSequence>(value).is_ok(),
        "type" => serde_json::from_value::<PgType>(value).is_ok(),
        "extension" => serde_json::from_value::<PgExtension>(value).is_ok(),
        _ => false,
    }
}

/// 마이그레이션 뒤 표·인덱스 이름과 표마다 열(이름·타입·NOT NULL·PK·숨김/생성)·인덱스(자동 인덱스 포함: UNIQUE·출처·부분 여부, 키 열·순서·콜레이션)·외래 키를
/// 최신 기준(파일 전용 표 포함)과 비교한다. 가져오기(merge)는 UNIQUE·FK 를 믿고 쓰므로 제약을 뺀 파일도 거른다. DDL 원문은 마이그레이션 전에 [`check_schema`] 가 본다
fn same_structure(conn: &Connection) -> Result<bool, Fail> {
    let reference = schema_gate::reference_db(None)?;
    Ok(structure_of(&reference)? == structure_of(conn)?)
}

/// 이름은 파일에서 온 값이라 SQL 에 끼우지 않고 pragma 함수에 바인딩한다
fn structure_of(conn: &Connection) -> rusqlite::Result<Value> {
    let objects = rows_json(
        conn,
        "SELECT type, name FROM sqlite_schema WHERE type IN ('table', 'index') AND name NOT LIKE 'sqlite_%' ORDER BY type, name",
        None,
    )?;
    let tables = objects
        .iter()
        .filter(|o| o["type"] == "table")
        .filter_map(|o| o["name"].as_str())
        .map(|table| table_structure(conn, table))
        .collect::<rusqlite::Result<Vec<Value>>>()?;
    Ok(json!({"objects": objects, "tables": tables}))
}

fn table_structure(conn: &Connection, table: &str) -> rusqlite::Result<Value> {
    let cols = rows_json(
        conn,
        r#"SELECT name, type, "notnull", pk, hidden FROM pragma_table_xinfo(?)"#,
        Some(table),
    )?;
    let indexes = rows_json(
        conn,
        r#"SELECT name, "unique", origin, partial FROM pragma_index_list(?) ORDER BY name"#,
        Some(table),
    )?
    .into_iter()
    .map(|mut index| -> rusqlite::Result<Value> {
        let name = index["name"].as_str().unwrap_or_default().to_owned();
        index["keys"] = rows_json(
            conn,
            r#"SELECT seqno, cid, name, "desc", coll, "key" FROM pragma_index_xinfo(?) ORDER BY seqno"#,
            Some(name.as_str()),
        )?
        .into();
        Ok(index)
    })
    .collect::<rusqlite::Result<Vec<Value>>>()?;
    let foreign_keys = rows_json(
        conn,
        r#"SELECT id, seq, "table", "from", "to", on_update, on_delete, "match" FROM pragma_foreign_key_list(?) ORDER BY id, seq"#,
        Some(table),
    )?;
    Ok(json!({
        "table": table,
        "cols": cols,
        "indexes": indexes,
        "foreignKeys": foreign_keys,
    }))
}

/// 행마다 `{열 이름: 값}` (node:sqlite `all`). TEXT 는 lossy, BLOB 은 바이트 배열이다
fn rows_json(conn: &Connection, sql: &str, param: Option<&str>) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(sql)?;
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let params: Vec<&str> = param.into_iter().collect();
    let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
        let mut object = Map::new();
        for (i, name) in names.iter().enumerate() {
            let value = match row.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => n.into(),
                ValueRef::Real(x) => x.into(),
                text @ ValueRef::Text(_) => lossy_text(text).into(),
                ValueRef::Blob(bytes) => bytes.into(),
            };
            object.insert(name.clone(), value);
        }
        Ok(Value::Object(object))
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::first_difference;

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        (items.iter())
            .map(|(key, json)| ((*key).to_owned(), (*json).to_owned()))
            .collect()
    }

    /// 객체 순서는 보지 않고, 빠지거나 더 있는 객체·JSON 이 다른 객체·겹친 키는 그 키를 낸다
    #[test]
    fn first_difference_ignores_order_and_names_the_object() {
        let file = pairs(&[("table:t", "1"), ("type:e", "2")]);
        let differs = |stored: &[(&str, &str)]| first_difference(file.clone(), pairs(stored));
        assert_eq!(differs(&[("type:e", "2"), ("table:t", "1")]), None);
        assert_eq!(differs(&[("table:t", "1")]), Some("type:e".to_owned()));
        assert_eq!(
            differs(&[("table:t", "1"), ("type:e", "3")]),
            Some("type:e".to_owned())
        );
        let extra = &[("table:t", "1"), ("type:e", "2"), ("view:v", "4")];
        assert_eq!(differs(extra), Some("view:v".to_owned()));
        let twice = pairs(&[("table:t", "1"), ("table:t", "1")]);
        assert_eq!(
            first_difference(twice, pairs(&[("table:t", "1")])),
            Some("table:t".to_owned())
        );
    }
}
