//! 버전 목록·상세·원문·ALTER 적용·파생 기록·기본값 제안·삭제 (routes/versions.ts `versionRoutes`, 정찰 §1.1 #14–20)
use std::sync::Arc;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use tdm_core::apply::types::PartialApplyDefaults;

use crate::app::{ApiError, AppContext, Req, Scope, json_reply};
use crate::auth::plugin::{Guard, require_login};
use crate::errors::AppError;
use crate::http::attachment;
use crate::limits::{ALTER_BODY_LIMIT, MAX_ALTER_SCRIPT};
use crate::repos::derivations::load_derivation;
use crate::repos::versions::{
    VersionSummary, delete_version, get_source, get_version_meta, list_versions, load_version,
};
use crate::schemas::{note_schema, parse_id, safe_filename};
use crate::server::Level;
use crate::services::alter::{AlterInput, PreviewBase, apply_alter, check_mysql_base};
use crate::services::alter_defaults::suggest_alter_defaults;
use crate::validate::{Schema, boolean, number, object, parse, string};

/// 미리보기가 돌려준 기준 버전 지문(base)을 그대로 되돌려 받는다. 문자열(모델 해시·버전을 만든 시각·이름)은 형식을 따지지 않고 길이만 막는다 — 저장된 값과 다르면 어차피 409 다.
/// 이름은 저장할 때 128자까지라 그보다 넉넉하게 둔다
const MAX_MODEL_HASH_LENGTH: usize = 128;
const MAX_FINGERPRINT_TEXT_LENGTH: usize = 256;
const INVALID_FINGERPRINT: &str =
    "기준 버전 지문(expectedBase)은 미리보기가 돌려준 base 그대로여야 합니다";

