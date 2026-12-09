//! 데스크톱의 계정 (3단계 계획 Task 2, 설계 §6.3·판정 D13): LAN 이 꺼져 있으면 /api/users 는 409, admin 은 만들거나 줄 수 없고
//! 로컬 사용자는 바꿀 수 없다. 로컬 사용자의 이름은 OS 사용자 이름 → desktop → desktop2 … 가운데 처음 비어 있는 것이다
mod common;

use common::desktop::{Desktop, desktop, free_port};
use common::{logged_in_app, test_app};
use serde_json::{Value, json};
use tdm_server::auth::session::delete_all_sessions;
use tdm_server::db::connection::open_db;
use tdm_server::desktop::local_user::ensure_local_user;
use tdm_server::repos::users::create_user;

const LAN_OFF: &str = "서버를 켜야 계정을 관리할 수 있습니다";
const NO_ADMIN: &str = "데스크톱에서는 admin 계정을 만들 수 없습니다";
const LOCAL_FIXED: &str = "로컬 사용자는 바꿀 수 없습니다";

fn error(message: &str) -> Value {
    json!({"error": message})
}

async fn lan_on(d: &Desktop) {
    let res = d.put_server(json!({"on": true, "port": free_port()})).await;
    assert_eq!(res.status, 200, "{}", res.text());
}

