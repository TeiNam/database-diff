//! PG `.tdm` 내보내기·가져오기: 왕복, 꾸민 모델 거부, 고치지 않은 내보내기의 원문 대조 (`pg.rs` 가 800줄을 넘어 나눴다)
use std::path::Path;

use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_server::repos::versions::load_version;
use tdm_server::services::cache::AppCache;
use tdm_server::services::diff_service::compute_diff;
use tdm_server::services::ingest::sha256;

use super::{DATABASE, ingest_as_admin, mixed_case, pg17, support};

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
