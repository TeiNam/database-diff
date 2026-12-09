//! databases.test.ts: Database 생성·수정·삭제와 `GET /api/tree` (정찰 §1.1 #7–12, §3.6).
//! 끝의 시험들은 TS 대응이 없다. `GET /api/objects/:id/history`(#23)는 TS 에 따로 된 파일이 없어 여기서 본다
mod common;

use common::{LoggedIn, logged_in_app};
use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_core::dialect::Dialect;
use tdm_server::repos::catalog::{ensure_database, ensure_schema};

const INVALID: &str = "입력값이 올바르지 않습니다";

impl LoggedIn {
    /// admin 이 JSON 본문으로 보낸 요청
    async fn admin_json(&self, method: &str, url: &str, body: Value) -> common::Res {
        let request = self.t.inject(method, url).logged_in(&self.admin);
        request.json(body).send().await
    }
}

// describe('/api/databases')

/// 생성·중복·수정·삭제 확인
#[tokio::test]
async fn create_duplicate_update_and_delete_confirmation() {
    let s = logged_in_app().await;
    let viewer = s.t.inject("POST", "/api/databases").logged_in(&s.viewer);
    let viewer = viewer.json(json!({"name": "prod"})).send().await;
    assert_eq!(viewer.status, 403);

    let body = json!({"name": "prod-db-01", "description": "운영"});
    let created = s.admin_json("POST", "/api/databases", body).await;
    assert_eq!(created.status, 201);
    let url = format!("/api/databases/{}", created.json()["id"]);
    let dup = s
        .admin_json("POST", "/api/databases", json!({"name": "prod-db-01"}))
        .await;
    assert_eq!(dup.status, 409);
    assert_eq!(
        dup.json(),
        json!({"error": "이미 존재하는 Database 이름입니다"})
    );

    let patched = s
        .admin_json("PATCH", &url, json!({"description": "운영 1호기"}))
        .await;
    let patched = patched.json();
    assert_eq!(
        (&patched["name"], &patched["description"]),
        (&json!("prod-db-01"), &json!("운영 1호기"))
    );

    let wrong = s
        .admin_json("DELETE", &url, json!({"confirmName": "prod"}))
        .await;
    assert_eq!(wrong.status, 400);
    assert_eq!(
        wrong.json(),
        json!({"error": "확인용 이름이 일치하지 않습니다"})
    );
    let deleted = s
        .admin_json("DELETE", &url, json!({"confirmName": "prod-db-01"}))
        .await;
    assert_eq!(deleted.status, 200);
    let gone = s.admin_json("PATCH", &url, json!({"name": "x"})).await;
    assert_eq!(gone.status, 404);
    assert_eq!(gone.json(), json!({"error": "Database를 찾을 수 없습니다"}));
}

// describe('GET /api/tree')

/// Database → Schema 목록, 버전이 없으면 latestVersion null
#[tokio::test]
async fn tree_lists_schemas_and_latest_version_is_null_without_versions() {
    let s = logged_in_app().await;
    let db_id = {
        let conn = s.t.ctx.db.lock();
        let db_id = ensure_database(&conn, "prod-db-01", Dialect::Mysql).unwrap();
        ensure_schema(&conn, db_id, "shop").unwrap();
        ensure_schema(&conn, db_id, "billing").unwrap();
        ensure_database(&conn, "stg-db-01", Dialect::Mysql).unwrap();
        assert_eq!(
            ensure_database(&conn, "prod-db-01", Dialect::Mysql).unwrap(),
            db_id
        );
        db_id
    };

    let tree =
        s.t.inject("GET", "/api/tree")
            .logged_in(&s.viewer)
            .send()
            .await
            .json();
    let names: Vec<&Value> = tree
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["name"])
        .collect();
    assert_eq!(names, ["prod-db-01", "stg-db-01"]);
    let schemas: Vec<(&Value, &Value)> = tree[0]["schemas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (&s["name"], &s["latestVersion"]))
        .collect();
    assert_eq!(
        schemas,
        [
            (&json!("billing"), &Value::Null),
            (&json!("shop"), &Value::Null)
        ]
    );
    assert_eq!(tree[1]["schemas"], json!([]));

    let schema_id = &tree[0]["schemas"][1]["id"];
    let url = format!("/api/schemas/{schema_id}");
    let schema = s.t.inject("GET", &url).logged_in(&s.viewer).send().await;
    assert_eq!(
        schema.json(),
        json!({"id": schema_id, "name": "shop", "databaseId": db_id, "databaseName": "prod-db-01"})
    );
}

// TS 대응 없음

