//! 사용자 관리 (routes/users.ts, 정찰 §1.1 #4–6). admin 만 쓴다
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use crate::app::{ApiError, AppContext, Req, Scope, json_reply};
use crate::auth::password::hash_password_limited;
use crate::auth::plugin::Guard;
use crate::repos::users::{User, UserPatch, create_user, list_users, update_user};
use crate::schemas::{parse_id, password_schema, role_schema, username_schema};
use crate::validate::{Schema, boolean, object, parse};

/// routes/users.ts `userRoutes` (`/api/users`)
pub fn routes(scope: &mut Scope<'_>) {
    // 본문을 읽기 전(onRequest)에 관리자 권한을 확인한다
    scope.require(Guard::Admin);
    scope.get("/", list);
    scope.post("/", create);
    scope.patch("/:id", update);
}

/// `CreateUserBody`
fn create_body() -> Schema {
    object([
        ("username", username_schema()),
        ("password", password_schema()),
        ("role", role_schema()),
    ])
}

/// `PatchUserBody`: 하나는 있어야 한다 (없는 키는 출력에도 없다)
fn patch_body() -> Schema {
    object([
        ("role", role_schema().optional()),
        ("disabled", boolean().optional()),
        ("password", password_schema().optional()),
    ])
    .refine(|v| v.as_object().is_some_and(|o| !o.is_empty()))
    .msg("변경할 항목이 없습니다")
}

/// 검증한 본문의 문자열 항목
fn text(body: &Value, key: &str) -> Option<String> {
    body.get(key).and_then(Value::as_str).map(str::to_owned)
}

async fn list(ctx: Arc<AppContext>, _req: Req) -> Result<Response, ApiError> {
    let users = list_users(&ctx.db.lock())?;
    Ok(json_reply(users.iter().map(User::to_json).collect()))
}

async fn create(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let body = parse(&create_body(), req.body.as_ref())?;
    let field = |key| text(&body, key).unwrap_or_default();
    let hash = hash_password_limited(field("password")).await?;
    let user = create_user(&ctx.db.lock(), &field("username"), &hash, &field("role"))?;
    Ok((StatusCode::CREATED, json_reply(user.to_json())).into_response())
}

async fn update(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    let body = parse(&patch_body(), req.body.as_ref())?;
    let password_hash = match text(&body, "password") {
        Some(password) => Some(hash_password_limited(password).await?),
        None => None,
    };
    let patch = UserPatch {
        role: text(&body, "role"),
        disabled: body.get("disabled").and_then(Value::as_bool),
        password_hash,
    };
    let user = update_user(&ctx.db.lock(), id, &patch)?;
    Ok(json_reply(user.to_json()))
}
