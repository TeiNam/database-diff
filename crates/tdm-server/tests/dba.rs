//! dba.test.ts: dba 는 계정 관리를 뺀 모든 데이터 변경을 실제로 할 수 있다
mod common;

use common::{dms_fixture, logged_in_app};
use serde_json::json;
use tdm_server::repos::versions::get_version_meta;

// describe('dba 역할')

/// 업로드·Database 생성/수정/삭제·버전/Schema 삭제·rename 저장·전환 매핑 올리기/삭제
#[tokio::test]
async fn uploads_database_crud_version_and_schema_delete_renames_and_mappings() {
    let s = logged_in_app().await;
    let as_dba = |method: &str, url: &str| s.t.inject(method, url).logged_in(&s.dba);
    let file = "s.sql";
    let upload = |content: &'static str, schema_name: &str| {
        let meta = json!([{"filename": file, "databaseName": "db", "schemaName": schema_name}])
            .to_string();
        let request = as_dba("POST", "/api/uploads")
            .multipart(&[("meta", &meta)], &[(file, content.as_bytes())]);
        async move { request.send().await.json()["results"][0].clone() }
    };
    let v1 = upload("CREATE TABLE `members` (\n  `id` int NOT NULL\n);", "app").await;
    assert_eq!((&v1["status"], &v1["versionNo"]), (&json!("ok"), &json!(1)));
    let v2 = upload("CREATE TABLE `member` (\n  `id` int NOT NULL\n);", "app").await["versionId"]
        .clone();

    let renames = json!([{"kind": "table", "from": "members", "to": "member"}]);
    let saved = as_dba("PUT", "/api/diff/renames")
        .json(json!({"base": v1["versionId"], "target": v2, "renames": renames}))
        .send()
        .await;
    assert_eq!(saved.status, 200, "{}", saved.text());

    let as_is = s.t.put("legacy", "as-is.sql", &dms_fixture("as-is.sql"));
    let to_be = s.t.put("newapp", "to-be.sql", &dms_fixture("to-be.sql"));
    let pair = json!({
        "fromSchemaId": as_is.schema_id,
        "toSchemaId": to_be.schema_id,
        "filename": "mapping.json",
        "source": dms_fixture("mapping.json"),
    });
    let mapping = as_dba("POST", "/api/migrations").json(pair).send().await;
    assert_eq!(mapping.status, 201, "{}", mapping.text());
    let body = mapping.json();
    let migration = &body["migration"];
    assert_eq!(migration["uploadedBy"], "dba");
    let url = format!("/api/migrations/{}", migration["id"]);
    assert_eq!(as_dba("DELETE", &url).send().await.status, 200);

    let removed = as_dba("DELETE", &format!("/api/versions/{v2}"))
        .send()
        .await;
    assert_eq!(removed.status, 200);
    let v1_id = v1["versionId"].as_i64().unwrap();
    let schema_id = get_version_meta(&s.t.ctx.db.lock(), v1_id)
        .unwrap()
        .schema_id;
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

/// 같은 버전끼리는 rename 매핑을 저장할 수 없다 (400)
#[tokio::test]
async fn cannot_save_renames_between_the_same_version() {
    let s = logged_in_app().await;
    let v = s.t.put("app", "a.sql", "CREATE TABLE `t` (\n  `x` int\n);");
    let body = json!({"base": v.version_id, "target": v.version_id, "renames": [{"kind": "table", "from": "a", "to": "b"}]});
    let res =
        s.t.inject("PUT", "/api/diff/renames")
            .logged_in(&s.dba)
            .json(body)
            .send()
            .await;
    assert_eq!(res.status, 400);
}
