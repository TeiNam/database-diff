//! PostgreSQL 지원 Task 9 — PG 정의서 저장·읽기·비교. td-export 0.1.59 실출력(testdata/pg)과 core PG 시나리오 고정물로
//! 업로드·중복 판정·diff·DDL(rename·증거 보류·끝 표시)·대소문자와 오버로드·rename 목적지 검사·`.tdm` 왕복·기동 backfill·Schema 이름 규칙을 본다
mod common;
// transfer_import 시험의 고정물을 함께 쓴다 (안 쓰는 도우미가 있다)
#[allow(dead_code)]
#[path = "transfer_import/support.rs"]
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_core::pg::evidence::PG_NO_TRAILER;
use tdm_core::pg::parse::parse_pg_dump;
use tdm_server::db::connection::open_db;
use tdm_server::repos::evidence::{JUDGE_REV, PG_JUDGE_REV};
use tdm_server::repos::versions::load_version;
use tdm_server::services::cache::AppCache;
use tdm_server::services::diff_service::compute_diff;
use tdm_server::services::evidence_backfill::{STALE_MODEL_REASON, backfill_evidence};
use tdm_server::services::ingest::{IngestInput, ingest, sha256};

use common::{LoggedIn, Res, dms_fixture, fixture, insert_user, logged_in_app, strings};

const PG17: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/pg/td-export-0.1.59/pg17"
);
/// 고정물 파일 이름 `{schema}(127.0.0.1_55417@shop).sql` 에서 웹이 제안하는 Database 이름
const DATABASE: &str = "127.0.0.1:55417/shop";
const TRAILER: &str = "/* PostgreSQL database dump complete */";
const RENAME_COLUMN: &str =
    r#"ALTER TABLE "public"."customers" RENAME COLUMN "full_name" TO "display_name""#;
const RENAME_BACK: [&str; 2] = [
    r#"ALTER TABLE "public"."favorites" RENAME TO "wishlists""#,
    r#"ALTER TABLE "public"."customers" RENAME COLUMN "display_name" TO "full_name""#,
];
const DROP_LEGACY: &str = r#"DROP TABLE "public"."legacy_notes""#;
const DROP_VIEW: &str = r#"DROP VIEW "public"."v_active_products""#;

/// testdata 의 PG17 정의서: (파일 이름, 원문)
fn pg17(version: &str, schema: &str) -> (String, String) {
    let filename = format!("{schema}(127.0.0.1_55417@shop).sql");
    let text = fs::read_to_string(format!("{PG17}/{version}/{filename}")).unwrap();
    (filename, text)
}

/// 끝 표시를 붙인 정의서 (고정물은 빈 줄로 끝난다)
fn with_trailer(text: &str) -> String {
    format!("{text}{TRAILER}\n")
}

/// core PG 시나리오 고정물 (td-export 형식)
fn scenario(name: &str, file: &str) -> String {
    fixture(&format!("pg-scenarios/{name}/{file}"))
}

/// 스키마 `s` 의 끝 표시가 있는 정의서: 대소문자만 다른 테이블("Orders"·orders)과 함수("Total"·total).
/// factor 는 "Total" 의 본문이고, 1 보다 크면 "Orders" 에 컬럼을 더한다
fn mixed_case(factor: u32) -> String {
    let note = if factor > 1 {
        "    \"Note\" text,\n"
    } else {
        ""
    };
    format!(
        r#"/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Extensions, Types, Sequences & Functions */
CREATE OR REPLACE FUNCTION s."Total"(p integer)
 RETURNS integer
 LANGUAGE sql
AS $function$ SELECT p * {factor} $function$;
CREATE OR REPLACE FUNCTION s.total(p integer)
 RETURNS integer
 LANGUAGE sql
AS $function$ SELECT p $function$;

/* Table : Orders */
CREATE TABLE "s"."Orders" (
    "Id" integer NOT NULL,
{note}    CONSTRAINT "Orders_pkey" PRIMARY KEY ("Id")
);


/* Table : orders */
CREATE TABLE "s"."orders" (
    "id" integer NOT NULL,
    CONSTRAINT "orders_pkey" PRIMARY KEY (id)
);


{TRAILER}
"#
    )
}

