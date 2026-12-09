//! DMS 전환 매핑 업로드와 전환 표 (services/migration-service.ts, 정찰 §5).
//! 함수는 모두 부르는 쪽이 잡은 DB 연결 하나로 읽고 캐시에 넣는다 (판정 S9: 캐시를 비우는 삭제 라우트도 연결을 잡은 채 비운다)
use std::sync::Arc;

use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_core::dialect::Dialect;
use tdm_core::dms_mapping::{
    DmsMapping, DmsWarning, DmsWarningCode, ParseDmsOptions, ParsedDmsMapping, parse_dms_mapping,
};
use tdm_core::error::CoreError;
use tdm_core::migration_flow::{MigrationFlow, RenameDirection, build_migration_flow};
use tdm_core::model::SchemaModel;

use crate::app::ApiError;
use crate::errors::AppError;
use crate::repos::catalog::get_schema;
use crate::repos::migrations::{
    MigrationInput, MigrationMeta, add_migration, get_migration, get_migration_source,
    latest_migration_id,
};
use crate::repos::versions::{VersionMeta, get_version_meta, load_version};
use crate::services::cache::AppCache;

const MYSQL_ONLY: &str = "DMS 전환 매핑은 MySQL 스키마에서만 쓸 수 있습니다";

/// `MigrationUpload`
#[derive(Debug, Clone, Default)]
pub struct MigrationUpload<'a> {
    pub from_schema_id: i64,
    pub to_schema_id: i64,
    pub filename: &'a str,
    pub source: &'a str,
    pub note: Option<&'a str>,
    pub user_id: i64,
}

/// `ParsedMigration`: 매핑 id 별 원문 파싱 결과 (캐시 값)
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedMigration {
    pub meta: MigrationMeta,
    pub mapping: DmsMapping,
    pub warnings: Vec<DmsWarning>,
}

/// 버전 쌍에 걸린 최신 전환 매핑. forward 는 BASE→TARGET 쌍, reverse 는 TARGET→BASE 쌍(되돌리기 비교)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationRef {
    pub id: i64,
    pub direction: RenameDirection,
}

/// core 의 DmsParseError 인가 (TS `e instanceof DmsParseError`)
fn is_dms_parse_error(e: &CoreError) -> bool {
    e.kind == "DmsParseError"
}

fn options(from_schema: Option<&str>) -> ParseDmsOptions {
    ParseDmsOptions {
        from_schema: from_schema.map(str::to_owned),
    }
}

/// `parseOrReject`: 파싱 불가·지정 스키마 룰 없음은 400 이다. 업로드 자체를 거부한다. fromSchema 는 BASE(As-Is) Schema 이름.
/// 원문 JSON 의 짝 없는 서로게이트 이스케이프(`\ud800`)는 core 의 JSON 파서가 형식 오류로 거부한다 — TS 의 assertWellFormed 가 볼 값이 생기지 않는다
pub fn parse_or_reject(source: &str, from_schema: &str) -> Result<ParsedDmsMapping, ApiError> {
    parse_dms_mapping(source, &options(Some(from_schema))).map_err(|e| {
        if is_dms_parse_error(&e) {
            AppError::new(StatusCode::BAD_REQUEST, e.message).into()
        } else {
            e.into()
        }
    })
}

/// DMS 전환 매핑(올리기·전환 흐름)은 두 쪽이 모두 MySQL 스키마일 때만 쓴다
fn check_mysql_pair(from: Dialect, to: Dialect) -> Result<(), ApiError> {
    if from == Dialect::Mysql && to == Dialect::Mysql {
        Ok(())
    } else {
        Err(AppError::new(StatusCode::BAD_REQUEST, MYSQL_ONLY).into())
    }
}

/// `schemaNameWarnings`: 파일의 schema 이름이 Schema 이름과 다르면 경고만 한다 (Schema 이름을 바꿔 올리는 경우가 있다)
pub fn schema_name_warnings(
    mapping: &DmsMapping,
    from_name: &str,
    to_name: &str,
) -> Vec<DmsWarning> {
    let differs = |a: &str, b: &str| a.to_lowercase() != b.to_lowercase();
    let invalid = |message: String| DmsWarning {
        rule_id: String::new(),
        code: DmsWarningCode::Invalid,
        message,
    };
    let mut out = Vec::new();
    if !mapping.from_schema.contains('%') && differs(&mapping.from_schema, from_name) {
        out.push(invalid(format!(
            "파일의 As-Is schema-name '{}' 이 BASE Schema '{from_name}' 과 다릅니다",
            mapping.from_schema
        )));
    }
    if let Some(to_schema) = mapping.to_schema.as_deref().filter(|s| differs(s, to_name)) {
        out.push(invalid(format!(
            "파일의 To-Be schema 이름 '{to_schema}' 이 TARGET Schema '{to_name}' 과 다릅니다"
        )));
    }
    out
}

/// `uploadMigration`: `{migration, warnings}` 응답 JSON
pub fn upload_migration(conn: &Connection, input: &MigrationUpload<'_>) -> Result<Value, ApiError> {
    if input.from_schema_id == input.to_schema_id {
        return Err(
            AppError::new(StatusCode::BAD_REQUEST, "As-Is 와 To-Be Schema 가 같습니다").into(),
        );
    }
    let from = get_schema(conn, input.from_schema_id)?;
    let to = get_schema(conn, input.to_schema_id)?;
    check_mysql_pair(from.dialect, to.dialect)?;
    let ParsedDmsMapping { mapping, warnings } = parse_or_reject(input.source, &from.name)?;
    let migration = add_migration(
        conn,
        &MigrationInput {
            from_schema_id: input.from_schema_id,
            to_schema_id: input.to_schema_id,
            filename: input.filename,
            source: input.source,
            // 룰 수(최대 MAX_DMS_RULES)라 정수다
            rule_count: mapping.rule_count as i64,
            note: input.note,
            user_id: input.user_id,
        },
    )?;
    let all_warnings = [
        schema_name_warnings(&mapping, &from.name, &to.name),
        warnings,
    ]
    .concat();
    Ok(json!({"migration": migration.to_json(), "warnings": serde_json::to_value(&all_warnings)?}))
}

