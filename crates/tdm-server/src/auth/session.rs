//! 세션 저장 (auth/session.ts, 정찰 §2.4). 토큰 원문은 쿠키로만 내보내고 DB 에는 해시만 둔다
use rusqlite::{Connection, OptionalExtension};

use crate::auth::token::{new_session_token, token_hash};
use crate::repos::users::{User, user_from_row};
use crate::time::{iso_from_ms, ms_from_iso};

pub const SESSION_COOKIE: &str = "tdm_session";

/// 새 세션을 만들고 쿠키 값(토큰 원문)을 준다. 만료 시각은 `now + ttl` 의 toISOString 이다
pub fn create_session(
    conn: &Connection,
    user_id: i64,
    ttl_ms: i64,
    now_ms: i64,
) -> rusqlite::Result<String> {
    let (token, hash) = new_session_token();
    conn.execute(
        "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)",
        (hash, user_id, iso_from_ms(now_ms + ttl_ms)),
    )?;
    Ok(token)
}

/// 유효한 세션의 사용자. 만료됐거나 비활성 사용자면 행을 지우고 None 이다.
/// 남은 시간이 절반 미만이면 만료를 `now + ttl` 로 늘린다(슬라이딩). 쿠키는 다시 보내지 않는다.
/// 읽을 수 없는 만료 시각은 만료로 본다 (Node 는 NaN 이라 영영 유효했다. 확인할 수 없는 세션은 받지 않는다)
pub fn resolve_session(
    conn: &Connection,
    token: &str,
    ttl_ms: i64,
    now_ms: i64,
) -> rusqlite::Result<Option<User>> {
    let hash = token_hash(token);
    let row = conn
        .query_row(
            "SELECT s.expires_at, u.id, u.username, u.role, u.disabled, u.created_at
               FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?",
            [&hash],
            |row| Ok((row.get::<_, String>(0)?, user_from_row(row, 1)?)),
        )
        .optional()?;
    let Some((expires_at, user)) = row else {
        return Ok(None);
    };
    let expires = ms_from_iso(&expires_at).filter(|&ms| ms > now_ms);
    let Some(expires) = expires.filter(|_| !user.disabled) else {
        conn.execute("DELETE FROM sessions WHERE token_hash = ?", [&hash])?;
        return Ok(None);
    };
    // `expiresAt - now < ttl / 2` (JS 나눗셈이라 홀수 ttl 도 반으로 정확히 비교한다)
    if 2 * (expires - now_ms) < ttl_ms {
        conn.execute(
            "UPDATE sessions SET expires_at = ? WHERE token_hash = ?",
            (iso_from_ms(now_ms + ttl_ms), &hash),
        )?;
    }
    Ok(Some(User {
        disabled: false,
        ..user
    }))
}

/// 로그아웃: 그 토큰의 세션을 지운다
pub fn delete_session(conn: &Connection, token: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE token_hash = ?",
        [token_hash(token)],
    )?;
    Ok(())
}

/// 모든 세션을 지운다. 데스크톱판은 앱 시작·종료 때와 LAN 을 끌 때 부른다 (3단계 계획 Global Constraints)
pub fn delete_all_sessions(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM sessions", [])?;
    Ok(())
}

/// 만료된 세션을 지운다 (ISO 문자열 비교)
pub fn purge_expired_sessions(conn: &Connection, now_ms: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE expires_at <= ?",
        [iso_from_ms(now_ms)],
    )?;
    Ok(())
}
