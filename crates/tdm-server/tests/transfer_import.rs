//! transfer-import.test.ts: 받은 .tdm 의 Database 들을 대상에 가져온다 (새로 만들기·이어 붙이기·덮어쓰기, 한 트랜잭션).
//! 끝의 경우는 TS 대응이 없다: 받은 TEXT 의 잘못된 UTF-8 은 node:sqlite 처럼 U+FFFD 로 읽어 저장한다 (carry §7)
mod common;
#[path = "transfer_import/support.rs"]
mod support;

use axum::http::StatusCode;
use common::{all, derive_version, insert_user, matches};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use tdm_server::json_body::parse_json;
use tdm_server::repos::catalog::update_database;
use tdm_server::repos::evidence::JUDGE_REV;
use tdm_server::repos::migrations::delete_migration;
use tdm_server::repos::renames::{list_renames, replace_renames};
use tdm_server::repos::versions::list_versions;
use tdm_server::services::ingest::{IngestInput, ingest};
use tdm_server::services::transfer::format::COPIED_TABLES;
use tdm_server::services::transfer::import::{ImportOptions, import_bundle, import_choices_schema};
use tdm_server::validate::safe_parse;

use support::*;

// describe('Database 가져오기')

/// 왕복: 빈 대상으로 가져오면 버전·객체·매핑·증거·파생·uid 가 같다
#[test]
fn round_trip_into_an_empty_target_keeps_everything() {
    let ctx = setup();
    {
        let s = ctx.src.lock();
        update_database(&s, db_id_of(&s, "A"), None, Some("레거시")).unwrap();
        put(&s, "A", &to_be()); // A v2
        derive_version(&s, version_id_of(&s, "C", 1), &to_be_with_memo(), ALTER); // C v2 (파생)
        let saved = renames(json!([{"kind": "table", "from": "tb_cust", "to": "customer"}]));
        replace_renames(
            &s,
            version_id_of(&s, "A", 1),
            version_id_of(&s, "A", 2),
            &saved,
            1,
        )
        .unwrap();
        upload_dms(&s, &mapping());
    }
    let file = ctx.exported(&["A", "C"]);
    let (uid_a, uid_c) = {
        let s = ctx.src.lock();
        (uid_of(&s, "A"), uid_of(&s, "C"))
    };
    assert_eq!(
        ctx.import_file(&file.path, none()),
        json!({
            "databases": [
                {"uid": uid_a, "name": "A", "targetName": null, "mode": "create", "status": "ok", "schemas": [created("legacy", json!([1, 2]))]},
                {"uid": uid_c, "name": "C", "targetName": null, "mode": "create", "status": "ok", "schemas": [created("newapp", json!([1, 2]))]},
            ],
            // rename A v1↔v2, ALTER 가 저장한 빈 rename C v1↔v2, DMS A→C
            "dropped": [], "warnings": [], "addedRefs": 3, "applied": true,
        })
    );
    let (s, t) = (ctx.src.lock(), ctx.tgt.lock());
    assert_eq!(picture(&t, &["A", "C"]), picture(&s, &["A", "C"]));
    // 표류 방지: 행을 그대로 옮기는 표마다 행 수가 같다. 원본이 모든 표에 행을 가져야 가져오기가 표 하나를 빠뜨렸을 때 실패한다
    let row_counts = |conn: &Connection| -> Vec<(&str, i64)> {
        COPIED_TABLES
            .iter()
            .map(|t| {
                (
                    *t,
                    common::int(conn, &format!("SELECT count(*) AS n FROM {t}")),
                )
            })
            .collect()
    };
    let empty: Vec<(&str, i64)> = row_counts(&s)
        .into_iter()
        .filter(|(_, n)| *n == 0)
        .collect();
    assert_eq!(empty, []);
    assert_eq!(row_counts(&t), row_counts(&s));
}