/// `/^\w{1,64}$/` (JS 의 \w 는 ASCII 영문·숫자·_)
fn is_charset_name(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn charset_name() -> Schema {
    string()
        .regex(is_charset_name, "/^\\w{1,64}$/")
        .msg("문자셋·콜레이션 이름은 영문·숫자·_ 만 쓸 수 있습니다")
}

fn fingerprint_number() -> Schema {
    let m = INVALID_FINGERPRINT;
    number().msg(m).int().msg(m).positive().msg(m)
}

fn fingerprint_text(max: usize) -> Schema {
    let m = INVALID_FINGERPRINT;
    string().msg(m).min(1).msg(m).max(max).msg(m)
}

fn preview_base_body() -> Schema {
    object([
        ("schemaId", fingerprint_number()),
        ("versionNo", fingerprint_number()),
        ("modelHash", fingerprint_text(MAX_MODEL_HASH_LENGTH)),
        ("uploadedAt", fingerprint_text(MAX_FINGERPRINT_TEXT_LENGTH)),
        (
            "databaseName",
            fingerprint_text(MAX_FINGERPRINT_TEXT_LENGTH),
        ),
        ("schemaName", fingerprint_text(MAX_FINGERPRINT_TEXT_LENGTH)),
        // 미리보기 때 그 스키마의 최신 SQL 버전 번호
        ("latestVersionNo", fingerprint_number()),
    ])
    .msg(INVALID_FINGERPRINT)
}

fn alter_body() -> Schema {
    let script = string()
        .min(1)
        .msg("스크립트가 비어 있습니다")
        .max(MAX_ALTER_SCRIPT)
        .msg(format!("스크립트는 {MAX_ALTER_SCRIPT}자 이하여야 합니다"));
    let defaults = object([
        ("charset", charset_name().optional()),
        ("collation", charset_name().optional()),
    ]);
    object([
        ("script", script),
        ("filename", safe_filename().optional()),
        ("note", note_schema().optional()),
        ("dryRun", boolean().optional()),
        ("defaults", defaults.optional()),
        // 저장(dryRun 아님)에는 꼭 있어야 한다 — 서비스(apply_alter)가 확인한다
        ("expectedBase", preview_base_body().optional()),
        // 최신 SQL 버전이 아닌 기준 버전에 저장한다 (사용자가 옛 버전을 직접 고른 저장만)
        ("allowHistoricalBase", boolean().optional()),
    ])
}

/// routes/versions.ts `versionRoutes` (`/api`)
pub fn routes(scope: &mut Scope<'_>) {
    scope.get("/schemas/:id/versions", list).guard(Guard::Login);
    scope.get("/versions/:id", detail).guard(Guard::Login);
    scope
        .get("/versions/:id/source", source)
        .guard(Guard::Login);
    // 권한은 본문을 읽기 전에 확인한다. 익명 요청이 큰 본문을 보내 파싱까지 가지 않도록
    scope
        .post("/versions/:id/alter", alter)
        .guard(Guard::Editor)
        .body_limit(ALTER_BODY_LIMIT);
    scope
        .get("/versions/:id/derivation", derivation)
        .guard(Guard::Login);
    scope
        .get("/versions/:id/alter-defaults", alter_defaults)
        .guard(Guard::Login);
    scope.delete("/versions/:id", remove).guard(Guard::Editor);
}

async fn list(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let versions = list_versions(&ctx.db.lock(), id)?;
    Ok(json_reply(Value::Array(
        versions.iter().map(VersionSummary::to_json).collect(),
    )))
}

async fn detail(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    Ok(json_reply(load_version(&ctx.db.lock(), id)?.to_json()))
}

/// 업로드한 원문 그대로 (내려받기)
async fn source(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let source = get_source(&ctx.db.lock(), id)?;
    let headers = [
        (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_owned()),
        (header::CONTENT_DISPOSITION, attachment(&source.filename)),
    ];
    Ok((headers, source.text).into_response())
}

/// `AlterBody` 의 zod 출력에서 스키마 기본값
fn defaults_of(body: &Value) -> Option<PartialApplyDefaults> {
    let defaults = body.get("defaults")?;
    let text = |key: &str| defaults.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(PartialApplyDefaults {
        charset: text("charset"),
        collation: text("collation"),
    })
}

async fn alter(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let body = parse(&alter_body(), req.body.as_ref())?;
    let user_id = require_login(req.user.as_ref())?.id;
    let flag = |key: &str| body.get(key).and_then(Value::as_bool).unwrap_or_default();
    let warn = |details: Value, msg: &str| {
        let mut fields = Map::new();
        fields.insert("reqId".into(), req.request_id.as_str().into());
        if let Value::Object(details) = details {
            fields.extend(details);
        }
        ctx.logger.log(Level::Warn, msg, Value::Object(fields));
    };
    let input = AlterInput {
        base_id: id,
        script: body["script"].as_str().unwrap_or_default(),
        filename: body.get("filename").and_then(Value::as_str),
        note: body.get("note").and_then(Value::as_str),
        defaults: defaults_of(&body),
        dry_run: flag("dryRun"),
        expected_base: body.get("expectedBase").and_then(PreviewBase::from_json),
        allow_historical_base: flag("allowHistoricalBase"),
        user_id,
        request_id: Some(&req.request_id),
        warn: Some(&warn),
    };
    // 지문 대조·409 판정·저장을 연결 하나로 한다 (판정 S9). 캐시는 비우지 않는다 — 새 버전의 id 는 캐시 키에 없다
    let result = apply_alter(&ctx.db.lock(), &input)?;
    Ok(json_reply(result.to_json()?))
}

async fn derivation(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let conn = ctx.db.lock();
    get_version_meta(&conn, id)?; // 없는 버전은 404
    let derivation = load_derivation(&conn, id)?.ok_or_else(|| {
        AppError::new(StatusCode::NOT_FOUND, "ALTER 적용으로 만든 버전이 아닙니다")
    })?;
    Ok(json_reply(derivation.to_json()))
}

/// ALTER 적용 대화상자의 스키마 기본값 제안: 기준 버전 테이블의 DEFAULT CHARSET·COLLATE 최빈값. 알 수 있는 테이블이 없으면 defaults 는 null.
/// /derivation 은 ALTER 로 만든 버전에만 있어(그 밖은 404) 아직 ALTER 를 적용한 적 없는 스키마의 기준 버전에는 쓸 수 없다
async fn alter_defaults(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let detail = {
        let conn = ctx.db.lock();
        // PG 버전은 모델(PG 모양)을 읽기 전에 가린다 (없는 버전은 404)
        check_mysql_base(&get_version_meta(&conn, id)?)?;
        load_version(&conn, id)?
    };
    let defaults = suggest_alter_defaults(&detail.schema_model()?.tables)?;
    Ok(json_reply(
        json!({"defaults": serde_json::to_value(defaults)?}),
    ))
}

async fn remove(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let conn = ctx.db.lock();
    delete_version(&conn, id)?;
    // SQLite rowid 가 재사용될 수 있으므로 캐시 전체를 비운다. 연결을 잡은 채 비운다 (채우는 쪽도 연결을 잡은 채 넣으면 지우기 전 결과가 남지 않는다)
    ctx.cache.clear();
    Ok(json_reply(json!({"ok": true})))
}
