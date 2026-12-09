//! `/api/desktop` (로컬 리스너에만 있다, 3단계 계획 Task 2): 창을 여는 주소와 LAN 서버 켜고 끄기
use std::sync::Arc;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{DesktopState, LanStatus, addresses, launch};
use crate::app::{ApiError, AppContext, Listener, Req, Scope, json_reply};
use crate::auth::plugin::Guard;
use crate::errors::AppError;
use crate::json_body::Json;
use crate::server::Logger;
use crate::validate::{Schema, boolean, number, object, parse};

/// app.rs 가 로컬 리스너에만 `/api/desktop` 으로 단다. 창을 여는 경로는 [`launch::LAUNCH_PATH`] 와 같아야 한다
pub(crate) fn routes(scope: &mut Scope<'_>) {
    scope.get("/launch", open_window);
    scope.get("/server", get_server).guard(Guard::Admin);
    scope.put("/server", put_server).guard(Guard::Admin);
}

/// `{ on: boolean, port?: integer 1..65535 }`
fn server_body() -> Schema {
    object([
        ("on", boolean()),
        ("port", number().int().min(1).max(65535).optional()),
    ])
}

/// 이 라우트는 로컬 리스너에만 달려 있어 다른 리스너에서는 닿지 않는다
fn local(req: &Req) -> Result<&Arc<DesktopState>, ApiError> {
    match &req.listener {
        Listener::DesktopLocal(state) => Ok(state),
        _ => Err(ApiError::Status(StatusCode::NOT_FOUND, None)),
    }
}

/// `GET /api/desktop/launch?token=<hex>`: 실행 토큰이 맞으면 쿠키를 심고 `/` 로 보낸다. 틀리면 403 이다
async fn open_window(_ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let state = local(&req)?;
    let token = match req.query.get("token") {
        Some(Json::String(token)) => token.as_str(),
        _ => "",
    };
    if !state.is_token(token) {
        return Err(AppError::new(StatusCode::FORBIDDEN, launch::APP_ONLY_MESSAGE).into());
    }
    let headers = [
        (header::LOCATION, "/".to_owned()),
        (header::SET_COOKIE, state.launch_cookie()),
    ];
    Ok((StatusCode::FOUND, headers).into_response())
}

async fn get_server(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    Ok(json_reply(server_view(local(&req)?, &ctx.logger)))
}

/// 켜기는 [`DesktopState::start_lan`], 끄기는 [`DesktopState::stop_lan`] 이다. 응답은 GET 과 같은 모양이다
async fn put_server(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let state = local(&req)?;
    let body = parse(&server_body(), req.body.as_ref())?;
    if body["on"] == true {
        let port = body
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok());
        state.start_lan(&ctx, port)?;
    } else {
        state.stop_lan(&ctx.db)?;
    }
    Ok(json_reply(server_view(state, &ctx.logger)))
}

/// `{ on, port, addresses }`. 접속 주소는 켜져 있을 때만 있다 (판정 D15)
fn server_view(state: &DesktopState, logger: &Logger) -> Value {
    let LanStatus { on, port } = state.lan_status();
    let addresses = if on {
        addresses::list(port, logger)
    } else {
        Vec::new()
    };
    json!({"on": on, "port": port, "addresses": addresses})
}
