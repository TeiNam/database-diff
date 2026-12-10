//! evidence.test.ts: TARGET 완전성 증거 저장·재판정 (15회차 1). 007 이전에 올린 버전은 기동 시 원문으로 다시 판정한다.
//! 끝의 골든 G1 경우는 TS 대응이 없다
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::json;
use tdm_core::ddl::generate_ddl;
use tdm_core::diff::diff_schemas;
use tdm_core::js::js_trim_start;
use tdm_core::model::SchemaModel;
use tdm_server::db::connection::{migrate, open_db};
use tdm_server::repos::evidence::JUDGE_REV;
use tdm_server::repos::versions::{list_versions, load_version};
use tdm_server::services::evidence_backfill::{NO_SOURCE_STALE_REASON, backfill_evidence};
use tdm_server::services::ingest::{IngestInput, ingest};

use common::{all, fixture, insert_user, int};

fn sample_0130() -> String {
    fixture("td-export-0130/sample-app.sql")
}

fn shop_0152() -> String {
    fixture("td-export-0152/shop.sql")
}

/// `SHOP_0152.replace(/\/\* Table : big_paid \*\/\n[^\n]+\n/, '')`: 뷰 big_paid 의 두 줄(머리 주석과 정의)을 뺀다
fn shop_no_view() -> String {
    let shop = shop_0152();
    let start = shop.find("/* Table : big_paid */\n").unwrap();
    let head = start + "/* Table : big_paid */\n".len();
    let end = head + shop[head..].find('\n').unwrap() + 1;
    assert!(end > head + 1, "[^\\n]+ 는 한 글자 이상이다");
    format!("{}{}", &shop[..start], &shop[end..])
}

/// `/\bDROP\s+(TABLE|VIEW|FUNCTION|PROCEDURE|COLUMN|PARTITION)\b/i.test(sql)`
fn is_destructive(sql: &str) -> bool {
    const KEYWORDS: [&str; 6] = [
        "TABLE",
        "VIEW",
        "FUNCTION",
        "PROCEDURE",
        "COLUMN",
        "PARTITION",
    ];
    let upper = sql.to_ascii_uppercase();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    upper.match_indices("DROP").any(|(i, _)| {
        let starts_word = i == 0 || !is_word(upper.as_bytes()[i - 1]);
        let rest = &upper[i + "DROP".len()..];
        let after = js_trim_start(rest);
        starts_word
            && after.len() < rest.len()
            && KEYWORDS.iter().any(|k| {
                after
                    .strip_prefix(k)
                    .is_some_and(|tail| tail.bytes().next().is_none_or(|b| !is_word(b)))
            })
    })
}

/// `runnableDrops(base, target)`: 실행 문장 가운데 파괴적인 것
fn runnable_drops(base: &SchemaModel, target: &SchemaModel) -> Vec<String> {
    let statements = generate_ddl(&diff_schemas(base, target, &[])).unwrap();
    statements
        .into_iter()
        .filter(|s| !s.body.comment && is_destructive(&s.body.sql))
        .map(|s| s.body.sql)
        .collect()
}

fn evidence_rows(conn: &Connection) -> serde_json::Value {
    all(
        conn,
        "SELECT version_id, level, judged_by FROM schema_version_evidence ORDER BY version_id",
    )
}

fn model(conn: &Connection, id: i64) -> SchemaModel {
    serde_json::from_value(load_version(conn, id).unwrap().model).unwrap()
}

/// beforeEach 의 임시 폴더와 그 안의 `tdm.db`
fn temp_db() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix("tdm-evidence-")
        .tempdir()
        .unwrap();
    let path = dir.path().join("tdm.db");
    (dir, path)
}

