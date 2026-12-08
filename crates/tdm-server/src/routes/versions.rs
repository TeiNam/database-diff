//! 버전 목록·상세·원문·파생 기록·삭제 (routes/versions.ts `versionRoutes`, 정찰 §1.1 #14–16·18·20).
//! ALTER 적용(`POST /versions/:id/alter`·`GET /versions/:id/alter-defaults`)은 ALTER 를 옮기는 Task 12 가 더한다
use std::sync::Arc;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::app::{ApiError, AppContext, Req, Scope, json_reply};
use crate::auth::plugin::Guard;
use crate::errors::AppError;
use crate::http::attachment;
use crate::repos::derivations::load_derivation;
use crate::repos::versions::{
    VersionSummary, delete_version, get_source, get_version_meta, list_versions, load_version,
};
use crate::schemas::parse_id;

/// routes/versions.ts `versionRoutes` (`/api`)
pub fn routes(scope: &mut Scope<'_>) {
    scope.get("/schemas/:id/versions", list).guard(Guard::Login);
    scope.get("/versions/:id", detail).guard(Guard::Login);
    scope
        .get("/versions/:id/source", source)
        .guard(Guard::Login);
    scope
        .get("/versions/:id/derivation", derivation)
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

async fn derivation(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let conn = ctx.db.lock();
    get_version_meta(&conn, id)?; // 없는 버전은 404
    let derivation = load_derivation(&conn, id)?.ok_or_else(|| {
        AppError::new(StatusCode::NOT_FOUND, "ALTER 적용으로 만든 버전이 아닙니다")
    })?;
    Ok(json_reply(derivation.to_json()))
}

async fn remove(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let conn = ctx.db.lock();
    delete_version(&conn, id)?;
    // SQLite rowid 가 재사용될 수 있으므로 캐시 전체를 비운다. 연결을 잡은 채 비운다 (채우는 쪽도 연결을 잡은 채 넣으면 지우기 전 결과가 남지 않는다)
    ctx.cache.clear();
    Ok(json_reply(json!({"ok": true})))
}
