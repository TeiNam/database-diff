//! transfer-merge.test.ts: 받은 파일의 Database 를 대상의 같은 uid Database 에 이어 붙인다 (이력 접두 비교)
mod common;

use std::fs;
use std::sync::LazyLock;

use common::{all, derive_version, fixture, insert_user};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use tdm_server::app::ApiError;
use tdm_server::db::connection::{Db, open_db, with_tx};
use tdm_server::repos::catalog::create_database;
use tdm_server::repos::derivations::load_derivation;
use tdm_server::repos::objects::object_history;
use tdm_server::repos::versions::{delete_version, get_source, list_versions, load_version};
use tdm_server::services::ingest::{IngestInput, IngestResult, IngestStatus, ingest};
use tdm_server::services::transfer::bundle::{Bundle, open_bundle};
use tdm_server::services::transfer::export::export_databases;
use tdm_server::services::transfer::merge::{
    MergeIds, SchemaMergeReport, check_database, merge_database,
};
use tdm_server::time::now_ms;
use tempfile::TempDir;

/// td-export 0.1.52 출력 (테이블 2·뷰 2·함수 tax·프로시저 mark_paid). 세율만 바꿔 버전마다 다른 원문을 만든다 — tax 만 바뀐다
static SHOP: LazyLock<String> = LazyLock::new(|| fixture("td-export-0152/shop.sql"));
const TABLES: [&str; 8] = [
    "schemas",
    "schema_versions",
    "schema_version_sources",
    "schema_version_evidence",
    "schema_version_derivations",
    "objects",
    "object_revisions",
    "version_objects",
];
const ALTER: &str = "ALTER TABLE orders ADD COLUMN memo TEXT;";

fn shop(rate: &str) -> String {
    shop_fn(rate, "tax")
}

fn shop_fn(rate: &str, function: &str) -> String {
    SHOP.replacen("RETURN a * 0.1;", &format!("RETURN a * {rate};"), 1)
        .replacen("FUNCTION `tax`", &format!("FUNCTION `{function}`"), 1)
}

/// ALTER(`ADD COLUMN memo`)를 적용한 덤프 — derive_version 이 그 결과로 저장한다
fn with_memo(text: &str) -> String {
    text.replacen("  `note` text,\n", "  `note` text,\n  `memo` text,\n", 1)
}

/// 받은 파일(임시 파일)과 그것을 연 bundle. 연결을 먼저 닫고 폴더를 지운다 (필드 순서)
struct Received {
    bundle: Bundle,
    _dir: TempDir,
}

/// 원본(내보내는 쪽)의 Database app 과, 같은 uid 의 Database 행만 미리 만든 대상(Task 6 이 만드는 행).
/// 대상에는 다른 Database 를 먼저 올려 두어 id 가 원본과 어긋나게 한다. 대상 계정: root(id 1, 가져온 사람)·admin(id 2)
struct Ctx {
    src: Db,
    tgt: Db,
    app_id: i64,
    ids: MergeIds,
}

fn ingest_into(conn: &Connection, schema_name: &str, text: &str, user_id: i64) -> IngestResult {
    let filename = format!("{schema_name}.sql");
    let input = IngestInput {
        database_name: "app",
        schema_name,
        filename: &filename,
        text,
        user_id,
        ..IngestInput::default()
    };
    ingest(conn, &input).unwrap()
}

fn setup() -> Ctx {
    let src = open_db(":memory:").unwrap();
    let tgt = open_db(":memory:").unwrap();
    let (app_id, ids) = {
        let (s, t) = (src.lock(), tgt.lock());
        insert_user(&s, "admin", "h", "admin");
        insert_user(&t, "root", "h", "admin");
        insert_user(&t, "admin", "h", "admin");
        let other = IngestInput {
            database_name: "other",
            schema_name: "misc",
            filename: "misc.sql",
            text: &shop("0.9"),
            user_id: 1,
            ..IngestInput::default()
        };
        ingest(&t, &other).unwrap();
        let app = create_database(&s, "app", None).unwrap();
        let uid: String = s
            .query_row("SELECT uid FROM databases WHERE id = ?", [app.id], |r| {
                r.get(0)
            })
            .unwrap();
        t.execute(
            "INSERT INTO databases (uid, name, created_at) VALUES (?, ?, ?)",
            (&uid, "app", &app.created_at),
        )
        .unwrap();
        let ids = MergeIds {
            bundle_db_id: app.id,
            target_db_id: t.last_insert_rowid(),
        };
        (app.id, ids)
    };
    Ctx {
        src,
        tgt,
        app_id,
        ids,
    }
}

