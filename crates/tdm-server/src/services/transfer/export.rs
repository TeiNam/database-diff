//! 고른 Database 들의 전체 이력을 .tdm 파일 하나로 내보낸다 (services/transfer/export.ts)
use std::fs;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;

use crate::app::ApiError;
use crate::cli::backup::backup_db;
use crate::db::connection::with_tx;
use crate::errors::AppError;
use crate::repos::catalog::{DatabaseRow, get_database};
use crate::time::iso_from_ms;

use super::format::{MappingRef, REF_TABLES, TRANSFER_APP_ID, TRANSFER_FORMAT};
use super::refs::collect_mapping_refs;

/// 임시 폴더 안 평문 파일 이름
const EXPORT_FILE: &str = "export.tdm";
pub(super) const FILE_TABLES: &str = "CREATE TABLE transfer_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
                 CREATE TABLE transfer_refs (id INTEGER PRIMARY KEY, payload TEXT NOT NULL) STRICT;";

/// 임시 폴더(`tdm-transfer-*`)에 만든 평문 .tdm. drop 하면 폴더째 지운다
pub struct ExportFile {
    pub filename: String,
    dir: TempDir,
}

impl ExportFile {
    /// 평문 파일 경로
    pub fn path(&self) -> PathBuf {
        self.dir.path().join(EXPORT_FILE)
    }

    /// 같은 임시 폴더 (암호문을 옆에 쓰면 함께 지워진다)
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }
}

/// `exportDatabases` 의 결과 `{filename, data}`
#[derive(Debug)]
pub struct Exported {
    pub filename: String,
    pub data: Vec<u8>,
}

fn unhandled(err: impl std::error::Error + Send + Sync + 'static) -> ApiError {
    ApiError::Unhandled(Box::new(err))
}

/// `exportDatabases`: 파일을 읽어 돌려준다 (임시 폴더는 지운다)
pub fn export_databases(
    conn: &Connection,
    database_ids: &[i64],
    now_ms: i64,
) -> Result<Exported, ApiError> {
    let file = export_file(conn, database_ids, now_ms)?;
    let data = fs::read(file.path()).map_err(unhandled)?;
    Ok(Exported {
        filename: file.filename,
        data,
    })
}

/// 평문 .tdm 을 임시 폴더에 만든다. 고른 것이 없으면 400, 없는 Database 는 404
pub fn export_file(
    conn: &Connection,
    database_ids: &[i64],
    now_ms: i64,
) -> Result<ExportFile, ApiError> {
    let mut ids: Vec<i64> = Vec::with_capacity(database_ids.len());
    for &id in database_ids {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        let message = "내보낼 Database 를 고르세요";
        return Err(AppError::new(StatusCode::BAD_REQUEST, message).into());
    }
    let databases = ids
        .iter()
        .map(|&id| get_database(conn, id))
        .collect::<Result<Vec<_>, _>>()?;
    let refs = collect_mapping_refs(conn, &ids)?;
    let dir = TempDir::with_prefix("tdm-transfer-").map_err(unhandled)?;
    let path = dir.path().join(EXPORT_FILE);
    let target = path
        .to_str()
        .ok_or_else(|| ApiError::Unhandled("임시 경로가 UTF-8 이 아닙니다".into()))?;
    backup_db(conn, target)?;
    prune_copy(&path, &ids, &refs, now_ms)?;
    Ok(ExportFile {
        filename: filename_of(conn, &databases, now_ms)?,
        dir,
    })
}

/// 사본에서 매핑 표(논리 키 ref 로 옮긴다)·고르지 않은 Database·세션·업로더가 아닌 계정을 지우고 파일 전용 표를 채운다
fn prune_copy(path: &Path, ids: &[i64], refs: &[MappingRef], now_ms: i64) -> rusqlite::Result<()> {
    let copy = Connection::open(path)?;
    copy.execute_batch("PRAGMA foreign_keys = ON")?;
    with_tx(&copy, || {
        for table in REF_TABLES {
            copy.execute_batch(&format!("DELETE FROM {table}"))?;
        }
        copy.execute(
            "DELETE FROM databases WHERE id NOT IN (SELECT value FROM json_each(?))",
            [Value::from(ids).to_string()],
        )?;
        copy.execute_batch(
            "DELETE FROM sessions;
             DELETE FROM users WHERE id NOT IN (SELECT uploaded_by FROM schema_versions);
             UPDATE users SET password_hash = '', role = 'viewer';",
        )?;
        copy.execute_batch(FILE_TABLES)?;
        copy.execute(
            "INSERT INTO transfer_meta (key, value) VALUES (?, ?), (?, ?)",
            (
                "format",
                TRANSFER_FORMAT.to_string(),
                "exportedAt",
                iso_from_ms(now_ms),
            ),
        )?;
        for r in refs {
            copy.execute(
                "INSERT INTO transfer_refs (payload) VALUES (?)",
                [r.to_json().to_string()],
            )?;
        }
        Ok::<_, rusqlite::Error>(())
    })?;
    copy.execute_batch(&format!("PRAGMA application_id = {TRANSFER_APP_ID}"))?;
    // 지운 행(비밀번호 해시·세션·다른 Database)이 빈 페이지에 남지 않게 파일을 다시 쓴다
    copy.execute_batch("VACUUM")
}

/// Database 하나면 그 이름, 여럿이면 `tdm-{n}db`. 뒤에 서버 로컬 시각 `-YYYYMMDD-HHmm.tdm`
fn filename_of(
    conn: &Connection,
    databases: &[DatabaseRow],
    now_ms: i64,
) -> rusqlite::Result<String> {
    let head = match databases {
        [only] => only.name.clone(),
        _ => format!("tdm-{}db", databases.len()),
    };
    // 표준 라이브러리에 시간대가 없어 SQLite 의 localtime(시스템 시간대)으로 적는다
    let stamp: String = conn.query_row(
        "SELECT strftime('%Y%m%d-%H%M', ?1 / 1000.0, 'unixepoch', 'localtime')",
        [now_ms],
        |row| row.get(0),
    )?;
    Ok(format!("{head}-{stamp}.tdm"))
}
