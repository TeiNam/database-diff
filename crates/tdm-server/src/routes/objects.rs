//! 객체 이력 (routes/objects.ts, 정찰 §1.1 #23)
use std::sync::Arc;

use axum::response::Response;

use crate::app::{ApiError, AppContext, Req, Scope, json_reply};
use crate::auth::plugin::Guard;
use crate::repos::objects::object_history;
use crate::schemas::parse_id;

/// routes/objects.ts `objectRoutes` (`/api/objects`)
pub fn routes(scope: &mut Scope<'_>) {
    scope.get("/:id/history", history).guard(Guard::Login);
}

async fn history(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let id = parse_id(&req.params)?;
    Ok(json_reply(object_history(&ctx.db.lock(), id)?))
}