impl Ctx {
    fn put(&self, text: &str) -> IngestResult {
        ingest_into(&self.src.lock(), "shop", text, 1)
    }

    fn exported(&self) -> Received {
        let data = export_databases(&self.src.lock(), &[self.app_id], now_ms())
            .unwrap()
            .data;
        let dir = TempDir::with_prefix("tdm-merge-test-").unwrap();
        let path = dir.path().join("in.tdm");
        fs::write(&path, data).unwrap();
        let bundle = open_bundle(&path).unwrap();
        Received { bundle, _dir: dir }
    }

    /// Task 6 처럼 트랜잭션 안에서 붙인다. userIdFor 를 감싸 부른 이름을 모은다 (vi.fn(ctx.byName))
    fn merge_recording(&self, received: &Received) -> (Value, Vec<String>) {
        let tgt = self.tgt.lock();
        let mut calls = Vec::new();
        let mut user_id_for = |username: &str| {
            calls.push(username.to_owned());
            by_name(&tgt, username)
        };
        let reports = with_tx(&tgt, || -> Result<_, ApiError> {
            merge_database(&tgt, &received.bundle.conn, self.ids, &mut user_id_for)
        })
        .unwrap();
        (reports_json(&reports), calls)
    }

    fn merge(&self, received: &Received) -> Value {
        self.merge_recording(received).0
    }

    fn check(&self, received: &Received) -> Value {
        let reports = check_database(&self.tgt.lock(), &received.bundle.conn, self.ids).unwrap();
        reports_json(&reports)
    }
}

