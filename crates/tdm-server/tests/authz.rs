//! authz.test.ts: 역할별 허용·거부와 "권한은 본문을 읽기 전에" 순서 (정찰 §1.2·§2.1·§2.5).
//!
//! CASES 는 TS 표 그대로이고, 줄마다 그 라우트를 옮기는 Task 번호를 붙였다. [`MOUNTED`] 에 든 Task 의 줄만 역할 네 개로 확인한다.
//! 아직 옮기지 않은 줄은 404 여야 한다([`unmounted_routes_are_404_until_their_task`]) — 라우트를 옮기는 Task 가 MOUNTED 에 번호를 더하면 그 줄이 켜진다.
//! TS 의 beforeAll 은 sample-app 을 ingest 한다. ingest 는 Task 9 가 옮기므로, 그 결과에 기대는 줄(200)은 Task 9 몫이다
mod common;

use std::sync::Arc;

use axum::response::Response;
use common::{TestApp, test_app_with, test_config};
use serde_json::json;
use tdm_server::app::{ApiError, AppContext, Req, RouteModule, Scope, json_reply};
use tdm_server::auth::plugin::Guard;
use tdm_server::limits::{MIGRATION_BODY_LIMIT, UPLOAD_BODY_LIMIT};

/// 옮긴 라우트의 Task 번호. 라우트를 옮기는 Task 가 여기에 번호를 더한다
const MOUNTED: &[u8] = &[6];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Expect {
    Is(u16),
    /// 401·403 이 아니면 통과
    Allowed,
}
use Expect::{Allowed, Is};

struct Case {
    method: &'static str,
    url: &'static str,
    payload: Option<&'static str>,
    anon: u16,
    viewer: Expect,
    dba: Expect,
    admin: Expect,
    task: u8,
}

const fn case(
    method: &'static str,
    url: &'static str,
    payload: Option<&'static str>,
    [anon, viewer, dba, admin]: [u16; 4],
    task: u8,
) -> Case {
    Case {
        method,
        url,
        payload,
        anon,
        viewer: Is(viewer),
        dba: Is(dba),
        admin: Is(admin),
        task,
    }
}

/// `viewer`·`dba`·`admin` 이 'allowed' 인 줄
const fn allowed(method: &'static str, url: &'static str, task: u8) -> Case {
    Case {
        method,
        url,
        payload: None,
        anon: 401,
        viewer: Allowed,
        dba: Allowed,
        admin: Allowed,
        task,
    }
}

const E: Option<&str> = Some("{}");

