//! schema-v3.test.ts
mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rusqlite::trace::{TraceEvent, TraceEventCodes};
use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};
use serde_json::json;
use tdm_core::js::{js_trim_end, js_trim_start};
use tdm_server::db::connection::{Db, apply_migration, migrate, open_db};
use tdm_server::repos::catalog::get_tree;
use tdm_server::repos::migrations::{
    MigrationInput, MigrationSource, add_migration, delete_migration, get_migration_source,
    list_migrations,
};
use tdm_server::repos::objects::object_history;
use tdm_server::repos::users::find_login_candidate;
use tdm_server::repos::versions::{delete_version, get_source, list_versions, load_version};
use tdm_server::services::ingest::{IngestInput, IngestResult, IngestStatus, ingest};

use common::{all, ingest_legacy, insert_user, int, strings};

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
    // findLoginCandidate(db, 'ADMIN')?.id. 사용자명은 대소문자를 가리지 않는다
    let found = find_login_candidate(&conn, "ADMIN").unwrap();
    assert_eq!(found.map(|c| c.user.id), Some(1));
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

/// 새 DB 에서도 001→최신(011) 이 적용되고 업로드가 동작한다
#[test]
fn fresh_db_applies_001_to_latest_and_uploads_work() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    assert_eq!(user_version(&conn), 11);
    let user_id = insert_user(&conn, "admin", "h", "admin");
    let text = "CREATE TABLE `t` (\n  `x` int\n);";
    let input = IngestInput {
        database_name: "db",
        schema_name: "app",
        filename: "a.sql",
        text,
        user_id,
        ..IngestInput::default()
    };
    let r = ingest(&conn, &input).unwrap();
    assert_eq!((r.status, r.version_no), (IngestStatus::Ok, 1));
    assert_eq!(get_source(&conn, r.version_id).unwrap().text, text);
    assert_eq!(count(&conn, "schema_version_sources"), 1);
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
    assert_eq!(user_version(&conn), 11);
    assert_eq!(int(&conn, "PRAGMA foreign_keys"), 1);
    // db.isTransaction 이 false
    assert!(conn.is_autocommit());
}

/// `T(type)`
fn t(kind: &str) -> String {
    format!("CREATE TABLE `t` (\n  `x` {kind}\n);")
}

/// `freshDb()`: 메모리 DB 와 admin, Database 'db' 에 올리는 `up`
struct Fresh {
    db: Db,
    user_id: i64,
}

fn fresh_db() -> Fresh {
    let db = open_db(":memory:").unwrap();
    let user_id = insert_user(&db.lock(), "admin", "h", "admin");
    Fresh { db, user_id }
}

impl Fresh {
    /// `up(text, schemaName = 'app')`
    fn up(&self, text: &str, schema_name: &str) -> IngestResult {
        let input = IngestInput {
            database_name: "db",
            schema_name,
            filename: "a.sql",
            text,
            user_id: self.user_id,
            ..IngestInput::default()
        };
        ingest(&self.db.lock(), &input).unwrap()
    }
}

fn version_schema(conn: &Connection, version_id: i64) -> i64 {
    conn.query_row(
        "SELECT schema_id FROM schema_versions WHERE id = ?",
        [version_id],
        |row| row.get(0),
    )
    .unwrap()
}

// describe('번호 재사용 방지')

