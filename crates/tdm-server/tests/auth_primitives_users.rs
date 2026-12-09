//! auth-primitives.test.ts 의 `users`·`createAdmin` (repos/users.ts, cli/create-admin.ts).
//! 끝의 create-admin 명령 시험은 TS 대응이 없다(create-admin.ts main 의 문구·종료 코드, 정찰 §6)
mod common;

use std::process::{Command, Stdio};

use tdm_server::app::ApiError;
use tdm_server::auth::session::{create_session, resolve_session};
use tdm_server::cli::create_admin::create_admin;
use tdm_server::db::connection::open_db;
use tdm_server::repos::users::{UserPatch, create_user, update_user};
use tdm_server::time::now_ms;

/// 12시간 (ms)
const TTL: i64 = 12 * 60 * 60 * 1000;

/// AppError 의 (상태, 문구)
fn app_error(err: ApiError) -> (u16, String) {
    match err {
        ApiError::App(e) => (e.status.as_u16(), e.message),
        other => panic!("AppError 가 아닙니다: {other:?}"),
    }
}

// describe('users')

/// 중복 사용자명은 409
#[test]
fn duplicate_username_is_409() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    create_user(&conn, "kim", "h", "viewer").unwrap();
    for name in ["kim", "KIM"] {
        let err = create_user(&conn, name, "h", "admin").unwrap_err();
        assert_eq!(
            app_error(err),
            (409, "이미 존재하는 사용자명입니다".into()),
            "{name}"
        );
    }
}

/// 마지막 활성 관리자는 강등·비활성화할 수 없다
#[test]
fn last_active_admin_cannot_be_demoted_or_disabled() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let admin = create_user(&conn, "admin", "h", "admin").unwrap();
    let role = |role: &str| UserPatch {
        role: Some(role.into()),
        ..UserPatch::default()
    };
    let disable = UserPatch {
        disabled: Some(true),
        ..UserPatch::default()
    };
    for patch in [role("viewer"), role("dba"), disable.clone()] {
        let (status, message) = app_error(update_user(&conn, admin.id, &patch).unwrap_err());
        assert_eq!(status, 409);
        assert!(message.contains("마지막 관리자"), "{message}");
    }
    create_user(&conn, "admin2", "h", "admin").unwrap();
    assert!(update_user(&conn, admin.id, &disable).unwrap().disabled);
}

/// 사용자를 변경하면 그 사용자의 세션을 끊는다
#[test]
fn updating_a_user_ends_their_sessions() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let user = create_user(&conn, "lee", "h", "viewer").unwrap();
    let token = create_session(&conn, user.id, TTL, now_ms()).unwrap();
    let patch = UserPatch {
        password_hash: Some("h2".into()),
        ..UserPatch::default()
    };
    update_user(&conn, user.id, &patch).unwrap();
    assert_eq!(resolve_session(&conn, &token, TTL, now_ms()).unwrap(), None);
}

// describe('createAdmin')

/// 검증 후 관리자를 만든다
#[test]
fn validates_then_creates_an_admin() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let short_name = create_admin(&conn, "a", "long-enough-pw").unwrap_err();
    assert!(short_name.contains("사용자명"), "{short_name}");
    let short_password = create_admin(&conn, "admin", "short").unwrap_err();
    assert!(short_password.contains("10자 이상"), "{short_password}");
    let user = create_admin(&conn, "admin", "long-enough-pw").unwrap();
    assert_eq!(
        (user.username.as_str(), user.role.as_str(), user.disabled),
        ("admin", "admin", false)
    );
    // 첫 이슈 문구 그대로이고, 중복은 createUser 의 409 문구다 (TS 대응 없음)
    assert_eq!(short_name, "사용자명은 영문·숫자·_.- 3~32자여야 합니다");
    assert_eq!(short_password, "비밀번호는 10자 이상이어야 합니다");
    let dup = create_admin(&conn, "ADMIN", "long-enough-pw").unwrap_err();
    assert_eq!(dup, "이미 존재하는 사용자명입니다");
}

// create-admin 명령 (TS 대응 없음)

/// 사용법(인자 없음·빈 값)과, stdin 이 터미널이 아니면 묻지 않고 끝난다. 둘 다 DB 를 만들기 전이다
#[test]
fn create_admin_command_needs_a_username_and_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_tdm-server"))
            .arg("create-admin")
            .args(args)
            .env_clear()
            .env("DATA_DIR", dir.path())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        (out.status.code(), text(out.stdout), text(out.stderr))
    };
    let failed = |message: &str| (Some(1), String::new(), format!("{message}\n"));
    let usage = failed("사용법: tdm-server create-admin <username>");
    assert_eq!(run(&[]), usage);
    assert_eq!(run(&[""]), usage);
    assert_eq!(
        run(&["admin"]),
        failed("비밀번호는 터미널에서 직접 입력해야 합니다")
    );
    assert!(!dir.path().join("tdm.db").exists());
}