/// 이름이 같고 uid 가 다르면 needs-name, 새 이름을 주면 만든다
#[test]
fn same_name_with_another_uid_needs_a_name_and_a_new_name_creates() {
    let ctx = setup();
    put(&ctx.tgt.lock(), "A", &as_is()); // 대상이 따로 만든 같은 이름의 Database (uid 가 다르다)
    let file = ctx.exported(&["A"]);
    let uid = uid_of(&ctx.src.lock(), "A");
    let fresh = json!({"uid": uid, "name": "A", "targetName": null, "mode": "create", "schemas": [created("legacy", json!([1]))]});
    let mut needs_name = fresh.clone();
    needs_name["status"] = "needs-name".into();
    needs_name["reason"] =
        "같은 이름의 다른 Database `A` 가 있습니다 — 새 이름을 입력하세요".into();
    let report = json!({"databases": [needs_name], "dropped": [], "warnings": [], "addedRefs": 0, "applied": false});
    assert_eq!(ctx.preview(&file.path, none()), report);
    let before = dump(&ctx.tgt.lock());
    assert_eq!(
        ctx.import_err(&file.path, none()),
        (StatusCode::CONFLICT, BLOCKED.to_owned(), report)
    );
    assert_eq!(dump(&ctx.tgt.lock()), before);

    let chosen = choices(json!({&uid: {"mode": "create", "name": "A-2"}}));
    let mut ok = fresh.clone();
    ok["status"] = "ok".into();
    assert_eq!(
        ctx.import_file(&file.path, chosen)["databases"],
        json!([ok])
    );
    let t = ctx.tgt.lock();
    assert_eq!(uid_of(&t, "A-2"), uid);
    assert_ne!(uid_of(&t, "A"), uid);
}

/// 이름이 달라도 uid 가 같으면 이어 붙이고 경고한다
#[test]
fn same_uid_with_another_name_appends_and_warns() {
    let ctx = setup();
    ctx.import_file(&ctx.exported(&["A"]).path, none());
    {
        let t = ctx.tgt.lock();
        update_database(&t, db_id_of(&t, "A"), Some("A-ops"), None).unwrap();
    }
    put(&ctx.src.lock(), "A", &to_be()); // 원본 A v2
    let file = ctx.exported(&["A"]);
    let uid = uid_of(&ctx.src.lock(), "A");
    let appended = json!({"uid": uid, "name": "A", "targetName": "A-ops", "mode": "append"});
    let mut ok = appended.clone();
    ok["status"] = "ok".into();
    ok["schemas"] = json!([{"schemaName": "legacy", "status": "appended", "addedVersions": [2]}]);
    assert_eq!(
        ctx.import_file(&file.path, none()),
        json!({
            "databases": [ok], "dropped": [], "warnings": ["파일의 `A` 를 이 서버의 `A-ops` 에 이어 붙였습니다"],
            "addedRefs": 0, "applied": true,
        })
    );
    {
        let t = ctx.tgt.lock();
        let numbers: Vec<i64> = list_versions(&t, schema_id_of(&t, "A-ops"))
            .unwrap()
            .iter()
            .map(|v| v.meta.version_no)
            .collect();
        assert_eq!(numbers, [2, 1]);
    }
    // 다시 가져오면 이미 최신이다
    let mut latest = appended.clone();
    latest["status"] = "up-to-date".into();
    latest["schemas"] =
        json!([{"schemaName": "legacy", "status": "up-to-date", "addedVersions": []}]);
    assert_eq!(
        ctx.preview(&file.path, none())["databases"],
        json!([latest])
    );
}