/// `migrationRefFor`: 정방향 쌍을 먼저 보고, 없으면 역쌍을 본다. id 만 조회한다 (원문은 캐시 miss 때만 읽는다)
pub fn migration_ref_for(
    conn: &Connection,
    base: &VersionMeta,
    target: &VersionMeta,
) -> Result<Option<MigrationRef>, ApiError> {
    if let Some(id) = latest_migration_id(conn, base.schema_id, target.schema_id)? {
        return Ok(Some(MigrationRef {
            id,
            direction: RenameDirection::Forward,
        }));
    }
    let reverse = latest_migration_id(conn, target.schema_id, base.schema_id)?;
    Ok(reverse.map(|id| MigrationRef {
        id,
        direction: RenameDirection::Reverse,
    }))
}

/// `parseStored`: 저장된 매핑은 업로드 때 검증됐다. 지정 스키마 룰을 못 찾는 예전 매핑은 예전처럼 파일의 첫 스키마로 읽는다
fn parse_stored(source: &str, from_schema: &str) -> Result<ParsedDmsMapping, ApiError> {
    match parse_dms_mapping(source, &options(Some(from_schema))) {
        Err(e) if is_dms_parse_error(&e) => {
            parse_dms_mapping(source, &options(None)).map_err(ApiError::from)
        }
        parsed => parsed.map_err(ApiError::from),
    }
}

/// `parsedMigration`: 매핑 id 별 파싱 결과 (캐시). As-Is Schema 이름은 매핑의 from Schema 라 id 로 정해진다
pub fn parsed_migration(
    conn: &Connection,
    cache: &AppCache,
    id: i64,
) -> Result<Arc<ParsedMigration>, ApiError> {
    let key = id.to_string();
    if let Some(cached) = cache.parsed.get(&key) {
        return Ok(cached);
    }
    let meta = get_migration(conn, id)?;
    let source = get_migration_source(conn, id)?;
    let from_name = get_schema(conn, meta.from_schema_id)?.name;
    let ParsedDmsMapping { mapping, warnings } = parse_stored(&source.text, &from_name)?;
    let parsed = Arc::new(ParsedMigration {
        meta,
        mapping,
        warnings,
    });
    cache.parsed.set(key, Arc::clone(&parsed));
    Ok(parsed)
}

/// `migrationFlowFor`: 전환 표 (캐시). 모델은 캐시 miss 때만 쓴다. 이미 읽어 둔 모델 (As-Is, To-Be) 이 있으면 넘겨 다시 읽지 않는다
pub fn migration_flow_for(
    conn: &Connection,
    cache: &AppCache,
    id: i64,
    (as_is_id, to_be_id): (i64, i64),
    models: Option<(&SchemaModel, &SchemaModel)>,
) -> Result<Arc<MigrationFlow>, ApiError> {
    let key = format!("{id}:{as_is_id}:{to_be_id}");
    if let Some(cached) = cache.flows.get(&key) {
        return Ok(cached);
    }
    let flow = match models {
        Some((as_is, to_be)) => build_flow(conn, cache, id, as_is, to_be)?,
        None => {
            let as_is = load_version(conn, as_is_id)?.schema_model()?;
            let to_be = load_version(conn, to_be_id)?.schema_model()?;
            build_flow(conn, cache, id, &as_is, &to_be)?
        }
    };
    let flow = Arc::new(flow);
    cache.flows.set(key, Arc::clone(&flow));
    Ok(flow)
}

fn build_flow(
    conn: &Connection,
    cache: &AppCache,
    id: i64,
    as_is: &SchemaModel,
    to_be: &SchemaModel,
) -> Result<MigrationFlow, ApiError> {
    let parsed = parsed_migration(conn, cache, id)?;
    Ok(build_migration_flow(as_is, to_be, &parsed.mapping))
}

/// `computeMigrationFlow`: BASE 버전의 Schema → TARGET 버전의 Schema 쌍에 걸린 최신 리비전만 쓴다 (역방향 전환 표는 보여 주지 않는다).
/// `{mapping: null}` 또는 `{mapping, flow, warnings}` 응답 JSON
pub fn compute_migration_flow(
    conn: &Connection,
    cache: &AppCache,
    base_id: i64,
    target_id: i64,
) -> Result<Value, ApiError> {
    let base = get_version_meta(conn, base_id)?;
    let target = get_version_meta(conn, target_id)?;
    check_mysql_pair(base.dialect, target.dialect)?;
    let Some(id) = latest_migration_id(conn, base.schema_id, target.schema_id)? else {
        return Ok(json!({"mapping": null}));
    };
    let parsed = parsed_migration(conn, cache, id)?;
    let flow = migration_flow_for(conn, cache, id, (base_id, target_id), None)?;
    let warnings = [
        schema_name_warnings(&parsed.mapping, &base.schema_name, &target.schema_name),
        parsed.warnings.clone(),
    ]
    .concat();
    Ok(json!({
        "mapping": parsed.meta.to_json(),
        "flow": serde_json::to_value(flow.as_ref())?,
        "warnings": serde_json::to_value(&warnings)?,
    }))
}
