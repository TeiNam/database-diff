//! 업로드한 덤프를 버전으로 저장한다 (services/ingest.ts, 정찰 §5). 직전 버전과 모델·근거가 같으면 duplicate 다.
//! ALTER 적용은 `evidence`·`before_create`·`on_created` 로 판정을 물려받고 같은 트랜잭션에서 파생 정보를 쓴다
use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value};
use tdm_core::canonical::canonical_json;
use tdm_core::dialect::{Dialect, DumpKind, rejection, sniff_dump};
use tdm_core::diff::routine_name_key;
use tdm_core::error::CoreError;
use tdm_core::js::{cmp_utf16, number_to_string};
use tdm_core::model::{EvidenceLevel, SchemaEvidence, UNIDENTIFIED_NAME};
use tdm_core::parse_dump::{
    ParseWarning, ParseWarningCode, ParseWarningKind, ParsedDump, parse_sql_dump,
};
use tdm_core::parse_md::parse_md_dump;
use tdm_core::pg::key::object_key as pg_object_key;
use tdm_core::pg::parse::{PgParsedDump, parse_pg_dump};
use tdm_core::suggest::SourceFormat;

use crate::app::ApiError;
use crate::auth::token::token_hash;
use crate::db::connection::with_tx;
use crate::errors::AppError;
use crate::repos::catalog::{ensure_database, ensure_schema};
use crate::repos::evidence::{
    JudgedBy, evidence_json, load_stale_reason, save_evidence, stored_evidence_json,
};
use crate::repos::versions::PG_OBJECT_LISTS;
use crate::time::{iso_from_ms, now_ms};

/// MySQL 모델의 객체 목록 (tables·views·routines 순서로 저장한다)
const OBJECT_LISTS: [&str; 3] = ["tables", "views", "routines"];
const ROUTINE_KINDS: [&str; 2] = ["function", "procedure"];
const DUMP_HINT: &str = " — 스키마 덤프(td-export) 파일인지 확인하세요";
const EMPTY_SCHEMA_MESSAGE: &str = "객체가 0개인 빈 스키마입니다 — 이 버전을 TARGET 으로 비교하면 객체 삭제는 수동 확인으로 막힙니다";
const UNVERIFIED_REASON: &str = "완전한 덤프인지 확인할 수 없습니다";
/// MySQL 만: PG 의 끝 표시 없음 사유(PG_NO_TRAILER)는 다시 내보내면 DROP 을 SQL 로 낸다는 안내까지 담고 있다
const UNVERIFIED_SUFFIX: &str = " — 이 버전을 TARGET 으로 비교하면 DROP TABLE·VIEW·ROUTINE·COLUMN·PARTITION 은 수동 확인 문장으로 나옵니다 (td-export 0.1.30+ 로 다시 추출하면 실행 문장으로 나옵니다)";

const LATEST_SQL: &str = "SELECT id, version_no, model_hash, source_format FROM schema_versions WHERE schema_id = ? ORDER BY version_no DESC LIMIT 1";
const NEXT_VERSION_NO: &str = "UPDATE schemas SET next_version_no = next_version_no + 1 WHERE id = ? RETURNING next_version_no - 1 AS n";
const NEXT_REVISION_NO: &str = "UPDATE objects SET next_revision_no = next_revision_no + 1 WHERE id = ? RETURNING next_revision_no - 1 AS n";
const INSERT_VERSION: &str = "
      INSERT INTO schema_versions (schema_id, version_no, source_format, source_filename, source_sha256, model_hash, note, uploaded_by, uploaded_at)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)";
const FIND_OBJECT: &str = "SELECT id FROM objects WHERE schema_id = ? AND kind = ? AND name = ?";
const LAST_REVISION: &str = "SELECT id, content_hash FROM object_revisions WHERE object_id = ? ORDER BY revision_no DESC LIMIT 1";
const INSERT_REVISION: &str = "INSERT INTO object_revisions (object_id, revision_no, content_hash, fidelity, parse_error, model_json) VALUES (?, ?, ?, ?, ?, ?)";

/// 새 버전을 만들기 직전에 부르는 검사 (`beforeCreate`). 오류면 아무것도 만들지 않는다
pub type BeforeCreate<'a> = &'a dyn Fn() -> Result<(), ApiError>;
/// 새 버전을 만든 뒤 그 id 로 부르는 쓰기 (`onCreated`)
pub type OnCreated<'a> = &'a dyn Fn(i64) -> Result<(), ApiError>;

