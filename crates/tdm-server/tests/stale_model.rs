//! stale-model.test.ts: 예전 파서로 저장된 모델의 재판정 (16회차 2). 기동 시 원문을 지금 파서로 다시 파싱한 모델과 저장 모델이 다르면 그 버전을
//! stale-model 로 표시하고, 그 버전이 BASE·TARGET 인 diff 의 실행 문장을 모두 수동 확인으로 돌린다
mod common;

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tdm_server::db::connection::{migrate, open_db};
use tdm_server::repos::evidence::JUDGE_REV;
use tdm_server::repos::versions::load_version;
use tdm_server::services::cache::AppCache;
use tdm_server::services::diff_service::compute_diff;
use tdm_server::services::evidence_backfill::{NO_SOURCE_STALE_REASON, backfill_evidence};
use tdm_server::services::ingest::{IngestInput, IngestStatus, ingest};

use common::{fixture, insert_user, int};

/// 공백이 든 테이블명 `Order Items`: td-export 0.1.52 이전 앱(bb5a7fb 등)의 MD 파서는 앵커를 따라 `order items` 로 저장했다
fn escapes_md() -> String {
    fixture("td-export-0152/escapes.md")
}

fn shop_sql() -> String {
    fixture("td-export-0152/shop.sql")
}

/// `SHOP_SQL.replace(/\/\* Table : big_paid \*\/\n[^\n]+\n/, '')`
fn shop_no_view() -> String {
    let shop = shop_sql();
    let head = "/* Table : big_paid */\n";
    let start = shop.find(head).unwrap();
    let body = start + head.len();
    let end = body + shop[body..].find('\n').unwrap() + 1;
    assert!(end > body + 1, "[^\\n]+ 는 한 글자 이상이다");
    format!("{}{}", &shop[..start], &shop[end..])
}

/// beforeEach 의 임시 폴더와 그 안의 `tdm.db`
fn temp_db() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix("tdm-stale-")
        .tempdir()
        .unwrap();
    let path = dir.path().join("tdm.db");
    (dir, path)
}

/// `ingest(db, {databaseName: 'db', schemaName, filename, text, userId})`
fn upload(conn: &Connection, schema_name: &str, filename: &str, text: &str, user_id: i64) -> i64 {
    let input = IngestInput {
        database_name: "db",
        schema_name,
        filename,
        text,
        user_id,
        ..IngestInput::default()
    };
    ingest(conn, &input).unwrap().version_id
}

/// 저장 모델을 옛 파서 결과 모양으로 바꾼다 (객체 이름·리비전 JSON). model_hash 는 그대로 둬 같은 원문 재업로드가 duplicate 로
/// 잘못 합쳐지지 않는지도 본다
fn to_old_model(conn: &Connection) {
    conn.execute_batch(
        "UPDATE objects SET name = 'order items' WHERE name = 'Order Items';
         UPDATE object_revisions SET model_json = replace(model_json, '\"name\":\"Order Items\"', '\"name\":\"order items\"');",
    )
    .unwrap();
}

/// 지금 앱으로 올린 뒤 저장 모델을 옛 모양으로 바꾸고 v6 DB(판정은 006 의 불완전 표시뿐)로 되돌린다
fn v6_db(path: &Path, uploads: &[(&str, &str, &str)]) -> Vec<i64> {
    let ids = {
        let db = open_db(path).unwrap();
        let conn = db.lock();
        let user_id = insert_user(&conn, "admin", "h", "admin");
        let ids = uploads
            .iter()
            .map(|(schema, filename, text)| upload(&conn, schema, filename, text, user_id))
            .collect();
        to_old_model(&conn);
        conn.execute_batch("DROP INDEX ux_databases_uid; ALTER TABLE databases DROP COLUMN uid; ALTER TABLE databases DROP COLUMN dialect; DROP TABLE schema_version_derivations; DROP TABLE schema_version_evidence; PRAGMA user_version = 5")
            .unwrap();
        ids
    };
    let raw = Connection::open(path).unwrap();
    raw.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    migrate(&raw, Some(6)).unwrap();
    ids
}

/// (version_id, stale 여부)
fn stale_rows(conn: &Connection) -> Vec<(i64, i64)> {
    let mut stmt = conn
        .prepare("SELECT version_id, stale_reason IS NOT NULL AS stale FROM schema_version_evidence ORDER BY version_id")
        .unwrap();
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    rows.map(Result::unwrap).collect()
}

fn stale_reason(conn: &Connection, id: i64) -> Option<String> {
    load_version(conn, id).unwrap().stale_reason
}

