//! users.test.ts: `/api/users` 는 admin 만 쓴다 (정찰 §1.1 #4–6). 끝의 두 시험은 TS 대응이 없다
mod common;

use common::{LoggedIn, logged_in_app};
use serde_json::{Value, json};

const LAST_ADMIN: &str = "마지막 관리자는 강등하거나 비활성화할 수 없습니다";

impl LoggedIn {
    /// `GET /api/users` (admin)
    async fn users(&self) -> Value {
        let res = self
            .t
            .inject("GET", "/api/users")
            .logged_in(&self.admin)
            .send()
            .await;
        assert_eq!(res.status, 200, "{}", res.text());
        res.json()
    }

    /// 목록에서 그 이름의 id
    async fn user_id(&self, username: &str) -> i64 {
        let users = self.users().await;
        let found = users
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["username"] == username);
        found.unwrap()["id"].as_i64().unwrap()
    }

    /// `GET /api/auth/me` 의 상태
    async fn me_status(&self, cookie: &str) -> u16 {
        let res = self.t.inject("GET", "/api/auth/me").logged_in(cookie);
        res.send().await.status
    }
}

// describe('/api/users')

/// viewer·dba는 403
#[tokio::test]
async fn viewer_and_dba_are_403() {
    let s = logged_in_app().await;
    for cookie in [&s.viewer, &s.dba] {
        let res =
            s.t.inject("GET", "/api/users")
                .logged_in(cookie)
                .send()
                .await;
        assert_eq!(res.status, 403);
        assert_eq!(res.json(), json!({"error": "관리자 권한이 필요합니다"}));
    }
}

/// 목록·생성·중복·약한 비밀번호
#[tokio::test]
async fn list_create_duplicate_and_weak_password() {
    let s = logged_in_app().await;
    let list =
        s.t.inject("GET", "/api/users")
            .logged_in(&s.admin)
            .send()
            .await;
    let users = list.json();
    let names: Vec<&Value> = users
        .as_array()
        .unwrap()
        .iter()
        .map(|u| &u["username"])
        .collect();
    assert_eq!(names, ["admin", "dba", "viewer"]);
    assert!(!list.text().contains("password"));
    // 사용자 객체는 {id, username, role, disabled, createdAt} 다 (TS 대응 없음)
    let first = users[0].as_object().unwrap();
    let mut keys: Vec<&str> = first.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["createdAt", "disabled", "id", "role", "username"]);
    assert!(tdm_server::time::ms_from_iso(first["createdAt"].as_str().unwrap()).is_some());

    let create = |username: &str, role: &str| {
        let body = json!({"username": username, "password": "long-password-1", "role": role});
        s.t.inject("POST", "/api/users")
            .logged_in(&s.admin)
            .json(body)
            .send()
    };
    let created = create("new.user", "viewer").await;
    assert_eq!(created.status, 201);
    let user = created.json();
    assert_eq!(
        (&user["username"], &user["role"], &user["disabled"]),
        (&json!("new.user"), &json!("viewer"), &json!(false))
    );
    // 만든 비밀번호로 로그인된다 (TS 대응 없음)
    s.t.login_with("new.user", "long-password-1").await;

    let dba_user = create("new.dba", "dba").await;
    assert_eq!(dba_user.status, 201);
    let dba_user = dba_user.json();
    assert_eq!(
        (&dba_user["username"], &dba_user["role"]),
        (&json!("new.dba"), &json!("dba"))
    );
    // 대소문자만 다른 이름도 중복이다
    let case_dup = create("NEW.USER", "viewer").await;
    assert_eq!(case_dup.status, 409);

    let dup = create("new.user", "viewer").await;
    assert_eq!(dup.status, 409);
    assert_eq!(dup.json(), json!({"error": "이미 존재하는 사용자명입니다"}));

    let weak = s.t.inject("POST", "/api/users").logged_in(&s.admin);
    let weak = weak.json(json!({"username": "weak", "password": "short", "role": "viewer"}));
    let weak = weak.send().await;
    assert_eq!(weak.status, 400);
    let message = weak.json()["details"][0]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(message.contains("10자 이상"), "{message}");
    assert_eq!(
        weak.json(),
        json!({"error": "입력값이 올바르지 않습니다", "details": [{"path": "password", "message": "비밀번호는 10자 이상이어야 합니다"}]})
    );
}