/// `IngestInput`
#[derive(Clone, Copy, Default)]
pub struct IngestInput<'a> {
    pub database_name: &'a str,
    pub schema_name: &'a str,
    pub filename: &'a str,
    pub text: &'a str,
    pub note: Option<&'a str>,
    pub user_id: i64,
    /// 완전성 판정을 원문 대신 이 값으로 (ALTER 적용 버전: 기준 버전의 판정을 물려받는다)
    pub evidence: Option<&'a SchemaEvidence>,
    /// 중복이 아니어서 새 버전을 만들기 직전에 같은 트랜잭션 안에서 부른다 (duplicate 면 부르지 않는다)
    pub before_create: Option<BeforeCreate<'a>>,
    /// 새 버전을 만든 같은 트랜잭션 안에서 부른다 (duplicate 면 부르지 않는다)
    pub on_created: Option<OnCreated<'a>>,
}

/// `IngestResult.status`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IngestStatus {
    Ok,
    Duplicate,
}

impl IngestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            IngestStatus::Ok => "ok",
            IngestStatus::Duplicate => "duplicate",
        }
    }
}

/// `IngestResult`: duplicate 면 같은 내용의 직전 버전이다
#[derive(Debug, Clone, PartialEq)]
pub struct IngestResult {
    pub status: IngestStatus,
    pub version_id: i64,
    pub version_no: i64,
    pub warnings: Vec<ParseWarning>,
}

/// 검사를 마친 업로드
struct Checked {
    format: SourceFormat,
    /// 정의서의 dialect. Database 가 없으면 이 dialect 로 만들고, 있으면 같아야 한다
    dialect: Dialect,
    evidence: SchemaEvidence,
    hash: String,
    /// 파서가 만든 모델(MySQL SchemaModel·PgSchemaModel)의 JSON
    model: Value,
    warnings: Vec<ParseWarning>,
}

/// 원문·객체 JSON 의 sha256 소문자 hex (세션 토큰 해시와 같은 계산)
pub fn sha256(value: &str) -> String {
    token_hash(value)
}

fn bad_request(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, message)
}

/// core 의 예외(ParseError·LexError 등)는 사용자 오류가 아니다: 업로드 라우트가 로그를 남기고 '파일을 처리하지 못했습니다' 로 답한다
fn core_error(e: CoreError) -> ApiError {
    ApiError::Unhandled(e.message.into())
}

/// 객체 JSON 의 문자열 필드. shortcut: 파서가 늘 채우므로 없으면 빈 문자열로 본다(JS 는 "undefined"), 손상된 모델을 받게 되면 맞춘다
fn text_field<'v>(obj: &'v Value, key: &str) -> &'v str {
    obj.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn is_routine(obj: &Value) -> bool {
    ROUTINE_KINDS.contains(&text_field(obj, "kind"))
}

fn name_of(obj: &Value) -> String {
    text_field(obj, "name").to_owned()
}

/// MySQL 루틴은 이름 대소문자만 다르면 같은 객체다 (core diff 와 같은 키). PG 는 이름을 접지 않는다
fn has_folded_key(dialect: Dialect, obj: &Value) -> bool {
    dialect == Dialect::Mysql && is_routine(obj)
}

/// `objectKey`: MySQL 루틴 이름은 대소문자를 구분하지 않는다. PG 는 (kind, name) 을 대소문자 그대로 쓴다
fn object_key(dialect: Dialect, obj: &Value) -> String {
    let (kind, name) = (text_field(obj, "kind"), text_field(obj, "name"));
    match dialect {
        Dialect::Mysql if is_routine(obj) => format!("{kind}:{}", routine_name_key(name)),
        Dialect::Mysql => format!("{kind}:{name}"),
        Dialect::Postgresql => pg_object_key(kind, name),
    }
}

fn mysql_key(obj: &Value) -> String {
    object_key(Dialect::Mysql, obj)
}

/// 모델의 객체 목록 이름 (저장 순서)
fn object_lists(dialect: Dialect) -> &'static [&'static str] {
    match dialect {
        Dialect::Mysql => &OBJECT_LISTS,
        Dialect::Postgresql => &PG_OBJECT_LISTS,
    }
}