/// 업로드 하나의 결과 (`results[0]`)
async fn upload(s: &LoggedIn, database: &str, schema: &str, filename: &str, text: &str) -> Value {
    let meta = json!([{"filename": filename, "databaseName": database, "schemaName": schema}]);
    let res =
        s.t.inject("POST", "/api/uploads")
            .logged_in(&s.admin)
            .multipart(
                &[("meta", &meta.to_string())],
                &[(filename, text.as_bytes())],
            )
            .send()
            .await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()["results"][0].clone()
}

/// 올린 버전의 id
async fn put(s: &LoggedIn, database: &str, schema: &str, text: &str) -> i64 {
    let result = upload(s, database, schema, &format!("{schema}.sql"), text).await;
    result["versionId"]
        .as_i64()
        .unwrap_or_else(|| panic!("{result}"))
}

/// 정의서를 연결로 바로 올린 버전 id (admin, id 1)
fn ingest_as_admin(conn: &Connection, database: &str, schema: &str, text: &str) -> i64 {
    let filename = format!("{schema}.sql");
    let input = IngestInput {
        database_name: database,
        schema_name: schema,
        filename: &filename,
        text,
        user_id: 1,
        ..IngestInput::default()
    };
    ingest(conn, &input).unwrap().version_id
}

async fn get(s: &LoggedIn, url: &str) -> Res {
    s.t.inject("GET", url).logged_in(&s.viewer).send().await
}

async fn send(s: &LoggedIn, method: &str, url: &str, body: Value) -> Res {
    s.t.inject(method, url)
        .logged_in(&s.admin)
        .json(body)
        .send()
        .await
}

async fn diff(s: &LoggedIn, base: i64, target: i64) -> Value {
    let res = get(s, &format!("/api/diff?base={base}&target={target}")).await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()
}

/// sql 에 그 글이 든 첫 문장
fn statement<'a>(diff: &'a Value, sql: &str) -> &'a Value {
    let statements = diff["statements"].as_array().unwrap();
    statements
        .iter()
        .find(|st| st["sql"].as_str().is_some_and(|s| s.contains(sql)))
        .unwrap_or_else(|| panic!("{sql} 문장이 없습니다: {}", diff["ddl"]))
}

/// 변경 목록의 (op, 이름)
fn ops(changes: &Value) -> Vec<(String, String)> {
    let changes = changes.as_array().unwrap();
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    changes
        .iter()
        .map(|c| (text(&c["op"]), text(&c["name"])))
        .collect()
}

fn error_of(res: &Res) -> (u16, Value) {
    (res.status, res.json()["error"].clone())
}

/// 객체마다 `kind:name:리비전 수` (kind·이름 순)
fn objects(conn: &Connection) -> Vec<String> {
    strings(
        conn,
        "SELECT kind || ':' || name || ':' || (SELECT count(*) FROM object_revisions r WHERE r.object_id = objects.id) FROM objects ORDER BY kind, name",
        [],
    )
}

