//! routines.test.ts
mod common;

use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_core::canonical::canonical_json;
use tdm_core::dialect::Dialect;
use tdm_core::diff::diff_schemas;
use tdm_core::js::{cmp_utf16, js_trim_end};
use tdm_core::model::SchemaModel;
use tdm_core::parse_dump::parse_sql_dump;
use tdm_server::db::connection::{Db, migrate, open_db};
use tdm_server::repos::objects::object_history;
use tdm_server::repos::versions::{list_versions, load_version};
use tdm_server::services::ingest::{
    IngestInput, IngestResult, IngestStatus, ingest, model_hash, sha256,
};

use common::{
    LoggedIn, SAMPLE_SQL, all, fixture, ingest_legacy, insert_user, int, logged_in_app, sample_text,
};

/// td-export 0.1.52 실제 출력 (함수 tax, 프로시저 mark_paid)
fn shop(ext: &str) -> String {
    fixture(&format!("td-export-0152/shop.{ext}"))
}

/// `SHOP.replace('RETURN a * 0.1;', 'RETURN a * 0.08;')` (JS 의 문자열 replace 는 첫 자리만 바꾼다)
fn shop_v2() -> String {
    shop("sql").replacen("RETURN a * 0.1;", "RETURN a * 0.08;", 1)
}

fn user_version(conn: &Connection) -> i64 {
    int(conn, "PRAGMA user_version")
}

fn snapshot(conn: &Connection) -> Value {
    json!({
        "objects": all(conn, "SELECT * FROM objects ORDER BY id"),
        "revisions": all(conn, "SELECT * FROM object_revisions ORDER BY id"),
        "links": all(conn, "SELECT * FROM version_objects ORDER BY version_id, object_id"),
    })
}

/// `expect(() => run(db, sql)).toThrow(pattern)`
fn fails_with(conn: &Connection, sql: &str, pattern: &str) {
    let err = conn.execute(sql, []).unwrap_err().to_string();
    assert!(err.contains(pattern), "{sql}: {err}");
}

// describe('마이그레이션 004 (objects.kind 에 function·procedure 추가)')

/// 데이터가 있는 v3 DB 를 올려도 객체·리비전·스냅샷을 보존하고 FK·STRICT·UNIQUE 를 유지한다
#[test]
fn migrating_v3_db_with_data_keeps_objects_revisions_snapshots_and_constraints() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    migrate(&conn, Some(3)).unwrap();
    let user_id = insert_user(&conn, "admin", "h", "admin");
    let text = sample_text(SAMPLE_SQL);
    let input = IngestInput {
        database_name: "db",
        schema_name: "app",
        filename: "a.sql",
        text: &text,
        user_id,
        ..IngestInput::default()
    };
    ingest_legacy(&conn, &input);
    let before = snapshot(&conn);
    let function_f = "INSERT INTO objects (schema_id, kind, name) VALUES (1, 'function', 'f')";
    fails_with(&conn, function_f, "CHECK");

    migrate(&conn, None).unwrap();
    assert_eq!(user_version(&conn), 11);
    assert_eq!(snapshot(&conn), before);
    assert_eq!(all(&conn, "PRAGMA foreign_key_check"), json!([]));
    assert_eq!(int(&conn, "PRAGMA foreign_keys"), 1);
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'objects'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    // /\)\s*STRICT$/
    let strict = sql
        .strip_suffix("STRICT")
        .is_some_and(|head| js_trim_end(head).ends_with(')'));
    assert!(strict, "{sql}");
    conn.execute_batch(
        "INSERT INTO objects (schema_id, kind, name) VALUES (1, 'function', 'f'), (1, 'procedure', 'f')",
    )
    .unwrap();
    fails_with(
        &conn,
        "INSERT INTO objects (schema_id, kind, name) VALUES (1, 'trigger', 't')",
        "CHECK",
    );
    fails_with(&conn, function_f, "UNIQUE");
    fails_with(
        &conn,
        "INSERT INTO objects (schema_id, kind, name) VALUES (999, 'function', 'g')",
        "FOREIGN KEY",
    );
    // 다른 테이블의 objects 참조(FK)가 새 테이블을 가리킨다
    fails_with(
        &conn,
        "INSERT INTO object_revisions (object_id, revision_no, content_hash, fidelity, model_json) VALUES (9999, 1, 'h', 'full', '{}')",
        "FOREIGN KEY",
    );
}

/// `freshDb()`: 메모리 DB 와 admin, Schema db/shop 에 올리는 `up`
struct Fresh {
    db: Db,
    user_id: i64,
}

fn fresh_db() -> Fresh {
    let db = open_db(":memory:").unwrap();
    let user_id = insert_user(&db.lock(), "admin", "h", "admin");
    Fresh { db, user_id }
}

impl Fresh {
    fn up(&self, text: &str) -> IngestResult {
        self.up_as(text, "shop.sql")
    }

    fn up_as(&self, text: &str, filename: &str) -> IngestResult {
        let input = IngestInput {
            database_name: "db",
            schema_name: "shop",
            filename,
            text,
            user_id: self.user_id,
            ..IngestInput::default()
        };
        ingest(&self.db.lock(), &input).unwrap()
    }

