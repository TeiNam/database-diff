//! 데스크톱 로컬 사용자 (판정 D13): 로그인 없는 로컬 창의 신원. 역할은 admin 이고 password_hash 는 [`LOCAL_PASSWORD_HASH`] 라
//! 어떤 비밀번호로도 로그인할 수 없다
use std::iter;

use rusqlite::Connection;

use crate::app::ApiError;
use crate::repos::users::{
    LOCAL_PASSWORD_HASH, create_user, find_local_user_id, find_login_candidate,
};
use crate::schemas::is_username;

const DEFAULT_NAME: &str = "desktop";

/// 로컬 사용자의 id. 없으면 만든다: 이름은 OS 사용자 이름(macOS `USER`·Windows `USERNAME`, 사용자명 규칙에 맞을 때만)
/// → `desktop` → `desktop2`, `desktop3`, … 가운데 처음 비어 있는 것이다(사용자명은 대소문자를 가리지 않는다)
pub fn ensure_local_user(conn: &Connection, os_username: Option<&str>) -> Result<i64, ApiError> {
    if let Some(id) = find_local_user_id(conn)? {
        return Ok(id);
    }
    let preferred = os_username
        .filter(|name| is_username(name))
        .map(str::to_owned);
    let numbered = (2u32..).map(|n| format!("{DEFAULT_NAME}{n}"));
    let candidates = preferred
        .into_iter()
        .chain(iter::once(DEFAULT_NAME.to_owned()))
        .chain(numbered);
    for name in candidates {
        if find_login_candidate(conn, &name)?.is_none() {
            return Ok(create_user(conn, &name, LOCAL_PASSWORD_HASH, "admin")?.id);
        }
    }
    unreachable!("desktop<n> 후보는 끝이 없다")
}