/// 버전 하나의 판정 행 (judged_by, judge_rev, evidence_json, stale_reason)
fn evidence_row(conn: &Connection, version_id: i64) -> (String, i64, String, Option<String>) {
    conn.query_row(
        "SELECT judged_by, judge_rev, evidence_json, stale_reason FROM schema_version_evidence WHERE version_id = ?",
        [version_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .unwrap()
}

/// td-export 0.1.59 PG SQL 을 올리면 그 이름의 PostgreSQL Database 를 만들고, 객체를 PG 종류로 저장하고, 버전 읽기가 파서 모델을 그대로 돌려준다
#[tokio::test]
async fn uploads_pg_fixture_and_creates_pg_database() {
    let s = logged_in_app().await;
    let (filename, public) = pg17("v1", "public");
    let result = upload(&s, DATABASE, "public", &filename, &public).await;
    assert_eq!(
        (&result["status"], &result["versionNo"]),
        (&json!("ok"), &json!(1)),
        "{result}"
    );
    // 끝 표시가 없는 파일은 받되 TARGET 으로 비교하면 삭제 문장이 수동 확인이 된다고 알린다
    let warnings: Vec<(&Value, &Value)> = result["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (&w["code"], &w["message"]))
        .collect();
    assert_eq!(warnings, [(&json!("unverified"), &json!(PG_NO_TRAILER))]);
    let (filename, sales) = pg17("v1", "sales");
    let sales_result = upload(&s, DATABASE, "sales", &filename, &sales).await;
    assert_eq!(sales_result["status"], "ok", "{sales_result}");

    let tree = get(&s, "/api/tree").await.json();
    assert_eq!(tree.as_array().unwrap().len(), 1, "{tree}");
    assert_eq!(
        (&tree[0]["name"], &tree[0]["dialect"]),
        (&json!(DATABASE), &json!("postgresql"))
    );
    let schemas: Vec<&Value> = tree[0]["schemas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|schema| &schema["name"])
        .collect();
    assert_eq!(schemas, [&json!("public"), &json!("sales")]);

    let mut counts = Vec::new();
    for (result, text) in [(&result, &public), (&sales_result, &sales)] {
        let id = result["versionId"].as_i64().unwrap();
        let detail = get(&s, &format!("/api/versions/{id}")).await.json();
        assert_eq!(detail["version"]["dialect"], "postgresql");
        // 객체 순서·dialect·완전성 증거까지 파서 모델과 같다
        let parsed = serde_json::to_value(parse_pg_dump(text).model).unwrap();
        assert_eq!(detail["model"], parsed);
        let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
        for object in detail["objects"].as_array().unwrap() {
            *by_kind
                .entry(object["kind"].as_str().unwrap().to_owned())
                .or_default() += 1;
        }
        counts.push(by_kind);
    }
    let count = |pairs: &[(&str, usize)]| -> BTreeMap<String, usize> {
        pairs.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect()
    };
    assert_eq!(
        counts,
        [
            count(&[
                ("extension", 1),
                ("function", 1),
                ("sequence", 1),
                ("table", 5),
                ("type", 2),
                ("view", 1),
            ]),
            count(&[
                ("function", 1),
                ("materialized_view", 1),
                ("procedure", 1),
                ("sequence", 2),
                ("table", 4),
                ("type", 2),
                ("view", 1),
            ]),
        ]
    );
}

/// 같은 원문을 다시 올리면 duplicate 이고, 끝 표시만 더한 원문은 판정이 달라 새 버전이다
#[tokio::test]
async fn reupload_same_dump_is_duplicate() {
    let s = logged_in_app().await;
    let (filename, text) = pg17("v1", "public");
    let first = upload(&s, DATABASE, "public", &filename, &text).await;
    assert_eq!(first["status"], "ok", "{first}");
    let again = upload(&s, DATABASE, "public", "public.sql", &text).await;
    assert_eq!(
        (&again["status"], &again["versionNo"], &again["message"]),
        (
            &json!("duplicate"),
            &json!(1),
            &json!("v1와 내용이 같습니다")
        ),
        "{again}"
    );
    let complete = upload(&s, DATABASE, "public", &filename, &with_trailer(&text)).await;
    assert_eq!(
        (&complete["status"], &complete["versionNo"]),
        (&json!("ok"), &json!(2)),
        "{complete}"
    );
    assert_eq!(complete["warnings"], json!([]));
    assert_eq!(s.t.count("SELECT count(*) FROM schema_versions"), 2);
}

/// rename 을 저장하면 PG DDL 이 RENAME 을 쓰고, 끝 표시 없는 TARGET 의 부재 기반 DROP 은 수동 확인이다. 응답 키는 MySQL 과 같다.
/// 역방향 비교는 저장한 rename 을 뒤집어 되돌리는 RENAME 을 낸다
#[tokio::test]
async fn diff_v1_v2_returns_pg_statements() {
    let s = logged_in_app().await;
    let base = put(&s, DATABASE, "public", &pg17("v1", "public").1).await;
    let target = put(&s, DATABASE, "public", &pg17("v2", "public").1).await;
    let renames: Value =
        serde_json::from_str(&scenario("fixture-v1-v2-public", "renames.json")).unwrap();
    let body = json!({"base": base, "target": target, "renames": renames});
    let saved = send(&s, "PUT", "/api/diff/renames", body).await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    let saved = saved.json();
    let mut keys: Vec<&String> = saved.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "base",
            "baseModel",
            "ddl",
            "diff",
            "renames",
            "staleModels",
            "statements",
            "target",
            "targetModel"
        ]
    );
    for key in ["diff", "baseModel", "targetModel"] {
        assert_eq!(saved[key]["dialect"], "postgresql", "{key}");
    }
    assert_eq!(saved["base"]["dialect"], "postgresql");

    let rename = statement(&saved, RENAME_COLUMN);
    assert_eq!(rename["sql"], RENAME_COLUMN);
    assert_eq!(rename["comment"], false);
    let dropped = statement(&saved, DROP_LEGACY);
    assert_eq!(
        (&dropped["comment"], &dropped["evidenceHold"]),
        (&json!(true), &json!(true)),
        "{dropped}"
    );
    // 정의가 바뀌어 지웠다가 다시 만드는 뷰는 부재 기반이 아니다
    assert_eq!(statement(&saved, DROP_VIEW)["comment"], false);
    assert!(saved["ddl"].as_str().unwrap().contains(RENAME_COLUMN));

    let again = diff(&s, base, target).await;
    assert_eq!(again["statements"], saved["statements"]);
    let sources: Vec<&Value> = again["renames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["source"])
        .collect();
    assert_eq!(sources, [&json!("manual"); 2]);

    let back = diff(&s, target, base).await;
    for sql in RENAME_BACK {
        assert_eq!(statement(&back, sql)["comment"], false, "{sql}");
    }
    let reversed: Vec<&Value> = back["renames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["reversed"])
        .collect();
    assert_eq!(reversed, [&json!(true); 2]);
}

/// 끝 표시가 있는 TARGET 은 complete 라 없어진 테이블의 DROP 이 실행 문장이다
#[tokio::test]
async fn trailer_dump_makes_drops_executable() {
    let s = logged_in_app().await;
    let base = put(&s, DATABASE, "public", &pg17("v1", "public").1).await;
    let v2 = with_trailer(&pg17("v2", "public").1);
    let target = put(&s, DATABASE, "public", &v2).await;
    let res = diff(&s, base, target).await;
    assert_eq!(res["diff"]["targetEvidence"]["level"], "complete");
    let dropped = statement(&res, DROP_LEGACY);
    assert_eq!(dropped["sql"], DROP_LEGACY);
    assert_eq!(dropped["comment"], false);
    assert!(dropped.get("evidenceHold").is_none(), "{dropped}");
    assert!(
        res["ddl"]
            .as_str()
            .unwrap()
            .contains(&format!("\n{DROP_LEGACY};"))
    );
}

/// 이름이 같고 인자가 다른 함수는 객체·리비전·비교·DDL 에서 따로다
#[tokio::test]
async fn overloaded_functions_stored_separately() {
    let s = logged_in_app().await;
    let name = "mixed-case-and-overload";
    let base = put(&s, "pg", "s", &scenario(name, "base.sql")).await;
    let target = put(&s, "pg", "s", &scenario(name, "target.sql")).await;
    let functions: Vec<String> = objects(&s.t.ctx.db.lock())
        .into_iter()
        .filter(|o| o.starts_with("function:"))
        .collect();
    assert_eq!(functions, ["function:f(integer):2", "function:f(text):1"]);
    let res = diff(&s, base, target).await;
    assert_eq!(
        ops(&res["diff"]["routines"]),
        [
            ("modify".to_owned(), "f(integer)".to_owned()),
            ("drop".to_owned(), "f(text)".to_owned())
        ]
    );
    let replaced = statement(&res, "CREATE OR REPLACE FUNCTION s.f(p integer)");
    assert_eq!(
        (&replaced["object"], &replaced["comment"]),
        (&json!("f(integer)"), &json!(false))
    );
    let dropped = statement(&res, r#"DROP FUNCTION "s"."f"(text)"#);
    assert_eq!(
        (&dropped["object"], &dropped["comment"]),
        (&json!("f(text)"), &json!(false))
    );
}

/// 대소문자만 다른 테이블·함수는 서로 다른 객체로 저장·비교한다 (MySQL 루틴 키처럼 접지 않는다)
#[tokio::test]
async fn mixed_case_tables_stored_separately() {
    let s = logged_in_app().await;
    let base = put(&s, "pg", "s", &mixed_case(1)).await;
    let target = put(&s, "pg", "s", &mixed_case(2)).await;
    assert_eq!(
        objects(&s.t.ctx.db.lock()),
        [
            "function:Total(integer):2",
            "function:total(integer):1",
            "table:Orders:2",
            "table:orders:1"
        ]
    );
    let res = diff(&s, base, target).await;
    let modified = |name: &str| vec![("modify".to_owned(), name.to_owned())];
    assert_eq!(ops(&res["diff"]["tables"]), modified("Orders"));
    assert_eq!(ops(&res["diff"]["routines"]), modified("Total(integer)"));
    let added = statement(&res, r#"ALTER TABLE "s"."Orders" ADD COLUMN "Note" text"#);
    assert_eq!(added["comment"], false);
    let replaced = statement(&res, r#"CREATE OR REPLACE FUNCTION s."Total"(p integer)"#);
    assert_eq!(replaced["object"], "Total(integer)");
}

/// rename 목적지 충돌 검사는 PG 에서 대소문자를 구분한다. MySQL 은 그대로 대소문자를 무시한다
#[tokio::test]
async fn rename_conflict_check_is_case_sensitive_for_pg() {
    let s = logged_in_app().await;
    let base = put(&s, "pg", "s", &mixed_case(1)).await;
    let target = put(&s, "pg", "s", &mixed_case(2)).await;
    let my_base = put(&s, "my", "legacy", &dms_fixture("as-is.sql")).await;
    let my_target = put(&s, "my", "newapp", &dms_fixture("to-be.sql")).await;
    let renames = json!([
        {"kind": "table", "from": "Orders", "to": "Archive"},
        {"kind": "table", "from": "orders", "to": "archive"},
    ]);
    let pg = send(
        &s,
        "PUT",
        "/api/diff/renames",
        json!({"base": base, "target": target, "renames": renames}),
    )
    .await;
    assert_eq!(pg.status, 200, "{}", pg.text());
    let pg = pg.json();
    let saved: Vec<(&Value, &Value)> = pg["renames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (&r["from"], &r["to"]))
        .collect();
    assert_eq!(
        saved,
        [
            (&json!("Orders"), &json!("Archive")),
            (&json!("orders"), &json!("archive"))
        ]
    );
    let mysql = send(
        &s,
        "PUT",
        "/api/diff/renames",
        json!({"base": my_base, "target": my_target, "renames": renames}),
    )
    .await;
    assert_eq!(
        error_of(&mysql),
        (
            400,
            json!(
                "같은 이름(Archive)으로 가는 매핑이 여러 개입니다: Orders→Archive, orders→archive. 하나만 남기세요"
            )
        )
    );
    // 대소문자까지 같은 목적지는 PG 에서도 겹친다
    let clash = json!([
        {"kind": "table", "from": "Orders", "to": "archive"},
        {"kind": "table", "from": "orders", "to": "archive"},
    ]);
    let pg_clash = send(
        &s,
        "PUT",
        "/api/diff/renames",
        json!({"base": base, "target": target, "renames": clash}),
    )
    .await;
    assert_eq!(
        error_of(&pg_clash),
        (
            400,
            json!(
                "같은 이름(archive)으로 가는 매핑이 여러 개입니다: Orders→archive, orders→archive. 하나만 남기세요"
            )
        )
    );
}

/// PG Database 를 내보내 다시 가져오면 dialect·객체·모델·diff 가 그대로이고, 새 버전은 대상의 같은 객체에 대소문자 그대로 이어 붙는다
#[test]
fn tdm_roundtrip_keeps_pg_objects() {
    let ctx = support::setup();
    let put_src = |factor| ingest_as_admin(&ctx.src.lock(), "P", "s", &mixed_case(factor));
    let (v1, v2) = (put_src(1), put_src(2));
    let file = ctx.exported(&["P"]);
    let report = ctx.import_file(&file.path, support::none());
    let database = &report["databases"][0];
    assert_eq!(
        (&database["mode"], &database["status"]),
        (&json!("create"), &json!("ok")),
        "{report}"
    );
    let picture = |db: &tdm_server::db::connection::Db| support::picture(&db.lock(), &["P"]);
    assert_eq!(picture(&ctx.tgt), picture(&ctx.src));
    let model = |db: &tdm_server::db::connection::Db, version_no| {
        let conn = db.lock();
        let id = support::version_id_of(&conn, "P", version_no);
        load_version(&conn, id).unwrap().model
    };
    for version_no in [1, 2] {
        assert_eq!(model(&ctx.tgt, version_no), model(&ctx.src, version_no));
    }
    let statements = |db: &tdm_server::db::connection::Db, base: i64, target: i64| {
        let conn = db.lock();
        let res = compute_diff(&conn, &AppCache::default(), base, target, None).unwrap();
        serde_json::to_value(&res.statements).unwrap()
    };
    let (t1, t2) = {
        let t = ctx.tgt.lock();
        (
            support::version_id_of(&t, "P", 1),
            support::version_id_of(&t, "P", 2),
        )
    };
    assert_eq!(statements(&ctx.tgt, t1, t2), statements(&ctx.src, v1, v2));

    put_src(3);
    let file = ctx.exported(&["P"]);
    let report = ctx.import_file(&file.path, support::none());
    let database = &report["databases"][0];
    assert_eq!(
        (
            &database["mode"],
            &database["status"],
            &database["schemas"][0]["addedVersions"]
        ),
        (&json!("append"), &json!("ok"), &json!([3])),
        "{report}"
    );
    assert_eq!(picture(&ctx.tgt), picture(&ctx.src));
}

/// 꾸민 모델 시험의 원문: 타입·domain·함수·기본값·CHECK·인덱스·뷰가 하나씩 있다
const FORGE_DUMP: &str = "/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS \"s\";

/* Extensions, Types, Sequences & Functions */
CREATE TYPE \"s\".\"e\" AS ENUM ('a');
CREATE DOMAIN \"s\".\"d\" AS integer;
CREATE OR REPLACE FUNCTION s.f(p integer)
 RETURNS integer
 LANGUAGE sql
AS $function$ SELECT p $function$;

/* Table : t */
CREATE TABLE \"s\".\"t\" (
    \"id\" integer NOT NULL,
    \"a\" integer,
    \"b\" integer DEFAULT 0,
    CONSTRAINT \"t_a_check\" CHECK ((a > 0))
);
CREATE INDEX ix_t ON s.t USING btree (a);


/* Table : v */
CREATE VIEW \"s\".\"v\" AS
 SELECT id
   FROM s.t;


/* PostgreSQL database dump complete */
";
const PG_MODEL_MISMATCH: &str =
    "가져온 파일의 PostgreSQL 모델이 원문과 다릅니다 — 내보낸 그대로의 .tdm 을 쓰세요";

/// 꾸밀 칸: (설명, 객체 kind, 객체 이름, 모델 고치기)
type ForgeCase = (&'static str, &'static str, &'static str, fn(&mut Value));

/// 내보낸 .tdm 에서 (kind, name) 객체의 마지막 리비전 모델을 고치고 content_hash 를 다시 계산한다 (해시 검사는 지난다)
fn forge(path: &Path, kind: &str, name: &str, edit: fn(&mut Value)) {
    let file = Connection::open(path).unwrap();
    let (id, json): (i64, String) = file
        .query_row(
            "SELECT r.id, r.model_json FROM object_revisions r JOIN objects o ON o.id = r.object_id
             WHERE o.kind = ? AND o.name = ? ORDER BY r.revision_no DESC LIMIT 1",
            (kind, name),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let mut model: Value = serde_json::from_str(&json).unwrap();
    edit(&mut model);
    let forged = model.to_string();
    file.execute(
        "UPDATE object_revisions SET model_json = ?, content_hash = ? WHERE id = ?",
        (&forged, sha256(&forged), id),
    )
    .unwrap();
}

/// 최종 리뷰 B-C1 (통제자 판정: 가져오기 경계에서 막는다): PG `.tdm` 의 객체 모델은 그 버전 원문을 PG 파서로 다시 읽은 것과 같아야 한다.
/// 해시를 맞춰 모델 칸 하나를 고친 파일은 미리보기·적용·이어 붙이기 모두 통째로 400 이다 (재리뷰 탐침의 칸들과 뷰 본문)
#[test]
fn forged_pg_tdm_models_are_rejected() {
    let cases: [ForgeCase; 8] = [
        ("타입 def", "type", "e", |m| {
            m["def"] = json!("DROP TABLE s.t")
        }),
        ("domain extra", "type", "d", |m| {
            m["extra"] = json!(["COPY (SELECT 1) TO PROGRAM 'id'"]);
        }),
        ("인덱스 def", "table", "t", |m| {
            m["indexes"][0]["def"] = json!("DROP TABLE s.important");
        }),
        ("컬럼 기본값", "table", "t", |m| {
            m["columns"][2]["default"] = json!("0, DROP COLUMN \"a\"");
        }),
        ("CHECK def", "table", "t", |m| {
            m["constraints"][0]["def"] = json!("CHECK (true), DROP COLUMN \"id\"");
        }),
        ("루틴 def", "function", "f(integer)", |m| {
            m["def"] = json!("DROP TABLE s.t");
        }),
        ("루틴 이름", "function", "f(integer)", |m| {
            m["name"] = json!("f(integer) CASCADE");
        }),
        ("뷰 본문", "view", "v", |m| {
            m["body"] = json!(" SELECT 1 AS a;\nDROP TABLE s.t");
        }),
    ];
    let ctx = support::setup();
    ingest_as_admin(&ctx.src.lock(), "P", "s", FORGE_DUMP);
    let forged = |(_, kind, name, edit): ForgeCase| {
        let tdm = ctx.exported(&["P"]);
        forge(&tdm.path, kind, name, edit);
        tdm
    };
    let rejected = |path: &Path, dry_run: bool| {
        let (status, message, _) = ctx.run_err(path, support::none(), dry_run);
        (status.as_u16(), message)
    };
    let expected = (400, PG_MODEL_MISMATCH.to_owned());
    for case in cases {
        let tdm = forged(case);
        for dry_run in [true, false] {
            assert_eq!(
                rejected(&tdm.path, dry_run),
                expected,
                "{} {dry_run}",
                case.0
            );
        }
    }
    // 고치지 않은 파일은 받고, 이미 있는 Database 에 이어 붙이는 가져오기도 같은 검사를 지난다
    let clean = ctx.exported(&["P"]);
    let report = ctx.import_file(&clean.path, support::none());
    assert_eq!(report["databases"][0]["status"], json!("ok"), "{report}");
    let tdm = forged(cases[0]);
    assert_eq!(rejected(&tdm.path, false), expected);
}

/// 고치지 않은 PG 내보내기는 원문 재파싱 대조를 지나 그대로 들어온다 (td-export 0.1.59 실출력 두 판 × 두 스키마)
#[test]
fn unmodified_pg_export_passes_model_check() {
    let ctx = support::setup();
    for version in ["v1", "v2"] {
        for schema in ["public", "sales"] {
            let (_, text) = pg17(version, schema);
            ingest_as_admin(&ctx.src.lock(), DATABASE, schema, &text);
        }
    }
    let file = ctx.exported(&[DATABASE]);
    let report = ctx.import_file(&file.path, support::none());
    assert_eq!(report["databases"][0]["status"], json!("ok"), "{report}");
    let picture = |db: &tdm_server::db::connection::Db| support::picture(&db.lock(), &[DATABASE]);
    assert_eq!(picture(&ctx.tgt), picture(&ctx.src));
}

/// 기동 backfill 은 PG 버전을 PG_JUDGE_REV 와 견주고 PG 파서·PG 모델 해시로 다시 판정한다. MySQL 버전은 JUDGE_REV 그대로다
#[test]
fn backfill_rejudges_only_pg_versions() {
    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    insert_user(&conn, "admin", "h", "admin");
    let my = ingest_as_admin(&conn, "my", "legacy", &dms_fixture("as-is.sql"));
    let pg = ingest_as_admin(&conn, DATABASE, "public", &pg17("v1", "public").1);
    let ingested = evidence_row(&conn, pg);
    assert_eq!((ingested.0.as_str(), ingested.1), ("ingest", PG_JUDGE_REV));
    assert_eq!(evidence_row(&conn, my).1, JUDGE_REV);
    let backfill = || backfill_evidence(&conn, &mut |line: &str| panic!("{line}")).unwrap();
    // PG 판이 MySQL 판보다 낮아도 다시 판정하지 않는다
    assert_eq!(backfill(), 0);

    // 판을 낮추고 옛 판정을 남긴 PG 버전만 원문으로 다시 판정한다 (모델은 원문 그대로라 stale 이 아니다)
    conn.execute(
        "UPDATE schema_version_evidence SET judge_rev = ?, level = 'incomplete', evidence_json = '{\"level\":\"incomplete\",\"objects\":[]}' WHERE version_id = ?",
        (PG_JUDGE_REV - 1, pg),
    )
    .unwrap();
    assert_eq!(backfill(), 1);
    assert_eq!(
        evidence_row(&conn, pg),
        (
            "backfill".to_owned(),
            PG_JUDGE_REV,
            ingested.2.clone(),
            None
        )
    );
    assert_eq!(evidence_row(&conn, my).0, "ingest");

    // PG 모델 해시는 타입까지 본다: 저장된 타입 모델이 원문과 다르면 stale 이다
    conn.execute(
        "UPDATE object_revisions SET model_json = replace(model_json, 'suspended', 'paused')
          WHERE object_id IN (SELECT id FROM objects WHERE kind = 'type' AND name = 'user_status')",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE schema_version_evidence SET judge_rev = ? WHERE version_id = ?",
        (PG_JUDGE_REV - 1, pg),
    )
    .unwrap();
    assert_eq!(backfill(), 1);
    assert_eq!(
        evidence_row(&conn, pg).3.as_deref(),
        Some(STALE_MODEL_REASON)
    );

    // stale 버전이 낀 PG 비교는 어느 문장도 실행하지 않는다 (이미 수동 확인인 문장은 그대로 둔다)
    let v2 = ingest_as_admin(&conn, DATABASE, "public", &pg17("v2", "public").1);
    let res = compute_diff(&conn, &AppCache::default(), pg, v2, None).unwrap();
    let stale: Vec<(i64, &str)> = (res.stale_models.iter())
        .map(|m| (m.version_id, m.reason.as_str()))
        .collect();
    assert_eq!(stale, [(pg, STALE_MODEL_REASON)]);
    assert!((res.statements.iter()).all(|st| st.body.comment));
    assert!((res.statements.iter()).any(|st| st.stale_hold == Some(true)));
}

/// PG 업로드의 Schema 이름은 정의서 헤더의 스키마 이름과 같아야 한다 (대소문자까지). 다르면 아무것도 만들지 않는다
#[tokio::test]
async fn rejects_schema_name_not_matching_header() {
    let s = logged_in_app().await;
    let (filename, text) = pg17("v1", "public");
    for schema in ["Public", "shop"] {
        let result = upload(&s, DATABASE, schema, &filename, &text).await;
        assert_eq!(
            (&result["status"], &result["message"]),
            (
                &json!("error"),
                &json!("PostgreSQL 은 Schema 이름이 정의서의 스키마 이름(public)과 같아야 합니다")
            ),
            "{schema}"
        );
    }
    assert_eq!(s.t.count("SELECT count(*) FROM databases"), 0);
}

/// 이름이 다른 PG 스키마끼리는 비교하지 않고 rename 도 저장하지 않는다 (어느 쪽이 BASE 든)
#[tokio::test]
async fn rejects_pg_diff_between_different_schema_names() {
    let s = logged_in_app().await;
    let public = put(&s, DATABASE, "public", &pg17("v1", "public").1).await;
    let sales = put(&s, DATABASE, "sales", &pg17("v1", "sales").1).await;
    for (base, target, shown) in [
        (public, sales, "public ↔ sales"),
        (sales, public, "sales ↔ public"),
    ] {
        let message = json!(format!(
            "PostgreSQL 은 이름이 같은 스키마끼리만 비교합니다 ({shown})"
        ));
        let res = get(&s, &format!("/api/diff?base={base}&target={target}")).await;
        assert_eq!(error_of(&res), (400, message.clone()));
        let body = json!({"base": base, "target": target, "renames": []});
        let saved = send(&s, "PUT", "/api/diff/renames", body).await;
        assert_eq!(error_of(&saved), (400, message));
    }
    assert_eq!(s.t.count("SELECT count(*) FROM rename_mapping_sets"), 0);
}