/// 목록 순서의 객체 JSON (MySQL tables·views·routines, PG 는 모델 필드 순서)
fn objects_of(dialect: Dialect, model: &Value) -> impl Iterator<Item = &Value> {
    object_lists(dialect).iter().flat_map(|key| {
        model
            .get(*key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    })
}

/// 키의 UTF-16 코드 단위 순서로 안정 정렬한 사본. model_hash 가 저장되므로 로케일과 무관한 비교를 쓴다
fn sorted_by(items: Option<&Value>, key: fn(&Value) -> String) -> Value {
    let mut keyed: Vec<(String, &Value)> = items
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|obj| (key(obj), obj))
        .collect();
    keyed.sort_by(|(a, _), (b, _)| cmp_utf16(a, b));
    Value::Array(keyed.into_iter().map(|(_, obj)| obj.clone()).collect())
}

/// `modelHash`: 덤프 안 객체 순서가 바뀌어도 같은 모델로 본다
pub fn model_hash(dialect: Dialect, model: &Value) -> String {
    match dialect {
        Dialect::Mysql => mysql_model_hash(model),
        Dialect::Postgresql => pg_model_hash(model),
    }
}

/// MySQL: 루틴이 없으면 루틴 지원 전과 같은 해시가 나오도록 키를 넣지 않는다
fn mysql_model_hash(model: &Value) -> String {
    let mut key = Map::new();
    key.insert("tables".into(), sorted_by(model.get("tables"), name_of));
    key.insert("views".into(), sorted_by(model.get("views"), name_of));
    let routines = model.get("routines");
    if routines
        .and_then(Value::as_array)
        .is_some_and(|r| !r.is_empty())
    {
        key.insert("routines".into(), sorted_by(routines, mysql_key));
    }
    sha256(&canonical_json(&Value::Object(key)))
}

/// PG: 여섯 목록을 모두 이름순으로 (빈 목록도 키를 넣는다)
fn pg_model_hash(model: &Value) -> String {
    let key: Map<String, Value> = PG_OBJECT_LISTS
        .iter()
        .map(|list| ((*list).to_owned(), sorted_by(model.get(*list), name_of)))
        .collect();
    sha256(&canonical_json(&Value::Object(key)))
}

/// dialect 에 맞는 파서가 읽은 정의서
#[derive(Debug, Clone)]
pub enum ParsedSource {
    Mysql(ParsedDump),
    Postgresql(PgParsedDump),
}

impl ParsedSource {
    pub fn warnings(&self) -> &[ParseWarning] {
        match self {
            Self::Mysql(p) => &p.warnings,
            Self::Postgresql(p) => &p.warnings,
        }
    }

    /// 원문 판정 (파서는 늘 판정한다)
    pub fn evidence(&self) -> Option<&SchemaEvidence> {
        match self {
            Self::Mysql(p) => p.model.evidence.as_ref(),
            Self::Postgresql(p) => p.model.evidence.as_ref(),
        }
    }

    /// 저장하는 모델 JSON
    pub fn model_json(&self) -> serde_json::Result<Value> {
        match self {
            Self::Mysql(p) => serde_json::to_value(&p.model),
            Self::Postgresql(p) => serde_json::to_value(&p.model),
        }
    }
}

/// `parseSource`. PG 파서는 실패하지 않는다 (문제는 경고·parseError·증거로 낸다). PG 는 SQL 만 받는다
pub fn parse_source(
    dialect: Dialect,
    format: SourceFormat,
    text: &str,
) -> Result<ParsedSource, CoreError> {
    match (dialect, format) {
        (Dialect::Mysql, SourceFormat::Sql) => parse_sql_dump(text).map(ParsedSource::Mysql),
        (Dialect::Mysql, SourceFormat::Md) => Ok(ParsedSource::Mysql(parse_md_dump(text))),
        (Dialect::Postgresql, SourceFormat::Sql | SourceFormat::Md) => {
            Ok(ParsedSource::Postgresql(parse_pg_dump(text)))
        }
    }
}

/// PG 원문을 업로드처럼 읽은 스키마 이름과 저장할 (객체 키, 모델 JSON) 목록 — `.tdm` 가져오기가 저장된 모델과 견준다
pub(crate) fn pg_stored_objects(text: &str) -> serde_json::Result<(String, Vec<(String, String)>)> {
    let model = serde_json::to_value(parse_pg_dump(text).model)?;
    let objects = objects_of(Dialect::Postgresql, &model)
        .map(|obj| (object_key(Dialect::Postgresql, obj), canonical_json(obj)))
        .collect();
    Ok((text_field(&model, "name").to_owned(), objects))
}

