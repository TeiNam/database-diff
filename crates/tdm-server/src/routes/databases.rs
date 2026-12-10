//! Database·Schema 관리와 트리 (routes/databases.ts `catalogRoutes`, 정찰 §1.1 #7–12).
//! 캐시는 연결을 잡은 채 비운다 (routes/versions.rs 의 버전 삭제와 같다)
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tdm_core::dialect::Dialect;

use crate::app::{ApiError, AppContext, Req, Scope, json_reply};
use crate::auth::plugin::Guard;
use crate::repos::catalog::{
    create_database, delete_database, delete_schema, dialect_of, get_schema, get_tree,
    update_database,
};
use crate::schemas::{dialect_schema, name_schema, parse_id};
use crate::validate::{Schema, object, parse, string};

/// `DescriptionSchema`
fn description_schema() -> Schema {
    string().trim().max(500)
}

/// `CreateBody`. dialect 는 웹이 쓰지 않는 선택 항목이다 (없으면 mysql)
fn create_body() -> Schema {
    object([
        ("name", name_schema()),
        ("description", description_schema().optional()),
        ("dialect", dialect_schema().optional()),
    ])
}

/// `PatchBody`: name·description 가운데 하나는 있어야 한다. dialect 는 만든 뒤 바꾸지 않으므로 받지 않는다(모르는 키라 버린다)
fn patch_body() -> Schema {
    object([
        ("name", name_schema().optional()),
        ("description", description_schema().optional()),
    ])
    .refine(|v| v.get("name").is_some() || v.get("description").is_some())
    .msg("변경할 항목이 없습니다")
}

/// routes/databases.ts `catalogRoutes` (`/api`)
pub fn routes(scope: &mut Scope<'_>) {
    scope.get("/tree", tree).guard(Guard::Login);
    scope.get("/schemas/:id", schema).guard(Guard::Login);
    scope
        .delete("/schemas/:id", remove_schema)
        .guard(Guard::Editor);
    scope.post("/databases", create).guard(Guard::Editor);
    scope.patch("/databases/:id", update).guard(Guard::Editor);
    scope
        .delete("/databases/:id", remove_database)
        .guard(Guard::Editor);
}

/// `DeleteBody.parse(req.body).confirmName`
fn confirm_name(req: &Req) -> Result<String, ApiError> {
    let schema = object([("confirmName", string())]);
    let body = parse(&schema, req.body.as_ref())?;
    Ok(body["confirmName"].as_str().unwrap_or_default().to_owned())
}

fn ok() -> Response {
    json_reply(json!({"ok": true}))
}

async fn tree(ctx: Arc<AppContext>, _req: Req) -> Result<Response, ApiError> {
    Ok(json_reply(get_tree(&ctx.db.lock())?))
}

async fn schema(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    Ok(json_reply(get_schema(&ctx.db.lock(), id)?.to_json()))
}

async fn remove_schema(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let (id, confirm) = (parse_id(&req.params)?, confirm_name(&req)?);
    let conn = ctx.db.lock();
    delete_schema(&conn, id, &confirm)?;
    ctx.cache.clear(); // 버전이 연쇄 삭제되므로 diff 캐시를 비운다(rowid 재사용 대비)
    Ok(ok())
}

async fn create(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let body = parse(&create_body(), req.body.as_ref())?;
    let (name, description) = (body["name"].as_str(), body["description"].as_str());
    let dialect = body["dialect"]
        .as_str()
        .and_then(dialect_of)
        .unwrap_or(Dialect::Mysql);
    let conn = ctx.db.lock();
    let database = create_database(&conn, name.unwrap_or_default(), description, dialect)?;
    Ok((StatusCode::CREATED, json_reply(database.to_json())).into_response())
}

async fn update(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let body = parse(&patch_body(), req.body.as_ref())?;
    let text = |key| body.get(key).and_then(Value::as_str);
    let conn = ctx.db.lock();
    let database = update_database(&conn, id, text("name"), text("description"))?;
    ctx.cache.diff.clear(); // diff 응답 메타(base·target)에 Database 이름이 들어 있어 옛 이름이 남지 않게 비운다
    Ok(json_reply(database.to_json()))
}

async fn remove_database(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let (id, confirm) = (parse_id(&req.params)?, confirm_name(&req)?);
    let conn = ctx.db.lock();
    delete_database(&conn, id, &confirm)?;
    ctx.cache.clear(); // 버전이 연쇄 삭제되므로 diff 캐시를 비운다(rowid 재사용 대비)
    Ok(ok())
}
