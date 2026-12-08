//! uploads.test.ts. 끝의 세 경우는 TS 대응이 없다: 동시 업로드의 중복 판정(Review Focus 5), 거부되는 세션의 업로드·버전 삭제(ARCC·판정 S11),
//! 원문 앞 BOM(H8)
mod common;

use std::sync::Arc;

use serde_json::{Value, json};
use tdm_server::app::{AppContext, RouteModule, build_app_with};
use tdm_server::auth::session::create_session;
use tdm_server::db::connection::open_db;
use tdm_server::repos::users::{UserPatch, create_user, update_user};
use tdm_server::server::Logger;
use tdm_server::services::ingest::sha256;
use tdm_server::time::now_ms;

use common::{
    Buf, LoggedIn, Res, SAMPLE_MD, SAMPLE_SQL, TestApp, logged_in_app, sample_text, test_config,
};

/// `META(filenames)`: 모두 10.0.0.15 / sample-app
fn meta(filenames: &[&str]) -> String {
    let entries: Vec<Value> = filenames
        .iter()
        .map(|filename| json!({"filename": filename, "databaseName": "10.0.0.15", "schemaName": "sample-app"}))
        .collect();
    Value::Array(entries).to_string()
}

/// `uploadFiles(app, headers, files, meta = META(파일명들))`
async fn upload_files(
    t: &TestApp,
    cookie: &str,
    files: &[(&str, &[u8])],
    meta_json: Option<&str>,
) -> Res {
    let names: Vec<&str> = files.iter().map(|(name, _)| *name).collect();
    let meta_json = meta_json.map_or_else(|| meta(&names), str::to_owned);
    t.inject("POST", "/api/uploads")
        .logged_in(cookie)
        .multipart(&[("meta", &meta_json)], files)
        .send()
        .await
}

fn results(res: &Res) -> Vec<Value> {
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()["results"].as_array().unwrap().clone()
}

async fn get(s: &LoggedIn, url: &str) -> Res {
    s.t.inject("GET", url).logged_in(&s.viewer).send().await
}

// describe('POST /api/uploads')

/// 여러 파일을 파일별 결과로 처리한다 (SQL v1, MD v2, 같은 SQL 재업로드 duplicate)
#[tokio::test]
async fn processes_each_file_separately() {
    let s = logged_in_app().await;
    let (sql, md) = (sample_text(SAMPLE_SQL), sample_text(SAMPLE_MD));
    let first = upload_files(
        &s.t,
        &s.admin,
        &[(SAMPLE_SQL, sql.as_bytes()), (SAMPLE_MD, md.as_bytes())],
        None,
    )
    .await;
    let first = results(&first);
    let pairs: Vec<(Value, Value)> = first
        .iter()
        .map(|r| (r["status"].clone(), r["versionNo"].clone()))
        .collect();
    assert_eq!(pairs, [(json!("ok"), json!(1)), (json!("ok"), json!(2))]);

    let again = upload_files(&s.t, &s.admin, &[(SAMPLE_MD, md.as_bytes())], None).await;
    let again = &results(&again)[0];
    assert_eq!(
        (&again["status"], &again["versionNo"], &again["versionId"]),
        (&json!("duplicate"), &json!(2), &first[1]["versionId"])
    );
    // uploads.ts: duplicate 에는 문구가 붙는다 (TS 는 보지 않는다)
    assert_eq!(again["message"], "v2와 내용이 같습니다");
}