/// 입력: 이름·설명은 trim 하고 빈 설명도 그대로 저장한다. 확인 이름은 trim 없이 정확히 같아야 하고, 본문이 없으면 zod 문구다
#[tokio::test]
async fn catalog_inputs_follow_node() {
    let s = logged_in_app().await;
    let created = s
        .admin_json(
            "POST",
            "/api/databases",
            json!({"name": "  a  ", "description": " d "}),
        )
        .await;
    let database = created.json();
    assert_eq!(
        (&database["name"], &database["description"]),
        (&json!("a"), &json!("d"))
    );
    let mut keys: Vec<&str> = database
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["createdAt", "description", "id", "name"]);
    let url = format!("/api/databases/{}", database["id"]);
    let plain = s
        .admin_json("POST", "/api/databases", json!({"name": "b"}))
        .await;
    assert_eq!(plain.json()["description"], Value::Null);

    let emptied = s
        .admin_json("PATCH", &url, json!({"description": ""}))
        .await;
    assert_eq!(
        (&emptied.json()["name"], &emptied.json()["description"]),
        (&json!("a"), &json!(""))
    );
    let renamed = s.admin_json("PATCH", &url, json!({"name": "c"})).await;
    assert_eq!(
        (&renamed.json()["name"], &renamed.json()["description"]),
        (&json!("c"), &json!(""))
    );
    let taken = s.admin_json("PATCH", &url, json!({"name": "b"})).await;
    assert_eq!(taken.status, 409);
    assert_eq!(
        taken.json(),
        json!({"error": "이미 존재하는 Database 이름입니다"})
    );

    let nothing = s.admin_json("PATCH", &url, json!({})).await;
    assert_eq!(
        nothing.json(),
        json!({"error": INVALID, "details": [{"path": "", "message": "변경할 항목이 없습니다"}]})
    );
    let blank = s
        .admin_json("POST", "/api/databases", json!({"name": " "}))
        .await;
    assert_eq!(
        blank.json()["details"],
        json!([{"path": "name", "message": "이름이 비어 있습니다"}])
    );
    let padded = s
        .admin_json("DELETE", &url, json!({"confirmName": " c"}))
        .await;
    assert_eq!(
        padded.json(),
        json!({"error": "확인용 이름이 일치하지 않습니다"})
    );
    let no_body = s.t.inject("DELETE", &url).logged_in(&s.admin).send().await;
    assert_eq!(
        no_body.json(),
        json!({"error": INVALID, "details": [{"path": "", "message": "Invalid input: expected object, received undefined"}]})
    );
    // 고정 경로가 없는 메서드는 같은 자리의 :id 라우트로 간다 (정찰 §2.9)
    let links = s
        .admin_json("PATCH", "/api/databases/links", json!({"name": "x"}))
        .await;
    assert_eq!(
        links.json()["details"],
        json!([{"path": "id", "message": "Invalid input: expected number, received NaN"}])
    );
    assert_eq!(s.t.count("SELECT COUNT(*) FROM databases"), 2);
}

/// Schema 삭제는 정확한 이름을 받고 없는 Schema 는 404 다
#[tokio::test]
async fn schema_delete_needs_its_exact_name() {
    let s = logged_in_app().await;
    let schema_id = {
        let conn = s.t.ctx.db.lock();
        let db_id = ensure_database(&conn, "db", Dialect::Mysql).unwrap();
        ensure_schema(&conn, db_id, "app").unwrap()
    };
    let url = format!("/api/schemas/{schema_id}");
    let wrong = s
        .admin_json("DELETE", &url, json!({"confirmName": "App"}))
        .await;
    assert_eq!(
        wrong.json(),
        json!({"error": "확인용 이름이 일치하지 않습니다"})
    );
    assert_eq!(
        s.admin_json("DELETE", &url, json!({"confirmName": "app"}))
            .await
            .status,
        200
    );
    let gone = s.t.inject("GET", &url).logged_in(&s.viewer).send().await;
    assert_eq!(gone.status, 404);
    assert_eq!(gone.json(), json!({"error": "Schema를 찾을 수 없습니다"}));
    let again = s
        .admin_json("DELETE", &url, json!({"confirmName": "app"}))
        .await;
    assert_eq!(again.status, 404);
    // Database 는 남는다
    assert_eq!(s.t.count("SELECT COUNT(*) FROM databases"), 1);
}

