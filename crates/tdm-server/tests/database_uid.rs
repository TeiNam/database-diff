//! database-uid.test.ts
mod common;

use rusqlite::Connection;
use tdm_core::dialect::Dialect;
use tdm_server::db::connection::{migrate, open_db};
use tdm_server::repos::catalog::{create_database, ensure_database};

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

/// createDatabase·ensureDatabase 는 uid 를 만든다
#[test]
fn create_database_and_ensure_database_make_uids() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    create_database(&conn, "a", None, Dialect::Mysql).unwrap();
    ensure_database(&conn, "b", Dialect::Mysql).unwrap();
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
    create_database(&conn, "a", None, Dialect::Mysql).unwrap();
    create_database(&conn, "b", None, Dialect::Mysql).unwrap();
    let a = uids(&conn).remove(0);
    assert!(
        conn.execute("UPDATE databases SET uid = ? WHERE name = ?", (a, "b"))
            .is_err()
    );
}