/// 최신 버전을 지우고 다시 올리면 version_no·revision_no 가 이어서 증가한다
#[test]
fn reuploading_after_deleting_latest_version_keeps_counting_numbers() {
    let f = fresh_db();
    assert_eq!(f.up(&t("int"), "app").version_no, 1);
    let v2 = f.up(&t("bigint"), "app");
    assert_eq!(v2.version_no, 2);
    delete_version(&f.db.lock(), v2.version_id).unwrap();
    let v3 = f.up(&t("varchar(10)"), "app");
    assert_eq!(v3.version_no, 3);
    let conn = f.db.lock();
    let object_id = load_version(&conn, v3.version_id).unwrap().objects[0].object_id;
    let history = object_history(&conn, object_id).unwrap();
    let numbers: Vec<i64> = history["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["revisionNo"].as_i64().unwrap())
        .collect();
    assert_eq!(numbers, [1, 3]);
}

/// 최신 매핑 리비전을 지우고 다시 올려도 리비전 번호를 재사용하지 않는다
#[test]
fn reuploading_after_deleting_latest_mapping_revision_keeps_counting_revisions() {
    let f = fresh_db();
    let (legacy, newapp) = (f.up(&t("int"), "legacy"), f.up(&t("int"), "newapp"));
    let conn = f.db.lock();
    let from = version_schema(&conn, legacy.version_id);
    let to = version_schema(&conn, newapp.version_id);
    let input = MigrationInput {
        from_schema_id: from,
        to_schema_id: to,
        filename: "m.json",
        source: r#"{"rules":[]}"#,
        rule_count: 1,
        note: None,
        user_id: f.user_id,
    };
    let add = || add_migration(&conn, &input).unwrap();
    assert_eq!(add().revision, 1);
    let r2 = add();
    assert_eq!(r2.revision, 2);
    delete_migration(&conn, r2.id).unwrap();
    let r3 = add();
    assert_eq!(r3.revision, 3);
    let revisions: Vec<i64> = list_migrations(&conn, from, to)
        .unwrap()
        .iter()
        .map(|m| m.revision)
        .collect();
    assert_eq!(revisions, [3, 1]);
    assert_eq!(
        get_migration_source(&conn, r3.id).unwrap(),
        MigrationSource {
            filename: "m.json".into(),
            text: r#"{"rules":[]}"#.into()
        }
    );
    assert_eq!(count(&conn, "migration_mapping_sources"), 2);
}

/// 버전 삭제는 그 버전의 고아 리비전·객체만 정리하고 다른 Schema 는 건드리지 않는다
#[test]
fn deleting_a_version_cleans_only_its_orphans_and_spares_other_schemas() {
    let f = fresh_db();
    let a = f.up(&t("int"), "a");
    f.up(&t("int"), "b");
    let conn = f.db.lock();
    delete_version(&conn, a.version_id).unwrap();
    assert_eq!(
        all(
            &conn,
            "SELECT s.name FROM objects o JOIN schemas s ON s.id = o.schema_id"
        ),
        json!([{"name": "b"}])
    );
    assert_eq!(count(&conn, "object_revisions"), 1);
    assert_eq!(count(&conn, "schema_version_sources"), 1);
}

/// `seeded()` 의 버전 하나와 그 버전이 연결한 객체
struct Linked {
    version_id: i64,
    object_id: i64,
    revision_id: i64,
    schema_id: i64,
}

/// 두 Schema 에 버전·객체를 하나씩 만든다
fn seeded() -> (Fresh, Linked, Linked) {
    let f = fresh_db();
    let a = f.up(&t("int"), "a").version_id;
    let b = f.up(&t("int"), "b").version_id;
    let object_of = |version_id: i64| {
        f.db.lock()
            .query_row(
                "SELECT object_id, revision_id, schema_id FROM version_objects WHERE version_id = ?",
                [version_id],
                |row| {
                    Ok(Linked {
                        version_id,
                        object_id: row.get(0)?,
                        revision_id: row.get(1)?,
                        schema_id: row.get(2)?,
                    })
                },
            )
            .unwrap()
    };
    let (a, b) = (object_of(a), object_of(b));
    (f, a, b)
}

/// 버전에 객체를 연결한다
fn link(
    conn: &Connection,
    version_id: i64,
    schema_id: i64,
    object_id: i64,
    revision_id: i64,
) -> String {
    conn.execute(
        "INSERT INTO version_objects (version_id, schema_id, object_id, revision_id) VALUES (?, ?, ?, ?)",
        (version_id, schema_id, object_id, revision_id),
    )
    .unwrap_err()
    .to_string()
}

// describe('DB 제약')

/// 같은 버전에 같은 객체를 두 번(다른 리비전으로) 연결할 수 없다
#[test]
fn same_object_cannot_be_linked_twice_to_one_version() {
    let (f, a, _) = seeded();
    let conn = f.db.lock();
    conn.execute(
        "INSERT INTO object_revisions (object_id, revision_no, content_hash, fidelity, model_json) VALUES (?, 2, 'h2', 'full', '{}')",
        [a.object_id],
    )
    .unwrap();
    let rev2 = conn.last_insert_rowid();
    let err = link(&conn, a.version_id, a.schema_id, a.object_id, rev2);
    assert!(
        err.contains("UNIQUE") || err.contains("PRIMARY KEY"),
        "{err}"
    );
}

/// 다른 Schema 의 객체·다른 객체의 리비전은 연결할 수 없다
#[test]
fn objects_of_other_schemas_and_revisions_of_other_objects_cannot_be_linked() {
    let (f, a, b) = seeded();
    let conn = f.db.lock();
    conn.execute(
        "DELETE FROM version_objects WHERE version_id = ?",
        [a.version_id],
    )
    .unwrap();
    let cases = [
        // 객체가 다른 Schema 소속
        (a.schema_id, b.object_id, b.revision_id),
        // 버전이 다른 Schema 소속
        (b.schema_id, b.object_id, b.revision_id),
        // 리비전이 다른 객체 소속
        (a.schema_id, a.object_id, b.revision_id),
    ];
    for (schema_id, object_id, revision_id) in cases {
        let err = link(&conn, a.version_id, schema_id, object_id, revision_id);
        assert!(err.contains("FOREIGN KEY"), "{err}");
    }
}

/// rename 매핑: table 중복·table_name 규칙·같은 버전 쌍을 거부한다
#[test]
fn rename_mappings_reject_duplicates_bad_table_name_and_same_version_pairs() {
    let (f, a, b) = seeded();
    let conn = f.db.lock();
    let add = |kind: &str, table: Option<&str>, base: i64, target: i64| {
        conn.execute(
            "INSERT INTO rename_mappings (base_version_id, target_version_id, kind, table_name, old_name, new_name, created_by)
               VALUES (?, ?, ?, ?, 'old', 'new', ?)",
            (base, target, kind, table, f.user_id),
        )
    };
    let error = |kind: &str, table: Option<&str>, base: i64, target: i64| {
        add(kind, table, base, target).unwrap_err().to_string()
    };
    let (av, bv) = (a.version_id, b.version_id);
    add("table", None, av, bv).unwrap();
    assert!(error("table", None, av, bv).contains("UNIQUE"));
    assert!(error("table", Some("t"), av, bv).contains("CHECK"));
    assert!(error("column", None, av, bv).contains("CHECK"));
    assert!(error("table", None, av, av).contains("CHECK"));
}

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

/// 실제 저장소 함수가 실행하는 SQL 을 모은다. TS 는 `db.prepare` 를 가로채고, 여기서는 sqlite3_trace_v2 의 문장 시작 이벤트를 받는다
fn capture(conn: &mut Connection, run: impl FnOnce(&Connection)) -> Vec<String> {
    let sqls = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&sqls);
    let on_event = move |event: TraceEvent<'_>| {
        if let TraceEvent::Stmt(_, sql) = event {
            sink.lock().unwrap().push(sql.to_owned());
        }
    };
    conn.trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(on_event))
        .unwrap();
    run(conn);
    conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT,
        None::<fn(TraceEvent<'_>)>,
    )
    .unwrap();
    sqls.lock().unwrap().clone()
}

