//! API 라우트 (apps/server/src/routes). 모듈마다 접두사와 등록 함수를 app.ts `ROUTES` 순서로 둔다
pub mod auth;
pub mod databases;
pub mod diff;
pub mod migrations;
pub mod objects;
pub mod transfer;
pub mod uploads;
pub mod users;
pub mod versions;

use crate::app::RouteModule;

/// app.ts `ROUTES`. 아직 옮기지 않은 모듈은 그 라우트를 옮기는 Task 가 더한다
pub(crate) const ROUTES: &[(&str, RouteModule)] = &[
    ("/api/auth", auth::routes),
    ("/api/users", users::routes),
    ("/api", databases::routes),
    ("/api/uploads", uploads::routes),
    ("/api", versions::routes),
    ("/api/diff", diff::routes),
    ("/api/objects", objects::routes),
    ("/api", migrations::routes),
    ("/api", transfer::routes),
];