/// 덮어쓰기: 확인 이름이 틀리면 거부, 맞으면 교체
#[test]
fn overwrite_rejects_a_wrong_confirm_name_and_replaces_with_the_right_one() {
    let ctx = setup();
    put(&ctx.src.lock(), "A", &to_be()); // 원본 A v2
    let file = ctx.exported(&["A"]);
    ctx.import_file(&file.path, none());
    {
        let t = ctx.tgt.lock();
        put(&t, "A", &variant(3)); // 대상에만 있는 v3
        let extra = IngestInput {
            database_name: "A",
            schema_name: "extra",
            filename: "extra.sql",
            text: &as_is(),
            user_id: 1,
            ..IngestInput::default()
        };
        ingest(&t, &extra).unwrap(); // 대상에만 있는 Schema
    }
    let uid = uid_of(&ctx.src.lock(), "A");
    let overwrite = json!({
        "uid": uid, "name": "A", "targetName": "A", "mode": "overwrite",
        "schemas": [created("legacy", json!([1, 2]))], "removed": {"schemas": 2, "versions": 4},
    });
    let mut ok = overwrite.clone();
    ok["status"] = "ok".into();
    // 미리보기는 확인 이름 없이도 지워질 수를 보여 준다
    let chosen = || choices(json!({&uid: {"mode": "overwrite"}}));
    assert_eq!(ctx.preview(&file.path, chosen())["databases"], json!([ok]));
    let before = dump(&ctx.tgt.lock());
    let wrong = choices(json!({&uid: {"mode": "overwrite", "confirmName": "a"}}));
    let (status, _, details) = ctx.import_err(&file.path, wrong);
    let mut rejected = overwrite.clone();
    rejected["status"] = "rejected".into();
    rejected["reason"] = "확인용 이름이 일치하지 않습니다".into();
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        matches(&details, &json!({"databases": [rejected]})),
        "{details:#}"
    );
    assert_eq!(dump(&ctx.tgt.lock()), before);

    let right = choices(json!({&uid: {"mode": "overwrite", "confirmName": "A"}}));
    assert_eq!(ctx.import_file(&file.path, right)["databases"], json!([ok]));
    let (s, t) = (ctx.src.lock(), ctx.tgt.lock());
    assert_eq!(
        all(
            &t,
            &format!(
                "SELECT name FROM schemas WHERE database_id = {}",
                db_id_of(&t, "A")
            )
        ),
        json!([{"name": "legacy"}])
    );
    assert_eq!(picture(&t, &["A"]), picture(&s, &["A"]));
}

/// 덮어쓰기는 대상 이름을 유지한다
#[test]
fn overwrite_keeps_the_target_name() {
    let ctx = setup();
    let file = ctx.exported(&["A"]);
    ctx.import_file(&file.path, none());
    {
        let t = ctx.tgt.lock();
        update_database(&t, db_id_of(&t, "A"), Some("A-ops"), None).unwrap();
    }
    let uid = uid_of(&ctx.src.lock(), "A");
    let chosen = choices(json!({&uid: {"mode": "overwrite", "confirmName": "A-ops"}}));
    assert_eq!(
        ctx.import_file(&file.path, chosen)["databases"],
        json!([{
            "uid": uid, "name": "A", "targetName": "A-ops", "mode": "overwrite", "status": "ok",
            "schemas": [created("legacy", json!([1]))], "removed": {"schemas": 1, "versions": 1},
        }])
    );
    assert_eq!(
        all(&ctx.tgt.lock(), "SELECT uid, name FROM databases"),
        json!([{"uid": uid, "name": "A-ops"}])
    );
    // 이름을 고르면 그 이름으로 만든다
    let named =
        choices(json!({&uid: {"mode": "overwrite", "confirmName": "A-ops", "name": "A-new"}}));
    ctx.import_file(&file.path, named);
    assert_eq!(
        all(&ctx.tgt.lock(), "SELECT uid, name FROM databases"),
        json!([{"uid": uid, "name": "A-new"}])
    );
}

/// 덮어쓰기에서 고른 이름이 겹치면 409 이고 아무것도 바뀌지 않는다
#[test]
fn overwrite_with_a_taken_name_is_409_and_changes_nothing() {
    let ctx = setup();
    let file = ctx.exported(&["A"]);
    ctx.import_file(&file.path, none());
    put(&ctx.tgt.lock(), "C", &to_be()); // 대상의 다른 Database C
    let uid = uid_of(&ctx.src.lock(), "A");
    let before = dump(&ctx.tgt.lock());
    let chosen = choices(json!({&uid: {"mode": "overwrite", "confirmName": "A", "name": "C"}}));
    let (status, message, details) = ctx.import_err(&file.path, chosen);
    assert_eq!((status, message.as_str()), (StatusCode::CONFLICT, BLOCKED));
    let expected = json!({"databases": [{
        "uid": uid, "name": "A", "targetName": "A", "mode": "overwrite", "status": "needs-name",
        "schemas": [created("legacy", json!([1]))], "removed": {"schemas": 1, "versions": 1},
        "reason": "같은 이름의 다른 Database `C` 가 있습니다 — 새 이름을 입력하세요",
    }]});
    assert!(matches(&details, &expected), "{details:#}");
    assert_eq!(dump(&ctx.tgt.lock()), before);
}

