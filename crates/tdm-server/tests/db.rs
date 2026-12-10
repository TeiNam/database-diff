//! db.test.ts. 끝의 골든 G1 경우는 TS 대응이 없다(정찰 §9.2 G1: Node 가 만든 v10 DB 를 011 만 돌려 연다)
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::types::Value;
use serde_json::json;
use tdm_server::config::Config;
use tdm_server::db::connection::{DbError, close_db, open_db, with_tx};

use common::{all, int, strings};

const MEMORY: &str = ":memory:";

/// `loadConfig({})`
const NO_ENV: [(&str, &str); 0] = [];

// describe('openDb')

/// 마이그레이션으로 테이블을 만들고 user_version을 올린다
#[test]
fn migrations_create_tables_and_raise_user_version() {
    let db = open_db(MEMORY).unwrap();
    let conn = db.lock();
    let tables = strings(
        &conn,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        [],
    );
    assert_eq!(
        tables,
        [
            "databases",
            "migration_mapping_sources",
            "migration_mappings",
            "migration_pairs",
            "object_revisions",
            "objects",
            "rename_mapping_sets",
            "rename_mappings",
            "schema_version_derivations",
            "schema_version_evidence",
            "schema_version_sources",
            "schema_versions",
            "schemas",
            "sessions",
            "users",
            "version_objects",
        ]
    );
    assert_eq!(int(&conn, "PRAGMA user_version"), 11);
    assert_eq!(int(&conn, "PRAGMA foreign_keys"), 1);
}

/// 다시 열어도 마이그레이션을 반복하지 않는다
#[test]
fn reopening_does_not_repeat_migrations() {
    let dir = tempfile::Builder::new().prefix("tdm-").tempdir().unwrap();
    let path = dir.path().join("tdm.db");
    drop(open_db(&path).unwrap());
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(int(&conn, "PRAGMA user_version"), 11);
    assert_eq!(int(&conn, "PRAGMA synchronous"), 1); // NORMAL
    assert_eq!(int(&conn, "PRAGMA journal_size_limit"), 67108864);
}

/// tx는 예외가 나면 롤백한다
#[test]
fn tx_rolls_back_on_error() {
    let db = open_db(MEMORY).unwrap();
    let conn = db.lock();
    let result = with_tx(&conn, || -> Result<(), DbError> {
        conn.execute(
            "INSERT INTO databases (name, created_at) VALUES ('a', 'now')",
            [],
        )?;
        Err("중단".into())
    });
    assert_eq!(result.unwrap_err().to_string(), "중단");
    assert_eq!(int(&conn, "SELECT COUNT(*) AS n FROM databases"), 0);
}

/// tx 안에서 트랜잭션이 이미 끝났으면 ROLLBACK 오류가 원래 오류를 가리지 않는다
#[test]
fn rollback_error_does_not_hide_original_error_when_tx_already_ended() {
    let db = open_db(MEMORY).unwrap();
    let conn = db.lock();
    let result = with_tx(&conn, || -> Result<(), DbError> {
        conn.execute_batch("ROLLBACK")?;
        Err("원래 오류".into())
    });
    assert_eq!(result.unwrap_err().to_string(), "원래 오류");
    // db.isTransaction 이 false
    assert!(conn.is_autocommit());
}

/// DB 가 앱이 아는 것보다 새 버전이면 기동을 거부한다
#[test]
fn refuses_db_newer_than_app() {
    let dir = tempfile::Builder::new()
        .prefix("tdm-future-")
        .tempdir()
        .unwrap();
    let path = dir.path().join("tdm.db");
    let db = open_db(&path).unwrap();
    db.lock()
        .execute_batch("PRAGMA user_version = 999")
        .unwrap();
    drop(db);
    let message = open_db(&path).unwrap_err().to_string();
    // TS 는 '구 버전' 이 들어 있는지만 본다. 문구 전체가 계약이다
    assert!(message.contains("구 버전"));
    assert_eq!(
        message,
        "DB 스키마 버전(999)이 이 앱이 아는 최신 버전(11)보다 높습니다. 구 버전 이미지로 내려간 것 같습니다 — 새 버전으로 실행하거나 백업에서 복원하세요"
    );
}

// describe('loadConfig')

/// 기본값과 env 해석
#[test]
fn load_config_defaults_and_env() {
    let config = Config::from_env(NO_ENV).unwrap();
    assert_eq!(
        (
            config.host.as_str(),
            config.port,
            config.cookie_secure,
            config.session_ttl
        ),
        ("127.0.0.1", 3000, true, Duration::from_secs(12 * 60 * 60))
    );
    let config = Config::from_env([
        ("PORT", "8080"),
        ("COOKIE_SECURE", "false"),
        ("DATA_DIR", "/tmp/x"),
    ])
    .unwrap();
    assert_eq!(
        (config.port, config.cookie_secure, config.data_dir),
        (8080, false, PathBuf::from("/tmp/x"))
    );
    assert!(
        Config::from_env([("PORT", "abc")])
            .unwrap_err()
            .contains("PORT")
    );
}

// describe('tx() 롤백 (isTransaction 이 없는 Node 22.13 대응)')