/// 지금 앱으로 올린 뒤 증거 표(007)·파생 표(009)·databases.uid(010)·databases.dialect(011)를 지우고 user_version 을 5 로 내려, 006 이전 앱이 남긴 DB 처럼 만든다
fn v5_db(path: &Path, uploads: &[(&str, &str)]) -> Vec<i64> {
    let db = open_db(path).unwrap();
    let conn = db.lock();
    let user_id = insert_user(&conn, "admin", "h", "admin");
    let ids = uploads
        .iter()
        .map(|(schema, text)| {
            let filename = format!("{schema}.sql");
            let input = IngestInput {
                database_name: "db",
                schema_name: schema,
                filename: &filename,
                text,
                user_id,
                ..IngestInput::default()
            };
            ingest(&conn, &input).unwrap().version_id
        })
        .collect();
    conn.execute_batch("DROP INDEX ux_databases_uid; ALTER TABLE databases DROP COLUMN uid; ALTER TABLE databases DROP COLUMN dialect; DROP TABLE schema_version_derivations; DROP TABLE schema_version_evidence; PRAGMA user_version = 5")
        .unwrap();
    ids
}

// describe('기동 시 재판정 (006 이전 버전)')

/// v5 DB 의 잘린 0.1.30·0.1.15·완전 0.1.52 를 원문으로 판정하고, 판정대로 DROP 을 막거나 실행한다
#[test]
fn v5_versions_are_judged_from_source_and_drops_follow_the_verdict() {
    let (_dir, path) = temp_db();
    let full = sample_0130();
    let cut = {
        let at = full.find("CREATE TABLE `chat_history`").unwrap();
        // JS 의 +80 은 UTF-16 단위다. 이 자리 뒤 80 글자는 ASCII 라 바이트로 자른다
        assert!(full[at..at + 80].is_ascii());
        full[..at + 80].to_owned()
    };
    let (v0115, shop, no_view) = (
        fixture("td-export-0115/sample-app.sql"),
        shop_0152(),
        shop_no_view(),
    );
    let ids = v5_db(
        &path,
        &[
            ("sample-app", &full),
            ("sample-app", &cut),
            ("sample-app", &v0115),
            ("shop", &shop),
            ("shop", &no_view),
        ],
    );
    let [full_0130, cut_0130, v_0115, shop_id, no_view_id] = ids[..] else {
        panic!("{ids:?}")
    };
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(int(&conn, "PRAGMA user_version"), 11);
    assert_eq!(
        evidence_rows(&conn),
        json!([
            {"version_id": full_0130, "level": "complete", "judged_by": "backfill"},
            {"version_id": cut_0130, "level": "incomplete", "judged_by": "backfill"},
            {"version_id": v_0115, "level": "unknown", "judged_by": "backfill"},
            {"version_id": shop_id, "level": "complete", "judged_by": "backfill"},
            {"version_id": no_view_id, "level": "complete", "judged_by": "backfill"},
        ])
    );
    let cut_evidence = model(&conn, cut_0130).evidence.unwrap();
    assert_eq!(
        serde_json::to_value(&cut_evidence).unwrap()["objects"],
        json!(["chat_history"])
    );
    assert_eq!(
        serde_json::to_value(&cut_evidence).unwrap()["level"],
        "incomplete"
    );
    assert_eq!(
        runnable_drops(&model(&conn, full_0130), &model(&conn, cut_0130)),
        Vec::<String>::new()
    );
    assert_eq!(
        runnable_drops(&model(&conn, shop_id), &model(&conn, no_view_id)),
        ["DROP VIEW `big_paid`"]
    );
    // 0.1.15 TARGET: 0.1.30 에만 있는 객체가 없어도 DROP 은 실행 문장이 아니다
    let mut fewer = model(&conn, v_0115);
    fewer.tables.remove(0);
    assert_eq!(
        runnable_drops(&model(&conn, full_0130), &fewer),
        Vec::<String>::new()
    );
}

/// 멱등: 다시 열면 다시 판정하지 않고, 판정이 있는 버전은 건드리지 않는다
#[test]
fn backfill_is_idempotent() {
    let (_dir, path) = temp_db();
    v5_db(&path, &[("shop", &shop_0152())]);
    drop(open_db(&path).unwrap());
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(backfill_evidence(&conn, &mut |_| {}).unwrap(), 0);
    assert_eq!(evidence_rows(&conn).as_array().unwrap().len(), 1);
}