/// 버전이 있는 Schema 하나: 버전 번호 2·1·3 을 이 순서로 넣는다(id 와 번호의 순서가 다르다).
/// 객체 하나의 리비전 1 은 번호 1·2 버전에, 리비전 2 는 번호 3 버전에 든다. (schema id, object id) 를 준다
fn seed_versions(conn: &Connection) -> (i64, i64) {
    let db_id = ensure_database(conn, "db", Dialect::Mysql).unwrap();
    let schema_id = ensure_schema(conn, db_id, "app").unwrap();
    let mut versions = Vec::new();
    for (no, at) in [
        (2, "2026-01-02T00:00:00.000Z"),
        (1, "2026-01-01T00:00:00.000Z"),
        (3, "2026-01-03T00:00:00.000Z"),
    ] {
        conn.execute(
            "INSERT INTO schema_versions (schema_id, version_no, source_format, source_filename, source_sha256, model_hash, uploaded_by, uploaded_at)
             VALUES (?, ?, 'sql', 'a.sql', 'sha', 'mh', 1, ?)",
            (schema_id, no, at),
        )
        .unwrap();
        versions.push(conn.last_insert_rowid());
    }
    conn.execute(
        "INSERT INTO objects (schema_id, kind, name) VALUES (?, 'table', 't')",
        [schema_id],
    )
    .unwrap();
    let object_id = conn.last_insert_rowid();
    let revision = |no: i64, fidelity: &str, error: Option<&str>| {
        conn.execute(
            "INSERT INTO object_revisions (object_id, revision_no, content_hash, fidelity, parse_error, model_json) VALUES (?, ?, 'h', ?, ?, '{}')",
            (object_id, no, fidelity, error),
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let (first, second) = (
        revision(1, "full", None),
        revision(2, "partial", Some("깨짐")),
    );
    for (version, revision) in [
        (versions[0], first),
        (versions[1], first),
        (versions[2], second),
    ] {
        conn.execute(
            "INSERT INTO version_objects (version_id, schema_id, object_id, revision_id) VALUES (?, ?, ?, ?)",
            (version, schema_id, object_id, revision),
        )
        .unwrap();
    }
    (schema_id, object_id)
}

/// 트리의 latestVersion 은 번호가 가장 큰 버전이고, 객체 이력은 리비전마다 그 리비전이 처음 든 버전(번호가 가장 작은 것)을 준다
#[tokio::test]
async fn tree_latest_version_and_object_history() {
    let s = logged_in_app().await;
    let (schema_id, object_id) = seed_versions(&s.t.ctx.db.lock());
    let version_id = |no: i64| {
        s.t.count(&format!(
            "SELECT id FROM schema_versions WHERE version_no = {no}"
        ))
    };

    let tree =
        s.t.inject("GET", "/api/tree")
            .logged_in(&s.viewer)
            .send()
            .await
            .json();
    assert_eq!(
        tree[0]["schemas"],
        json!([{"id": schema_id, "name": "app", "latestVersion": {"id": version_id(3), "versionNo": 3, "uploadedAt": "2026-01-03T00:00:00.000Z"}}])
    );

    let url = format!("/api/objects/{object_id}/history");
    let history = s.t.inject("GET", &url).logged_in(&s.viewer).send().await;
    assert_eq!(history.status, 200);
    assert_eq!(
        history.json(),
        json!({
            "object": {"id": object_id, "kind": "table", "name": "t", "schemaId": schema_id},
            "revisions": [
                {"revisionNo": 1, "fidelity": "full", "parseError": null,
                 "firstVersion": {"id": version_id(1), "versionNo": 1, "uploadedAt": "2026-01-01T00:00:00.000Z"}},
                {"revisionNo": 2, "fidelity": "partial", "parseError": "깨짐",
                 "firstVersion": {"id": version_id(3), "versionNo": 3, "uploadedAt": "2026-01-03T00:00:00.000Z"}},
            ],
        })
    );
    let missing =
        s.t.inject("GET", "/api/objects/999/history")
            .logged_in(&s.viewer)
            .send()
            .await;
    assert_eq!(missing.status, 404);
    assert_eq!(missing.json(), json!({"error": "객체를 찾을 수 없습니다"}));

    // Schema 를 지우면 버전·객체가 함께 지워진다 (FK 연쇄)
    let deleted = s
        .admin_json(
            "DELETE",
            &format!("/api/schemas/{schema_id}"),
            json!({"confirmName": "app"}),
        )
        .await;
    assert_eq!(deleted.status, 200);
    for table in [
        "schema_versions",
        "objects",
        "object_revisions",
        "version_objects",
    ] {
        assert_eq!(
            s.t.count(&format!("SELECT COUNT(*) FROM {table}")),
            0,
            "{table}"
        );
    }
}