/// 덮어쓰기는 다른 Database 에 걸린 DMS 매핑을 보존한다
#[test]
fn overwrite_preserves_dms_mappings_to_other_databases() {
    let ctx = setup();
    ctx.import_file(&ctx.exported(&["A", "C"]).path, none());
    let server_renames = renames(json!([{"kind": "table", "from": "tb_cust", "to": "customer"}]));
    {
        let t = ctx.tgt.lock();
        put(&t, "C", &variant(1)); // 대상에만 있는 C v2 — 덮어쓰면 사라진다
        upload_dms(&t, &mapping()); // 대상에서만 올린 A→C r1
        let a1 = version_id_of(&t, "A", 1);
        replace_renames(&t, a1, version_id_of(&t, "C", 1), &server_renames, 1).unwrap();
        replace_renames(&t, a1, version_id_of(&t, "C", 2), &server_renames, 1).unwrap();
    }
    {
        let s = ctx.src.lock();
        // 원본은 같은 쌍을 빈 목록으로 저장했다
        replace_renames(
            &s,
            version_id_of(&s, "A", 1),
            version_id_of(&s, "C", 1),
            &[],
            1,
        )
        .unwrap();
    }
    let uid = uid_of(&ctx.src.lock(), "C");
    let chosen = choices(json!({&uid: {"mode": "overwrite", "confirmName": "C"}}));
    assert_eq!(
        ctx.import_file(&ctx.exported(&["C"]).path, chosen),
        json!({
            "databases": [{
                "uid": uid, "name": "C", "targetName": "C", "mode": "overwrite", "status": "ok",
                "schemas": [created("newapp", json!([1]))], "removed": {"schemas": 1, "versions": 2},
            }],
            "dropped": ["`A › legacy v1` ↔ `C › newapp v2` rename 매핑"], // 새 내용에 C v2 가 없다
            // 보존한 이 서버의 매핑을 먼저 다시 붙이므로 파일 쪽과 다르면 이 서버의 것이 남는다
            "warnings": ["`A › legacy v1` ↔ `C › newapp v1` 의 rename 매핑이 서로 달라 이 서버의 것을 유지했습니다"],
            "addedRefs": 2,
            "applied": true,
        })
    );
    let t = ctx.tgt.lock();
    assert_eq!(dms_of(&t), [(1, mapping())]);
    assert_eq!(
        list_renames(&t, version_id_of(&t, "A", 1), version_id_of(&t, "C", 1)).unwrap(),
        server_renames
    );
}

