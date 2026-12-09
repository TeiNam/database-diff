//! DMS 전환 매핑 올리기·목록·원문·삭제와 전환 표 (routes/migrations.ts, 정찰 §1.1 #24–28)
use std::sync::Arc;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::app::{ApiError, AppContext, Req, Scope, json_reply};
use crate::auth::plugin::{Guard, require_login};
use crate::http::attachment;
use crate::limits::{MAX_UPLOAD_BYTES, MIGRATION_BODY_LIMIT};
use crate::repos::catalog::get_schema;
use crate::repos::migrations::{
    MigrationMeta, delete_migration, get_migration_source, list_migrations,
};
use crate::schemas::{note_schema, parse_id, safe_filename};
use crate::services::migration_service::{
    MigrationUpload, compute_migration_flow, upload_migration,
};
use crate::validate::{Schema, coerce_number, object, parse, string};

const MIB: u64 = 1024 * 1024;

fn id() -> Schema {
    coerce_number().int().positive()
}

fn upload_body() -> Schema {
    let source = string()
        .min(1)
        .msg("파일이 비어 있습니다")
        .max(MAX_UPLOAD_BYTES as usize)
        .msg(format!(
            "파일이 너무 큽니다 (최대 {}MB)",
            MAX_UPLOAD_BYTES / MIB
        ));
    object([
        ("fromSchemaId", id()),
        ("toSchemaId", id()),
        ("filename", safe_filename()),
        ("source", source),
        ("note", note_schema().optional()),
    ])
}

fn pair_query() -> Schema {
    object([("from", id()), ("to", id())])
}

fn flow_query() -> Schema {
    object([("base", id()), ("target", id())])
}

/// 통과한 zod 출력의 정수 필드
fn int(value: &Value, key: &str) -> i64 {
    value[key].as_i64().unwrap_or_default()
}

/// routes/migrations.ts `migrationRoutes` (`/api`)
pub fn routes(scope: &mut Scope<'_>) {
    // 권한은 본문을 읽기 전에 확인한다. 익명 요청이 40MB 본문을 다 보내고 파싱까지 하지 않도록
    scope
        .post("/migrations", upload)
        .guard(Guard::Editor)
        .body_limit(MIGRATION_BODY_LIMIT);
    scope.get("/migrations", list).guard(Guard::Login);
    scope
        .get("/migrations/:id/source", source)
        .guard(Guard::Login);
    scope.delete("/migrations/:id", remove).guard(Guard::Editor);
    scope.get("/migration-flow", flow).guard(Guard::Login);
}

async fn upload(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let body = parse(&upload_body(), req.body.as_ref())?;
    let user_id = require_login(req.user.as_ref())?.id;
    let input = MigrationUpload {
        from_schema_id: int(&body, "fromSchemaId"),
        to_schema_id: int(&body, "toSchemaId"),
        filename: body["filename"].as_str().unwrap_or_default(),
        source: body["source"].as_str().unwrap_or_default(),
        // `body.note || undefined`: trim 뒤 빈 메모는 NULL 로 저장한다
        note: body["note"].as_str().filter(|note| !note.is_empty()),
        user_id,
    };
    let conn = ctx.db.lock();
    let result = upload_migration(&conn, &input)?;
    // 쌍의 최신 매핑이 바뀌어 diff 결과가 달라진다. 연결을 잡은 채 비운다
    ctx.cache.clear();
    Ok((StatusCode::CREATED, json_reply(result)).into_response())
}

async fn list(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let query = parse(&pair_query(), Some(&req.query))?;
    let (from, to) = (int(&query, "from"), int(&query, "to"));
    let conn = ctx.db.lock();
    get_schema(&conn, from)?;
    get_schema(&conn, to)?;
    let migrations = list_migrations(&conn, from, to)?;
    Ok(json_reply(Value::Array(
        migrations.iter().map(MigrationMeta::to_json).collect(),
    )))
}

/// 올린 원문 그대로 (내려받기)
async fn source(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let source = get_migration_source(&ctx.db.lock(), id)?;
    let headers = [
        (
            header::CONTENT_TYPE,
            "application/json; charset=utf-8".to_owned(),
        ),
        (header::CONTENT_DISPOSITION, attachment(&source.filename)),
    ];
    Ok((headers, source.text).into_response())
}

async fn remove(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let conn = ctx.db.lock();
    delete_migration(&conn, id)?;
    ctx.cache.clear();
    Ok(json_reply(json!({"ok": true})))
}

async fn flow(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let query = parse(&flow_query(), Some(&req.query))?;
    let conn = ctx.db.lock();
    let flow = compute_migration_flow(
        &conn,
        &ctx.cache,
        int(&query, "base"),
        int(&query, "target"),
    )?;
    Ok(json_reply(flow))
}
