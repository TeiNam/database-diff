//! 통합 테스트 공용 도우미 (apps/server/test/helpers.ts). HTTP 도우미(testApp·login·as·multipart 등)는 HTTP 셸을 옮길 때 더한다
// 테스트 파일마다 쓰는 도우미가 달라 안 쓰는 항목 경고를 끈다
#![allow(dead_code)]

use std::path::PathBuf;
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, Params};
use serde_json::{Map, Value};
use tdm_server::config::{Config, TrustProxy};

// 골든 G6 KAT 도우미는 src 의 단위 테스트와 같은 파일을 쓴다
#[path = "../../src/test_support.rs"]
pub mod kat;

/// helpers.ts `TEST_CONFIG`: 메모리 DB, 쿠키 Secure 끔. 프록시는 믿지 않고 웹 dist 는 없다(API 만)
pub fn test_config() -> Config {
    Config {
        host: "127.0.0.1".into(),
        port: 0,
        data_dir: PathBuf::from(":memory:"),
        cookie_secure: false,
        session_ttl: Duration::from_secs(12 * 60 * 60),
        trust_proxy: TrustProxy::Off,
        web_dist: None,
    }
}

/// 정수 값 하나 (connection.ts `one` 으로 PRAGMA·COUNT 를 읽던 자리)
pub fn int(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// 첫 열의 문자열 목록
pub fn strings(conn: &Connection, sql: &str, params: impl Params) -> Vec<String> {
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt.query_map(params, |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// connection.ts `all`: 행마다 `{열 이름: 값}` 객체. TS 의 `toEqual([{…}])` 처럼 JSON 값으로 비교한다
pub fn all(conn: &Connection, sql: &str) -> Value {
    let mut stmt = conn.prepare(sql).unwrap();
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let rows = stmt
        .query_map([], |row| {
            let mut object = Map::new();
            for (i, name) in names.iter().enumerate() {
                let value = match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => n.into(),
                    ValueRef::Real(x) => x.into(),
                    ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
                    ValueRef::Blob(bytes) => bytes.into(),
                };
                object.insert(name.clone(), value);
            }
            Ok(Value::Object(object))
        })
        .unwrap();
    rows.map(Result::unwrap).collect()
}

/// shortcut: repos/users 의 createUser 를 같은 INSERT 로 흉내 낸다(created_at 은 고정값), Task 7 이 repos/users 를 옮기면 그 함수로 바꾼다
pub fn insert_user(conn: &Connection, username: &str, password_hash: &str, role: &str) -> i64 {
    conn.execute(
        "INSERT INTO users (username, password_hash, role, created_at) VALUES (?, ?, ?, ?)",
        (username, password_hash, role, "2026-01-01T00:00:00.000Z"),
    )
    .unwrap();
    conn.last_insert_rowid()
}
