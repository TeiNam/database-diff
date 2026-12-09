//! SQLite 백업 (cli/backup.ts): `tdm-server backup <저장할 경로>`.
//! VACUUM INTO 로 한 시점의 일관된 스냅샷을 만든다. 서버가 실행 중이어도 안전하다
//! (운영 중에 .db 파일만 복사하면 -wal 에 있는 최근 커밋이 빠지거나 깨진 사본이 될 수 있다)
use std::fs::{self, OpenOptions};
use std::path::PathBuf;

use rusqlite::Connection;
use tdm_core::js::js_trim;

use crate::config::{Config, db_path, normalize_path};
use crate::db::connection::DbError;

/// Node 는 `npm run backup -w @tdm/server -- <저장할 경로>` 였다. 이 실행 파일의 명령으로 바꿔 적는다
const USAGE: &str = "사용법: tdm-server backup <저장할 경로>";

/// 백업 파일 권한(소유자만 읽고 쓴다). 비밀번호·세션 해시가 들어 있다
#[cfg(unix)]
const BACKUP_FILE_MODE: u32 = 0o600;

/// `backupDb`: target(현재 폴더 기준)에 db 의 스냅샷을 만들고, 접은 절대 경로를 돌려준다. 이미 있는 파일은 덮어쓰지 않는다
pub fn backup_db(db: &Connection, target: &str) -> Result<PathBuf, DbError> {
    if js_trim(target).is_empty() {
        return Err("백업 파일 경로가 비어 있습니다".into());
    }
    // path.resolve(target)
    let path = normalize_path(&std::env::current_dir()?.join(target));
    if path.exists() {
        return Err(format!("백업 파일이 이미 있습니다: {}", path.display()).into());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    create_private_file(&path)?;
    // 빈 파일이 있어도 VACUUM INTO 는 받는다. 실패하면 남은 빈 파일을 치운다
    if let Err(e) = db.execute("VACUUM INTO ?", [path.to_string_lossy()]) {
        let _ = fs::remove_file(&path);
        return Err(e.into());
    }
    Ok(path)
}

/// 데이터를 쓰기 전에 빈 파일을 먼저 만든다. unix 에서는 0600 으로 만들어 umask 의 영향을 받지 않는다
fn create_private_file(path: &std::path::Path) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, BACKUP_FILE_MODE);
    options.open(path).map(drop)
}

/// backup.ts `main`: 설정의 DB 를 target 에 백업하고 알릴 문구를 돌려준다. 실패하면 오류 문구다
pub fn run(target: Option<&str>) -> Result<String, String> {
    let target = target.filter(|target| !target.is_empty()).ok_or(USAGE)?;
    let source = db_path(&Config::from_env(std::env::vars_os())?);
    // 백업은 원본을 바꾸지 않는다: 없는 DB 를 새로 만들거나 마이그레이션하지 않는다
    if !source.exists() {
        return Err(format!("DB 파일이 없습니다: {}", source.display()));
    }
    let db = Connection::open(&source).map_err(|e| e.to_string())?;
    db.execute_batch("PRAGMA busy_timeout = 5000")
        .map_err(|e| e.to_string())?;
    let path = backup_db(&db, target).map_err(|e| e.to_string())?;
    Ok(format!(
        "백업했습니다: {} → {}",
        source.display(),
        path.display()
    ))
}
