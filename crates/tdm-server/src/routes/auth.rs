//! 로그인·로그아웃·현재 사용자 (routes/auth.ts, 정찰 §2.4·§2.6)
use std::error::Error;
use std::future::Future;
use std::sync::Arc;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde_json::{Value, json};

use crate::app::{ApiError, AppContext, Listener, RateLimitRule, Req, Scope, json_reply};
use crate::auth::password::{dummy_hash, verify_password_limited};
use crate::auth::plugin::{Guard, require_login};
use crate::auth::session::{
    SESSION_COOKIE, create_session, delete_session, purge_expired_sessions,
};
use crate::db::connection::with_tx;
use crate::errors::AppError;
use crate::json_body::Json;
use crate::repos::users::{LOCAL_PASSWORD_HASH, LoginCandidate, User, find_login_candidate};
use crate::time::now_ms;
use crate::validate::{object, parse, string};

const LOGIN_FAILED: &str = "사용자명 또는 비밀번호가 올바르지 않습니다";
/// `reply.clearCookie(SESSION_COOKIE, { path: '/' })` 가 쓰는 줄. 보안 모드에서도 Secure 가 없다 (골든 G7)
const CLEAR_COOKIE: &str =
    "tdm_session=; Max-Age=0; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT; SameSite=Lax";
const USERNAME_MAX: usize = 64;
const PASSWORD_MAX: usize = 256;

/// `LOGIN_RATE_LIMIT`: ip+사용자명마다 1분에 5번. 같은 NAT 뒤의 다른 사용자가 함께 잠기지 않게 한다
pub const LOGIN_RATE_LIMIT: RateLimitRule = RateLimitRule {
    max: 5,
    window_ms: 60_000,
    key: login_rate_key,
};

/// routes/auth.ts `authRoutes` (`/api/auth`). 데스크톱 로컬 창은 늘 로컬 사용자라 로그인·로그아웃이 없다
pub fn routes(scope: &mut Scope<'_>) {
    if !matches!(scope.listener(), Listener::DesktopLocal(_)) {
        scope.post("/login", login).rate_limit(LOGIN_RATE_LIMIT);
        scope.post("/logout", logout);
    }
    scope.get("/me", me).guard(Guard::Login);
}

/// `loginRateKey`: 본문의 username 이 비지 않은 문자열이면 `ip:소문자 사용자명`, 아니면 ip.
/// USERNAME_MAX 를 넘는 이름은 어차피 400 이라 키에 넣지 않는다(검사보다 먼저 돌아 긴 이름이 키 저장소를 채운다). 길이는 검증기와 같은 코드 포인트 수다
pub fn login_rate_key(ip: &str, body: Option<&Json>) -> String {
    match body.and_then(|body| body.get("username")) {
        Some(Json::String(name))
            if !name.is_empty() && name.chars().nth(USERNAME_MAX).is_none() =>
        {
            format!("{ip}:{}", name.to_lowercase())
        }
        _ => ip.to_owned(),
    }
}

async fn login(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let schema = object([
        ("username", string().min(1).max(USERNAME_MAX)),
        ("password", string().min(1).max(PASSWORD_MAX)),
    ]);
    let body = parse(&schema, req.body.as_ref())?;
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let (username, password) = (text("username"), text("password"));
    // LAN 의 admin 은 검증을 그대로 돌린 뒤 틀린 계정과 같은 401 이다 (판정 D14). LAN 은 평문 HTTP 라 Secure 를 붙이지 않는다
    let is_lan = matches!(req.listener, Listener::DesktopLan(_));
    // 비밀번호 칸을 기다리는 동안(대기열 한도 없음) 파싱한 본문을 쥐고 있지 않게 필요한 값만 남기고 버린다
    drop((body, req));
    let may_log_in: fn(&User) -> bool = if is_lan {
        |user| !user.is_admin()
    } else {
        |_| true
    };
    let (user, token) = login_user_if(
        &ctx,
        &username,
        &password,
        verify_password_limited,
        may_log_in,
    )
    .await?;
    let cookie = session_cookie(&token, ctx.config.cookie_secure && !is_lan)?;
    let mut response = json_reply(user.public());
    response.headers_mut().append(header::SET_COOKIE, cookie);
    Ok(response)
}

/// 로그인 한 번: 후보를 찾아 비밀번호를 검증하고(없는 사용자도 같은 해시 비교), 같은 트랜잭션에서 다시 읽어
/// 검증할 때와 같을 때만 세션을 만든다(검증하는 동안 재설정·비활성화가 끝났을 수 있다). 검증 함수는 인자로 받는다
pub async fn login_user<F, Fut>(
    ctx: &AppContext,
    username: &str,
    password: &str,
    verify: F,
) -> Result<(User, String), ApiError>
where
    F: FnOnce(String, String) -> Fut,
    Fut: Future<Output = Result<bool, Box<dyn Error + Send + Sync>>>,
{
    login_user_if(ctx, username, password, verify, |_| true).await
}

