//! auth.test.ts: 로그인·세션·CSRF·오류 처리·보안 헤더 (정찰 §2.1–2.5)
mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::Response;
use common::{PASSWORD, test_app, test_app_with, test_config};
use serde_json::json;
use tdm_server::app::{ApiError, AppContext, Req, Scope};
use tdm_server::config::Config;

// describe('POST /api/auth/login')

/// 성공하면 HttpOnly·SameSite=Strict 쿠키를 주고 me가 사용자를 돌려준다
#[tokio::test]
async fn login_sets_http_only_strict_cookie_and_me_returns_user() {
    let t = test_app();
    t.seed_user("kim", "viewer");
    let res = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .json(json!({"username": "kim", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(res.status, 200);
    assert_eq!(res.json()["username"], "kim");
    assert_eq!(res.json()["role"], "viewer");
    let attributes = res.cookie_attributes("tdm_session").expect("쿠키");
    let has = |name: &str, value: &str| attributes.iter().any(|(k, v)| k == name && v == value);
    assert!(has("httponly", ""));
    assert!(has("samesite", "Strict"));
    assert!(has("path", "/"));
    assert!(
        !attributes
            .iter()
            .any(|(k, _)| k == "max-age" || k == "expires")
    );
    let token = res.cookie("tdm_session").expect("토큰");
    let me = t
        .inject("GET", "/api/auth/me")
        .cookie(&format!("tdm_session={token}"))
        .send()
        .await;
    assert_eq!(me.json()["username"], "kim");
    assert_eq!(me.json()["role"], "viewer");
}

/// 없는 사용자와 틀린 비밀번호는 같은 401 메시지
#[tokio::test]
async fn unknown_user_and_wrong_password_share_one_401_message() {
    let t = test_app();
    t.seed_user("kim", "viewer");
    let wrong = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .json(json!({"username": "kim", "password": "nope-nope-nope"}))
        .send()
        .await;
    let unknown = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .json(json!({"username": "ghost", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(wrong.status, 401);
    assert_eq!(unknown.status, 401);
    assert_eq!(wrong.json()["error"], unknown.json()["error"]);
}

/// 분당 5회를 넘으면 429
#[tokio::test]
async fn more_than_five_attempts_per_minute_is_429() {
    let t = test_app();
    let attempt = || {
        t.inject("POST", "/api/auth/login")
            .csrf()
            .json(json!({"username": "x", "password": "y"}))
            .send()
    };
    for _ in 0..5 {
        assert_eq!(attempt().await.status, 401);
    }
    let blocked = attempt().await;
    assert_eq!(blocked.status, 429);
    let error = blocked.json()["error"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(error.contains("요청이 너무 많습니다"), "{error}");
}

/// 잘못된 본문은 400
#[tokio::test]
async fn invalid_body_is_400() {
    let t = test_app();
    let res = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .json(json!({"username": ""}))
        .send()
        .await;
    assert_eq!(res.status, 400);
    assert_eq!(res.json()["error"], "입력값이 올바르지 않습니다");
}

/// 짝 없는 서로게이트는 검증(preValidation)에서 400 이고 rate limit 에 세지 않는다 (정찰 §2.6 [실측])
#[tokio::test]
async fn lone_surrogate_login_is_400_before_rate_limit() {
    let t = test_app();
    let res = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .header("content-type", "application/json")
        .payload(r#"{"username":"\ud800","password":"x"}"#)
        .send()
        .await;
    assert_eq!(res.status, 400);
    assert_eq!(
        res.json(),
        json!({"error": "입력값에 짝이 맞지 않는 유니코드 문자가 있습니다"})
    );
    assert_eq!(res.header("x-ratelimit-limit"), None);
    assert_eq!(res.header("connection"), None);
}

// describe('세션·CSRF·오류 처리')

/// 로그인 없이 me는 401
#[tokio::test]
async fn me_without_login_is_401() {
    let t = test_app();
    assert_eq!(t.inject("GET", "/api/auth/me").send().await.status, 401);
}

/// X-Requested-With 없는 변경 요청은 403
#[tokio::test]
async fn mutation_without_x_requested_with_is_403() {
    let t = test_app();
    let res = t
        .inject("POST", "/api/auth/login")
        .json(json!({"username": "a", "password": "b"}))
        .send()
        .await;
    assert_eq!(res.status, 403);
}

/// 인코딩된 경로(/%61pi)와 끝 슬래시로도 CSRF 검사를 우회할 수 없다
#[tokio::test]
async fn encoded_path_and_trailing_slash_cannot_bypass_csrf() {
    let t = test_app();
    let encoded = t
        .inject("POST", "/%61pi/auth/login")
        .json(json!({"username": "a", "password": "b"}))
        .send()
        .await;
    assert_eq!(encoded.status, 403);
    let slash = t.inject("POST", "/api/auth/logout/").send().await;
    assert_eq!(slash.status, 403);
}

/// 없는 경로는 한국어 404
#[tokio::test]
async fn unknown_path_is_korean_404() {
    let t = test_app();
    let res = t.inject("GET", "/api/nope").send().await;
    assert_eq!(res.status, 404);
    assert_eq!(
        res.json(),
        json!({"error": "요청한 경로를 찾을 수 없습니다"})
    );
}

/// 깨진 JSON 본문은 영어 프레임워크 메시지 없이 한국어 400
#[tokio::test]
async fn broken_json_body_is_korean_400() {
    let t = test_app();
    let res = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .header("content-type", "application/json")
        .payload(r#"{"username":"#)
        .send()
        .await;
    assert_eq!(res.status, 400);
    assert_eq!(
        res.json(),
        json!({"error": "요청 형식이 올바르지 않습니다"})
    );
    // 파서 오류는 연결을 닫는다 (content-type-parser.js onDone)
    assert_eq!(res.header("connection").as_deref(), Some("close"));
}

/// 지원하지 않는 Content-Type은 한국어 415
#[tokio::test]
async fn unsupported_content_type_is_korean_415() {
    let t = test_app();
    let res = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .header("content-type", "application/xml")
        .payload("<a/>")
        .send()
        .await;
    assert_eq!(res.status, 415);
    assert_eq!(
        res.json(),
        json!({"error": "지원하지 않는 Content-Type입니다"})
    );
    assert_eq!(res.header("connection"), None);
}

/// 세션이 이미 무효여도 logout은 200이고 쿠키를 지운다
#[tokio::test]
async fn logout_with_stale_session_is_200_and_clears_cookie() {
    let t = test_app();
    let res = t
        .inject("POST", "/api/auth/logout")
        .csrf()
        .cookie("tdm_session=stale")
        .send()
        .await;
    assert_eq!(res.status, 200);
    assert_eq!(res.json(), json!({"ok": true}));
    assert_eq!(res.cookie("tdm_session").as_deref(), Some(""));
}

/// logout 후 세션은 무효
#[tokio::test]
async fn session_is_invalid_after_logout() {
    let t = test_app();
    t.seed_user("kim", "viewer");
    let cookie = t.login("kim").await;
    let logout = t
        .inject("POST", "/api/auth/logout")
        .logged_in(&cookie)
        .send()
        .await;
    assert_eq!(logout.status, 200);
    let me = t
        .inject("GET", "/api/auth/me")
        .logged_in(&cookie)
        .send()
        .await;
    assert_eq!(me.status, 401);
}

/// `app.get('/api/boom', () => { throw new Error('secret internal detail') })`
async fn boom(_ctx: Arc<AppContext>, _req: Req) -> Result<Response, ApiError> {
    Err(ApiError::Unhandled("secret internal detail".into()))
}

fn boom_routes(scope: &mut Scope<'_>) {
    scope.get("/boom", boom);
}

/// 예상하지 못한 오류는 상세 없이 500과 requestId
#[tokio::test]
async fn unexpected_error_is_500_with_request_id_only() {
    let t = test_app_with(test_config(), &[("/api", boom_routes)]);
    let res = t.inject("GET", "/api/boom").send().await;
    assert_eq!(res.status, 500);
    assert!(!res.text().contains("secret"));
    assert_eq!(res.json()["error"], "서버 오류가 발생했습니다");
    let request_id = res.json()["requestId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(request_id.starts_with("req-"), "{request_id}");
}

/// CSP 헤더
#[tokio::test]
async fn csp_header() {
    let t = test_app();
    let res = t.inject("GET", "/api/auth/me").send().await;
    let csp = res.header("content-security-policy").unwrap_or_default();
    assert!(csp.contains("default-src 'self'"), "{csp}");
}

/// HTTP 모드(cookieSecure=false)는 HSTS와 https 승격을 끈다
#[tokio::test]
async fn http_mode_turns_off_hsts_and_upgrade() {
    let t = test_app();
    let res = t.inject("GET", "/api/auth/me").send().await;
    assert_eq!(res.header("strict-transport-security"), None);
    let csp = res.header("content-security-policy").unwrap_or_default();
    assert!(!csp.contains("upgrade-insecure-requests"), "{csp}");
}

/// 보안 모드(cookieSecure=true)는 HSTS와 https 승격을 유지한다
#[tokio::test]
async fn secure_mode_keeps_hsts_and_upgrade() {
    let config = Config {
        cookie_secure: true,
        ..test_config()
    };
    let t = test_app_with(config, &[]);
    let res = t.inject("GET", "/api/auth/me").send().await;
    let hsts = res.header("strict-transport-security").unwrap_or_default();
    assert!(hsts.contains("max-age="), "{hsts}");
    let csp = res.header("content-security-policy").unwrap_or_default();
    assert!(csp.contains("upgrade-insecure-requests"), "{csp}");
    assert_eq!(StatusCode::UNAUTHORIZED.as_u16(), res.status);
}
