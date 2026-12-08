//! auth-race.test.ts: 비밀번호 재설정과 로그인이 겹칠 때 (정찰 §2.4).
//! 검증(비동기) 중 바뀐 비밀번호·비활성화를 세션 발급 직전에 다시 확인한다.
//! TS 는 vi.mock 으로 verifyPassword 를 바꿔 HTTP 로 부른다. Rust 는 검증 함수를 인자로 받는 `login_user` 를 직접 부른다
mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use common::{PASSWORD, TestApp, test_app};
use tdm_server::app::{ApiError, AppContext};
use tdm_server::auth::password::{hash_password, verify_password};
use tdm_server::routes::auth::login_user;

/// 옛 비밀번호 검증이 끝나기 직전에 다른 요청이 계정을 바꾼 상황을 만든다
async fn race_login(change: fn(&AppContext, i64)) -> (Result<String, ApiError>, TestApp) {
    let t = test_app();
    let user_id = t.seed_user("kim", "viewer");
    let ctx = Arc::clone(&t.ctx);
    let result = login_user(
        &t.ctx,
        "kim",
        PASSWORD,
        move |password, stored| async move {
            let ok = verify_password(&password, &stored);
            change(&ctx, user_id);
            Ok(ok)
        },
    )
    .await
    .map(|(_, token)| token);
    (result, t)
}

fn status(result: &Result<String, ApiError>) -> StatusCode {
    match result {
        Ok(_) => StatusCode::OK,
        Err(ApiError::App(e)) => e.status,
        Err(other) => panic!("AppError 가 아닙니다: {other:?}"),
    }
}

// describe('로그인 · 비밀번호 재설정 경합')

/// 검증 중 비밀번호가 재설정되면 옛 비밀번호로는 세션을 만들지 않는다
#[tokio::test]
async fn password_reset_during_verify_creates_no_session() {
    let (result, t) = race_login(|ctx, id| {
        // updateUser(passwordHash) 는 그 사용자의 세션도 지운다 (repos/users.ts)
        let conn = ctx.db.lock();
        conn.execute(
            "UPDATE users SET password_hash = ? WHERE id = ?",
            (hash_password("brand-new-password"), id),
        )
        .unwrap();
        conn.execute("DELETE FROM sessions WHERE user_id = ?", [id])
            .unwrap();
    })
    .await;
    assert_eq!(status(&result), StatusCode::UNAUTHORIZED);
    assert_eq!(t.count("SELECT COUNT(*) FROM sessions"), 0);
}

/// 검증 중 비활성화되면 세션을 만들지 않는다
#[tokio::test]
async fn disabled_during_verify_creates_no_session() {
    let (result, t) = race_login(|ctx, id| {
        let conn = ctx.db.lock();
        conn.execute("UPDATE users SET disabled = 1 WHERE id = ?", [id])
            .unwrap();
        conn.execute("DELETE FROM sessions WHERE user_id = ?", [id])
            .unwrap();
    })
    .await;
    assert_eq!(status(&result), StatusCode::UNAUTHORIZED);
    assert_eq!(t.count("SELECT COUNT(*) FROM sessions"), 0);
}

/// 검증 중 바뀐 것이 없으면 그대로 로그인된다
#[tokio::test]
async fn unchanged_account_logs_in() {
    let (result, t) = race_login(|_, _| {}).await;
    assert_eq!(status(&result), StatusCode::OK);
    assert_eq!(t.count("SELECT COUNT(*) FROM sessions"), 1);
}

/// HTTP 경로도 같은 함수를 쓴다: 응답의 401 은 쿠키를 주지 않는다
#[tokio::test]
async fn failed_http_login_sets_no_cookie() {
    let t = test_app();
    t.seed_user("kim", "viewer");
    let res = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .json(serde_json::json!({"username": "kim", "password": "wrong-password"}))
        .send()
        .await;
    assert_eq!(res.status, 401);
    assert_eq!(res.cookie("tdm_session"), None);
    assert_eq!(t.count("SELECT COUNT(*) FROM sessions"), 0);
}