/// 같은 이름 계정이 없으면 가져온 사람(root) — Task 6 의 userIdFor 를 흉내 낸다
fn by_name(tgt: &Connection, username: &str) -> rusqlite::Result<i64> {
    let id = tgt
        .query_row("SELECT id FROM users WHERE username = ?", [username], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(id.unwrap_or(1))
}

fn reports_json(reports: &[SchemaMergeReport]) -> Value {
    reports.iter().map(SchemaMergeReport::to_json).collect()
}

fn schema_id_of(conn: &Connection, schema_name: &str) -> i64 {
    conn.query_row(
        "SELECT s.id FROM schemas s JOIN databases d ON d.id = s.database_id WHERE d.name = 'app' AND s.name = ?",
        [schema_name],
        |r| r.get(0),
    )
    .unwrap()
}

fn version_id_of(conn: &Connection, version_no: i64) -> i64 {
    conn.query_row(
        "SELECT id FROM schema_versions WHERE schema_id = ? AND version_no = ?",
        (schema_id_of(conn, "shop"), version_no),
        |r| r.get(0),
    )
    .unwrap()
}

fn one(conn: &Connection, sql: &str, id: i64) -> Value {
    let mut stmt = conn.prepare(sql).unwrap();
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    stmt.query_row([id], |row| {
        let mut object = serde_json::Map::new();
        for (i, name) in names.iter().enumerate() {
            let value = match row.get_ref(i)? {
                rusqlite::types::ValueRef::Null => Value::Null,
                rusqlite::types::ValueRef::Integer(n) => n.into(),
                rusqlite::types::ValueRef::Real(x) => x.into(),
                rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into(),
                rusqlite::types::ValueRef::Blob(b) => b.into(),
            };
            object.insert(name.clone(), value);
        }
        Ok(Value::Object(object))
    })
    .optional()
    .unwrap()
    .unwrap_or(Value::Null)
}

fn without(mut value: Value, keys: &[&str]) -> Value {
    if let Value::Object(map) = &mut value {
        for key in keys {
            map.remove(*key);
        }
    }
    value
}

/// 인스턴스마다 다른 id 를 뺀 Schema 이력: 목록 메타·원문·해시·모델·객체 리비전 번호·증거 행
fn history(conn: &Connection, schema_name: &str) -> Value {
    let versions = list_versions(conn, schema_id_of(conn, schema_name)).unwrap();
    versions
        .iter()
        .map(|v| {
            let id = v.meta.id;
            let detail = load_version(conn, id).unwrap();
            let objects: Vec<Value> = detail
                .objects
                .iter()
                .map(|o| json!({"kind": o.kind, "name": o.name, "revisionNo": o.revision_no}))
                .collect();
            json!({
                "meta": without(v.to_json(), &["id", "schemaId", "databaseId"]),
                "hashes": one(conn, "SELECT source_sha256, model_hash FROM schema_versions WHERE id = ?", id),
                "source": get_source(conn, id).unwrap().text,
                "model": detail.model,
                "objects": objects,
                "evidence": one(conn, "SELECT level, evidence_json, judged_by, judge_rev, stale_reason FROM schema_version_evidence WHERE version_id = ?", id),
            })
        })
        .collect()
}

/// 다음 번호 카운터 (Schema 의 버전 번호, 객체의 리비전 번호)
fn counters(conn: &Connection) -> Value {
    let schema_id = schema_id_of(conn, "shop");
    let objects = all(
        conn,
        &format!(
            "SELECT kind, name, next_revision_no FROM objects WHERE schema_id = {schema_id} ORDER BY kind, name"
        ),
    );
    json!({
        "versions": one(conn, "SELECT next_version_no FROM schemas WHERE id = ?", schema_id),
        "objects": objects,
    })
}

/// 대상의 모든 이력 행 (아무것도 쓰지 않았는지 확인)
fn snapshot(conn: &Connection) -> Value {
    TABLES
        .iter()
        .map(|t| {
            (
                t.to_string(),
                all(conn, &format!("SELECT * FROM {t} ORDER BY rowid")),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// 버전의 객체 이름 → 대상 리비전 id
fn revision_ids_of(conn: &Connection, version_no: i64) -> serde_json::Map<String, Value> {
    let rows = all(
        conn,
        &format!(
            "SELECT o.name, vo.revision_id FROM version_objects vo JOIN objects o ON o.id = vo.object_id WHERE vo.version_id = {}",
            version_id_of(conn, version_no)
        ),
    );
    rows.as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap().to_owned(),
                r["revision_id"].clone(),
            )
        })
        .collect()
}

fn ingest_target(ctx: &Ctx, text: &str, user_id: i64) -> IngestResult {
    ingest_into(&ctx.tgt.lock(), "shop", text, user_id)
}

fn report(status: &str, added: Value) -> Value {
    json!([{"schemaName": "shop", "status": status, "addedVersions": added}])
}

fn rejected(reason: &str) -> Value {
    json!({"schemaName": "shop", "status": "rejected", "addedVersions": [], "reason": reason})
}

// describe('Database 병합')

/// 빈 대상에 Schema 를 통째로 만든다
#[test]
fn creates_the_whole_schema_on_an_empty_target() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.put(&shop("0.2"));
    assert_eq!(ctx.merge(&ctx.exported()), report("created", json!([1, 2])));
    let (s, t) = (ctx.src.lock(), ctx.tgt.lock());
    assert_eq!(history(&t, "shop"), history(&s, "shop"));
    assert_eq!(counters(&t), counters(&s));
}

/// 앞부분이 같으면 새 버전만 붙인다
#[test]
fn appends_only_new_versions_when_the_head_matches() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.put(&shop("0.2"));
    ctx.merge(&ctx.exported());
    let v2 = revision_ids_of(&ctx.tgt.lock(), 2);
    ctx.put(&shop("0.3"));
    ctx.put(&shop("0.4"));
    let received = ctx.exported();
    let appended = report("appended", json!([3, 4]));
    assert_eq!(ctx.check(&received), appended);
    assert_eq!(ctx.merge(&received), appended);
    let (s, t) = (ctx.src.lock(), ctx.tgt.lock());
    assert_eq!(history(&t, "shop"), history(&s, "shop"));
    assert_eq!(counters(&t), counters(&s));
    // 바뀌지 않은 객체(tax 밖)는 대상 v2 의 리비전 id 를 그대로 쓴다
    let mut unchanged = v2.clone();
    let tax2 = unchanged.remove("tax");
    let mut kept = revision_ids_of(&t, 4);
    let tax4 = kept.remove("tax");
    assert_eq!(kept, unchanged);
    assert_ne!(tax4, tax2);
}

