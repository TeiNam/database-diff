//! auth-primitives.test.ts 의 `session` (정찰 §4.2). password 는 auth_primitives_password.rs, users·createAdmin 은 Task 7 이 옮긴다
mod common;

use common::{insert_user, int};
use rusqlite::Connection;
use tdm_server::auth::session::{create_session, purge_expired_sessions, resolve_session};
use tdm_server::db::connection::open_db;

/// 12시간 (ms)
const TTL: i64 = 12 * 60 * 60 * 1000;

fn session_count(conn: &Connection) -> i64 {
    int(conn, "SELECT COUNT(*) FROM sessions")
}

// describe('session')

/// 토큰 원문은 저장하지 않고 해시로 찾는다
#[test]
fn token_is_stored_only_as_hash() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let user = insert_user(&conn, "park", "h", "viewer");
    let token = create_session(&conn, user, TTL, 0).unwrap();
    let raw: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE token_hash = ?",
            [&token],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(raw, 0);
    let found = resolve_session(&conn, &token, TTL, 1000).unwrap();
    assert_eq!(found.map(|u| u.username).as_deref(), Some("park"));
    assert_eq!(resolve_session(&conn, "other", TTL, 1000).unwrap(), None);
}

/// 만료 시간이 절반 미만으로 남으면 연장하고, 지나면 무효
#[test]
fn extends_when_less_than_half_remains_and_expires_after() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let user = insert_user(&conn, "choi", "h", "viewer");
    let token = create_session(&conn, user, TTL, 0).unwrap();
    // 연장 → 만료 시각 = 1.75 TTL
    assert!(
        resolve_session(&conn, &token, TTL, TTL * 3 / 4)
            .unwrap()
            .is_some()
    );
    assert!(
        resolve_session(&conn, &token, TTL, TTL * 3 / 2)
            .unwrap()
            .is_some()
    );
    assert!(
        resolve_session(&conn, &token, TTL, TTL * 3)
            .unwrap()
            .is_none()
    );
    // 만료된 행은 지운다
    assert_eq!(session_count(&conn), 0);
}

/// 비활성 사용자의 세션은 무효
#[test]
fn disabled_user_session_is_invalid() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    insert_user(&conn, "admin", "h", "admin");
    let user = insert_user(&conn, "jung", "h", "viewer");
    let now = tdm_server::time::now_ms();
    let token = create_session(&conn, user, TTL, now).unwrap();
    conn.execute("UPDATE users SET disabled = 1 WHERE id = ?", [user])
        .unwrap();
    assert_eq!(resolve_session(&conn, &token, TTL, now).unwrap(), None);
}

/// purgeExpiredSessions
#[test]
fn purge_expired_sessions_removes_them() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let user = insert_user(&conn, "han", "h", "viewer");
    create_session(&conn, user, TTL, 0).unwrap();
    purge_expired_sessions(&conn, TTL * 2).unwrap();
    assert_eq!(session_count(&conn), 0);
}

/// 저장 값은 toISOString 이고, 남은 시간이 절반 이상이면 고치지 않는다. 읽을 수 없는 만료 시각은 만료로 본다(fail closed)
#[test]
fn expiry_is_iso_and_unreadable_expiry_is_expired() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let user = insert_user(&conn, "lim", "h", "viewer");
    let token = create_session(&conn, user, TTL, 0).unwrap();
    let expiry = || -> String {
        conn.query_row("SELECT expires_at FROM sessions", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(expiry(), "1970-01-01T12:00:00.000Z");
    assert!(
        resolve_session(&conn, &token, TTL, TTL / 2)
            .unwrap()
            .is_some()
    );
    assert_eq!(expiry(), "1970-01-01T12:00:00.000Z");
    assert!(
        resolve_session(&conn, &token, TTL, TTL / 2 + 1)
            .unwrap()
            .is_some()
    );
    assert_eq!(expiry(), "1970-01-01T18:00:00.001Z");
    conn.execute("UPDATE sessions SET expires_at = 'garbage'", [])
        .unwrap();
    assert_eq!(resolve_session(&conn, &token, TTL, 0).unwrap(), None);
    assert_eq!(session_count(&conn), 0);
}
