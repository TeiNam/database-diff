//! schema-v3.test.ts. 아직 Rust 에 없는 저장소 함수(ingest·versions·objects·catalog·migrations)가 필요한 경우는 그 함수를 옮기는 Task 가 이 파일에 더한다
//! - Task 9: '새 DB 에서도 001→최신(010) 이 적용되고 업로드가 동작한다', '번호 재사용 방지' 의 버전 두 경우,
//!   'DB 제약' 의 버전·객체·rename 세 경우, '쿼리 계획' 의 저장소 SQL 경우, '마이그레이션 005'
//! - Task 11: '번호 재사용 방지 › 최신 매핑 리비전을 지우고 다시 올려도 리비전 번호를 재사용하지 않는다'
mod common;

use std::collections::BTreeMap;

use rusqlite::Connection;
use rusqlite::types::Value;
use serde_json::json;
use tdm_core::js::js_trim_end;
use tdm_server::db::connection::{apply_migration, migrate, open_db};

use common::{all, insert_user, int, strings};

fn count(conn: &Connection, table: &str) -> i64 {
    int(conn, &format!("SELECT COUNT(*) AS n FROM {table}"))
}

fn user_version(conn: &Connection) -> i64 {
    int(conn, "PRAGMA user_version")
}

const DATA_TABLES: [&str; 11] = [
    "databases",
    "schemas",
    "schema_versions",
    "schema_version_sources",
    "objects",
    "object_revisions",
    "version_objects",
    "rename_mappings",
    "migration_mappings",
    "migration_mapping_sources",
    "migration_pairs",
];

/// 001+002 까지만 적용하고 운영 DB 처럼 사용자·세션·업로드 데이터를 채운 DB. KIM 은 kim 과 대소문자만 다르다
fn legacy_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    migrate(&conn, Some(2)).unwrap();
    conn.execute_batch(
        "
    INSERT INTO users VALUES (1, 'admin', 'hash-a', 'admin', 0, '2026-01-01'), (2, 'kim', 'hash-k', 'viewer', 1, '2026-01-02'),
                             (3, 'KIM', 'hash-K', 'admin', 0, '2026-01-03'), (4, 'lee', 'hash-l', 'viewer', 0, '2026-01-04');
    INSERT INTO sessions VALUES ('token', 1, '2099-01-01T00:00:00.000Z');
    INSERT INTO databases VALUES (1, 'db', NULL, '2026-01-01');
    INSERT INTO schemas VALUES (1, 1, 'app'), (2, 1, 'app2');
    INSERT INTO schema_versions VALUES (1, 1, 1, 'sql', 'a.sql', 'CREATE TABLE t (x int);', 'sha', 'mh', NULL, 1, '2026-01-01'),
                                       (2, 2, 1, 'sql', 'b.sql', 'CREATE TABLE t (x int);', 'sha', 'mh', NULL, 1, '2026-01-01');
    INSERT INTO objects VALUES (1, 1, 'table', 't');
    INSERT INTO object_revisions VALUES (1, 1, 1, 'ch', '{}', 'full', NULL);
    INSERT INTO version_objects VALUES (1, 1);
    INSERT INTO rename_mappings VALUES (1, 1, 2, 'table', NULL, 'a', 'b', 1);
    INSERT INTO migration_mappings VALUES (1, 1, 2, 1, 'm.json', '{}', 1, NULL, 1, '2026-01-01');
  ",
    )
    .unwrap();
    conn
}

// describe('마이그레이션 003 (001+002 상태에서 올리기)')