/// 예외 뒤에도 트랜잭션이 남지 않아 다음 tx 가 동작한다.
/// (isTransaction 을 가리는 Proxy 는 옮기지 않았다. with_tx 는 연결의 트랜잭션 상태를 묻지 않는다)
#[test]
fn no_transaction_is_left_after_error_so_next_tx_works() {
    let db = open_db(MEMORY).unwrap();
    let conn = db.lock();
    conn.execute_batch("CREATE TABLE t (v INTEGER NOT NULL)")
        .unwrap();
    let result = with_tx(&conn, || -> Result<(), DbError> {
        conn.execute("INSERT INTO t (v) VALUES (1)", [])?;
        Err("원래 오류".into())
    });
    assert_eq!(result.unwrap_err().to_string(), "원래 오류");
    with_tx(&conn, || conn.execute("INSERT INTO t (v) VALUES (2)", [])).unwrap();
    assert_eq!(all(&conn, "SELECT v FROM t"), json!([{"v": 2}]));
    // SQL 오류로 이미 롤백된 경우에도 원래 오류를 그대로 던진다
    let err = with_tx(&conn, || {
        conn.execute_batch("INSERT INTO t (v) VALUES (NULL)")
    })
    .unwrap_err();
    assert!(err.to_string().contains("NOT NULL"), "{err}");
}

// 골든 G1 (TS 대응 없음)

/// Node 서버가 만든 DB 를 backup 으로 뜬 스냅샷 (testdata/golden/README.md). 원본은 열지 않고 사본을 연다
const G1: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/golden/g1-tdm.sqlite"
);

/// G1 을 임시 폴더에 `tdm.db` 로 복사한다
fn g1_copy(dir: &Path) -> PathBuf {
    let path = dir.join("tdm.db");
    fs::copy(G1, &path).unwrap();
    path
}

/// 앱 표마다 모든 행. 쿼리 계획과 상관없도록 모든 열로 정렬한다
fn table_rows(conn: &Connection) -> Vec<(String, Vec<Vec<Value>>)> {
    let tables = strings(
        conn,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        [],
    );
    tables
        .into_iter()
        .map(|table| {
            let select = format!("SELECT * FROM \"{table}\"");
            let columns = conn.prepare(&select).unwrap().column_count();
            let order: Vec<String> = (1..=columns).map(|i| i.to_string()).collect();
            let mut stmt = conn
                .prepare(&format!("{select} ORDER BY {}", order.join(", ")))
                .unwrap();
            let rows = stmt
                .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
                .unwrap()
                .map(Result::unwrap)
                .collect();
            (table, rows)
        })
        .collect()
}

/// 011 이 databases 끝에 더하는 dialect 열: 옛 Database 는 모두 mysql 이다 (정렬은 앞 열에서 끝나 그대로다)
fn with_mysql_dialect(tables: Vec<(String, Vec<Vec<Value>>)>) -> Vec<(String, Vec<Vec<Value>>)> {
    tables
        .into_iter()
        .map(|(table, rows)| {
            if table != "databases" {
                return (table, rows);
            }
            let mysql = Value::Text("mysql".to_owned());
            let rows = rows
                .into_iter()
                .map(|row| [row, vec![mysql.clone()]].concat())
                .collect();
            (table, rows)
        })
        .collect()
}

/// 앱의 표·인덱스 정의 (sqlite_master)
fn schema(conn: &Connection) -> Vec<Vec<Value>> {
    let mut stmt = conn
        .prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap();
    stmt.query_map([], |row| (0..4).map(|i| row.get(i)).collect())
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn journal_mode(conn: &Connection) -> String {
    conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap()
}

/// open_db 가 G1 사본(v10)에 011 만 돌려 연다. 기동 시 재판정(backfill)도 할 일이 없어 표 내용은 databases 의 dialect 열(모두 mysql)이
/// 붙는 것 말고 그대로이고(브리프: G1 에서 아무것도 바꾸지 않는다) WAL 로 바뀐다
fn check_g1(path: &Path, journal_before: &str) {
    let before = Connection::open(path).unwrap();
    assert_eq!(journal_mode(&before), journal_before);
    assert_eq!(int(&before, "PRAGMA user_version"), 10);
    let rows = with_mysql_dialect(table_rows(&before));
    drop(before);

    let db = open_db(path).unwrap();
    {
        let conn = db.lock();
        assert_eq!(int(&conn, "PRAGMA user_version"), 11);
        assert_eq!(journal_mode(&conn), "wal");
        // 003~010 이 다시 돌았다면 003 이 업로드 데이터를 비우고 010 은 열을 다시 더하다 실패한다. 재판정이 돌았다면 judged_by 가 backfill 이 된다
        assert_eq!(table_rows(&conn), rows);
        assert_eq!(
            strings(&conn, "SELECT username FROM users ORDER BY id", []),
            ["admin", "dba", "viewer"]
        );
        // 같은 마이그레이션 SQL 을 Rust 가 돌린 새 DB 와 스키마가 같다
        assert_eq!(schema(&conn), schema(&open_db(MEMORY).unwrap().lock()));
    }
    close_db(db).unwrap();
}

/// 골든 G1 을 011 만 돌려 연다 (VACUUM INTO 결과라 delete 저널)
#[test]
fn opens_golden_g1_with_only_migration_011() {
    let dir = tempfile::tempdir().unwrap();
    check_g1(&g1_copy(dir.path()), "delete");
}

/// 운영 DB 처럼 WAL 로 바꾼 G1 사본도 똑같이 연다
#[test]
fn opens_golden_g1_converted_to_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = g1_copy(dir.path());
    let conn = Connection::open(&path).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    drop(conn);
    check_g1(&path, "wal");
}
