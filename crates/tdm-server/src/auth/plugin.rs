//! CSRF·권한 가드 (auth/plugin.ts, 정찰 §2.1·§2.5). 세션 해석은 HTTP 셸이 모든 요청에서 한다
use axum::http::{HeaderMap, Method, StatusCode};

use crate::errors::AppError;
use crate::repos::users::User;

pub const CSRF_HEADER: &str = "x-requested-with";
pub const CSRF_VALUE: &str = "tdm";
pub const CSRF_MESSAGE: &str = "허용되지 않은 요청입니다";

/// CSRF 검사 대상 메서드 (POST·PUT·PATCH·DELETE)
pub fn is_mutating(method: &Method) -> bool {
    [Method::POST, Method::PUT, Method::PATCH, Method::DELETE].contains(method)
}

/// `req.headers['x-requested-with'] === 'tdm'`. 같은 헤더가 여러 줄이면 Node 가 `, ` 로 이어 붙여 같지 않다
pub fn csrf_ok(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(CSRF_HEADER).iter();
    matches!((values.next(), values.next()), (Some(v), None) if v.as_bytes() == CSRF_VALUE.as_bytes())
}

/// 라우트·scope 의 onRequest 가드
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// requireLogin
    Login,
    /// requireEditor: admin·dba
    Editor,
    /// requireAdmin
    Admin,
}

impl Guard {
    /// 서버가 세션으로 찾은 사용자만 본다. 없으면 401, 역할이 모자라면 403 이다
    pub fn check(self, user: Option<&User>) -> Result<(), AppError> {
        match self {
            Guard::Login => require_login(user),
            Guard::Editor => require_editor(user),
            Guard::Admin => require_admin(user),
        }
        .map(|_| ())
    }
}

pub fn require_login(user: Option<&User>) -> Result<&User, AppError> {
    user.ok_or_else(|| AppError::new(StatusCode::UNAUTHORIZED, "로그인이 필요합니다"))
}

/// 데이터 변경(업로드·삭제·매핑·rename 저장)은 admin·dba 만 한다. viewer 는 읽기 전용
pub fn require_editor(user: Option<&User>) -> Result<&User, AppError> {
    let user = require_login(user)?;
    if user.role != "admin" && user.role != "dba" {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "데이터 변경 권한이 필요합니다 (admin·dba)",
        ));
    }
    Ok(user)
}

pub fn require_admin(user: Option<&User>) -> Result<&User, AppError> {
    let user = require_login(user)?;
    if !user.is_admin() {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "관리자 권한이 필요합니다",
        ));
    }
    Ok(user)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn user(role: &str) -> User {
        User {
            id: 1,
            username: "kim".into(),
            role: role.into(),
            disabled: false,
            created_at: String::new(),
        }
    }

    /// 익명 401, 역할이 모자라면 403, 맞으면 통과
    #[test]
    fn guards_check_role_of_server_side_user() {
        let status = |guard: Guard, role: Option<&str>| {
            let user = role.map(user);
            guard.check(user.as_ref()).err().map(|e| e.status.as_u16())
        };
        assert_eq!(status(Guard::Login, None), Some(401));
        assert_eq!(status(Guard::Editor, None), Some(401));
        assert_eq!(status(Guard::Admin, None), Some(401));
        assert_eq!(status(Guard::Login, Some("viewer")), None);
        assert_eq!(status(Guard::Editor, Some("viewer")), Some(403));
        assert_eq!(status(Guard::Editor, Some("dba")), None);
        assert_eq!(status(Guard::Admin, Some("dba")), Some(403));
        assert_eq!(status(Guard::Admin, Some("admin")), None);
        // 모르는 역할은 어느 쪽 권한도 없다
        assert_eq!(status(Guard::Editor, Some("Admin")), Some(403));
    }

    /// 정확히 `tdm` 한 줄일 때만 통과한다
    #[test]
    fn csrf_needs_exactly_one_tdm_value() {
        let with = |values: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for value in values {
                headers.append(CSRF_HEADER, HeaderValue::from_static(value));
            }
            csrf_ok(&headers)
        };
        assert!(with(&["tdm"]));
        assert!(!with(&[]));
        assert!(!with(&["TDM"]));
        assert!(!with(&["tdm", "tdm"]));
        assert!(!with(&["tdm, tdm"]));
    }
}
