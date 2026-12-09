//! describe('POST /versions/:id/alter — 출력→재파싱 안전망'). TS 는 vi.mock 으로 printSqlDump 를 바꿔 HTTP 로 부른다.
//! Rust 는 출력 함수를 받는 `apply_alter_with` 를 직접 부른다. 진짜 출력으로 도는 경우는 HTTP 로 부른다
use std::cell::RefCell;

use serde_json::{Value, json};
use tdm_core::apply::print_dump::print_sql_dump;
use tdm_core::error::CoreError;
use tdm_core::model::{SchemaModel, Table};
use tdm_core::parse_dump::ParseWarningCode;
use tdm_server::app::ApiError;
use tdm_server::errors::AppError;
use tdm_server::services::alter::{
    AlterInput, AlterResult, PreviewBase, Printer, apply_alter_with,
};

use super::{Ctx, TABLE, dump_with, int, matches, setup};

const ADD_AGE: &str = "ALTER TABLE member ADD age INT;";

/// `ctx.save(id, {script, dryRun})` 를 출력 함수 print 로 (지금 미리보기했다면 받았을 expectedBase 를 붙인다)
fn apply(
    ctx: &Ctx,
    base_id: i64,
    script: &str,
    dry_run: bool,
    print: &Printer,
) -> Result<AlterResult, ApiError> {
    let expected_base = PreviewBase::from_json(&ctx.fingerprint(base_id));
    assert!(expected_base.is_some(), "지문을 읽지 못했습니다");
    let input = AlterInput {
        base_id,
        script,
        dry_run,
        expected_base,
        user_id: 1,
        ..AlterInput::default()
    };
    apply_alter_with(&ctx.s.t.ctx.db.lock(), &input, print)
}

/// 사용자에게 보이는 오류 (AppError)
fn app_error(result: Result<AlterResult, ApiError>) -> AppError {
    match result {
        Err(ApiError::App(e)) => e,
        other => panic!("AppError 가 아닙니다: {other:?}"),
    }
}

/// 다시 읽은 모델에서 객체가 빠지면 미리보기·저장 모두 400 이고 새 버전은 생기지 않는다
#[tokio::test]
async fn objects_lost_on_reparse_are_400_for_preview_and_save() {
    let ctx = setup().await;
    let without_tables = |model: &SchemaModel| {
        print_sql_dump(&SchemaModel {
            tables: Vec::new(),
            ..model.clone()
        })
    };
    for dry_run in [true, false] {
        let e = app_error(apply(&ctx, ctx.base_id, ADD_AGE, dry_run, &without_tables));
        assert_eq!(e.status, 400, "dryRun {dry_run}");
        assert!(e.message.contains("다시 읽으면"), "{}", e.message);
    }
    assert_eq!(ctx.version_count(), 1);
    assert_eq!(ctx.derivation_count(), 0);
}

/// 모델은 같아도 다시 읽을 때 경고가 나면(스키마 정의가 아닌 문장이 섞임) 400
#[tokio::test]
async fn warnings_on_reparse_are_400() {
    let ctx = setup().await;
    let with_select = |model: &SchemaModel| Ok(format!("{}\nSELECT 1;\n", print_sql_dump(model)?));
    for dry_run in [true, false] {
        let e = app_error(apply(&ctx, ctx.base_id, ADD_AGE, dry_run, &with_select));
        assert_eq!(e.status, 400, "dryRun {dry_run}");
        assert!(e.message.contains("다시 읽으면"), "{}", e.message);
    }
    assert_eq!(ctx.version_count(), 1);
}

// 기준에 이미 있는 이상한 객체: 파싱하지 못한 테이블(parse-error), 다시 찍으면 원문과 다른 테이블·루틴(round-trip, 모델에 rawDdl 이 남는다).
// 스크립트가 건드리지 않았으면 기준을 그대로 출력·다시 읽은 결과와 같아야 하고, 건드린 객체는 적용 결과와 같아야 한다 (rawDdl 은 출력한 덤프가 원문이라 보지 않는다)
const BAD: &str = "CREATE TABLE `bad` (\n  `x` int NOT NULL FOO\n) ENGINE=InnoDB;";
const ODD: &str = "CREATE TABLE `odd` (\n  `a` int    NOT NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";
const ODD_ROUTINE: &str =
    "DELIMITER ;;\nCREATE FUNCTION `f`() RETURNS int   DETERMINISTIC RETURN 1;;\nDELIMITER ;";

/// `oddSetup()`: 기준 버전과, 이상한 객체가 든 Schema odd 의 버전 id
async fn odd_setup() -> (Ctx, i64) {
    let ctx = setup().await;
    let text = dump_with("odd", &[TABLE, BAD, ODD, ODD_ROUTINE].join("\n"));
    let odd = ctx.ingest("odd", "odd.sql", &text);
    let warnings: Vec<(ParseWarningCode, &str)> = odd
        .warnings
        .iter()
        .map(|w| (w.code, w.object.as_str()))
        .collect();
    assert_eq!(
        warnings,
        [
            (ParseWarningCode::ParseError, "bad"),
            (ParseWarningCode::RoundTrip, "odd"),
            (ParseWarningCode::RoundTrip, "f"),
        ]
    );
    (ctx, odd.version_id)
}

/// 이름이 name 인 테이블 JSON
fn table_named<'m>(detail: &'m Value, name: &str) -> &'m Value {
    let tables = detail["model"]["tables"].as_array().unwrap();
    tables.iter().find(|t| t["name"] == name).unwrap()
}

