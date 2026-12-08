//! SQLite 연결·마이그레이션·트랜잭션 (db/connection.ts, 정찰 §3.1–3.4).
//! connection.ts 의 `one`·`all`·`run` 은 옮기지 않는다. rusqlite 의 `query_row`·`prepare`·`execute` 가 그 자리다
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::config::DbConfig;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use tdm_core::js::js_trim_end;

use crate::services::evidence_backfill::backfill_evidence;

/// DB 계층의 오류. 문구(`Display`)가 Node 의 `e.message` 자리다. SQLite 엔진 문구는 계약이 아니다 (판정 S2)
pub type DbError = Box<dyn Error + Send + Sync>;

/// `migrations/NNN_*.sql` 의 파일 바이트 그대로 (Task 14 에서 crates/tdm-server/migrations/ 로 옮긴다)
macro_rules! migration {
    ($version:literal, $file:literal) => {
        (
            $version,
            include_str!(concat!("../../../../apps/server/src/db/migrations/", $file)),
        )
    };
}

/// 파일 이름 순서. 번호는 파일 이름 앞 세 자리다
const MIGRATIONS: [(u32, &str); 10] = [
    migration!(1, "001_init.sql"),
    migration!(2, "002_migration_mappings.sql"),
    migration!(3, "003_schema_v3.sql"),
    migration!(4, "004_routines.sql"),
    migration!(5, "005_rename_sets.sql"),
    migration!(6, "006_version_incomplete.sql"),
    migration!(7, "007_version_evidence.sql"),
    migration!(8, "008_version_model_check.sql"),
    migration!(9, "009_version_derivations.sql"),
    migration!(10, "010_database_uid.sql"),
];

const PRAGMAS: &str = concat!(
    "PRAGMA journal_mode = WAL;",
    "PRAGMA foreign_keys = ON;",
    "PRAGMA busy_timeout = 5000;",
    // WAL 에서는 NORMAL 로도 커밋된 트랜잭션이 손상되지 않는다 (전원 장애 시 마지막 커밋만 잃을 수 있음)
    "PRAGMA synchronous = NORMAL;",
    // 체크포인트 뒤 -wal 파일을 64MB 로 줄인다
    "PRAGMA journal_size_limit = 67108864;",
);

/// 첫 줄이 이 표시인 마이그레이션은 foreign_keys 를 끄고 실행한다 (테이블 재생성용)
const FK_OFF_MARKER: &str = "-- foreign_keys: off";

/// 서버 전체가 함께 쓰는 SQLite 연결 하나 (판정 S9). 읽기→판단→쓰기 동안 `lock()` 을 놓지 않는다 (정찰 §3.4)
#[derive(Debug)]
pub struct Db(Mutex<Connection>);