    fn count(&self, sql: &str) -> i64 {
        int(&self.db.lock(), sql)
    }

    fn changed_objects(&self) -> Vec<i64> {
        let versions = list_versions(&self.db.lock(), 1).unwrap();
        versions.iter().map(|v| v.changed_objects).collect()
    }

    fn model(&self, id: i64) -> SchemaModel {
        serde_json::from_value(load_version(&self.db.lock(), id).unwrap().model).unwrap()
    }
}

const FUNCTIONS: &str = "SELECT COUNT(*) AS n FROM objects WHERE kind = 'function'";

// describe('ingest: 루틴')

/// 루틴도 객체·리비전으로 저장하고 버전을 불러오면 model.routines 로 돌아온다
#[test]
fn routines_are_stored_as_objects_and_come_back_as_model_routines() {
    let f = fresh_db();
    let r = f.up(&shop("sql"));
    assert_eq!(r.status, IngestStatus::Ok);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let detail = load_version(&f.db.lock(), r.version_id).unwrap();
    let routines: Vec<(&Value, &Value)> = detail.model["routines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| (&x["kind"], &x["name"]))
        .collect();
    assert_eq!(
        routines,
        [
            (&json!("function"), &json!("tax")),
            (&json!("procedure"), &json!("mark_paid"))
        ]
    );
    assert_eq!(detail.model.get("routinesUnknown"), None);
    let objects: Vec<(&str, &str)> = detail
        .objects
        .iter()
        .filter(|o| o.kind == "function" || o.kind == "procedure")
        .map(|o| (o.kind.as_str(), o.name.as_str()))
        .collect();
    assert_eq!(objects, [("function", "tax"), ("procedure", "mark_paid")]);
}

/// 같은 내용은 duplicate, 루틴만 바뀌면 그 루틴만 새 리비전이고 변경 객체 수·이력에 포함된다
#[test]
fn only_the_changed_routine_gets_a_revision_counted_in_changes_and_history() {
    let f = fresh_db();
    f.up(&shop("sql"));
    assert_eq!(f.up(&shop("sql")).status, IngestStatus::Duplicate);
    let v2 = f.up(&shop_v2());
    assert_eq!(v2.status, IngestStatus::Ok);
    assert_eq!(f.changed_objects(), [1, 6]);
    let conn = f.db.lock();
    let detail = load_version(&conn, v2.version_id).unwrap();
    let tax = detail
        .objects
        .iter()
        .find(|o| o.kind == "function")
        .unwrap();
    let history = object_history(&conn, tax.object_id).unwrap();
    let numbers: Vec<&Value> = history["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| &x["revisionNo"])
        .collect();
    assert_eq!(numbers, [&json!(1), &json!(2)]);
}

/// 이름이 대소문자만 다른 루틴은 같은 객체로 본다
#[test]
fn routines_differing_only_in_letter_case_are_one_object() {
    let f = fresh_db();
    f.up(&shop("sql"));
    f.up(&shop_v2().replacen("FUNCTION `tax`", "FUNCTION `TAX`", 1));
    assert_eq!(f.count(FUNCTIONS), 1);
}

/// MD 버전이 끼면 그 쌍의 변경 객체 수에서 루틴을 뺀다 (MD 에는 루틴이 없다)
#[test]
fn pairs_with_an_md_version_do_not_count_routines() {
    let f = fresh_db();
    f.up(&shop("sql"));
    f.up_as(&shop("md"), "shop.md");
    f.up(&shop("sql"));
    // SQL→MD: 테이블 2개가 partial 로 바뀜(뷰는 원문이 같고, 루틴 2개는 세지 않음), MD→SQL: 다시 2개
    assert_eq!(f.changed_objects(), [2, 2, 6]);
}

/// 비ASCII 이름도 core 와 같은 규칙(대소문자 무시)으로 같은 객체로 본다
#[test]
fn non_ascii_routine_names_use_the_core_case_rule() {
    let f = fresh_db();
    f.up(&shop("sql").replacen("FUNCTION `tax`", "FUNCTION `Ä`", 1));
    f.up(&shop_v2().replacen("FUNCTION `tax`", "FUNCTION `ä`", 1));
    assert_eq!(f.count(FUNCTIONS), 1);
    assert_eq!(f.changed_objects()[0], 1);
}

/// 같은 내용이라도 루틴을 아는 SQL 버전과 모르는 MD 버전은 duplicate 로 합치지 않는다
#[test]
fn sql_and_md_versions_with_the_same_hash_are_not_merged() {
    let f = fresh_db();
    let (sql, md) = (shop("sql"), shop("md"));
    // 뷰만 있는 정의: MD 와 SQL 의 모델 해시가 같다
    let from = sql.find("/* Table : big_paid */").unwrap();
    let to = sql.find("SET FOREIGN_KEY_CHECKS = @OLD").unwrap();
    let view_sql = format!("/* Database : shop */\n{}", &sql[from..to]);
    let view_md = &md[..md.find("## order_audit").unwrap()];
    let sql_first = f.up(&view_sql);
    let md_version = f.up_as(view_md, "shop.md");
    assert_eq!(md_version.status, IngestStatus::Ok);
    let md_model = load_version(&f.db.lock(), md_version.version_id)
        .unwrap()
        .model;
    assert_eq!(md_model["routinesUnknown"], true);
    let with_fn = f.up(&sql);
    let diff = diff_schemas(
        &f.model(with_fn.version_id),
        &f.model(md_version.version_id),
        &[],
    );
    let diff = serde_json::to_value(diff).unwrap();
    assert_eq!(
        (&diff["routines"], &diff["routinesUnknown"]),
        (&json!([]), &json!(true))
    );
    // MD 를 같은 MD 로 다시 올리면 duplicate 그대로
    assert_eq!(f.up_as(view_md, "shop.md").status, IngestStatus::Ok);
    assert_eq!(f.up_as(view_md, "shop.md").status, IngestStatus::Duplicate);
    assert_eq!(sql_first.status, IngestStatus::Ok);
}

/// 루틴이 없는 모델의 해시는 루틴 지원 전과 같다 (기존 버전과 duplicate 판정 유지)
#[test]
fn hash_of_a_model_without_routines_is_the_pre_routine_hash() {
    let parsed = parse_sql_dump(&sample_text(SAMPLE_SQL)).unwrap();
    let model = serde_json::to_value(&parsed.model).unwrap();
    // `a.name < b.name` 정렬 (UTF-16 코드 단위)
    let sort = |key: &str| {
        let mut items = model[key].as_array().unwrap().clone();
        items.sort_by(|a, b| cmp_utf16(a["name"].as_str().unwrap(), b["name"].as_str().unwrap()));
        Value::Array(items)
    };
    let legacy = sha256(&canonical_json(
        &json!({"tables": sort("tables"), "views": sort("views")}),
    ));
    assert_eq!(model_hash(Dialect::Mysql, &model), legacy);
}

// describe('업로드·diff API: 루틴')

/// `upload(ctx, filename, content, schemaName = 'shop')`: Database 는 127.0.0.1, 결과는 `results[0]`
async fn upload(s: &LoggedIn, filename: &str, content: &str) -> Value {
    let meta = json!([{"filename": filename, "databaseName": "127.0.0.1", "schemaName": "shop"}])
        .to_string();
    let res =
        s.t.inject("POST", "/api/uploads")
            .logged_in(&s.admin)
            .multipart(&[("meta", &meta)], &[(filename, content.as_bytes())])
            .send()
            .await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()["results"][0].clone()
}

/// viewer 가 본 diff 응답
async fn diff(s: &LoggedIn, base: &Value, target: &Value) -> Value {
    let url = format!(
        "/api/diff?base={}&target={}",
        base["versionId"], target["versionId"]
    );
    let res = s.t.inject("GET", &url).logged_in(&s.viewer).send().await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()
}

/// td-export 0.1.52 샘플을 업로드하면 경고 없이 저장되고, diff·DDL 응답에 루틴이 들어간다
#[tokio::test]
async fn td_export_0152_sample_uploads_without_warnings_and_diff_ddl_include_routines() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "shop(127.0.0.1_33099).sql", &shop("sql")).await;
    assert_eq!(v1["warnings"], json!([]));
    let v2 = upload(&s, "shop(127.0.0.1_33099).sql", &shop_v2()).await;
    let body = diff(&s, &v1, &v2).await;
    assert_eq!(body["targetModel"]["routines"].as_array().unwrap().len(), 2);
    assert_eq!(body["diff"]["routinesUnknown"], false);
    let routines: Vec<Value> = body["diff"]["routines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!([r["op"], r["kind"], r["name"], r["fields"]]))
        .collect();
    assert_eq!(routines, [json!(["modify", "function", "tax", ["body"]])]);
    let statements: Vec<String> = body["statements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|st| {
            format!(
                "{}:{}",
                st["kind"].as_str().unwrap(),
                st["object"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(statements, ["function:tax", "function:tax"]);
    let ddl = body["ddl"].as_str().unwrap();
    assert!(
        ddl.contains("DELIMITER ;;\nCREATE FUNCTION `tax`(a decimal(10,2)) RETURNS decimal(10,2)")
    );
    assert!(!ddl.contains("DELIMITER ;;;"));
}

/// MD 버전과 비교하면 루틴은 routinesUnknown 으로 비교하지 않는다
#[tokio::test]
async fn md_version_comparison_leaves_routines_unknown() {
    let s = logged_in_app().await;
    let sql = upload(&s, "shop.sql", &shop("sql")).await;
    let md = upload(&s, "shop.md", &shop("md")).await;
    let body = diff(&s, &sql, &md).await;
    assert_eq!(body["diff"]["routinesUnknown"], true);
    assert_eq!(body["diff"]["routines"], json!([]));
    assert_eq!(body["targetModel"]["routinesUnknown"], true);
    let has_routine = body["statements"]
        .as_array()
        .unwrap()
        .iter()
        .any(|st| st["kind"] == "function" || st["kind"] == "procedure");
    assert!(!has_routine);
}