/// `source_format` 열의 값
fn format_name(format: SourceFormat) -> &'static str {
    match format {
        SourceFormat::Sql => "sql",
        SourceFormat::Md => "md",
    }
}

/// `/\.(sql|md)$/i` 의 한 갈래: JS 정규식의 i 는 (u 플래그 없이) ASCII 밖 글자를 ASCII 로 접지 않는다
pub(crate) fn has_extension(filename: &str, ext: &str) -> bool {
    let name = filename.as_bytes();
    name.len()
        .checked_sub(ext.len())
        .and_then(|start| name.get(start..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(ext.as_bytes()))
}

/// `formatOf`
fn format_of(filename: &str) -> Result<SourceFormat, AppError> {
    if has_extension(filename, ".sql") {
        Ok(SourceFormat::Sql)
    } else if has_extension(filename, ".md") {
        Ok(SourceFormat::Md)
    } else {
        Err(bad_request("지원하지 않는 파일 형식입니다 (.sql, .md)"))
    }
}

/// 덤프 종류로 나눈다 (파일 이름과 내용으로 판별). 받지 않는 PostgreSQL 파일(0.1.53 이하·cross-schema FK·Markdown)은 그 이유로 400 이다
fn dialect_of_dump(filename: &str, text: &str) -> Result<Dialect, AppError> {
    let kind = sniff_dump(filename, text);
    match kind {
        DumpKind::Mysql => Ok(Dialect::Mysql),
        DumpKind::Postgresql => Ok(Dialect::Postgresql),
        DumpKind::PgLegacy | DumpKind::PgCrossSchema | DumpKind::PgMarkdown => {
            Err(bad_request(rejection(kind).unwrap_or_default()))
        }
    }
}

/// `bad.map((w) => w.line).join(', ')`
fn line_list(warnings: &[&ParseWarning]) -> String {
    let lines: Vec<String> = warnings.iter().map(|w| number_to_string(w.line)).collect();
    lines.join(", ")
}

/// `assertSchemaDump`: 스키마 정의가 아닌 문장(ALTER·INSERT 등)·구조(MD 제목·Table List 없음)가 있으면 거부한다 (14회차 1)
fn assert_schema_dump(warnings: &[ParseWarning]) -> Result<(), AppError> {
    let bad: Vec<&ParseWarning> = warnings
        .iter()
        .filter(|w| w.code == ParseWarningCode::NonSchema)
        .collect();
    let Some(first) = bad.first() else {
        return Ok(());
    };
    let whole_file = bad
        .iter()
        .any(|w| w.kind == ParseWarningKind::Schema && w.message.contains("정의서가 아닙니다"));
    let place = if whole_file {
        String::new()
    } else {
        format!(" (줄 {})", line_list(&bad))
    };
    Err(bad_request(format!("{}{place}{DUMP_HINT}", first.message)))
}

/// `assertIdentified`: 이름을 알 수 없는 파싱 실패 문장(스키마 덤프가 아닌 내용 등)이 있으면 거부한다. 불완전한 버전을 TARGET 으로 비교하면 빠진 객체가 DROP 된다
fn assert_identified(warnings: &[ParseWarning]) -> Result<(), AppError> {
    let bad: Vec<&ParseWarning> = warnings
        .iter()
        .filter(|w| w.code == ParseWarningCode::ParseError && w.object == UNIDENTIFIED_NAME)
        .collect();
    if bad.is_empty() {
        return Ok(());
    }
    Err(bad_request(format!(
        "식별할 수 없는 문장이 있습니다 (줄 {}){DUMP_HINT}",
        line_list(&bad)
    )))
}

/// 서버가 붙이는 스키마 경고 (1번 줄)
fn schema_warning(code: ParseWarningCode, object: &str, message: String) -> ParseWarning {
    ParseWarning {
        code,
        kind: ParseWarningKind::Schema,
        object: object.to_owned(),
        line: 1.0,
        message,
    }
}

/// `withEmptySchemaWarning`: 객체 0개는 td-export SQL 헤더(`/* Database : x */`)가 있으면 빈 스키마로 받고 경고를 남긴다. 그 밖(헤더 없는 SQL, MD)은 거부한다.
/// PG 는 헤더가 있는 파일만 PG 로 판별하므로 스키마 이름을 읽었으면 받는다
fn with_empty_schema_warning(
    dialect: Dialect,
    format: SourceFormat,
    model: &Value,
    mut warnings: Vec<ParseWarning>,
) -> Result<Vec<ParseWarning>, AppError> {
    if objects_of(dialect, model).next().is_some() {
        return Ok(warnings);
    }
    let name = text_field(model, "name");
    if format != SourceFormat::Sql || name.is_empty() {
        return Err(bad_request("파일에서 테이블이나 뷰를 찾지 못했습니다"));
    }
    let message = EMPTY_SCHEMA_MESSAGE.to_owned();
    warnings.push(schema_warning(ParseWarningCode::EmptySchema, name, message));
    Ok(warnings)
}

/// `withUnverifiedWarning`: 완전하다는 증거도 불완전하다는 증거도 없는 파일(td-export 0.1.15 SQL, 끝 표시 없는 PG SQL 등)은 받되, 이 버전을
/// TARGET 으로 비교하면 삭제 문장이 수동 확인이 된다고 안내한다 (15회차 3)
fn with_unverified_warning(
    dialect: Dialect,
    evidence: &SchemaEvidence,
    name: &str,
    mut warnings: Vec<ParseWarning>,
) -> Vec<ParseWarning> {
    if evidence.level != EvidenceLevel::Unknown {
        return warnings;
    }
    let reason = evidence.reason.as_deref().unwrap_or(UNVERIFIED_REASON);
    let suffix = match dialect {
        Dialect::Mysql => UNVERIFIED_SUFFIX,
        Dialect::Postgresql => "",
    };
    let message = format!("{reason}{suffix}");
    warnings.push(schema_warning(ParseWarningCode::Unverified, name, message));
    warnings
}

/// PG 정의 글(기본값·CHECK·인덱스·뷰·함수)에는 스키마 이름이 들어 있어, 다른 이름으로 저장하면 DDL 의 한정자가 틀린다 (대소문자까지 같아야 한다)
fn assert_pg_schema_name(
    dialect: Dialect,
    model: &Value,
    schema_name: &str,
) -> Result<(), AppError> {
    let header = text_field(model, "name");
    match dialect {
        Dialect::Postgresql if header != schema_name => Err(bad_request(format!(
            "PostgreSQL 은 Schema 이름이 정의서의 스키마 이름({header})과 같아야 합니다"
        ))),
        Dialect::Mysql | Dialect::Postgresql => Ok(()),
    }
}

/// `assertUniqueNames`
fn assert_unique_names(dialect: Dialect, model: &Value) -> Result<(), AppError> {
    let mut seen = HashSet::new();
    for obj in objects_of(dialect, model) {
        if !seen.insert(object_key(dialect, obj)) {
            let name = text_field(obj, "name");
            return Err(bad_request(format!(
                "같은 이름의 객체가 두 번 정의되어 있습니다: {name}"
            )));
        }
    }
    Ok(())
}

/// 파서가 판정하지 못한 모델 (파서는 항상 판정하므로 방어용)
fn unjudged() -> SchemaEvidence {
    SchemaEvidence {
        level: EvidenceLevel::Unknown,
        reason: Some("완전성 판정이 없습니다".to_owned()),
        objects: Vec::new(),
    }
}

/// DB 를 보기 전 단계: 형식·파싱·거부 검사·경고·모델 해시 (ingest 의 트랜잭션 앞부분)
fn check(input: &IngestInput<'_>) -> Result<Checked, ApiError> {
    let format = format_of(input.filename)?;
    let dialect = dialect_of_dump(input.filename, input.text)?;
    let parsed = parse_source(dialect, format, input.text).map_err(core_error)?;
    assert_schema_dump(parsed.warnings())?;
    assert_identified(parsed.warnings())?;
    let model = parsed
        .model_json()
        .map_err(|e| ApiError::Unhandled(Box::new(e)))?;
    assert_pg_schema_name(dialect, &model, input.schema_name)?;
    // 완전성 증거를 버전마다 저장해 diff 가 TARGET 일 때 증거가 complete 가 아니면 부재 기반 파괴 문장을 막는다 (15회차)
    let evidence = input
        .evidence
        .or(parsed.evidence())
        .cloned()
        .unwrap_or_else(unjudged);
    let warnings = parsed.warnings().to_vec();
    let warnings = with_empty_schema_warning(dialect, format, &model, warnings)?;
    let name = text_field(&model, "name");
    let warnings = with_unverified_warning(dialect, &evidence, name, warnings);
    assert_unique_names(dialect, &model)?;
    let hash = model_hash(dialect, &model);
    Ok(Checked {
        format,
        dialect,
        evidence,
        hash,
        model,
        warnings,
    })
}

/// `ingest`: 검사한 뒤 한 트랜잭션에서 직전 버전과 비교해 duplicate 이거나 새 버전을 만든다.
/// 부르는 쪽이 연결을 잡고 있으므로 읽기→판단→쓰기 사이에 다른 요청이 끼지 않는다 (판정 S9)
pub fn ingest(conn: &Connection, input: &IngestInput<'_>) -> Result<IngestResult, ApiError> {
    let checked = check(input)?;
    with_tx(conn, move || save(conn, input, checked))
}

fn save(conn: &Connection, input: &IngestInput<'_>, up: Checked) -> Result<IngestResult, ApiError> {
    let database_id = ensure_database(conn, input.database_name, up.dialect)?;
    let schema_id = ensure_schema(conn, database_id, input.schema_name)?;
    if let Some((version_id, version_no)) = duplicate_of(conn, schema_id, &up)? {
        return Ok(IngestResult {
            status: IngestStatus::Duplicate,
            version_id,
            version_no,
            warnings: up.warnings,
        });
    }
    if let Some(before_create) = input.before_create {
        before_create()?;
    }
    let version_no = take_number(conn, NEXT_VERSION_NO, schema_id)?;
    let uploaded_at = iso_from_ms(now_ms());
    let row = (
        schema_id,
        version_no,
        format_name(up.format),
        input.filename,
        sha256(input.text),
        &up.hash,
        input.note,
        input.user_id,
        uploaded_at,
    );
    conn.execute(INSERT_VERSION, row)?;
    let version_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO schema_version_sources (version_id, source_text) VALUES (?, ?)",
        (version_id, input.text),
    )?;
    save_evidence(
        conn,
        version_id,
        &up.evidence,
        JudgedBy::Ingest,
        up.dialect,
        None,
    )?;
    // MySQL 루틴만 이 접은 키로 찾는다 (PG 는 이름 그대로 찾는다)
    let mut routine_ids = routine_object_ids(conn, schema_id)?;
    for obj in objects_of(up.dialect, &up.model) {
        link_object(
            conn,
            schema_id,
            version_id,
            up.dialect,
            obj,
            &mut routine_ids,
        )?;
    }
    if let Some(on_created) = input.on_created {
        on_created(version_id)?;
    }
    Ok(IngestResult {
        status: IngestStatus::Ok,
        version_id,
        version_no,
        warnings: up.warnings,
    })
}