/// (username, role, disabled, password_hash)
fn row(d: &Desktop, id: i64) -> (String, String, i64, String) {
    d.lan
        .ctx
        .db
        .lock()
        .query_row(
            "SELECT username, role, disabled, password_hash FROM users WHERE id = ?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

/// LAN 이 꺼져 있으면 /api/users 는 목록·만들기·바꾸기 모두 409 다
#[tokio::test]
async fn users_api_is_409_while_lan_is_off() {
    let d = desktop();
    let kim = d.lan.seed_user("kim", "viewer");
    let create = json!({"username": "lee", "password": "password-1234", "role": "viewer"});
    for (method, uri, body) in [
        ("GET", "/api/users".to_owned(), None),
        ("POST", "/api/users".to_owned(), Some(create)),
        (
            "PATCH",
            format!("/api/users/{kim}"),
            Some(json!({"role": "dba"})),
        ),
        (
            "PATCH",
            format!("/api/users/{}", d.local_id),
            Some(json!({"disabled": true})),
        ),
    ] {
        let mut req = d.local(method, &uri);
        if let Some(body) = body {
            req = req.json(body);
        }
        let res = req.send().await;
        assert_eq!(
            (res.status, res.json()),
            (409, error(LAN_OFF)),
            "{method} {uri}"
        );
    }
    assert_eq!(d.lan.count("SELECT COUNT(*) FROM users"), 2);
    assert_eq!(row(&d, kim).1, "viewer");
}

/// 켜져 있으면 dba·viewer 만 만든다. admin 으로 만들거나 바꾸면 400 이고 아무것도 바뀌지 않는다
#[tokio::test]
async fn desktop_never_makes_admins() {
    let d = desktop();
    lan_on(&d).await;
    let res = d
        .local("POST", "/api/users")
        .json(json!({"username": "boss", "password": "password-1234", "role": "admin"}))
        .send()
        .await;
    assert_eq!((res.status, res.json()), (400, error(NO_ADMIN)));
    let res = d
        .local("POST", "/api/users")
        .json(json!({"username": "lee", "password": "password-1234", "role": "dba"}))
        .send()
        .await;
    assert_eq!(res.status, 201, "{}", res.text());
    let lee = res.json()["id"].as_i64().unwrap();
    for body in [
        json!({"role": "admin"}),
        json!({"role": "admin", "disabled": true}),
    ] {
        let res = d
            .local("PATCH", &format!("/api/users/{lee}"))
            .json(body.clone())
            .send()
            .await;
        assert_eq!((res.status, res.json()), (400, error(NO_ADMIN)), "{body}");
    }
    assert_eq!(row(&d, lee).1, "dba");
    assert_eq!(row(&d, lee).2, 0);
    let res = d
        .local("PATCH", &format!("/api/users/{lee}"))
        .json(json!({"role": "viewer", "disabled": true}))
        .send()
        .await;
    assert_eq!(res.status, 200, "{}", res.text());
    assert_eq!(
        (res.json()["role"].clone(), res.json()["disabled"].clone()),
        (json!("viewer"), json!(true))
    );
    assert_eq!(
        d.lan
            .count("SELECT COUNT(*) FROM users WHERE role = 'admin'"),
        1
    );
}

/// 로컬 사용자는 역할·비활성화·비밀번호 재설정 모두 403 이다. 목록에는 보인다
#[tokio::test]
async fn the_local_user_cannot_be_changed() {
    let d = desktop();
    lan_on(&d).await;
    let before = row(&d, d.local_id);
    for body in [
        json!({"role": "viewer"}),
        json!({"role": "admin"}),
        json!({"disabled": true}),
        json!({"password": "new-password-123"}),
        json!({}),
    ] {
        let res = d
            .local("PATCH", &format!("/api/users/{}", d.local_id))
            .json(body.clone())
            .send()
            .await;
        assert_eq!(
            (res.status, res.json()),
            (403, error(LOCAL_FIXED)),
            "{body}"
        );
    }
    assert_eq!(row(&d, d.local_id), before);
    assert_eq!(
        before,
        ("desktop".into(), "admin".into(), 0, "!local".into())
    );
    let list = d.local("GET", "/api/users").send().await;
    assert_eq!(list.status, 200);
    let local = list
        .json()
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["id"] == d.local_id)
        .cloned();
    assert_eq!(
        local.map(|u| (
            u["username"].clone(),
            u["role"].clone(),
            u["disabled"].clone()
        )),
        Some((json!("desktop"), json!("admin"), json!(false)))
    );
}

/// LAN 에서는 admin 이 로그인할 수 없으니 계정 관리 API 가 늘 닫혀 있다
#[tokio::test]
async fn lan_logins_cannot_manage_accounts() {
    let d = desktop();
    lan_on(&d).await;
    d.lan.seed_user("dba", "dba");
    let dba = d.lan.login("dba").await;
    let anonymous = d.lan.inject("GET", "/api/users").send().await;
    assert_eq!(anonymous.status, 401);
    let list = d.lan.inject("GET", "/api/users").cookie(&dba).send().await;
    let create = d
        .lan
        .inject("POST", "/api/users")
        .logged_in(&dba)
        .json(json!({"username": "lee", "password": "password-1234", "role": "viewer"}))
        .send()
        .await;
    for res in [list, create] {
        assert_eq!(
            (res.status, res.json()),
            (403, error("관리자 권한이 필요합니다"))
        );
    }
    d.state.stop_lan(&d.lan.ctx.db).unwrap();
}

/// 로컬 사용자 이름: OS 사용자 이름(형식이 맞을 때) → desktop → desktop2 → … 가운데 처음 비어 있는 것(대소문자 무시).
/// 역할은 admin, password_hash 는 `!local` 이다
#[test]
fn ensure_local_user_takes_the_first_free_name() {
    let name_of = |os: Option<&str>, taken: &[&str]| -> String {
        let db = open_db(":memory:").unwrap();
        let conn = db.lock();
        for name in taken {
            create_user(&conn, name, "h", "viewer").unwrap();
        }
        let id = ensure_local_user(&conn, os).unwrap();
        let (username, role, hash): (String, String, String) = conn
            .query_row(
                "SELECT username, role, password_hash FROM users WHERE id = ?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((role.as_str(), hash.as_str()), ("admin", "!local"));
        username
    };
    assert_eq!(name_of(Some("kim"), &[]), "kim");
    assert_eq!(name_of(Some("kim.lee-2_x"), &[]), "kim.lee-2_x");
    assert_eq!(name_of(None, &[]), "desktop");
    let long = "a".repeat(33);
    for bad in ["ab", "김철수", "kim lee", "kim@corp", long.as_str(), ""] {
        assert_eq!(name_of(Some(bad), &[]), "desktop", "{bad}");
    }
    assert_eq!(name_of(Some("kim"), &["KIM"]), "desktop");
    assert_eq!(name_of(Some("kim"), &["kim", "Desktop"]), "desktop2");
    assert_eq!(name_of(None, &["desktop", "desktop2"]), "desktop3");
}

/// 이미 있으면 그 사용자다. OS 사용자 이름이 바뀌어도 새로 만들지 않는다
#[test]
fn ensure_local_user_is_idempotent() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    let first = ensure_local_user(&conn, Some("kim")).unwrap();
    assert_eq!(ensure_local_user(&conn, Some("lee")).unwrap(), first);
    assert_eq!(ensure_local_user(&conn, None).unwrap(), first);
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

/// 로컬 사용자는 서버판 로그인으로도 들어갈 수 없다 (dummy 비밀번호로도)
#[tokio::test]
async fn the_local_user_cannot_log_in_on_the_server_edition() {
    let t = test_app();
    ensure_local_user(&t.ctx.db.lock(), Some("kim")).unwrap();
    for password in ["password-1234", "dummy-password-for-timing"] {
        let res = t
            .inject("POST", "/api/auth/login")
            .csrf()
            .json(json!({"username": "kim", "password": password}))
            .send()
            .await;
        assert_eq!(
            (res.status, res.json()),
            (401, error("사용자명 또는 비밀번호가 올바르지 않습니다")),
            "{password}"
        );
    }
}

/// 모든 사용자의 세션을 지운다 (셸은 앱 시작·종료 때 부른다)
#[tokio::test]
async fn delete_all_sessions_removes_every_session() {
    let s = logged_in_app().await;
    assert_eq!(s.t.count("SELECT COUNT(*) FROM sessions"), 3);
    delete_all_sessions(&s.t.ctx.db.lock()).unwrap();
    assert_eq!(s.t.count("SELECT COUNT(*) FROM sessions"), 0);
    let me =
        s.t.inject("GET", "/api/auth/me")
            .cookie(&s.admin)
            .send()
            .await;
    assert_eq!(me.status, 401);
}