/// 역할 변경·비활성화·비밀번호 재설정
#[tokio::test]
async fn change_role_disable_and_reset_password() {
    let s = logged_in_app().await;
    let viewer_id = s.user_id("viewer").await;
    let url = format!("/api/users/{viewer_id}");
    let patch = |body: Value| {
        s.t.inject("PATCH", &url)
            .logged_in(&s.admin)
            .json(body)
            .send()
    };

    let disabled = patch(json!({"disabled": true})).await;
    assert_eq!(disabled.json()["disabled"], true);
    assert_eq!(s.me_status(&s.viewer).await, 401);

    let body = json!({"disabled": false, "password": "brand-new-pass", "role": "admin"});
    assert_eq!(patch(body).await.status, 200);
    let relogin = s.t.login_with("viewer", "brand-new-pass").await;
    let me =
        s.t.inject("GET", "/api/auth/me")
            .logged_in(&relogin)
            .send()
            .await;
    assert_eq!(me.json()["role"], "admin");
}

/// 빈 PATCH는 400, 없는 사용자는 404, 마지막 관리자 강등은 409
#[tokio::test]
async fn empty_patch_400_missing_user_404_and_demoting_last_admin_409() {
    let s = logged_in_app().await;
    let me =
        s.t.inject("GET", "/api/auth/me")
            .logged_in(&s.admin)
            .send()
            .await;
    let admin_url = format!("/api/users/{}", me.json()["id"]);
    let patch = |url: &str, body: Value| {
        s.t.inject("PATCH", url)
            .logged_in(&s.admin)
            .json(body)
            .send()
    };

    let empty = patch(&admin_url, json!({})).await;
    assert_eq!(empty.status, 400);
    assert_eq!(
        empty.json()["details"],
        json!([{"path": "", "message": "변경할 항목이 없습니다"}])
    );
    let missing = patch("/api/users/999", json!({"disabled": true})).await;
    assert_eq!(missing.status, 404);
    assert_eq!(
        missing.json(),
        json!({"error": "사용자를 찾을 수 없습니다"})
    );
    for role in ["viewer", "dba"] {
        let demoted = patch(&admin_url, json!({"role": role})).await;
        assert_eq!(demoted.status, 409, "{role}");
        assert_eq!(demoted.json(), json!({"error": LAST_ADMIN}));
    }
    // 409 는 트랜잭션을 되돌리므로 admin 의 세션이 남는다
    assert_eq!(s.me_status(&s.admin).await, 200);
}

// TS 대응 없음

/// PATCH 는 바뀐 것이 없어도 그 사용자의 세션만 모두 끊는다 (repos/users.ts updateUser, 정찰 §2.4)
#[tokio::test]
async fn patch_ends_only_that_users_sessions_even_without_change() {
    let s = logged_in_app().await;
    let viewer_id = s.user_id("viewer").await;
    let second = s.t.login("viewer").await;
    let url = format!("/api/users/{viewer_id}");
    let res =
        s.t.inject("PATCH", &url)
            .logged_in(&s.admin)
            .json(json!({"role": "viewer"}));
    let res = res.send().await;
    assert_eq!(res.status, 200);
    assert_eq!(res.json()["role"], "viewer");
    assert_eq!(s.me_status(&s.viewer).await, 401);
    assert_eq!(s.me_status(&second).await, 401);
    assert_eq!(s.me_status(&s.dba).await, 200);
    assert_eq!(s.me_status(&s.admin).await, 200);
}

/// scope 가드는 라우트에만 걸린다: 범위 안의 없는 경로는 익명도 404 이고, 루트 라우트는 끝 슬래시가 있어도 같다 (정찰 §1.1·§2.1)
#[tokio::test]
async fn admin_scope_guards_routes_only_and_root_takes_trailing_slash() {
    let s = logged_in_app().await;
    let anonymous = |url: &'static str| s.t.inject("GET", url).send();
    let missing = anonymous("/api/users/abc/def").await;
    assert_eq!(missing.status, 404);
    assert_eq!(
        missing.json(),
        json!({"error": "요청한 경로를 찾을 수 없습니다"})
    );
    assert_eq!(anonymous("/api/users/").await.status, 401);
    let slash =
        s.t.inject("GET", "/api/users/")
            .logged_in(&s.admin)
            .send()
            .await;
    assert_eq!(slash.status, 200);
    assert_eq!(slash.json(), s.users().await);
}