/// `runnable(db, base, target)`: 새 캐시로 계산한 diff 의 실행 문장 SQL
fn runnable(conn: &Connection, base: i64, target: i64) -> Vec<String> {
    let res = compute_diff(conn, &AppCache::default(), base, target, None).unwrap();
    res.statements
        .iter()
        .filter(|st| !st.body.comment)
        .map(|st| st.body.sql.clone())
        .collect()
}

// describe('예전 파서로 저장된 모델 (stale-model)')

/// v6 → 최신 업그레이드: 원문을 다시 파싱한 모델과 다르면 stale 로 표시하고, 같은 원문 재업로드와의 diff 는 실행 문장 0
#[test]
fn v6_upgrade_marks_models_differing_from_reparsed_source_as_stale() {
    let (_dir, path) = temp_db();
    let (md, shop) = (escapes_md(), shop_sql());
    let ids = v6_db(
        &path,
        &[("tdm_md", "escapes.md", &md), ("shop", "shop.sql", &shop)],
    );
    let [old, shop_id] = ids[..] else {
        panic!("{ids:?}")
    };
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(stale_rows(&conn), [(old, 1), (shop_id, 0)]);
    assert!(stale_reason(&conn, old).unwrap().contains("예전 파서"));
    assert_eq!(stale_reason(&conn, shop_id), None);
    // 같은 원문을 다시 올리면 지금 파서 모델로 새 버전이 된다 (stale 버전과 duplicate 로 합치지 않는다)
    let input = IngestInput {
        database_name: "db",
        schema_name: "tdm_md",
        filename: "escapes.md",
        text: &md,
        user_id: 1,
        ..IngestInput::default()
    };
    let again = ingest(&conn, &input).unwrap();
    assert_eq!(again.status, IngestStatus::Ok);
    assert_eq!(stale_reason(&conn, again.version_id), None);
    // 판정을 고치기 전: 역방향(새 → stale) 비교에서 CREATE `order items`·DROP `Order Items` 가 실행 문장이었다
    for (base, target) in [(again.version_id, old), (old, again.version_id)] {
        let res = compute_diff(&conn, &AppCache::default(), base, target, None).unwrap();
        assert!(!res.statements.is_empty(), "{base}→{target}");
        assert_eq!(
            runnable(&conn, base, target),
            Vec::<String>::new(),
            "{base}→{target}"
        );
        assert!(res.statements.iter().all(|st| st.stale_hold == Some(true)));
        let stale: Vec<i64> = res.stale_models.iter().map(|m| m.version_id).collect();
        assert_eq!(stale, [old]);
        assert!(res.ddl.contains("예전 파서"));
    }
}

/// 이미 v7 로 올린 DB(15회차 재판정이 stale 모델을 complete 로 올린 DB)도 다시 판정한다 — 다시 열면 할 일이 없다
#[test]
fn v7_db_with_stale_model_judged_complete_is_judged_again() {
    let (_dir, path) = temp_db();
    let version_id = {
        let db = open_db(&path).unwrap();
        let conn = db.lock();
        let user_id = insert_user(&conn, "admin", "h", "admin");
        let id = upload(&conn, "tdm_md", "escapes.md", &escapes_md(), user_id);
        to_old_model(&conn);
        conn.execute_batch("UPDATE schema_version_evidence SET judged_by = 'backfill'; ALTER TABLE schema_version_evidence DROP COLUMN judge_rev; ALTER TABLE schema_version_evidence DROP COLUMN stale_reason; DROP INDEX ux_databases_uid; ALTER TABLE databases DROP COLUMN uid; ALTER TABLE databases DROP COLUMN dialect; DROP TABLE schema_version_derivations; PRAGMA user_version = 7")
            .unwrap();
        id
    };
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(stale_rows(&conn), [(version_id, 1)]);
    assert_eq!(backfill_evidence(&conn, &mut |_| {}).unwrap(), 0);
}

