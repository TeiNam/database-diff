//! backup.test.ts. 끝의 `backup` 명령 경우는 TS 대응이 없다(backup.ts main 의 문구·종료 코드, 정찰 §6)
mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use tdm_server::cli::backup::backup_db;
use tdm_server::db::connection::open_db;

use common::{insert_user, int};

fn temp_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("tdm-backup-")
        .tempdir()
        .unwrap()
}

fn utf8(path: &Path) -> &str {
    path.to_str().unwrap()
}

// describe('backupDb')

/// VACUUM INTO 로 실행 중인 DB 의 일관된 스냅샷을 만든다
#[test]
fn vacuum_into_makes_consistent_snapshot_of_running_db() {
    let dir = temp_dir();
    let db = open_db(dir.path().join("tdm.db")).unwrap();
    insert_user(&db.lock(), "admin", "h", "admin");
    let target = dir.path().join("out").join("backup.db");
    backup_db(&db.lock(), utf8(&target)).unwrap();
    drop(db);
    let copy = open_db(&target).unwrap();
    let conn = copy.lock();
    assert_eq!(int(&conn, "SELECT COUNT(*) AS n FROM users"), 1);
    assert_eq!(int(&conn, "PRAGMA user_version"), 10);
}

/// 이미 있는 파일은 덮어쓰지 않는다
#[test]
fn does_not_overwrite_existing_file() {
    let dir = temp_dir();
    let db = open_db(":memory:").unwrap();
    let target = dir.path().join("exists.db");
    fs::write(&target, "x").unwrap();
    let err = backup_db(&db.lock(), utf8(&target)).unwrap_err();
    // TS 는 '이미 있습니다' 가 들어 있는지만 본다. 문구 전체가 계약이다
    assert!(err.to_string().contains("이미 있습니다"));
    assert_eq!(
        err.to_string(),
        format!("백업 파일이 이미 있습니다: {}", target.display())
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "x");
}

// backup 명령 (TS 대응 없음)

/// (종료 코드, stdout, stderr)
type Run = (Option<i32>, String, String);

fn failed(message: &str) -> Run {
    (Some(1), String::new(), format!("{message}\n"))
}

/// 사용법·DB 없음·빈 경로·성공·이미 있음. 경로는 Node path.join·resolve 처럼 글자로 접어 찍는다
#[test]
fn backup_command_messages_and_exit_codes() {
    let dir = temp_dir();
    // 자식 프로세스의 현재 폴더는 getcwd 가 주는 실제 경로다 (macOS 는 /var → /private/var)
    let cwd = fs::canonicalize(dir.path()).unwrap();
    let run = |args: &[&str]| -> Run {
        let out = Command::new(env!("CARGO_BIN_EXE_tdm-server"))
            .arg("backup")
            .args(args)
            .env_clear()
            .env("DATA_DIR", "./data/")
            .current_dir(&cwd)
            .output()
            .unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        (out.status.code(), text(out.stdout), text(out.stderr))
    };

    let usage = failed("사용법: tdm-server backup <저장할 경로>");
    assert_eq!(run(&[]), usage);
    assert_eq!(run(&[""]), usage);
    // 백업은 원본을 바꾸지 않는다: 없는 DB 를 새로 만들지 않는다
    assert_eq!(run(&["snap.db"]), failed("DB 파일이 없습니다: data/tdm.db"));
    assert!(!cwd.join("data").exists());

    drop(open_db(cwd.join("data").join("tdm.db")).unwrap());
    assert_eq!(run(&["  "]), failed("백업 파일 경로가 비어 있습니다"));
    let snap = cwd.join("snap.db");
    assert_eq!(
        run(&["out/../snap.db"]),
        (
            Some(0),
            format!("백업했습니다: data/tdm.db → {}\n", snap.display()),
            String::new()
        )
    );
    assert_eq!(
        int(&open_db(&snap).unwrap().lock(), "PRAGMA user_version"),
        10
    );
    assert_eq!(
        run(&["./snap.db"]),
        failed(&format!("백업 파일이 이미 있습니다: {}", snap.display()))
    );
}

/// 백업 파일에는 비밀번호·세션 해시가 있으므로 소유자만 읽고 쓴다(0600)
#[cfg(unix)]
#[test]
fn backup_file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir();
    let db = open_db(":memory:").unwrap();
    let target = dir.path().join("private.db");
    backup_db(&db.lock(), utf8(&target)).unwrap();
    let mode = fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}