/// 같으면 up-to-date
#[test]
fn same_history_is_up_to_date() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.put(&shop("0.2"));
    let received = ctx.exported();
    ctx.merge(&received);
    let before = snapshot(&ctx.tgt.lock());
    assert_eq!(ctx.merge(&received), report("up-to-date", json!([])));
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
}

/// 파일이 대상보다 뒤처졌으면 up-to-date 이고 아무것도 쓰지 않는다
#[test]
fn file_behind_the_target_is_up_to_date_and_writes_nothing() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.put(&shop("0.2"));
    let old = ctx.exported();
    ctx.merge(&old);
    ingest_target(&ctx, &shop("0.3"), 1); // 대상에만 올린 v3
    let before = snapshot(&ctx.tgt.lock());
    assert_eq!(ctx.merge(&old), report("up-to-date", json!([])));
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
}

/// 파일 Schema 에 버전이 없으면 대상이 있어도 up-to-date
#[test]
fn file_schema_without_versions_is_up_to_date() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.merge(&ctx.exported());
    {
        let s = ctx.src.lock();
        delete_version(&s, version_id_of(&s, 1)).unwrap(); // 원본은 하나뿐인 버전을 지워 빈 Schema 가 됐다
    }
    let before = snapshot(&ctx.tgt.lock());
    assert_eq!(ctx.merge(&ctx.exported()), report("up-to-date", json!([])));
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
}

/// 같은 번호에 다른 해시면 갈라짐으로 거부한다
#[test]
fn same_number_with_another_hash_is_rejected_as_diverged() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.merge(&ctx.exported());
    ingest_target(&ctx, &shop("0.2"), 1); // 대상 v2
    ctx.put(&shop("0.3")); // 원본 v2 (다른 원문)
    let before = snapshot(&ctx.tgt.lock());
    assert_eq!(
        ctx.merge(&ctx.exported()),
        json!([rejected(
            "`shop` 의 v2 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요"
        )])
    );
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
}

/// 대상에만 있는 버전이 있으면 거부하고 아무것도 쓰지 않는다
#[test]
fn target_only_versions_are_rejected_and_nothing_is_written() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.put(&shop("0.2"));
    ctx.merge(&ctx.exported());
    ingest_target(&ctx, &shop("0.5"), 1); // 대상 v3
    let v3 = ctx.put(&shop("0.3")).version_id;
    delete_version(&ctx.src.lock(), v3).unwrap(); // 원본은 v3 을 지우고 v4 를 올렸다
    ctx.put(&shop("0.4"));
    ingest_into(&ctx.src.lock(), "extra", &shop("0.1"), 1); // 같은 파일의 다른 Schema 도 쓰지 않는다
    let before = snapshot(&ctx.tgt.lock());
    assert_eq!(
        ctx.merge(&ctx.exported()),
        json!([
            {"schemaName": "extra", "status": "created", "addedVersions": [1]},
            rejected("`shop` 의 v3 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요"),
        ])
    );
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
}

// describe('대상에서 버전을 지웠으면 거부한다')