/// 원문이 없는 버전은 낮은 판의 complete 판정이 남아 있어도 stale(원문 없음)로 다시 판정하고, 그 버전이 낀 diff 는 실행 문장 0.
/// 17회차 1: 16회차 앱(판 1)은 원문 없는 버전의 stale 판정을 건너뛰어 complete 판정이 남았다 — 옛 모델 역방향 diff 에 CREATE/DROP
#[test]
fn source_less_version_is_rejudged_stale_despite_low_rev_complete() {
    let (_dir, path) = temp_db();
    let (a, b) = {
        let db = open_db(&path).unwrap();
        let conn = db.lock();
        let user_id = insert_user(&conn, "admin", "h", "admin");
        let a = upload(&conn, "shop", "shop.sql", &shop_sql(), user_id);
        let b = upload(&conn, "shop", "shop.sql", &shop_no_view(), user_id);
        conn.execute(
            "DELETE FROM schema_version_sources WHERE version_id = ?",
            [b],
        )
        .unwrap();
        conn.execute(
            "UPDATE schema_version_evidence SET judged_by = 'backfill', judge_rev = ?, stale_reason = NULL",
            [JUDGE_REV - 1],
        )
        .unwrap();
        (a, b)
    };
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(stale_rows(&conn), [(a, 0), (b, 1)]);
    let detail = load_version(&conn, b).unwrap();
    assert_eq!(detail.stale_reason.as_deref(), Some(NO_SOURCE_STALE_REASON));
    assert_eq!(detail.model["evidence"]["level"], "unknown");
    for (base, target) in [(a, b), (b, a)] {
        let res = compute_diff(&conn, &AppCache::default(), base, target, None).unwrap();
        assert!(!res.statements.is_empty());
        let stale: Vec<(i64, &str)> = res
            .stale_models
            .iter()
            .map(|m| (m.version_id, m.reason.as_str()))
            .collect();
        assert_eq!(stale, [(b, NO_SOURCE_STALE_REASON)]);
        assert_eq!(runnable(&conn, base, target), Vec::<String>::new());
    }
    // 역방향(b → a)의 CREATE VIEW 는 부재 기반이 아니어도 stale 이라 보류한다
    let reverse = compute_diff(&conn, &AppCache::default(), b, a, None).unwrap();
    let held: Vec<(bool, Option<bool>)> = reverse
        .statements
        .iter()
        .map(|st| (st.body.comment, st.stale_hold))
        .collect();
    assert_eq!(held, [(true, Some(true))]);
    assert_eq!(backfill_evidence(&conn, &mut |_| {}).unwrap(), 0);
}

/// 저장 모델 JSON 이 손상된 버전은 기동을 막지 않고 stale 로 표시한다 (17회차 6)
#[test]
fn corrupted_model_json_does_not_block_startup_and_is_stale() {
    let (_dir, path) = temp_db();
    let a = {
        let db = open_db(&path).unwrap();
        let conn = db.lock();
        let user_id = insert_user(&conn, "admin", "h", "admin");
        let a = upload(&conn, "shop", "shop.sql", &shop_sql(), user_id);
        conn.execute(
            "UPDATE object_revisions SET model_json = '{broken' WHERE id = (SELECT min(revision_id) FROM version_objects WHERE version_id = ?)",
            [a],
        )
        .unwrap();
        conn.execute(
            "UPDATE schema_version_evidence SET judge_rev = ?",
            [JUDGE_REV - 1],
        )
        .unwrap();
        a
    };
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(stale_rows(&conn), [(a, 1)]);
    let reason: String = conn
        .query_row(
            "SELECT stale_reason FROM schema_version_evidence WHERE version_id = ?",
            [a],
            |row| row.get(0),
        )
        .unwrap();
    assert!(reason.contains("저장된 모델을 읽지 못해"), "{reason}");
    // TS 는 console.warn 을 가로챈다. open_db 의 경고는 stderr 로 가므로, 판을 다시 낮춰 같은 판정의 경고를 모은다
    conn.execute(
        "UPDATE schema_version_evidence SET judge_rev = ?",
        [JUDGE_REV - 1],
    )
    .unwrap();
    let mut warnings: Vec<String> = Vec::new();
    let judged = backfill_evidence(&conn, &mut |line| warnings.push(line.to_owned())).unwrap();
    assert_eq!(judged, 1);
    assert!(
        warnings.iter().any(|w| w.contains(&format!("버전 {a}"))),
        "{warnings:?}"
    );
}

/// 지금 앱으로 올린 버전은 stale 이 아니고 다시 판정하지 않는다
#[test]
fn versions_uploaded_by_this_app_are_not_stale_or_rejudged() {
    let (_dir, path) = temp_db();
    let (a, b) = {
        let db = open_db(&path).unwrap();
        let conn = db.lock();
        let user_id = insert_user(&conn, "admin", "h", "admin");
        let a = upload(&conn, "shop", "shop.sql", &shop_sql(), user_id);
        let b = upload(&conn, "shop", "shop.sql", &shop_no_view(), user_id);
        (a, b)
    };
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(backfill_evidence(&conn, &mut |_| {}).unwrap(), 0);
    assert_eq!(stale_rows(&conn), [(a, 0), (b, 0)]);
    let res = compute_diff(&conn, &AppCache::default(), a, b, None).unwrap();
    assert!(res.stale_models.is_empty());
    assert_eq!(runnable(&conn, a, b), ["DROP VIEW `big_paid`"]);
    assert_eq!(
        int(
            &conn,
            "SELECT count(*) AS n FROM schema_version_evidence WHERE judge_rev < 1"
        ),
        0
    );
}
