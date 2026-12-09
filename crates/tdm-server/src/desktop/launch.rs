//! 로컬 리스너의 문지기 (설계 §6.2, 판정 D3): Host 검사 → 실행 토큰 쿠키. 기존 CSRF·라우트는 그 뒤다.
//! 창은 [`LAUNCH_PATH`] 에 토큰을 쿼리로 붙여 열고, 토큰이 맞으면 서버가 쿠키를 심은 뒤 `/` 로 보낸다
use axum::http::{HeaderMap, StatusCode, header};
use subtle::ConstantTimeEq;

use super::DesktopState;
use crate::errors::AppError;

/// 실행 토큰 쿠키 없이 받는 유일한 경로 (토큰은 쿼리로 온다)
pub(crate) const LAUNCH_PATH: &str = "/api/desktop/launch";
const LAUNCH_COOKIE: &str = "tdm_desktop";
pub(crate) const APP_ONLY_MESSAGE: &str = "데스크톱 앱 창에서만 열 수 있습니다";
const HOST_MESSAGE: &str = "허용되지 않은 호스트입니다";
const TOKEN_BYTES: usize = 32;

/// 실행마다 새로 만드는 토큰: 32바이트 난수의 소문자 hex 64자
pub(crate) fn new_token() -> String {
    let mut bytes = [0; TOKEN_BYTES];
    // OS 난수원이 없으면 계속할 수 없다(입력과 무관한 실패라 panic 한다)
    getrandom::fill(&mut bytes).expect("OS 난수원을 읽을 수 없습니다");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl DesktopState {
    /// 실행 토큰과 같은지 (상수 시간 비교. 길이는 비밀이 아니다)
    pub(crate) fn is_token(&self, candidate: &str) -> bool {
        candidate.as_bytes().ct_eq(self.token.as_bytes()).into()
    }

    /// 창을 열 때 심는 쿠키 줄. 데스크톱은 HTTP 라 Secure 가 없다
    pub(crate) fn launch_cookie(&self) -> String {
        format!(
            "{LAUNCH_COOKIE}={}; Path=/; HttpOnly; SameSite=Strict",
            self.token
        )
    }
}

/// 로컬 리스너의 모든 요청: Host 가 `127.0.0.1:<로컬 포트>`·`localhost:<로컬 포트>` 한 줄이어야 하고(DNS rebinding 방지),
/// 창을 여는 경로(원문 경로가 정확히 같을 때)가 아니면 `tdm_desktop` 쿠키(같은 이름이면 처음 것)가 실행 토큰과 같아야 한다
pub(crate) fn admit(
    state: &DesktopState,
    headers: &HeaderMap,
    cookies: &[(String, String)],
    raw_url: &str,
) -> Result<(), AppError> {
    if !is_local_host(headers, state.local_port) {
        return Err(AppError::new(StatusCode::FORBIDDEN, HOST_MESSAGE));
    }
    let cookie = cookies
        .iter()
        .find(|(name, _)| name == LAUNCH_COOKIE)
        .map(|(_, value)| value.as_str());
    if path_of(raw_url) == LAUNCH_PATH || cookie.is_some_and(|value| state.is_token(value)) {
        Ok(())
    } else {
        Err(AppError::new(StatusCode::FORBIDDEN, APP_ONLY_MESSAGE))
    }
}

/// 로컬 리스너의 요청 기록에 적는 URL: 창을 여는 주소는 쿼리(실행 토큰)를 빼고 경로만 적는다
pub(crate) fn loggable_url(raw_url: &str) -> &str {
    let path = path_of(raw_url);
    if path == LAUNCH_PATH { path } else { raw_url }
}

/// 원문 URL 의 쿼리 앞
fn path_of(raw_url: &str) -> &str {
    raw_url.split_once('?').map_or(raw_url, |(path, _)| path)
}

fn is_local_host(headers: &HeaderMap, port: u16) -> bool {
    let mut hosts = headers.get_all(header::HOST).iter();
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return false;
    };
    [format!("127.0.0.1:{port}"), format!("localhost:{port}")]
        .iter()
        .any(|allowed| host.as_bytes().eq_ignore_ascii_case(allowed.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 토큰은 실행마다 다른 소문자 hex 64자다
    #[test]
    fn tokens_are_64_lowercase_hex_and_differ() {
        let token = new_token();
        assert_eq!(token.len(), 64);
        assert!(
            token
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{token}"
        );
        assert_ne!(new_token(), token);
    }
}