/// 사용자는 보존하고(대소문자 중복은 먼저 생긴 것만), 세션·업로드 데이터는 비운다
#[test]
fn keeps_users_first_of_case_duplicates_and_clears_sessions_and_uploads() {
    let conn = legacy_db();
    migrate(&conn, Some(3)).unwrap();
    assert_eq!(user_version(&conn), 3);
    assert_eq!(
        all(
            &conn,
            "SELECT id, username, password_hash, role, disabled, typeof(disabled) AS t, created_at FROM users ORDER BY id"
        ),
        json!([
            { "id": 1, "username": "admin", "password_hash": "hash-a", "role": "admin", "disabled": 0, "t": "integer", "created_at": "2026-01-01" },
            { "id": 2, "username": "kim", "password_hash": "hash-k", "role": "viewer", "disabled": 1, "t": "integer", "created_at": "2026-01-02" },
            { "id": 4, "username": "lee", "password_hash": "hash-l", "role": "viewer", "disabled": 0, "t": "integer", "created_at": "2026-01-04" },
        ])
    );
    assert_eq!(count(&conn, "sessions"), 0);
    for table in DATA_TABLES {
        assert_eq!(count(&conn, table), 0, "{table}");
    }
    assert_eq!(all(&conn, "PRAGMA foreign_key_check"), json!([]));
    assert_eq!(int(&conn, "PRAGMA foreign_keys"), 1);
    // findLoginCandidate(db, 'ADMIN')?.id 와 같은 조회 (repos/users.ts:57, Task 7). 사용자명은 대소문자를 가리지 않는다
    let id: i64 = conn
        .query_row(
            "SELECT id FROM users WHERE username = ?",
            ["ADMIN"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(id, 1);
}

/// 모든 테이블이 STRICT 이고, 불필요한 인덱스는 없고 필요한 인덱스는 있다
#[test]
fn all_tables_are_strict_and_only_needed_indexes_exist() {
    let conn = legacy_db();
    migrate(&conn, None).unwrap();
    let mut stmt = conn
        .prepare("SELECT name, sql FROM sqlite_master WHERE type = 'table'")
        .unwrap();
    let tables = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap();
    for table in tables {
        let (name, sql) = table.unwrap();
        // /\)\s*STRICT$/
        let strict = sql
            .strip_suffix("STRICT")
            .is_some_and(|head| js_trim_end(head).ends_with(')'));
        assert!(strict, "{name}: {sql}");
    }
    let indexes = strings(
        &conn,
        "SELECT name FROM sqlite_master WHERE type = 'index' AND name NOT LIKE 'sqlite_%'",
        [],
    );
    let has = |name: &str| indexes.iter().any(|index| index == name);
    assert!(!has("ix_versions_uploaded"));
    assert!(!has("ix_revisions_object"));
    for name in [
        "ix_sessions_expires",
        "ix_sessions_user",
        "ix_revisions_history",
        "ux_renames",
        "ix_renames_target",
        "ix_version_objects_revision",
    ] {
        assert!(has(name), "{name}: {indexes:?}");
    }
}

/// foreign_keys: off 마이그레이션이 FK 위반을 남기면 롤백하고 foreign_keys 를 되돌린다
#[test]
fn fk_off_migration_with_violation_rolls_back_and_restores_foreign_keys() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let err = apply_migration(
        &conn,
        99,
        "-- foreign_keys: off\nINSERT INTO sessions VALUES ('x', 12345, '2099');",
    )
    .unwrap_err();
    // TS 는 '외래 키' 가 들어 있는지만 본다. 문구 전체가 계약이다
    assert!(err.to_string().contains("외래 키"));
    assert_eq!(
        err.to_string(),
        "마이그레이션 99 이후 외래 키 위반 1건: sessions→users"
    );
    assert_eq!(count(&conn, "sessions"), 0);
    assert_eq!(user_version(&conn), 10);
    assert_eq!(int(&conn, "PRAGMA foreign_keys"), 1);
    // db.isTransaction 이 false
    assert!(conn.is_autocommit());
}

// describe('DB 제약')

/// users: 역할·disabled 값과 타입을 DB 가 검사한다
#[test]
fn users_role_and_disabled_are_checked_by_db() {
    // freshDb(): openDb + createUser(admin)
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    insert_user(&conn, "admin", "h", "admin");
    let insert = |role: &str, disabled: Value| {
        conn.execute(
            "INSERT INTO users (username, password_hash, role, disabled, created_at) VALUES ('u', 'h', ?, ?, 'now')",
            (role, disabled),
        )
    };
    let error = |role: &str, disabled: Value| insert(role, disabled).unwrap_err().to_string();
    assert!(error("root", Value::Integer(0)).contains("CHECK"));
    assert!(error("viewer", Value::Integer(2)).contains("CHECK"));
    assert!(
        error("viewer", Value::Text("yes".into()))
            .contains("cannot store TEXT value in INTEGER column")
    );
    insert("dba", Value::Integer(0)).unwrap();
}

// describe('쿼리 계획')

/// 모든 외래 키의 자식 컬럼에 인덱스가 있다 (삭제 연쇄가 자식 테이블을 훑지 않도록. users 는 삭제하지 않으므로 제외)
#[test]
fn every_foreign_key_child_column_has_an_index() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let tables = strings(
        &conn,
        "SELECT name FROM sqlite_master WHERE type = 'table'",
        [],
    );
    let mut missing: Vec<String> = Vec::new();
    for table in &tables {
        let mut groups: BTreeMap<i64, (String, Vec<String>)> = BTreeMap::new();
        let mut stmt = conn
            .prepare("SELECT id, \"table\", \"from\", seq FROM pragma_foreign_key_list(?) ORDER BY id, seq")
            .unwrap();
        let fks = stmt
            .query_map([table], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .unwrap();
        for fk in fks {
            let (id, parent, from) = fk.unwrap();
            groups
                .entry(id)
                .or_insert((parent, Vec::new()))
                .1
                .push(from);
        }
        // 식 열(ux_renames 의 coalesce(…))은 이름이 NULL 이다
        let index_columns = |index: &String| -> Vec<Option<String>> {
            let mut stmt = conn
                .prepare("SELECT name FROM pragma_index_info(?) ORDER BY seqno")
                .unwrap();
            let names = stmt.query_map([index], |row| row.get(0)).unwrap();
            names.map(Result::unwrap).collect()
        };
        let mut indexes: Vec<Vec<Option<String>>> =
            strings(&conn, "SELECT name FROM pragma_index_list(?)", [table])
                .iter()
                .map(index_columns)
                .collect();
        let pk = strings(
            &conn,
            "SELECT name FROM pragma_table_info(?) WHERE pk > 0 ORDER BY pk",
            [table],
        );
        indexes.push(pk.into_iter().map(Some).collect());
        for (parent, cols) in groups.values() {
            if parent == "users" && table != "sessions" {
                continue;
            }
            // 인덱스의 선두 컬럼이 FK 컬럼이면 자식 행을 인덱스로 찾는다 (복합 FK 는 나머지 컬럼을 그 범위 안에서 거른다)
            let covered = indexes.iter().any(|index| {
                index
                    .first()
                    .is_some_and(|first| first.as_ref().is_some_and(|name| cols.contains(name)))
            });
            if !covered {
                missing.push(format!("{table}({}) → {parent}", cols.join(", ")));
            }
        }
    }
    assert_eq!(missing, Vec::<String>::new());
}