/// 원문이 없는 버전은 unknown, 006 의 불완전 표시는 원문으로 다시 판정한다 (원문이 없으면 유지)
#[test]
fn versions_without_source_are_unknown_and_v6_marks_are_rejudged() {
    let (_dir, path) = temp_db();
    let ids = v5_db(
        &path,
        &[
            ("shop", &shop_0152()),
            ("shop", &shop_no_view()),
            ("x", &shop_0152()),
        ],
    );
    let [a, b, c] = ids[..] else {
        panic!("{ids:?}")
    };
    // 006 까지만 올린 상태(옛 앱)에서 b·c 에 불완전 표시를 남기고, a·c 의 원문을 지운다
    {
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        migrate(&raw, Some(6)).unwrap();
        raw.execute(
            "INSERT INTO schema_version_incomplete (version_id, incomplete_json) VALUES (?, ?), (?, ?)",
            (b, r#"{"reason":"옛 판정","objects":[]}"#, c, r#"{"reason":"옛 판정","objects":["orders"]}"#),
        )
        .unwrap();
        raw.execute(
            "DELETE FROM schema_version_sources WHERE version_id IN (?, ?)",
            (a, c),
        )
        .unwrap();
    }
    let db = open_db(&path).unwrap();
    let conn = db.lock();
    assert_eq!(
        evidence_rows(&conn),
        json!([
            {"version_id": a, "level": "unknown", "judged_by": "backfill"},
            {"version_id": b, "level": "complete", "judged_by": "backfill"},
            {"version_id": c, "level": "incomplete", "judged_by": "backfill"},
        ])
    );
    assert_eq!(
        load_version(&conn, c).unwrap().model["evidence"],
        json!({"level": "incomplete", "reason": "옛 판정", "objects": ["orders"]})
    );
    // 원문이 없으면 저장 모델을 확인할 수 없으므로 stale 로 표시한다 — 이 버전이 낀 비교의 문장을 실행하지 않는다 (17회차 1)
    let stale: Vec<Option<String>> = [a, b, c]
        .iter()
        .map(|&id| load_version(&conn, id).unwrap().stale_reason)
        .collect();
    let no_source = Some(NO_SOURCE_STALE_REASON.to_owned());
    assert_eq!(stale, [no_source.clone(), None, no_source]);
    assert_eq!(list_versions(&conn, 1).unwrap().len(), 2);
}

// 골든 G1 (TS 대응 없음)

const G1: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/golden/g1-tdm.sqlite"
);

/// Node 가 판정한 G1 의 모든 버전을 판(judge_rev)을 낮춰 다시 판정해도 판정·stale 사유가 그대로다.
/// ALTER 로 만든 버전 9 는 기준 버전 3 의 판정을 물려받는다 (backfill 의 파생 갈래)
#[test]
fn rejudging_golden_g1_keeps_every_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tdm.db");
    fs::copy(G1, &path).unwrap();
    let conn = Connection::open(&path).unwrap();
    // 기동(open_db)처럼 마이그레이션(v10 → 011) 뒤에 재판정한다: 저장 모델을 읽는 쿼리가 databases.dialect 를 본다
    migrate(&conn, None).unwrap();
    let verdicts = "SELECT version_id, level, evidence_json, stale_reason FROM schema_version_evidence ORDER BY version_id";
    let before = all(&conn, verdicts);
    conn.execute(
        "UPDATE schema_version_evidence SET judge_rev = ?",
        [JUDGE_REV - 1],
    )
    .unwrap();
    let mut warnings: Vec<String> = Vec::new();
    let judged = backfill_evidence(&conn, &mut |line| warnings.push(line.to_owned())).unwrap();
    assert_eq!(judged, 8);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(all(&conn, verdicts), before);
    assert_eq!(
        int(
            &conn,
            "SELECT COUNT(*) FROM schema_version_evidence WHERE judged_by = 'backfill' AND judge_rev = 2"
        ),
        8
    );
}