/// Ruling 21: rename 매핑처럼 이 서버의 것을 유지하고 경고한다. 갈라진 파일 리비전도, 이 서버가 지운 번호의 파일 리비전도 붙이지 않는다 (it.each)
#[test]
fn overwrite_keeps_the_preserved_server_dms_pair_when_the_file_pair_does_not_fit() {
    type ServerDms = fn(&Connection);
    /// (이름, 이 서버의 DMS 준비, 남아야 할 (리비전, 원문))
    type Case = (&'static str, ServerDms, Vec<(i64, String)>);
    let cases: [Case; 2] = [
        (
            "이 서버 r1·r2, 파일 r1·r2' (갈라짐)",
            |t| {
                upload_dms(t, &mapping());
                upload_dms(t, &mapping());
            },
            vec![(2, mapping()), (1, mapping())],
        ),
        (
            "이 서버가 리비전을 모두 지웠다 (쌍이 다음 번호를 기억한다)",
            |t| {
                let ids = [
                    upload_dms(t, &mapping())["id"].clone(),
                    upload_dms(t, &mapping())["id"].clone(),
                ];
                for id in ids {
                    delete_migration(t, id.as_i64().unwrap()).unwrap();
                }
            },
            vec![],
        ),
    ];
    for (label, server_dms, kept) in cases {
        let ctx = setup();
        ctx.import_file(&ctx.exported(&["A", "C"]).path, none());
        server_dms(&ctx.tgt.lock());
        upload_dms(&ctx.src.lock(), &mapping()); // 파일 r1
        upload_dms(&ctx.src.lock(), &other_mapping()); // 파일 r2' (다른 원문)
        let uid = uid_of(&ctx.src.lock(), "C");
        let chosen = choices(json!({&uid: {"mode": "overwrite", "confirmName": "C"}}));
        assert_eq!(
            ctx.import_file(&ctx.exported(&["C"]).path, chosen),
            json!({
                "databases": [{
                    "uid": uid, "name": "C", "targetName": "C", "mode": "overwrite", "status": "ok",
                    "schemas": [created("newapp", json!([1]))], "removed": {"schemas": 1, "versions": 1},
                }],
                "dropped": [],
                "warnings": ["이 서버의 `A › legacy` → `C › newapp` DMS 매핑을 유지했습니다 (파일의 것과 갈라짐)"],
                "addedRefs": 1, // 보존한 이 서버의 매핑을 다시 이은 것
                "applied": true,
            }),
            "{label}"
        );
        assert_eq!(dms_of(&ctx.tgt.lock()), kept, "{label}");
    }
}

/// ref 거부는 그 ref 의 첫 Database 에 붙고, 양쪽을 덮어쓰면 파일의 매핑을 받는다
#[test]
fn ref_rejection_goes_to_its_first_database_and_overwriting_both_takes_the_file() {
    let ctx = setup();
    ctx.import_file(&ctx.exported(&["A", "C"]).path, none());
    upload_dms(&ctx.tgt.lock(), &mapping()); // 대상 r1
    upload_dms(&ctx.src.lock(), &other_mapping()); // 파일 r1 (다른 원문)
    let file = ctx.exported(&["A", "C"]);
    let diverged = "`A › legacy` → `C › newapp` DMS 매핑 이력이 갈라졌습니다";
    let preview = ctx.preview(&file.path, none());
    let summary: Vec<Value> = preview["databases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| json!([d["name"], d["status"], d.get("reason")]))
        .collect();
    assert_eq!(
        summary,
        [
            json!(["A", "rejected", diverged]),
            json!(["C", "up-to-date", null])
        ]
    );
    // 둘 다 덮어쓰면 둘 사이의 이 서버 매핑은 보존하지 않는다 — 보존하면 파일 쪽과 갈라져 덮어쓸 수 없다
    let (uid_a, uid_c) = {
        let s = ctx.src.lock();
        (uid_of(&s, "A"), uid_of(&s, "C"))
    };
    let both = choices(json!({
        &uid_a: {"mode": "overwrite", "confirmName": "A"},
        &uid_c: {"mode": "overwrite", "confirmName": "C"},
    }));
    let report = ctx.import_file(&file.path, both);
    assert!(
        matches(
            &report,
            &json!({"dropped": [], "warnings": [], "addedRefs": 1, "applied": true})
        ),
        "{report:#}"
    );
    assert_eq!(dms_of(&ctx.tgt.lock()), [(1, other_mapping())]);
}

/// 여러 Database 중 하나가 거부되면 아무것도 바뀌지 않는다
#[test]
fn one_rejected_database_changes_nothing() {
    let ctx = setup();
    ctx.import_file(&ctx.exported(&["A"]).path, none());
    put(&ctx.tgt.lock(), "A", &variant(1)); // 대상 A v2
    put(&ctx.src.lock(), "A", &variant(2)); // 원본 A v2 (다른 원문)
    let file = ctx.exported(&["A", "C"]); // C 는 새로 만들 수 있다
    let before = dump(&ctx.tgt.lock());
    let diverged = "`legacy` 의 v2 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요";
    let (uid_a, uid_c) = {
        let s = ctx.src.lock();
        (uid_of(&s, "A"), uid_of(&s, "C"))
    };
    assert_eq!(
        ctx.import_err(&file.path, none()),
        (
            StatusCode::CONFLICT,
            BLOCKED.to_owned(),
            json!({
                "databases": [
                    {"uid": uid_a, "name": "A", "targetName": "A", "mode": "append", "status": "rejected", "reason": diverged,
                     "schemas": [{"schemaName": "legacy", "status": "rejected", "addedVersions": [], "reason": diverged}]},
                    {"uid": uid_c, "name": "C", "targetName": null, "mode": "create", "status": "ok", "schemas": [created("newapp", json!([1]))]},
                ],
                "dropped": [], "warnings": [], "addedRefs": 0, "applied": false,
            })
        )
    );
    assert_eq!(dump(&ctx.tgt.lock()), before);
}

/// 막힌 Database 에 닿는 매핑은 미리보기에 버려질 매핑으로 나오지 않는다
#[test]
fn mappings_touching_blocked_databases_are_not_reported_as_dropped() {
    let ctx = setup();
    ctx.import_file(&ctx.exported(&["A"]).path, none());
    upload_dms(&ctx.src.lock(), &mapping()); // A→C
    put(&ctx.tgt.lock(), "C", &to_be()); // 대상이 따로 만든 같은 이름의 C — 파일의 C 는 needs-name
    let needs_name = ctx.preview(&ctx.exported(&["C"]).path, none());
    let statuses = |report: &Value| -> Vec<Value> {
        report["databases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["status"].clone())
            .collect()
    };
    assert_eq!(statuses(&needs_name), [json!("needs-name")]);
    let quiet = json!({"dropped": [], "warnings": [], "addedRefs": 0});
    assert!(matches(&needs_name, &quiet), "{needs_name:#}");
    // Schema 가 거부된 Database 도 같다: 판정했다면 rename 은 대상의 다른 v2 에 붙고(added) A→C 는 빠졌을 것이다(dropped)
    put(&ctx.tgt.lock(), "A", &variant(1)); // 대상 A v2
    {
        let s = ctx.src.lock();
        put(&s, "A", &variant(2)); // 원본 A v2 (갈라짐)
        let saved = renames(json!([{"kind": "table", "from": "tb_cust", "to": "customer"}]));
        replace_renames(
            &s,
            version_id_of(&s, "A", 1),
            version_id_of(&s, "A", 2),
            &saved,
            1,
        )
        .unwrap();
    }
    let rejected = ctx.preview(&ctx.exported(&["A"]).path, none());
    assert_eq!(statuses(&rejected), [json!("rejected")]);
    assert!(matches(&rejected, &quiet), "{rejected:#}");
}

/// dryRun 은 아무것도 남기지 않는다
#[test]
fn dry_run_leaves_nothing() {
    let ctx = setup();
    ctx.import_file(&ctx.exported(&["A"]).path, none());
    put(&ctx.src.lock(), "A", &to_be()); // 원본 A v2 — 이어 붙일 것
    upload_dms(&ctx.src.lock(), &mapping()); // C 를 만든 뒤에야 이을 수 있는 매핑
    let file = ctx.exported(&["A", "C"]);
    let before = dump(&ctx.tgt.lock());
    let report = ctx.preview(&file.path, none());
    let (uid_a, uid_c) = {
        let s = ctx.src.lock();
        (uid_of(&s, "A"), uid_of(&s, "C"))
    };
    assert_eq!(
        report,
        json!({
            "databases": [
                {"uid": uid_a, "name": "A", "targetName": "A", "mode": "append", "status": "ok", "schemas": [{"schemaName": "legacy", "status": "appended", "addedVersions": [2]}]},
                {"uid": uid_c, "name": "C", "targetName": null, "mode": "create", "status": "ok", "schemas": [created("newapp", json!([1]))]},
            ],
            "dropped": [], "warnings": [], "addedRefs": 1, "applied": false,
        })
    );
    assert_eq!(ctx.preview(&file.path, none()), report);
    // 덮어쓰기 미리보기도 지운 Database 를 되돌린다
    let overwrite = ctx.preview(&file.path, choices(json!({&uid_a: {"mode": "overwrite"}})));
    assert!(
        matches(
            &overwrite["databases"][0],
            &json!({"status": "ok", "removed": {"schemas": 1, "versions": 1}})
        ),
        "{overwrite:#}"
    );
    assert_eq!(dump(&ctx.tgt.lock()), before);
}

/// append 를 골랐는데 대상에 uid 가 없으면 400
#[test]
fn append_without_the_uid_on_the_target_is_400() {
    let ctx = setup();
    let file = ctx.exported(&["A"]);
    let uid = uid_of(&ctx.src.lock(), "A");
    let before = dump(&ctx.tgt.lock());
    let missing = (
        StatusCode::BAD_REQUEST,
        "파일의 `A` 가 이 서버에 없어 이어 붙이거나 덮어쓸 수 없습니다".to_owned(),
        Value::Null,
    );
    assert_eq!(
        ctx.import_err(&file.path, choices(json!({&uid: {"mode": "append"}}))),
        missing
    );
    assert_eq!(
        ctx.run_err(
            &file.path,
            choices(json!({&uid: {"mode": "overwrite"}})),
            true
        ),
        missing
    );
    assert_eq!(
        ctx.run_err(
            &file.path,
            choices(json!({"0".repeat(32): {"mode": "create"}})),
            true
        ),
        (
            StatusCode::BAD_REQUEST,
            "파일에 없는 Database 를 골랐습니다".to_owned(),
            Value::Null
        )
    );
    assert_eq!(dump(&ctx.tgt.lock()), before);
    ctx.import_file(&file.path, none());
    assert_eq!(
        ctx.run_err(&file.path, choices(json!({&uid: {"mode": "create"}})), true),
        (
            StatusCode::BAD_REQUEST,
            "파일의 `A` 는 이 서버의 `A` 와 같은 Database 라 새로 만들 수 없습니다".to_owned(),
            Value::Null
        )
    );
}

/// 업로더는 같은 이름 계정(대소문자 무시), 없으면 가져온 사람
#[test]
fn uploader_is_the_same_named_account_ignoring_case_or_the_importer() {
    let ctx = setup();
    {
        let s = ctx.src.lock();
        let bob = insert_user(&s, "BOB", "h", "dba");
        let carol = insert_user(&s, "carol", "h", "dba");
        insert_user(&ctx.tgt.lock(), "bob", "h", "viewer");
        put_as(&s, "A", &to_be(), bob);
        put_as(&s, "A", &variant(1), carol);
    }
    ctx.import_file(&ctx.exported(&["A"]).path, none());
    let t = ctx.tgt.lock();
    let uploaders: Vec<Value> = list_versions(&t, schema_id_of(&t, "A"))
        .unwrap()
        .iter()
        .map(|v| json!([v.meta.version_no, v.meta.uploaded_by]))
        .collect();
    assert_eq!(
        uploaders,
        [json!([3, "root"]), json!([2, "bob"]), json!([1, "admin"])]
    );
}

fn judged(conn: &Connection) -> Value {
    all(
        conn,
        &format!(
            "SELECT judged_by, judge_rev FROM schema_version_evidence WHERE version_id = {}",
            version_id_of(conn, "A", 1)
        ),
    )
}

/// 적용한 뒤 옛 규칙으로 판정한 완전성 증거를 다시 판정한다
#[test]
fn applying_rejudges_evidence_judged_by_old_rules() {
    let ctx = setup();
    let file = ctx.exported(&["A"]);
    Connection::open(&file.path)
        .unwrap()
        .execute_batch("UPDATE schema_version_evidence SET judge_rev = 0") // 옛 판정 규칙으로 판정한 파일
        .unwrap();
    ctx.import_file(&file.path, none());
    assert_eq!(
        judged(&ctx.tgt.lock()),
        json!([{"judged_by": "backfill", "judge_rev": JUDGE_REV}])
    );
}

/// 커밋 뒤 완전성 재판정이 실패해도 가져온 것으로 보고하고 경고한다.
/// TS 는 backfillEvidence 를 mock 으로 던지게 했다. 여기서는 옛 판정 파일을 받고, 재판정이 쓰는 UPDATE 를 TEMP 트리거로 막는다 (가져오기의 INSERT 는 막지 않는다)
#[test]
fn failed_rejudging_after_commit_still_reports_the_import_and_warns() {
    let ctx = setup();
    let file = ctx.exported(&["A"]);
    Connection::open(&file.path)
        .unwrap()
        .execute_batch("UPDATE schema_version_evidence SET judge_rev = 0")
        .unwrap();
    ctx.tgt
        .lock()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_backfill BEFORE UPDATE ON main.schema_version_evidence BEGIN SELECT RAISE(ABORT, 'disk I/O error'); END",
        )
        .unwrap();
    let mut warned = Vec::new();
    let opts = ImportOptions {
        importer_id: 1,
        ..ImportOptions::default()
    };
    let report = import_bundle(&ctx.tgt.lock(), &file.path, &opts, &mut |line| {
        warned.push(line.to_owned())
    })
    .unwrap()
    .to_json();
    assert!(
        matches(
            &report,
            &json!({"applied": true, "warnings": ["완전성 증거 재판정은 다음 기동 때 다시 합니다"]})
        ),
        "{report:#}"
    );
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(
        warned[0].starts_with("가져온 버전의 완전성 증거 재판정 실패 (가져오기는 완료됨):"),
        "{warned:?}"
    );
    let (s, t) = (ctx.src.lock(), ctx.tgt.lock());
    assert_eq!(uid_of(&t, "A"), uid_of(&s, "A")); // 가져온 것은 커밋됐다
}

/// 선택은 uid 키·모드·이름을 검사한다
#[test]
fn choices_check_uid_keys_modes_and_names() {
    let uid = "a".repeat(32);
    let parse = |value: Value| {
        let parsed = parse_json(&value.to_string()).unwrap().value;
        safe_parse(&import_choices_schema(), Some(&parsed))
    };
    assert_eq!(
        parse(json!({&uid: {"mode": "create", "name": " A-2 "}})),
        Ok(json!({&uid: {"mode": "create", "name": "A-2"}}))
    );
    assert_eq!(
        parse(json!({&uid: {"mode": "overwrite", "confirmName": "A"}})),
        Ok(json!({&uid: {"mode": "overwrite", "confirmName": "A"}}))
    );
    for bad in [
        json!({"A".repeat(32): {"mode": "create"}}),
        json!({&uid: {"mode": "replace"}}),
        json!({&uid: {"mode": "create", "name": "  "}}),
        json!({&uid: {"mode": "create", "name": "x".repeat(129)}}),
    ] {
        assert!(parse(bad.clone()).is_err(), "{bad}");
    }
}

/// 받은 TEXT 의 잘못된 UTF-8 은 node:sqlite 처럼 U+FFFD 로 읽어 저장한다 (carry §7, TS 대응 없음).
/// DMS 매핑 원문(transfer_refs.payload 안)과 Database 설명에 0xFF 를 넣는다. 저장된 값은 올바른 UTF-8 이고 그 자리는 U+FFFD 다
#[test]
fn invalid_utf8_text_in_the_bundle_is_stored_with_replacement_characters() {
    let ctx = setup();
    upload_dms(&ctx.src.lock(), &mapping());
    let file = ctx.exported(&["A", "C"]);
    {
        let f = Connection::open(&file.path).unwrap();
        let (id, payload): (i64, String) = f
            .query_row(
                "SELECT id, payload FROM transfer_refs WHERE payload LIKE '%migration_pair%'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        // 원문 안의 첫 "promotion" 에 0xFF 한 바이트를 끼운다 (JSON 문자열 안이라 lossy 로 읽으면 U+FFFD 가 된다)
        let crafted = invalid_utf8(&payload.replacen("promotion", "promo\u{1}tion", 1));
        f.execute(
            "UPDATE transfer_refs SET payload = CAST(? AS TEXT) WHERE id = ?",
            (crafted, id),
        )
        .unwrap();
        f.execute(
            "UPDATE databases SET description = CAST(? AS TEXT) WHERE name = 'A'",
            [invalid_utf8("레거시\u{1}")],
        )
        .unwrap();
        let stored_type: String = f
            .query_row(
                "SELECT typeof(description) FROM databases WHERE name = 'A'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored_type, "text");
    }
    let report = ctx.import_file(&file.path, none());
    assert!(
        matches(
            &report,
            &json!({"applied": true, "addedRefs": 1, "dropped": [], "warnings": []})
        ),
        "{report:#}"
    );
    let t = ctx.tgt.lock();
    let expected = mapping().replacen("promotion", "promo\u{FFFD}tion", 1);
    assert_eq!(dms_of(&t), [(1, expected)]);
    let description: Option<String> = t
        .query_row(
            "SELECT description FROM databases WHERE name = 'A'",
            [],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
        .flatten();
    assert_eq!(description.as_deref(), Some("레거시\u{FFFD}"));
}

/// U+0001 자리를 잘못된 UTF-8 바이트 0xFF 로 바꾼 바이트
fn invalid_utf8(text: &str) -> Vec<u8> {
    text.bytes()
        .map(|b| if b == 1 { 0xff } else { b })
        .collect()
}