impl Db {
    /// 연결을 잡는다. 앞서 잡은 쪽이 panic 했어도 쓴다 (그때 열려 있던 트랜잭션은 `with_tx` 가 되돌렸다)
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `openDb`: 폴더가 없으면 만들고 연 뒤 PRAGMA 를 걸고 마이그레이션하고 근거를 다시 판정한다. `:memory:` 는 메모리 DB 다
pub fn open_db(path: impl AsRef<Path>) -> Result<Db, DbError> {
    let path = path.as_ref();
    if path != Path::new(":memory:")
        && let Some(dir) = path.parent()
    {
        fs::create_dir_all(dir)?;
    }
    let conn = Connection::open(path)?;
    // node:sqlite DatabaseSync 의 기본값과 같게: 큰따옴표 문자열 금지, defensive 켬 (외래 키는 bundled 기본값이 켠다)
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.execute_batch(PRAGMAS)?;
    migrate(&conn, None)?;
    // 마이그레이션 직후 단계: 판정 전에 올린 버전의 완전성 증거를 원문으로 채운다 (15회차 1, 멱등). 경고는 Node 의 console.warn 처럼 stderr 로
    backfill_evidence(&conn, &mut |line| {
        let _ = writeln!(std::io::stderr(), "{line}");
    })?;
    // 오래 떠 있는 서버도 쿼리 통계를 갖도록 기동 시 한 번 (종료 시에도 실행)
    conn.execute_batch("PRAGMA optimize=0x10002")?;
    Ok(Db(Mutex::new(conn)))
}

/// `closeDb`: 종료 전에 통계를 갱신하고 닫는다. 갱신이 실패해도 닫는다
pub fn close_db(db: Db) -> Result<(), DbError> {
    let conn = db.0.into_inner().unwrap_or_else(PoisonError::into_inner);
    let optimized = conn.execute_batch("PRAGMA optimize");
    conn.close().map_err(|(_, e)| e)?;
    Ok(optimized?)
}

/// 이 앱이 아는 가장 높은 마이그레이션 번호
pub fn latest_migration_version() -> u32 {
    MIGRATIONS.last().map_or(0, |&(version, _)| version)
}

/// `PRAGMA user_version` 보다 번호가 크고 target 이하(None 이면 끝까지)인 마이그레이션을 차례로 적용한다
pub fn migrate(conn: &Connection, target: Option<u32>) -> Result<(), DbError> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let latest = latest_migration_version();
    if current > i64::from(latest) {
        return Err(format!("DB 스키마 버전({current})이 이 앱이 아는 최신 버전({latest})보다 높습니다. 구 버전 이미지로 내려간 것 같습니다 — 새 버전으로 실행하거나 백업에서 복원하세요").into());
    }
    let mut rebuilt = false;
    for (version, sql) in MIGRATIONS {
        if i64::from(version) <= current || target.is_some_and(|target| version > target) {
            continue;
        }
        rebuilt = apply_migration(conn, version, sql)? || rebuilt;
    }
    // 테이블을 다시 만들면 빈 페이지가 남으므로 트랜잭션 밖에서 한 번 정리한다.
    // 디스크 부족 등으로 실패해도 데이터는 이미 커밋됐으므로 기동은 계속한다
    if rebuilt && let Err(e) = conn.execute_batch("VACUUM") {
        let _ = writeln!(
            std::io::stderr(),
            "마이그레이션 후 VACUUM 실패 (데이터는 정상): {e}"
        );
    }
    Ok(())
}

/// 마이그레이션 하나를 한 트랜잭션으로 적용한다. foreign_keys 를 끄고 실행했으면 true.
/// `PRAGMA foreign_keys` 는 트랜잭션 안에서 바뀌지 않으므로 BEGIN 전에 끄고, 끝나면 원래 값으로 되돌린다
pub fn apply_migration(conn: &Connection, version: u32, sql: &str) -> Result<bool, DbError> {
    let fk_off = is_fk_off(sql);
    let fk_before: i64 = conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
    if fk_off {
        conn.execute_batch("PRAGMA foreign_keys = OFF")?;
    }
    let applied = with_tx(conn, || -> Result<(), DbError> {
        conn.execute_batch(sql)?;
        if fk_off {
            let violations = foreign_key_violations(conn)?;
            if !violations.is_empty() {
                let sample: Vec<String> = violations
                    .iter()
                    .take(5)
                    .map(|(table, parent)| format!("{table}→{parent}"))
                    .collect();
                return Err(format!(
                    "마이그레이션 {version} 이후 외래 키 위반 {}건: {}",
                    violations.len(),
                    sample.join(", ")
                )
                .into());
            }
        }
        conn.execute_batch(&format!("PRAGMA user_version = {version}"))?;
        Ok(())
    });
    // finally 처럼: 되돌리기가 실패하면 그 오류가 앞선다
    if fk_off {
        conn.execute_batch(if fk_before != 0 {
            "PRAGMA foreign_keys = ON"
        } else {
            "PRAGMA foreign_keys = OFF"
        })?;
    }
    applied.map(|()| fk_off)
}