/// UTF-8이 아니거나 메타가 없거나 형식이 틀린 파일은 그 파일만 error
#[tokio::test]
async fn bad_files_fail_alone() {
    let s = logged_in_app().await;
    let res = upload_files(
        &s.t,
        &s.admin,
        &[
            ("bad.sql", &[0xff, 0xfe, 0x00]),
            ("ok.sql", b"CREATE TABLE `a` (\n  `x` int\n);"),
            ("orphan.sql", b"x"),
            ("sheet.xlsx", b"x"),
        ],
        Some(&meta(&["bad.sql", "ok.sql", "sheet.xlsx"])),
    )
    .await;
    let results = results(&res);
    let pairs: Vec<(&str, &str)> = results
        .iter()
        .map(|r| {
            (
                r["filename"].as_str().unwrap(),
                r["status"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        [
            ("bad.sql", "error"),
            ("ok.sql", "ok"),
            ("sheet.xlsx", "error"),
            ("orphan.sql", "error")
        ]
    );
    assert!(results[0]["message"].as_str().unwrap().contains("UTF-8"));
    assert!(
        results[3]["message"]
            .as_str()
            .unwrap()
            .contains("메타 정보")
    );
}

/// viewer는 403, multipart가 아니거나 meta가 깨지면 400, 20MB 초과는 413
#[tokio::test]
async fn viewer_403_not_multipart_or_broken_meta_400_over_20mb_413() {
    let s = logged_in_app().await;
    let a = [("a.sql", b"x".as_slice())];
    assert_eq!(upload_files(&s.t, &s.viewer, &a, None).await.status, 403);
    let not_multipart =
        s.t.inject("POST", "/api/uploads")
            .logged_in(&s.admin)
            .json(json!({"a": 1}))
            .send()
            .await;
    assert_eq!(not_multipart.status, 400);
    assert_eq!(
        not_multipart.json(),
        json!({"error": "multipart/form-data 요청이어야 합니다"})
    );
    let broken = upload_files(&s.t, &s.admin, &a, Some("{not json")).await;
    assert_eq!(broken.status, 400);
    assert_eq!(
        broken.json(),
        json!({"error": "meta 필드가 올바른 JSON이 아닙니다"})
    );
    let big = vec![0x20; 20 * 1024 * 1024 + 1];
    let huge = upload_files(&s.t, &s.admin, &[("big.sql", &big)], None).await;
    assert_eq!(huge.status, 413);
    assert_eq!(
        huge.json(),
        json!({"error": "파일이 너무 큽니다 (최대 20MB)"})
    );
}

// describe('업로드 견고성')

/// uploads 모듈을 app보다 먼저 직접 import해도 로드된다 (순환 import 없음). Rust 에서는 라우트 모듈을 바로 집을 수 있는지다
#[test]
fn uploads_module_can_be_used_directly() {
    let module: RouteModule = tdm_server::routes::uploads::routes;
    let _ = module;
}

/// 한 파일에서 예기치 않은 오류가 나도 다른 파일은 처리되고 200을 돌려준다
#[tokio::test]
async fn unexpected_error_in_one_file_does_not_stop_others() {
    // 로그(level 50)를 보기 위해 helpers.ts loggedInApp 을 Buf 로그로 만든다
    let log = Buf::default();
    let ctx = Arc::new(AppContext::new(
        open_db(":memory:").unwrap(),
        test_config(),
        Logger::new(log.clone()),
    ));
    let t = TestApp {
        app: build_app_with(Arc::clone(&ctx), &[]).unwrap(),
        ctx,
    };
    t.seed_user("admin", "admin");
    let admin = t.login("admin").await;
    t.ctx
        .db
        .lock()
        .execute_batch(
            "CREATE TRIGGER boom BEFORE INSERT ON databases WHEN NEW.name = 'boom' BEGIN SELECT RAISE(ABORT, 'boom'); END",
        )
        .unwrap();
    let meta = json!([
        {"filename": "a.sql", "databaseName": "boom", "schemaName": "s"},
        {"filename": "b.sql", "databaseName": "fine", "schemaName": "s"},
    ])
    .to_string();
    let table = b"CREATE TABLE `a` (\n  `x` int\n);".as_slice();
    let res = upload_files(
        &t,
        &admin,
        &[("a.sql", table), ("b.sql", table)],
        Some(&meta),
    )
    .await;
    let results = results(&res);
    assert_eq!(
        (&results[0]["status"], &results[0]["message"]),
        (&json!("error"), &json!("파일을 처리하지 못했습니다"))
    );
    assert_eq!(results[1]["status"], "ok");
    // routes/uploads.ts: log.error({ err, filename }, '업로드 파일 처리 중 오류') (TS 는 보지 않는다)
    let line = log
        .text()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|line| line["msg"] == "업로드 파일 처리 중 오류")
        .expect("오류 로그");
    assert_eq!(
        (&line["level"], &line["filename"]),
        (&json!(50), &json!("a.sql"))
    );
    assert!(line["reqId"].as_str().unwrap().starts_with("req-"));
    assert!(line["err"]["message"].as_str().unwrap().contains("boom"));
}

/// meta 파일명 검증: 경로 구분자·255자 초과·중복은 400
#[tokio::test]
async fn meta_filenames_are_validated() {
    let s = logged_in_app().await;
    let (t, admin) = (&s.t, s.admin.as_str());
    let send = |filenames: &[&str]| {
        let meta = meta(filenames);
        async move { upload_files(t, admin, &[("a.sql", b"x")], Some(&meta)).await }
    };
    assert_eq!(send(&["../a.sql"]).await.status, 400);
    assert_eq!(send(&["a\\b.sql"]).await.status, 400);
    let long = format!("{}.sql", "a".repeat(256));
    assert_eq!(send(&[&long]).await.status, 400);
    let dup = send(&["a.sql", "a.sql"]).await;
    assert_eq!(dup.status, 400);
    assert_eq!(
        dup.json()["error"],
        "같은 파일명이 meta에 두 번 들어 있습니다"
    );
}

// describe('버전 API')

/// 목록·상세·원문·삭제
#[tokio::test]
async fn list_detail_source_and_delete() {
    let s = logged_in_app().await;
    let sql = sample_text(SAMPLE_SQL);
    upload_files(&s.t, &s.admin, &[(SAMPLE_SQL, sql.as_bytes())], None).await;
    let tree = get(&s, "/api/tree").await.json();
    let schema = &tree[0]["schemas"][0];
    assert_eq!(schema["latestVersion"]["versionNo"], 1);

    let versions = get(&s, &format!("/api/schemas/{}/versions", schema["id"]))
        .await
        .json();
    let v = &versions[0];
    assert_eq!(
        (
            &v["versionNo"],
            &v["sourceFormat"],
            &v["uploadedBy"],
            &v["changedObjects"]
        ),
        (&json!(1), &json!("sql"), &json!("admin"), &json!(33))
    );

    let url = format!("/api/versions/{}", v["id"]);
    let detail = get(&s, &url).await.json();
    assert_eq!(detail["model"]["tables"].as_array().unwrap().len(), 33);
    assert_eq!(detail["objects"].as_array().unwrap().len(), 33);

    let source = get(&s, &format!("{url}/source")).await;
    assert_eq!(
        source.header("content-disposition").as_deref(),
        Some(
            "attachment; filename=\"sample-app(10.0.0.15).sql\"; filename*=UTF-8''sample-app%2810.0.0.15%29.sql"
        )
    );
    // versions.ts 의 content-type (TS 는 보지 않는다)
    assert_eq!(
        source.header("content-type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(source.text(), sql);

    let delete = |cookie: &str| s.t.inject("DELETE", &url).logged_in(cookie).send();
    assert_eq!(delete(&s.viewer).await.status, 403);
    let deleted = delete(&s.admin).await;
    assert_eq!((deleted.status, deleted.json()), (200, json!({"ok": true})));
    assert_eq!(get(&s, &url).await.status, 404);
}

/// 중간 버전을 지워도 changedObjects는 내용(content_hash) 기준이라 과대 계산되지 않는다
#[tokio::test]
async fn changed_objects_after_deleting_a_middle_version() {
    let s = logged_in_app().await;
    for kind in ["int", "bigint", "int"] {
        let sql = format!("CREATE TABLE `a` (\n  `x` {kind}\n);");
        let filename = format!("{kind}.sql");
        let res = upload_files(&s.t, &s.admin, &[(&filename, sql.as_bytes())], None).await;
        assert_eq!(results(&res)[0]["status"], "ok");
    }
    let schema_id = get(&s, "/api/tree").await.json()[0]["schemas"][0]["id"].clone();
    let url = format!("/api/schemas/{schema_id}/versions");
    let before = get(&s, &url).await.json();
    let changed: Vec<&Value> = before
        .as_array()
        .unwrap()
        .iter()
        .map(|v| &v["changedObjects"])
        .collect();
    assert_eq!(changed, [&json!(1), &json!(1), &json!(1)]);

    let v2 = before
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["versionNo"] == 2)
        .unwrap();
    let res =
        s.t.inject("DELETE", &format!("/api/versions/{}", v2["id"]))
            .logged_in(&s.admin)
            .send()
            .await;
    assert_eq!(res.status, 200);
    let after = get(&s, &url).await.json();
    let pairs: Vec<(i64, i64)> = after
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["versionNo"].as_i64().unwrap(),
                v["changedObjects"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(pairs, [(3, 0), (1, 1)]);
}

/// 업로드된 Database를 확인명과 함께 삭제하면 트리에서 사라진다 (FK 연쇄 삭제)
#[tokio::test]
async fn deleting_uploaded_database_removes_it_from_tree() {
    let s = logged_in_app().await;
    let sql = sample_text(SAMPLE_SQL);
    upload_files(&s.t, &s.admin, &[(SAMPLE_SQL, sql.as_bytes())], None).await;
    let tree = get(&s, "/api/tree").await.json();
    let del =
        s.t.inject("DELETE", &format!("/api/databases/{}", tree[0]["id"]))
            .logged_in(&s.admin)
            .json(json!({"confirmName": tree[0]["name"]}))
            .send()
            .await;
    assert_eq!(del.status, 200);
    assert_eq!(get(&s, "/api/tree").await.json(), json!([]));
}

/// Schema를 확인명과 함께 삭제하면 버전까지 사라지고 Database는 남는다
#[tokio::test]
async fn deleting_schema_removes_versions_and_keeps_database() {
    let s = logged_in_app().await;
    let sql = sample_text(SAMPLE_SQL);
    upload_files(&s.t, &s.admin, &[(SAMPLE_SQL, sql.as_bytes())], None).await;
    let tree = get(&s, "/api/tree").await.json();
    let (db, schema) = (&tree[0], &tree[0]["schemas"][0]);
    let url = format!("/api/schemas/{}", schema["id"]);
    let delete = |confirm: &Value| {
        s.t.inject("DELETE", &url)
            .logged_in(&s.admin)
            .json(json!({"confirmName": confirm}))
            .send()
    };
    assert_eq!(delete(&json!("nope")).await.status, 400);
    assert_eq!(delete(&schema["name"]).await.status, 200);
    let tree = get(&s, "/api/tree").await.json();
    let rows: Vec<(Value, usize)> = tree
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["name"].clone(), d["schemas"].as_array().unwrap().len()))
        .collect();
    assert_eq!(rows, [(db["name"].clone(), 0)]);
    assert_eq!(get(&s, &format!("{url}/versions")).await.status, 404);
}

// TS 대응 없음

/// 같은 원문 업로드 두 개를 동시에 보내도 새 버전은 하나이고 다른 하나는 duplicate 다 (판정 S9: 읽기→판단→쓰기 동안 연결을 놓지 않는다).
/// 두 요청은 따로 spawn 해 다른 작업 스레드에서 함께 돈다 (join! 은 한 작업 안에서 번갈아 돌 뿐이다)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_identical_uploads_make_one_version() {
    let s = logged_in_app().await;
    let sql = sample_text(SAMPLE_SQL);
    let spawn_upload = |cookie: &str| {
        let request = s.t.inject("POST", "/api/uploads").logged_in(cookie);
        let request = request.multipart(
            &[("meta", &meta(&[SAMPLE_SQL]))],
            &[(SAMPLE_SQL, sql.as_bytes())],
        );
        tokio::spawn(request.send())
    };
    let (a, b) = (spawn_upload(&s.admin), spawn_upload(&s.dba));
    let (a, b) = (a.await.unwrap(), b.await.unwrap());
    let mut statuses = [
        results(&a)[0]["status"].clone(),
        results(&b)[0]["status"].clone(),
    ];
    statuses.sort_by_key(|status| status.to_string());
    assert_eq!(statuses, [json!("duplicate"), json!("ok")]);
    assert_eq!(results(&a)[0]["versionId"], results(&b)[0]["versionId"]);
    assert_eq!(s.t.count("SELECT COUNT(*) FROM schema_versions"), 1);
    assert_eq!(s.t.count("SELECT COUNT(*) FROM version_objects"), 33);
}

/// 세션 없음·viewer·만료된 세션·비활성 사용자는 올바른 본문이어도 업로드·버전 삭제를 할 수 없고(아무것도 바뀌지 않는다), dba 는 할 수 있다.
/// 버전 읽기는 viewer 가 할 수 있고 세션 없음·만료·비활성은 401 이다 (ARCC 음성 시험, 판정 S11)
#[tokio::test]
async fn denied_sessions_cannot_upload_or_delete_versions() {
    let s = logged_in_app().await;
    let ttl = s.t.ctx.session_ttl_ms();
    let (expired, disabled) = {
        let conn = s.t.ctx.db.lock();
        let off = create_user(&conn, "off", "h", "admin").unwrap();
        let patch = UserPatch {
            disabled: Some(true),
            ..UserPatch::default()
        };
        update_user(&conn, off.id, &patch).unwrap();
        // admin(id 1) 의 만료된 세션, 비활성 admin 의 아직 유효한 세션
        let expired = create_session(&conn, 1, ttl, now_ms() - 2 * ttl).unwrap();
        let disabled = create_session(&conn, off.id, ttl, now_ms()).unwrap();
        (
            format!("tdm_session={expired}"),
            format!("tdm_session={disabled}"),
        )
    };
    let sql = sample_text(SAMPLE_SQL);
    let files = [(SAMPLE_SQL, sql.as_bytes())];
    let denied = [
        ("세션 없음", "", 401),
        ("viewer", s.viewer.as_str(), 403),
        ("만료", expired.as_str(), 401),
        ("비활성", disabled.as_str(), 401),
    ];
    for (label, cookie, status) in denied {
        assert_eq!(
            upload_files(&s.t, cookie, &files, None).await.status,
            status,
            "{label}"
        );
    }
    assert_eq!(s.t.count("SELECT COUNT(*) FROM schema_versions"), 0);

    let ok = results(&upload_files(&s.t, &s.dba, &files, None).await);
    assert_eq!(ok[0]["status"], "ok");
    let url = format!("/api/versions/{}", ok[0]["versionId"]);
    for (label, cookie, status) in denied {
        let res = s.t.inject("DELETE", &url).logged_in(cookie).send().await;
        assert_eq!(res.status, status, "{label}");
        let read = s.t.inject("GET", &url).logged_in(cookie).send().await;
        assert_eq!(
            read.status,
            if label == "viewer" { 200 } else { 401 },
            "{label}"
        );
    }
    assert_eq!(s.t.count("SELECT COUNT(*) FROM schema_versions"), 1);
    let res = s.t.inject("DELETE", &url).logged_in(&s.dba).send().await;
    assert_eq!(res.status, 200);
    assert_eq!(s.t.count("SELECT COUNT(*) FROM schema_versions"), 0);
}

/// 원문 앞 BOM 하나는 떼고 저장한다(TextDecoder). 원문 해시도 BOM 을 뗀 원문의 것이라 BOM 없는 같은 파일은 duplicate 다 (H8)
#[tokio::test]
async fn leading_bom_is_stripped_before_storing() {
    let s = logged_in_app().await;
    let sql = sample_text(SAMPLE_SQL);
    let with_bom = format!("\u{FEFF}{sql}");
    let first = upload_files(&s.t, &s.admin, &[(SAMPLE_SQL, with_bom.as_bytes())], None).await;
    let first = &results(&first)[0];
    assert_eq!(first["status"], "ok");
    let source = get(&s, &format!("/api/versions/{}/source", first["versionId"])).await;
    assert_eq!(source.text(), sql);
    let stored = s.t.count(&format!(
        "SELECT COUNT(*) FROM schema_versions WHERE source_sha256 = '{}'",
        sha256(&sql)
    ));
    assert_eq!(stored, 1);
    let again = upload_files(&s.t, &s.admin, &[(SAMPLE_SQL, sql.as_bytes())], None).await;
    assert_eq!(results(&again)[0]["status"], "duplicate");
}