/// 직전 버전이 이 업로드와 같은가: (id, 번호). 모델이 같아도 완전성 증거가 다르면(끊긴 파일·0.1.15 형식 → 완전한 파일) 새 버전이다.
/// MD 출처는 루틴을 알 수 없어 해시가 같아도 루틴을 아는 버전(SQL)과 모르는 버전(MD)은 합치지 않는다. 예전 파서로 저장된 모델(stale)인
/// 버전과도 합치지 않는다 — 같은 원문을 다시 올려 지금 파서 모델로 새 버전을 만드는 것이 stale 버전을 벗어나는 길이다 (16회차 2)
fn duplicate_of(
    conn: &Connection,
    schema_id: i64,
    up: &Checked,
) -> rusqlite::Result<Option<(i64, i64)>> {
    let latest = conn
        .query_row(LATEST_SQL, [schema_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .optional()?;
    let Some((id, version_no, hash, format)) = latest else {
        return Ok(None);
    };
    let same = hash == up.hash
        && (format != "md") == (up.format != SourceFormat::Md)
        && stored_evidence_json(conn, id)?.as_deref() == Some(evidence_json(&up.evidence).as_str())
        && load_stale_reason(conn, id)?.is_none();
    Ok(same.then_some((id, version_no)))
}

/// 번호 카운터를 같은 트랜잭션 안에서 1 올리고 올리기 전 값을 쓴다 (지운 번호를 다시 쓰지 않는다)
fn take_number(conn: &Connection, sql: &str, id: i64) -> Result<i64, ApiError> {
    let n: Option<i64> = conn.query_row(sql, [id], |row| row.get(0)).optional()?;
    n.ok_or_else(|| ApiError::Unhandled(format!("번호 카운터 행이 없습니다: {id}").into()))
}

/// `routineObjectIds`: 루틴 객체 id (objectKey → id). 루틴은 이름 대소문자만 바뀌어도 같은 객체다 — SQLite NOCASE 는 ASCII 만 접으므로
/// core 와 같은 키(routine_name_key)로 맞춘다. 객체 이름은 처음 표기를 유지하고 리비전 모델에 새 표기가 남는다
pub fn routine_object_ids(
    conn: &Connection,
    schema_id: i64,
) -> rusqlite::Result<HashMap<String, i64>> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, name FROM objects WHERE schema_id = ? AND kind IN ('function', 'procedure') ORDER BY id",
    )?;
    let rows = stmt.query_map([schema_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut ids = HashMap::new();
    for row in rows {
        let (id, kind, name) = row?;
        ids.entry(format!("{kind}:{}", routine_name_key(&name)))
            .or_insert(id);
    }
    Ok(ids)
}

/// `objectIdOf`: 없으면 객체를 만든다
fn object_id_of(
    conn: &Connection,
    schema_id: i64,
    dialect: Dialect,
    obj: &Value,
    routine_ids: &mut HashMap<String, i64>,
) -> rusqlite::Result<i64> {
    let (kind, name) = (text_field(obj, "kind"), text_field(obj, "name"));
    let folded = has_folded_key(dialect, obj);
    let found = if folded {
        routine_ids.get(&object_key(dialect, obj)).copied()
    } else {
        conn.query_row(FIND_OBJECT, (schema_id, kind, name), |row| row.get(0))
            .optional()?
    };
    if let Some(id) = found {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO objects (schema_id, kind, name) VALUES (?, ?, ?)",
        (schema_id, kind, name),
    )?;
    let id = conn.last_insert_rowid();
    if folded {
        routine_ids.insert(object_key(dialect, obj), id);
    }
    Ok(id)
}

/// `linkObject`: 객체 내용 해시가 직전 리비전과 같으면 그 리비전을 다시 쓰고, 다르면 새 리비전을 만든다
fn link_object(
    conn: &Connection,
    schema_id: i64,
    version_id: i64,
    dialect: Dialect,
    obj: &Value,
    routine_ids: &mut HashMap<String, i64>,
) -> Result<(), ApiError> {
    let object_id = object_id_of(conn, schema_id, dialect, obj, routine_ids)?;
    let json = canonical_json(obj);
    let content_hash = sha256(&json);
    let last: Option<(i64, String)> = conn
        .query_row(LAST_REVISION, [object_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let revision_id = match last {
        Some((id, hash)) if hash == content_hash => id,
        _ => {
            let revision_no = take_number(conn, NEXT_REVISION_NO, object_id)?;
            let fidelity = if is_routine(obj) {
                "full"
            } else {
                text_field(obj, "fidelity")
            };
            let parse_error = obj.get("parseError").and_then(Value::as_str);
            let row = (
                object_id,
                revision_no,
                &content_hash,
                fidelity,
                parse_error,
                &json,
            );
            conn.execute(INSERT_REVISION, row)?;
            conn.last_insert_rowid()
        }
    };
    conn.execute(
        "INSERT INTO version_objects (version_id, schema_id, object_id, revision_id) VALUES (?, ?, ?, ?)",
        (version_id, schema_id, object_id, revision_id),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `/\.(sql|md)$/i.exec(filename)?.[1]?.toLowerCase()` (Node 26 에서 확인한 값). 비ASCII 글자는 접지 않는다
    #[test]
    fn format_follows_js_extension_regex() {
        for (filename, expected) in [
            ("a.sql", Some(SourceFormat::Sql)),
            ("A.SQL", Some(SourceFormat::Sql)),
            ("x.Md", Some(SourceFormat::Md)),
            (".md", Some(SourceFormat::Md)),
            ("a.sql.md", Some(SourceFormat::Md)),
            ("sql", None),
            ("a.sql ", None),
            ("a.ſql", None),
            ("한글.sql", Some(SourceFormat::Sql)),
            ("", None),
        ] {
            assert_eq!(format_of(filename).ok(), expected, "{filename:?}");
        }
    }
}