/// `tx`: `BEGIN IMMEDIATE … COMMIT`. f 나 COMMIT 이 실패하면 ROLLBACK 하고 원래 오류를 돌려준다. 중첩하지 않는다.
/// rusqlite `Transaction` 은 commit 하지 못하고 drop 되면(panic 포함) ROLLBACK 한다.
/// 트랜잭션이 이미 끝났으면(오류로 자동 롤백 등) ROLLBACK 을 건너뛰고, ROLLBACK 오류는 버린다
pub fn with_tx<T, E: From<rusqlite::Error>>(
    conn: &Connection,
    f: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let value = f()?;
    tx.commit()?;
    Ok(value)
}

/// `/^-- foreign_keys: off\s*$/m` 을 첫 줄(`\n` 앞)에 적용한다. m 플래그라 `\r`·U+2028·U+2029 도 줄 경계다
fn is_fk_off(sql: &str) -> bool {
    let first = sql.split('\n').next().unwrap_or_default();
    first
        .split(['\r', '\u{2028}', '\u{2029}'])
        .any(|line| js_trim_end(line) == FK_OFF_MARKER)
}

/// `PRAGMA foreign_key_check` 의 (자식 표, 부모 표)
fn foreign_key_violations(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let rows = stmt.query_map([], |row| Ok((row.get("table")?, row.get("parent")?)))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fk_off_marker_matches_js_regex_on_first_line() {
        // Node 26 에서 `/^-- foreign_keys: off\s*$/m.test(sql.split('\n', 1)[0])` 로 확인한 값
        for (sql, expected) in [
            ("-- foreign_keys: off\nX", true),
            ("-- foreign_keys: off  \r\nX", true),
            ("-- foreign_keys: off \u{FEFF}", true),
            ("-- foreign_keys: off\u{A0}", true),
            ("-- foreign_keys: off\r junk", true),
            ("-- foreign_keys: off\u{2029}x", true),
            ("a\r-- foreign_keys: off", true),
            ("a\u{2028}-- foreign_keys: off", true),
            ("-- foreign_keys: off\tjunk", false),
            ("-- foreign_keys: off x", false),
            ("-- foreign_keys: off\u{85}", false),
            ("-- foreign_keys: offX", false),
            ("-- foreign_keys: OFF", false),
            (" -- foreign_keys: off", false),
            ("a -- foreign_keys: off", false),
            ("x\n-- foreign_keys: off", false),
            ("", false),
        ] {
            assert_eq!(is_fk_off(sql), expected, "{sql:?}");
        }
        let fk_off: Vec<u32> = MIGRATIONS
            .iter()
            .filter(|(_, sql)| is_fk_off(sql))
            .map(|&(version, _)| version)
            .collect();
        assert_eq!(fk_off, [3, 4]);
    }

    /// 파일 이름에서 읽던 번호를 손으로 옮겼으므로, 폴더의 `NNN_*.sql` 과 번호·내용이 같은지 본다
    #[test]
    fn migrations_match_directory() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/server/src/db/migrations");
        let mut files: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| {
                // /^(\d{3})_.+\.sql$/
                let bytes = name.as_bytes();
                bytes.len() > 8
                    && bytes[..3].iter().all(u8::is_ascii_digit)
                    && bytes[3] == b'_'
                    && name.ends_with(".sql")
            })
            .collect();
        files.sort();
        assert_eq!(files.len(), MIGRATIONS.len(), "{files:?}");
        for (file, (version, sql)) in files.iter().zip(MIGRATIONS) {
            assert_eq!(file[..3].parse::<u32>().unwrap(), version, "{file}");
            assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), sql, "{file}");
        }
        assert_eq!(latest_migration_version(), 10);
    }

    #[test]
    fn connection_rejects_double_quoted_strings_like_node_sqlite() {
        let db = open_db(":memory:").unwrap();
        let conn = db.lock();
        assert!(conn.query_row("SELECT \"nope\"", [], |_| Ok(())).is_err());
        assert!(conn.db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE).unwrap());
    }
}