/// `EXPLAIN QUERY PLAN` 의 SCAN 줄 (가상 테이블 제외). 매개변수는 모두 1 이다
fn scans(conn: &Connection, sql: &str) -> Vec<String> {
    let params = vec![1; sql.matches('?').count()];
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    let details = stmt
        .query_map(params_from_iter(params), |row| {
            row.get::<_, String>("detail")
        })
        .unwrap();
    details
        .map(Result::unwrap)
        .filter(|d| d.starts_with("SCAN") && !d.contains("VIRTUAL TABLE"))
        .collect()
}

/// `/^\s*(SELECT|DELETE|WITH)/i`
fn is_read(sql: &str) -> bool {
    let head = js_trim_start(sql).as_bytes();
    ["SELECT", "DELETE", "WITH"].iter().any(|k| {
        head.get(..k.len())
            .is_some_and(|h| h.eq_ignore_ascii_case(k.as_bytes()))
    })
}

/// `/^SCAN d\b/`
fn is_scan_d(detail: &str) -> bool {
    detail.strip_prefix("SCAN d").is_some_and(|rest| {
        rest.bytes()
            .next()
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
    })
}

/// 버전 목록·트리·버전 로드·객체 이력·버전 삭제가 테이블 전체를 훑지 않는다 (트리의 databases 목록 제외)
#[test]
fn version_list_tree_load_history_and_delete_do_not_scan_tables() {
    let f = fresh_db();
    let v1 = f.up(&t("int"), "app");
    f.up(&t("bigint"), "app");
    let mut conn = f.db.lock();
    let schema_id = version_schema(&conn, v1.version_id);
    let object_id = load_version(&conn, v1.version_id).unwrap().objects[0].object_id;
    let sqls = capture(&mut conn, |conn| {
        list_versions(conn, schema_id).unwrap();
        load_version(conn, v1.version_id).unwrap();
        object_history(conn, object_id).unwrap();
        get_tree(conn).unwrap();
        delete_version(conn, v1.version_id).unwrap();
    });
    let read: Vec<&String> = sqls.iter().filter(|sql| is_read(sql)).collect();
    assert!(read.len() > 5, "{read:?}");
    for sql in read {
        // 트리는 Database 전체 목록이라 databases 만 훑는다 (이름 순서 인덱스를 쓸 수 있다)
        let found: Vec<String> = scans(&conn, sql)
            .into_iter()
            .filter(|d| !(sql.contains("FROM databases d") && is_scan_d(d)))
            .collect();
        assert_eq!(found, Vec::<String>::new(), "{sql}");
    }
}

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