/// 기준에 파싱 실패·왕복 불일치 객체가 있어도 그 객체를 건드리지 않는 ALTER 는 받고, 그 객체는 그대로 남는다
#[tokio::test]
async fn odd_objects_the_script_does_not_touch_are_kept() {
    let (ctx, odd_id) = odd_setup().await;
    let preview = ctx
        .alter(odd_id, json!({"script": ADD_AGE, "dryRun": true}))
        .await;
    assert_eq!(preview.status, 200, "{}", preview.text());
    assert_eq!(
        preview.json()["changes"],
        json!([{"kind": "table", "name": "member", "op": "modify"}])
    );
    let saved = ctx.save(odd_id, json!({"script": ADD_AGE})).await.json();
    assert!(
        matches(&saved, &json!({"status": "ok", "applied": 1})),
        "{saved}"
    );
    let detail = ctx
        .get_json(&format!("/api/versions/{}", int(&saved, "versionId")))
        .await;
    let bad = table_named(&detail, "bad");
    for key in ["parseError", "rawDdl"] {
        assert!(
            bad[key].as_str().is_some_and(|s| s.contains("FOO")),
            "{key}: {bad}"
        );
    }
    let columns = &table_named(&detail, "odd")["columns"];
    assert!(matches(
        columns,
        &json!([{"name": "a", "type": "int", "nullable": false}])
    ));
}

/// 왕복 불일치 객체를 건드리는 ALTER 도 받는다 (적용 결과를 다시 찍은 덤프가 새 원문이다)
#[tokio::test]
async fn alter_touching_a_round_trip_mismatch_is_accepted() {
    let (ctx, odd_id) = odd_setup().await;
    let res = ctx
        .alter(
            odd_id,
            json!({"script": "ALTER TABLE odd ADD b INT;", "dryRun": true}),
        )
        .await;
    assert_eq!(res.status, 200, "{}", res.text());
    assert_eq!(
        res.json()["changes"],
        json!([{"kind": "table", "name": "odd", "op": "modify"}])
    );
}

/// odd 테이블을 빼고 출력한다
fn without_odd(model: &SchemaModel) -> Result<String, CoreError> {
    let tables = model
        .tables
        .iter()
        .filter(|t| t.name != "odd")
        .cloned()
        .collect();
    print_sql_dump(&SchemaModel {
        tables,
        ..model.clone()
    })
}

/// 그래도 객체가 빠지거나 바뀌면 막고, 객체 이름과 요청 ID 를 서버 로그에 남긴다 (스크립트는 남기지 않는다)
#[tokio::test]
async fn lost_or_changed_objects_are_blocked_and_logged_without_the_script() {
    let (ctx, odd_id) = odd_setup().await;
    let lost = app_error(apply(&ctx, odd_id, ADD_AGE, true, &without_odd));
    assert_eq!(lost.status, 400);
    assert!(lost.message.contains("`odd`"), "{}", lost.message);
    // 다시 뽑아 올려도 풀리지 않는다
    assert!(!lost.message.contains("td-export"));
    // 건드리지 않은 정상 테이블이 다시 읽으며 바뀌어도 막는다 — 기준을 그대로 다시 읽어도 똑같이 바뀌는 출력 버그도 놓치지 않는다
    let without_member_options = |model: &SchemaModel| {
        let tables = model.tables.iter().map(|t| match t.name.as_str() {
            "member" => Table {
                options: Vec::new(),
                ..t.clone()
            },
            _ => t.clone(),
        });
        print_sql_dump(&SchemaModel {
            tables: tables.collect(),
            ..model.clone()
        })
    };
    let script = "ALTER TABLE odd ADD b INT;";
    let changed = app_error(apply(&ctx, odd_id, script, true, &without_member_options));
    assert_eq!(changed.status, 400);
    assert!(changed.message.contains("`member`"), "{}", changed.message);
    let calls: RefCell<Vec<(Value, String)>> = RefCell::new(Vec::new());
    let warn = |details: Value, msg: &str| calls.borrow_mut().push((details, msg.to_owned()));
    let input = AlterInput {
        base_id: odd_id,
        script: "ALTER TABLE member ADD age INT; -- 비밀",
        dry_run: true,
        user_id: 1,
        request_id: Some("req-7"),
        warn: Some(&warn),
        ..AlterInput::default()
    };
    let result = apply_alter_with(&ctx.s.t.ctx.db.lock(), &input, &without_odd);
    let e = app_error(result);
    assert!(e.message.contains("req-7"), "{}", e.message);
    let calls = calls.into_inner();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0,
        json!({"requestId": "req-7", "baseVersionId": odd_id, "objects": ["table `odd`"]})
    );
    let logged = json!(calls.iter().map(|(d, m)| json!([d, m])).collect::<Vec<_>>());
    assert!(!logged.to_string().contains("비밀"));
}

/// 서버 오류(ApplyFailure 가 아닌 예외)는 400 으로 바뀌지 않는다. 처리되지 않은 오류는 500 이고 문구는 로그에만 남는다 (app.rs)
#[tokio::test]
async fn non_apply_failure_errors_stay_server_errors() {
    let ctx = setup().await;
    let broken = |_: &SchemaModel| Err(CoreError::error("출력기 버그"));
    let result = apply(&ctx, ctx.base_id, ADD_AGE, true, &broken);
    assert!(
        matches!(&result, Err(ApiError::Unhandled(e)) if e.to_string() == "출력기 버그"),
        "{result:?}"
    );
}
