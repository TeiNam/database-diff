//! dba.test.ts: dba 는 계정 관리를 뺀 모든 데이터 변경을 실제로 할 수 있다.
//! 아직 없는 라우트의 단계는 그 라우트를 옮기는 Task 가 이 파일에 더한다:
//! - 첫 시험의 업로드 v1·v2 와 버전 삭제(Task 9), rename 저장(Task 10), 전환 매핑 올리기·삭제(Task 11)
//! - '같은 버전끼리는 rename 매핑을 저장할 수 없다 (400)' 는 ingest·PUT /api/diff/renames 를 쓴다(Task 10)
mod common;

use common::logged_in_app;
use serde_json::json;
use tdm_server::repos::catalog::{ensure_database, ensure_schema};

// describe('dba 역할')

/// 업로드·Database 생성/수정/삭제·버전/Schema 삭제·rename 저장·전환 매핑 올리기/삭제
#[tokio::test]
async fn uploads_database_crud_version_and_schema_delete_renames_and_mappings() {
    let s = logged_in_app().await;
    let as_dba = |method: &str, url: &str| s.t.inject(method, url).logged_in(&s.dba);
    // shortcut: 업로드가 만들 Schema 'app' 을 같은 catalog 함수로 만든다, Task 9 가 업로드 v1·v2 와 버전 삭제로 바꾼다
    let schema_id = {
        let conn = s.t.ctx.db.lock();
        let database_id = ensure_database(&conn, "db").unwrap();
        ensure_schema(&conn, database_id, "app").unwrap()
    };
    let url = format!("/api/schemas/{schema_id}");
    let deleted = as_dba("DELETE", &url)
        .json(json!({"confirmName": "app"}))
        .send()
        .await;
    assert_eq!(deleted.status, 200);
    assert_eq!(deleted.json(), json!({"ok": true}));

    let created = as_dba("POST", "/api/databases")
        .json(json!({"name": "stg"}))
        .send()
        .await;
    assert_eq!(created.status, 201);
    let url = format!("/api/databases/{}", created.json()["id"]);
    let patched = as_dba("PATCH", &url)
        .json(json!({"description": "스테이징"}))
        .send()
        .await;
    assert_eq!(patched.json()["description"], "스테이징");
    let removed = as_dba("DELETE", &url)
        .json(json!({"confirmName": "stg"}))
        .send()
        .await;
    assert_eq!(removed.status, 200);
}

/// 계정 관리는 할 수 없다 (403)
#[tokio::test]
async fn cannot_manage_accounts() {
    let s = logged_in_app().await;
    let body = json!({"username": "x.user", "password": "long-password-1", "role": "admin"});
    let res =
        s.t.inject("POST", "/api/users")
            .logged_in(&s.dba)
            .json(body)
            .send()
            .await;
    assert_eq!(res.status, 403);
    // 거부한 요청은 사용자를 만들지 않았다 (TS 대응 없음)
    assert_eq!(
        s.t.count("SELECT COUNT(*) FROM users WHERE username = 'x.user'"),
        0
    );
}