/// 원본 v1~v3 을 대상에 만든 뒤 대상에서 version_no 를 지우고 같은 파일을 다시 붙인다
fn merge_after_target_deletes(version_no: i64) -> Value {
    let ctx = setup();
    for rate in ["0.1", "0.2", "0.3"] {
        ctx.put(&shop(rate));
    }
    let received = ctx.exported();
    ctx.merge(&received);
    {
        let t = ctx.tgt.lock();
        delete_version(&t, version_id_of(&t, version_no)).unwrap();
    }
    let before = snapshot(&ctx.tgt.lock());
    let report = ctx.merge(&received);
    assert_eq!(snapshot(&ctx.tgt.lock()), before);
    report
}

/// 맨 뒤 버전: 지운 번호를 되살리지 않는다
#[test]
fn last_version_deleted_number_is_not_resurrected() {
    assert_eq!(
        merge_after_target_deletes(3),
        json!([rejected(
            "`shop` 에서 지운 버전 v3 을 되살리지 않습니다 — 덮어쓰기로 가져오세요"
        )])
    );
}

/// 중간 버전: 처음 어긋난 번호부터 갈라졌다
#[test]
fn middle_version_diverges_from_the_first_mismatch() {
    assert_eq!(
        merge_after_target_deletes(2),
        json!([rejected(
            "`shop` 의 v2 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요"
        )])
    );
}