// 파괴적 동작이 실제로 일어나지 않도록 admin·dba 요청은 잘못된 id·본문으로 검증 단계에서 멈추게 한다
const CASES: &[Case] = &[
    case("POST", "/api/auth/login", E, [400, 400, 400, 400], 6),
    case("GET", "/api/auth/me", None, [401, 200, 200, 200], 6),
    case("GET", "/api/users", None, [401, 403, 403, 200], 7),
    case("POST", "/api/users", E, [401, 403, 403, 400], 7),
    case("PATCH", "/api/users/1", E, [401, 403, 403, 400], 7),
    case(
        "PATCH",
        "/api/users/abc",
        Some(r#"{"role":"viewer"}"#),
        [401, 403, 403, 400],
        7,
    ),
    case("GET", "/api/tree", None, [401, 200, 200, 200], 7),
    case("GET", "/api/schemas/1", None, [401, 200, 200, 200], 9),
    case("GET", "/api/schemas/abc", None, [401, 400, 400, 400], 7),
    case(
        "GET",
        "/api/schemas/1/versions",
        None,
        [401, 200, 200, 200],
        9,
    ),
    case("POST", "/api/databases", E, [401, 403, 400, 400], 7),
    case("PATCH", "/api/databases/1", E, [401, 403, 400, 400], 7),
    case(
        "PATCH",
        "/api/databases/abc",
        Some(r#"{"name":"x"}"#),
        [401, 403, 400, 400],
        7,
    ),
    case("DELETE", "/api/databases/1", E, [401, 403, 400, 400], 7),
    case(
        "DELETE",
        "/api/databases/abc",
        Some(r#"{"confirmName":"x"}"#),
        [401, 403, 400, 400],
        7,
    ),
    case("DELETE", "/api/schemas/1", E, [401, 403, 400, 400], 7),
    case(
        "DELETE",
        "/api/schemas/abc",
        Some(r#"{"confirmName":"x"}"#),
        [401, 403, 400, 400],
        7,
    ),
    case("POST", "/api/uploads", E, [401, 403, 400, 400], 9),
    case("GET", "/api/versions/1", None, [401, 200, 200, 200], 9),
    case("GET", "/api/versions/abc", None, [401, 400, 400, 400], 9),
    case(
        "GET",
        "/api/versions/1/source",
        None,
        [401, 200, 200, 200],
        9,
    ),
    case("POST", "/api/versions/1/alter", E, [401, 403, 400, 400], 12),
    case(
        "POST",
        "/api/versions/abc/alter",
        Some(r#"{"script":"x"}"#),
        [401, 403, 400, 400],
        12,
    ),
    case(
        "GET",
        "/api/versions/1/derivation",
        None,
        [401, 404, 404, 404],
        9,
    ),
    case(
        "GET",
        "/api/versions/abc/derivation",
        None,
        [401, 400, 400, 400],
        9,
    ),
    case(
        "GET",
        "/api/versions/1/alter-defaults",
        None,
        [401, 200, 200, 200],
        12,
    ),
    case(
        "GET",
        "/api/versions/abc/alter-defaults",
        None,
        [401, 400, 400, 400],
        12,
    ),
    case("DELETE", "/api/versions/abc", None, [401, 403, 400, 400], 9),
    case(
        "DELETE",
        "/api/versions/99999",
        None,
        [401, 403, 404, 404],
        9,
    ),
    allowed("GET", "/api/diff?base=1&target=1", 10),
    case(
        "GET",
        "/api/diff?base=abc&target=1",
        None,
        [401, 400, 400, 400],
        10,
    ),
    case("PUT", "/api/diff/renames", E, [401, 403, 400, 400], 10),
    case(
        "GET",
        "/api/objects/1/history",
        None,
        [401, 200, 200, 200],
        9,
    ),
    case(
        "GET",
        "/api/objects/abc/history",
        None,
        [401, 400, 400, 400],
        7,
    ),
    case("POST", "/api/migrations", E, [401, 403, 400, 400], 11),
    case(
        "GET",
        "/api/migrations?from=1&to=1",
        None,
        [401, 200, 200, 200],
        11,
    ),
    case(
        "GET",
        "/api/migrations?from=abc&to=1",
        None,
        [401, 400, 400, 400],
        11,
    ),
    case(
        "GET",
        "/api/migrations/99999/source",
        None,
        [401, 404, 404, 404],
        11,
    ),
    case(
        "GET",
        "/api/migrations/abc/source",
        None,
        [401, 400, 400, 400],
        11,
    ),
    case(
        "DELETE",
        "/api/migrations/abc",
        None,
        [401, 403, 400, 400],
        11,
    ),
    case(
        "DELETE",
        "/api/migrations/99999",
        None,
        [401, 403, 404, 404],
        11,
    ),
    case(
        "GET",
        "/api/migration-flow?base=1&target=1",
        None,
        [401, 200, 200, 200],
        11,
    ),
    case(
        "GET",
        "/api/migration-flow?base=abc&target=1",
        None,
        [401, 400, 400, 400],
        11,
    ),
    // 로그아웃은 세션을 지우므로 다른 케이스가 끝난 뒤 마지막에 실행한다
    case("POST", "/api/auth/logout", None, [200, 200, 200, 200], 6),
];

fn is_mounted(c: &Case) -> bool {
    MOUNTED.contains(&c.task)
}

/// helpers.ts `loggedInApp`: admin(id 1)·viewer·dba 로 로그인한 앱
struct LoggedIn {
    t: TestApp,
    viewer: String,
    dba: String,
    admin: String,
}

async fn logged_in_app(extra: &[(&'static str, RouteModule)]) -> LoggedIn {
    let t = test_app_with(test_config(), extra);
    assert_eq!(t.seed_user("admin", "admin"), 1);
    t.seed_user("viewer", "viewer");
    t.seed_user("dba", "dba");
    let admin = t.login("admin").await;
    let viewer = t.login("viewer").await;
    let dba = t.login("dba").await;
    LoggedIn {
        t,
        viewer,
        dba,
        admin,
    }
}

/// 쿠키가 없으면 익명(CSRF 헤더만)
async fn call(t: &TestApp, c: &Case, cookie: Option<&str>) -> u16 {
    let mut request = t.inject(c.method, c.url).csrf();
    if let Some(cookie) = cookie {
        request = request.cookie(cookie);
    }
    if let Some(payload) = c.payload {
        request = request
            .header("content-type", "application/json")
            .payload(payload);
    }
    request.send().await.status
}

fn check(actual: u16, expected: Expect) -> bool {
    match expected {
        Is(status) => actual == status,
        Allowed => actual != 401 && actual != 403,
    }
}

// describe.each(CASES)('$method $url')

/// 익명·viewer·dba·admin 의 상태가 표와 같다 (옮긴 라우트만)
#[tokio::test]
async fn role_matrix_matches_for_mounted_routes() {
    let s = logged_in_app(&[]).await;
    let mut failures = Vec::new();
    let mut checked = 0;
    for c in CASES.iter().filter(|c| is_mounted(c)) {
        let roles = [
            ("익명", None, Is(c.anon)),
            ("viewer", Some(s.viewer.as_str()), c.viewer),
            ("dba", Some(s.dba.as_str()), c.dba),
            ("admin", Some(s.admin.as_str()), c.admin),
        ];
        for (role, cookie, expected) in roles {
            let actual = call(&s.t, c, cookie).await;
            checked += 1;
            if !check(actual, expected) {
                failures.push(format!(
                    "{} {} {role}: {actual} (기대 {expected:?})",
                    c.method, c.url
                ));
            }
        }
    }
    assert!(checked >= 12, "확인한 경우가 너무 적다: {checked}");
    assert!(failures.is_empty(), "{failures:#?}");
}

/// 아직 옮기지 않은 라우트는 없는 경로다. 그 Task 가 라우트를 옮기며 MOUNTED 에 번호를 더해야 한다
#[tokio::test]
async fn unmounted_routes_are_404_until_their_task() {
    let s = logged_in_app(&[]).await;
    let mut failures = Vec::new();
    for c in CASES.iter().filter(|c| !is_mounted(c)) {
        let actual = call(&s.t, c, None).await;
        if actual != 404 {
            failures.push(format!(
                "{} {} (Task {}): {actual}",
                c.method, c.url, c.task
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

// describe.each(BODY_CASES): 본문이 있는 모든 변경 라우트는 깨진 JSON 이어도 권한부터 거절한다

/// 익명 401, 권한 없는 viewer 403 (옮긴 라우트 가운데 GET 이 아니고 익명이 401 인 줄)
#[tokio::test]
async fn broken_body_is_rejected_by_role_first() {
    let s = logged_in_app(&[]).await;
    let mut failures = Vec::new();
    let body_cases = CASES
        .iter()
        .filter(|c| is_mounted(c) && c.method != "GET" && c.anon == 401);
    for c in body_cases {
        let broken = |cookie: Option<&str>| {
            let mut request =
                s.t.inject(c.method, c.url)
                    .csrf()
                    .header("content-type", "application/json")
                    .payload("{ not json");
            if let Some(cookie) = cookie {
                request = request.cookie(cookie);
            }
            request.send()
        };
        let anon = broken(None).await.status;
        if anon != 401 {
            failures.push(format!("{} {} 익명: {anon}", c.method, c.url));
        }
        if c.viewer == Is(403) {
            let viewer = broken(Some(s.viewer.as_str())).await.status;
            if viewer != 403 {
                failures.push(format!("{} {} viewer: {viewer}", c.method, c.url));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

// 순서 시험: 셸이 본문을 읽기 전에 권한을 보는지. 라우트가 아직 없으므로 같은 권한·본문 한도를 단 대역을 붙인다.
// 그 라우트를 옮기는 Task 가 대역을 지우고 실제 라우트로 돌린다(같은 경로라 둘 다 두면 기동이 실패한다)

async fn ok(_ctx: Arc<AppContext>, _req: Req) -> Result<Response, ApiError> {
    Ok(json_reply(json!({})))
}

/// routes/migrations.ts `POST /api/migrations` 대역 (Task 11): requireEditor, MIGRATION_BODY_LIMIT
fn migrations_stand_in(scope: &mut Scope<'_>) {
    scope
        .post("/migrations", ok)
        .guard(Guard::Editor)
        .body_limit(MIGRATION_BODY_LIMIT);
}

/// routes/diff.ts 대역 (Task 10): 범위 전체 requireLogin, `PUT /renames` 는 requireEditor
fn diff_stand_in(scope: &mut Scope<'_>) {
    scope.require(Guard::Login);
    scope.put("/renames", ok).guard(Guard::Editor);
}

/// routes/uploads.ts 대역 (Task 9): requireEditor, UPLOAD_BODY_LIMIT
fn uploads_stand_in(scope: &mut Scope<'_>) {
    scope
        .post("/", ok)
        .guard(Guard::Editor)
        .body_limit(UPLOAD_BODY_LIMIT);
}

const STAND_INS: &[(&str, RouteModule)] = &[
    ("/api", migrations_stand_in),
    ("/api/diff", diff_stand_in),
    ("/api/uploads", uploads_stand_in),
];

const MB: usize = 1024 * 1024;

// describe('POST /api/migrations 본문 크기와 권한 순서')

/// 익명이 40MB 넘는 본문을 보내도 413 이 아니라 401
#[tokio::test]
async fn anonymous_over_40mb_body_is_401_not_413() {
    let s = logged_in_app(STAND_INS).await;
    let res =
        s.t.inject("POST", "/api/migrations")
            .csrf()
            .header("content-type", "application/json")
            .payload("x".repeat(41 * MB))
            .send()
            .await;
    assert_eq!(res.status, 401);
}

// 'admin 이 20MB 넘는 source 를 보내면 400' 은 전환 매핑 스키마(source 최대 20MB)가 필요해 Task 11 이 옮긴다

/// admin 이 40MB 넘는 본문을 보내면 413
#[tokio::test]
async fn admin_over_40mb_body_is_413() {
    let s = logged_in_app(STAND_INS).await;
    let body = json!({"fromSchemaId": 1, "toSchemaId": 2, "filename": "m.json", "source": "a".repeat(41 * MB)});
    let res =
        s.t.inject("POST", "/api/migrations")
            .logged_in(&s.admin)
            .json(body)
            .send()
            .await;
    assert_eq!(res.status, 413);
    assert_eq!(res.json(), json!({"error": "요청 본문이 너무 큽니다"}));
}

// describe('PUT /api/diff/renames 권한 순서')

/// 익명이 깨진 JSON 본문을 보내도 400 이 아니라 401 (본문 파싱 전에 거절)
#[tokio::test]
async fn anonymous_broken_json_renames_is_401() {
    let s = logged_in_app(STAND_INS).await;
    let res =
        s.t.inject("PUT", "/api/diff/renames")
            .csrf()
            .header("content-type", "application/json")
            .payload("{ not json")
            .send()
            .await;
    assert_eq!(res.status, 401);
}

/// viewer 가 깨진 JSON 본문을 보내도 400 이 아니라 403 (본문 파싱 전에 거절)
#[tokio::test]
async fn viewer_broken_json_renames_is_403() {
    let s = logged_in_app(STAND_INS).await;
    let res =
        s.t.inject("PUT", "/api/diff/renames")
            .logged_in(&s.viewer)
            .header("content-type", "application/json")
            .payload("{ not json")
            .send()
            .await;
    assert_eq!(res.status, 403);
}

// describe('POST /api/uploads 권한 순서')

/// 익명이 큰 본문(깨진 JSON 2MB)을 보내도 400·413 이 아니라 401 (본문 파싱 전에 거절)
#[tokio::test]
async fn anonymous_large_broken_upload_body_is_401() {
    let s = logged_in_app(STAND_INS).await;
    let res =
        s.t.inject("POST", "/api/uploads")
            .csrf()
            .header("content-type", "application/json")
            .payload(format!("{{{}", "x".repeat(2 * MB)))
            .send()
            .await;
    assert_eq!(res.status, 401);
}