// describe('마이그레이션 005 (rename_mapping_sets)')

/// 매핑이 있는 쌍을 저장한 쌍으로 채우고, 버전을 지우면 함께 지운다
#[test]
fn migration_005_fills_pairs_with_mappings_and_deletes_them_with_versions() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    migrate(&conn, Some(4)).unwrap();
    let user_id = insert_user(&conn, "admin", "h", "admin");
    let up = |text: &str| {
        let input = IngestInput {
            database_name: "db",
            schema_name: "app",
            filename: "a.sql",
            text,
            user_id,
            ..IngestInput::default()
        };
        ingest_legacy(&conn, &input).version_id
    };
    let a = up(&t("int"));
    let b = up(&t("bigint"));
    conn.execute(
        "INSERT INTO rename_mappings (base_version_id, target_version_id, kind, table_name, old_name, new_name, created_by)
           VALUES (?, ?, 'table', NULL, 'x', 'y', ?)",
        (a, b, user_id),
    )
    .unwrap();
    migrate(&conn, None).unwrap();
    assert_eq!(user_version(&conn), 11);
    assert_eq!(
        all(
            &conn,
            "SELECT base_version_id AS base, target_version_id AS target FROM rename_mapping_sets"
        ),
        json!([{"base": a, "target": b}])
    );
    delete_version(&conn, b).unwrap();
    assert_eq!(count(&conn, "rename_mapping_sets"), 0);
}
