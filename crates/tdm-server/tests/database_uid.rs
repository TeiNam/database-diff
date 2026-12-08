//! database-uid.test.ts. 'createDatabase·ensureDatabase 는 uid 를 만든다' 는 repos/catalog 를 옮기는 Task 7 이 이 파일에 더한다
mod common;

use rusqlite::Connection;
use tdm_server::db::connection::{migrate, open_db};

use common::strings;

/// `/^[0-9a-f]{32}$/`
fn is_uid(uid: &str) -> bool {
    uid.len() == 32 && uid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn uids(conn: &Connection) -> Vec<String> {
    strings(conn, "SELECT uid FROM databases ORDER BY id", [])
}

// describe('Database uid')

/// 마이그레이션 010 이 기존 Database 에 서로 다른 uid 를 채운다
#[test]
fn migration_010_fills_distinct_uids_for_existing_databases() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn, Some(9)).unwrap();
    conn.execute_batch("INSERT INTO databases (name, created_at) VALUES ('a', 'x'), ('b', 'x')")
        .unwrap();
    migrate(&conn, None).unwrap();
    let uids = uids(&conn);
    let [a, b] = uids.as_slice() else {
        panic!("Database 두 개여야 한다: {uids:?}");
    };
    assert!(is_uid(a), "{a}");
    assert!(is_uid(b), "{b}");
    assert_ne!(a, b);
}

/// uid 는 UNIQUE 다
#[test]
fn uid_is_unique() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    // shortcut: createDatabase 를 같은 INSERT 로 흉내 낸다(uid 는 마이그레이션 010 과 같은 식), Task 7 이 repos/catalog 를 옮기면 그 함수로 바꾼다
    for name in ["a", "b"] {
        conn.execute(
            "INSERT INTO databases (uid, name, created_at) VALUES (lower(hex(randomblob(16))), ?, '2026-01-01T00:00:00.000Z')",
            [name],
        )
        .unwrap();
    }
    let a = uids(&conn).remove(0);
    assert!(
        conn.execute("UPDATE databases SET uid = ? WHERE name = ?", (a, "b"))
            .is_err()
    );
}