/// [`login_user`] 에 `may_log_in` 이 거짓인 사용자를 더 막는다: 검증은 그대로 돌리고 틀린 계정과 같은 401 이다.
/// 데스크톱 로컬 사용자(판정 D13)는 없는 사용자처럼 dummy 해시와 비교한다(로그인할 수 없고 걸리는 시간도 같다)
pub async fn login_user_if<F, Fut>(
    ctx: &AppContext,
    username: &str,
    password: &str,
    verify: F,
    may_log_in: fn(&User) -> bool,
) -> Result<(User, String), ApiError>
where
    F: FnOnce(String, String) -> Fut,
    Fut: Future<Output = Result<bool, Box<dyn Error + Send + Sync>>>,
{
    let candidate = find_login_candidate(&ctx.db.lock(), username)?
        .filter(|c| c.password_hash != LOCAL_PASSWORD_HASH);
    let stored = candidate
        .as_ref()
        .map_or_else(|| dummy_hash().to_owned(), |c| c.password_hash.clone());
    let valid = verify(password.to_owned(), stored).await?;
    let allowed = |c: &LoginCandidate| valid && !c.user.disabled && may_log_in(&c.user);
    let Some(candidate) = candidate.filter(allowed) else {
        return Err(login_failed());
    };
    let now = now_ms();
    let conn = ctx.db.lock();
    let token = with_tx(&conn, || {
        let current = find_login_candidate(&conn, username)?;
        let unchanged = current.is_some_and(|c| {
            c.user.id == candidate.user.id
                && !c.user.disabled
                && c.password_hash == candidate.password_hash
        });
        if !unchanged {
            return Err(login_failed());
        }
        purge_expired_sessions(&conn, now)?;
        Ok(create_session(
            &conn,
            candidate.user.id,
            ctx.session_ttl_ms(),
            now,
        )?)
    })?;
    Ok((candidate.user, token))
}

fn login_failed() -> ApiError {
    AppError::new(StatusCode::UNAUTHORIZED, LOGIN_FAILED).into()
}

/// `setCookie(SESSION_COOKIE, token, {path: '/', httpOnly: true, sameSite: 'strict', secure})`.
/// maxAge 없는 브라우저 세션 쿠키이고 만료는 서버의 expires_at 이 정한다(슬라이딩)
fn session_cookie(token: &str, secure: bool) -> Result<HeaderValue, ApiError> {
    let secure = if secure { "; Secure" } else { "" };
    let cookie = format!("{SESSION_COOKIE}={token}; Path=/; HttpOnly{secure}; SameSite=Strict");
    HeaderValue::from_str(&cookie).map_err(|e| ApiError::Unhandled(Box::new(e)))
}

/// 세션이 이미 무효여도 200 이고 쿠키를 지운다
async fn logout(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    if let Some(token) = req.cookie(SESSION_COOKIE).filter(|token| !token.is_empty()) {
        delete_session(&ctx.db.lock(), token)?;
    }
    let mut response = json_reply(json!({"ok": true}));
    response
        .headers_mut()
        .append(header::SET_COOKIE, HeaderValue::from_static(CLEAR_COOKIE));
    Ok(response)
}

/// 데스크톱 로컬 창에만 `desktop: { lanOn }` 이 붙는다. 서버판·LAN 에는 그 키가 아예 없다
async fn me(_ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let mut body = require_login(req.user.as_ref())?.public();
    if let Listener::DesktopLocal(state) = &req.listener {
        body["desktop"] = json!({"lanOn": state.lan_status().on});
    }
    Ok(json_reply(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_key_uses_lowercased_username_only_when_it_is_a_non_empty_string() {
        let object = |value: Json| Json::Object(vec![("username".into(), value)]);
        let key = |body: Option<Json>| login_rate_key("1.2.3.4", body.as_ref());
        assert_eq!(key(Some(object(Json::String("Kim".into())))), "1.2.3.4:kim");
        assert_eq!(key(Some(object(Json::String(String::new())))), "1.2.3.4");
        assert_eq!(key(Some(object(Json::Number(1.0)))), "1.2.3.4");
        assert_eq!(key(Some(Json::String("kim".into()))), "1.2.3.4");
        assert_eq!(key(None), "1.2.3.4");
    }

    /// 경계: 64자는 `ip:name`, 65자는 ip 만. 길이는 코드 포인트로 센다(대리쌍 글자 하나는 1)
    #[test]
    fn rate_key_drops_usernames_over_the_limit() {
        let key = |name: String| {
            login_rate_key(
                "1.2.3.4",
                Some(&Json::Object(vec![("username".into(), Json::String(name))])),
            )
        };
        assert_eq!(key("a".repeat(64)), format!("1.2.3.4:{}", "a".repeat(64)));
        assert_eq!(key("a".repeat(65)), "1.2.3.4");
        let astral = "\u{1F600}";
        assert_eq!(
            key(astral.repeat(64)),
            format!("1.2.3.4:{}", astral.repeat(64))
        );
        assert_eq!(key(astral.repeat(65)), "1.2.3.4");
        assert_eq!(
            key(format!("{}{astral}", "a".repeat(63))),
            format!("1.2.3.4:{}{astral}", "a".repeat(63))
        );
    }
}