/// 루틴은 대소문자만 다른 이름을 같은 객체로 붙인다
#[test]
fn routines_differing_only_in_case_are_the_same_object() {
    let ctx = setup();
    // 두 인스턴스가 같은 v2 원문을 따로 올렸다. 대상은 지운 v1 에서 GetUser 로 처음 적어 객체 이름이 GetUser, 원본은 v2 에서 처음 생겨 getuser 다
    let t1 = ingest_target(&ctx, &shop_fn("0.1", "GetUser"), 1);
    ingest_target(&ctx, &shop_fn("0.2", "getuser"), 2);
    delete_version(&ctx.tgt.lock(), t1.version_id).unwrap();
    let s1 = ctx.put(&shop("0.1")).version_id;
    delete_version(&ctx.src.lock(), s1).unwrap();
    ctx.put(&shop_fn("0.2", "getuser"));
    ctx.put(&shop_fn("0.3", "getuser"));
    assert_eq!(ctx.merge(&ctx.exported()), report("appended", json!([3])));
    let t = ctx.tgt.lock();
    let functions = all(
        &t,
        &format!(
            "SELECT id, name FROM objects WHERE schema_id = {} AND kind = 'function'",
            schema_id_of(&t, "shop")
        ),
    );
    let names: Vec<&Value> = functions
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["name"])
        .collect();
    assert_eq!(names, [&json!("GetUser")]);
    let history = object_history(&t, functions[0]["id"].as_i64().unwrap()).unwrap();
    let revisions: Vec<Value> = history["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!([r["revisionNo"], r["firstVersion"]["versionNo"]]))
        .collect();
    assert_eq!(revisions, [json!([2, 2]), json!([3, 3])]);
    let model = load_version(&t, version_id_of(&t, 3)).unwrap().model;
    let function = model["routines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "function")
        .map(|r| r["name"].clone());
    assert_eq!(function, Some(json!("getuser")));
}

/// A→B→A 이력의 리비전을 원본처럼 보존한다
#[test]
fn a_b_a_history_keeps_revisions_like_the_source() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.merge(&ctx.exported());
    ctx.put(&shop("0.2"));
    ctx.put(&shop("0.1"));
    assert_eq!(
        ctx.merge(&ctx.exported()),
        report("appended", json!([2, 3]))
    );
    let tax_revisions = |conn: &Connection| -> Value {
        let tax: i64 = conn
            .query_row(
                "SELECT id FROM objects WHERE schema_id = ? AND name = 'tax'",
                [schema_id_of(conn, "shop")],
                |r| r.get(0),
            )
            .unwrap();
        let history = object_history(conn, tax).unwrap();
        history["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| json!([r["revisionNo"], r["firstVersion"]["versionNo"]]))
            .collect()
    };
    let (s, t) = (ctx.src.lock(), ctx.tgt.lock());
    assert_eq!(tax_revisions(&t), json!([[1, 1], [2, 2], [3, 3]]));
    assert_eq!(tax_revisions(&t), tax_revisions(&s));
    assert_eq!(history(&t, "shop"), history(&s, "shop"));
}

/// 파일의 다음 번호가 들어 있는 번호보다 작아도 대상 번호가 겹치지 않는다
#[test]
fn bundle_counters_below_contained_numbers_do_not_collide() {
    let ctx = setup();
    ctx.put(&shop("0.1"));
    ctx.put(&shop("0.2"));
    let received = ctx.exported();
    received
        .bundle
        .conn
        .execute_batch(
            "UPDATE schemas SET next_version_no = 1; UPDATE objects SET next_revision_no = 1",
        )
        .unwrap();
    ctx.merge(&received);
    assert_eq!(counters(&ctx.tgt.lock()), counters(&ctx.src.lock()));
    let next = ingest_target(&ctx, &shop("0.3"), 1);
    assert_eq!((next.status, next.version_no), (IngestStatus::Ok, 3));
}

/// 업로더는 같은 이름 계정, 없으면 가져온 사람
#[test]
fn uploader_is_the_same_named_account_or_the_importer() {
    let ctx = setup();
    let bob = insert_user(&ctx.src.lock(), "bob", "h", "dba");
    ctx.put(&shop("0.1"));
    ingest_into(&ctx.src.lock(), "shop", &shop("0.2"), bob);
    let (_, calls) = ctx.merge_recording(&ctx.exported());
    assert_eq!(calls, ["admin", "bob"]);
    let t = ctx.tgt.lock();
    let uploaders: Vec<Value> = list_versions(&t, schema_id_of(&t, "shop"))
        .unwrap()
        .iter()
        .map(|v| json!([v.meta.version_no, v.meta.uploaded_by]))
        .collect();
    assert_eq!(uploaders, [json!([2, "root"]), json!([1, "admin"])]);
}

// describe('파생 버전')

fn derivation_json(conn: &Connection, version_id: i64) -> Value {
    load_derivation(conn, version_id)
        .unwrap()
        .map_or(Value::Null, |d| d.to_json())
}

/// 파생 버전의 기준 버전을 다시 잇는다
#[test]
fn derived_version_relinks_its_base_version() {
    let ctx = setup();
    let v1 = ctx.put(&shop("0.1"));
    let v2 = derive_version(
        &ctx.src.lock(),
        v1.version_id,
        &with_memo(&shop("0.1")),
        ALTER,
    );
    ctx.merge(&ctx.exported());
    let (s, t) = (ctx.src.lock(), ctx.tgt.lock());
    let target = version_id_of(&t, 1);
    assert_ne!(target, v1.version_id); // 대상 id 가 원본과 다를 때만 재매핑을 확인할 수 있다
    let mut expected = derivation_json(&s, v2.version_id);
    expected["baseVersionId"] = target.into();
    assert_eq!(derivation_json(&t, version_id_of(&t, 2)), expected);
    assert_eq!(history(&t, "shop"), history(&s, "shop"));
}

/// 기준 버전이 파일에 없으면 NULL 로 둔다
#[test]
fn base_version_missing_from_the_file_becomes_null() {
    let ctx = setup();
    let v1 = ctx.put(&shop("0.1"));
    let v2 = derive_version(
        &ctx.src.lock(),
        v1.version_id,
        &with_memo(&shop("0.1")),
        ALTER,
    );
    delete_version(&ctx.src.lock(), v1.version_id).unwrap();
    ctx.merge(&ctx.exported());
    let (s, t) = (ctx.src.lock(), ctx.tgt.lock());
    let mut expected = derivation_json(&s, v2.version_id);
    expected["baseVersionId"] = Value::Null;
    assert_eq!(derivation_json(&t, version_id_of(&t, 2)), expected);
}
