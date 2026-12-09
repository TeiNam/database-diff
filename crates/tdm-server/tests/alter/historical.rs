//! describe('POST /versions/:id/alter — 최신이 아닌 기준 버전').
//! 2way 리뷰 5회차 (M-2)·6회차: 저장은 기준 버전이 저장할 때의 최신 SQL 버전이어야 하고, 옛 버전을 기준으로 저장하는 것은 요청이 allowHistoricalBase: true 로 밝힐 때만 받는다
use serde_json::{Value, json};

use super::{
    Ctx, Res, SAMPLE_MD, dump_with, error_of, int, matches, merged, sample_text, setup,
    table_replacing,
};

const SCRIPT: &str = "ALTER TABLE member ADD x INT;";
const ADD_A: &str = "ALTER TABLE member ADD a INT;";
const ADD_Y: &str = "ALTER TABLE member ADD y INT;";

fn replacement() -> String {
    dump_with("shop", &table_replacing("`name`", "`title`"))
}

/// `preview(ctx, id, script, headers)`: 미리보기가 돌려준 base
async fn preview_as(ctx: &Ctx, id: i64, script: &str, cookie: &str) -> Value {
    let res = ctx
        .alter_as(id, json!({"script": script, "dryRun": true}), cookie)
        .await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()["base"].clone()
}

async fn preview(ctx: &Ctx, id: i64, script: &str) -> Value {
    preview_as(ctx, id, script, ctx.admin()).await
}

/// 다른 사용자(dba)가 id 에서 script 를 미리보기·저장한다
async fn save_as_dba(ctx: &Ctx, id: i64, script: &str) -> Value {
    let base = preview_as(ctx, id, script, &ctx.s.dba).await;
    let body = json!({"script": script, "expectedBase": base});
    ctx.alter_as(id, body, &ctx.s.dba).await.json()
}

/// `{ script, expectedBase, ...extra }` 로 저장한다
async fn save_on(ctx: &Ctx, id: i64, script: &str, base: &Value, extra: Value) -> Res {
    let body = merged(json!({"script": script, "expectedBase": base}), extra);
    ctx.alter(id, body).await
}

/// 최신 버전 {id, versionNo}
fn latest_of(saved: &Value) -> Value {
    json!({"id": saved["versionId"], "versionNo": saved["versionNo"]})
}

fn expect_newer(res: &Res, base_no: i64, latest: &Value) {
    assert_eq!(res.status, 409, "{}", res.text());
    let error = error_of(res);
    let newer = format!(
        "기준 버전(v{base_no})보다 더 새 버전(v{})이 있습니다",
        latest["versionNo"]
    );
    assert!(error.contains(&newer), "{error}");
    assert!(error.contains("최신 버전에서 미리보기를 다시 실행하세요"));
    // 화면이 목록을 다시 받아 최신 버전으로 기준 버전을 옮긴다
    assert_eq!(res.json()["details"], json!({"latestVersion": latest}));
}

/// 미리보기 뒤에 다른 사용자가 더 새 버전을 저장했으면 409 — 옛 미리보기로 저장해 최신 버전에서 그 변경이 빠지지 않게 한다
#[tokio::test]
async fn newer_version_saved_after_the_preview_is_409() {
    let ctx = setup().await;
    let mine = preview(&ctx, ctx.base_id, ADD_A).await;
    assert!(matches(
        &mine,
        &json!({"versionNo": 1, "latestVersionNo": 1})
    ));
    let theirs = save_as_dba(&ctx, ctx.base_id, "ALTER TABLE member ADD b INT;").await;
    assert!(matches(&theirs, &json!({"status": "ok", "versionNo": 2})));
    let res = save_on(&ctx, ctx.base_id, ADD_A, &mine, json!({})).await;
    expect_newer(&res, 1, &latest_of(&theirs));
    assert_eq!(ctx.version_count(), 2);
    assert_eq!(ctx.derivation_count(), 1);
    // 최신 버전에서 다시 낸 미리보기로는 저장되고, 앞 사람의 변경이 남는다
    let theirs_id = int(&theirs, "versionId");
    let again = preview(&ctx, theirs_id, ADD_A).await;
    let saved = save_on(&ctx, theirs_id, ADD_A, &again, json!({})).await;
    assert!(matches(
        &saved.json(),
        &json!({"status": "ok", "versionNo": 3})
    ));
    let columns = ctx.columns_of(int(&saved.json(), "versionId")).await;
    assert_eq!(columns, ["id", "name", "b", "a"]);
}

/// Claude M-1: 대화상자를 연 뒤·미리보기 전에 다른 사용자가 더 새 버전을 저장했어도 409 — allowHistoricalBase 없이는 옛 기준 버전으로 저장하지 않는다
#[tokio::test]
async fn newer_version_saved_before_the_preview_is_409_without_allow_historical_base() {
    let ctx = setup().await;
    let theirs = save_as_dba(&ctx, ctx.base_id, "ALTER TABLE member ADD b INT;").await;
    let mine = preview(&ctx, ctx.base_id, ADD_A).await;
    assert!(matches(
        &mine,
        &json!({"versionNo": 1, "latestVersionNo": 2})
    ));
    for extra in [json!({}), json!({"allowHistoricalBase": false})] {
        let res = save_on(&ctx, ctx.base_id, ADD_A, &mine, extra).await;
        expect_newer(&res, 1, &latest_of(&theirs));
    }
    assert_eq!(ctx.version_count(), 2);
    assert_eq!(ctx.derivation_count(), 1);
}

/// Codex #1 — 편집자 셋: 409 가 알려 준 버전에서 다시 낸 미리보기도 그 뒤에 저장된 버전이 있으면 409 이고, 최신 버전에서 다시 내면 b·c·a 가 모두 남는다
#[tokio::test]
async fn three_editors_keep_every_change() {
    let ctx = setup().await;
    let a_on_v1 = preview(&ctx, ctx.base_id, ADD_A).await;
    let v2 = save_as_dba(&ctx, ctx.base_id, "ALTER TABLE member ADD b INT;").await;
    let res = save_on(&ctx, ctx.base_id, ADD_A, &a_on_v1, json!({})).await;
    expect_newer(&res, 1, &latest_of(&v2));
    // A 가 목록을 다시 받기 전에 C 가 저장한다
    let v2_id = int(&v2, "versionId");
    let v3 = save_as_dba(&ctx, v2_id, "ALTER TABLE member ADD c INT;").await;
    assert!(matches(&v3, &json!({"status": "ok", "versionNo": 3})));
    let a_on_v2 = preview(&ctx, v2_id, ADD_A).await;
    assert!(matches(
        &a_on_v2,
        &json!({"versionNo": 2, "latestVersionNo": 3})
    ));
    let res = save_on(&ctx, v2_id, ADD_A, &a_on_v2, json!({})).await;
    expect_newer(&res, 2, &latest_of(&v3));
    assert_eq!(ctx.version_count(), 3);
    let v3_id = int(&v3, "versionId");
    let a_on_v3 = preview(&ctx, v3_id, ADD_A).await;
    let saved = save_on(&ctx, v3_id, ADD_A, &a_on_v3, json!({})).await;
    assert!(matches(
        &saved.json(),
        &json!({"status": "ok", "versionNo": 4})
    ));
    let columns = ctx.columns_of(int(&saved.json(), "versionId")).await;
    assert_eq!(columns, ["id", "name", "b", "c", "a"]);
}

/// 업로드로 올라온 SQL 버전도 더 새 버전이다 — MD 버전은 ALTER 의 기준이 될 수 없어 세지 않는다
#[tokio::test]
async fn uploaded_sql_versions_count_but_md_versions_do_not() {
    let ctx = setup().await;
    let mine = preview(&ctx, ctx.base_id, SCRIPT).await;
    // v2 (MD)
    ctx.ingest("shop", SAMPLE_MD, &sample_text(SAMPLE_MD));
    let saved = save_on(&ctx, ctx.base_id, SCRIPT, &mine, json!({})).await;
    assert!(matches(
        &saved.json(),
        &json!({"status": "ok", "versionNo": 3})
    ));
    let saved_id = int(&saved.json(), "versionId");
    let next = preview(&ctx, saved_id, ADD_Y).await;
    assert!(matches(
        &next,
        &json!({"versionNo": 3, "latestVersionNo": 3})
    ));
    // v4 (SQL)
    let uploaded = ctx.ingest("shop", "shop.sql", &replacement());
    let res = save_on(&ctx, saved_id, ADD_Y, &next, json!({})).await;
    expect_newer(&res, 3, &json!({"id": uploaded.version_id, "versionNo": 4}));
    assert_eq!(ctx.version_count(), 4);
}

/// 사용자가 옛 버전을 기준으로 직접 고른 저장(allowHistoricalBase: true)은 더 새 버전이 있어도, 미리보기 뒤에 새 버전이 더 생겨도 저장된다
#[tokio::test]
async fn allow_historical_base_saves_on_an_old_base() {
    let ctx = setup().await;
    // v2
    ctx.ingest("shop", "shop.sql", &replacement());
    let mine = preview(&ctx, ctx.base_id, SCRIPT).await;
    assert!(matches(
        &mine,
        &json!({"versionNo": 1, "latestVersionNo": 2})
    ));
    // v3
    let label = dump_with("shop", &table_replacing("`name`", "`label`"));
    ctx.ingest("shop", "shop.sql", &label);
    let historical = json!({"allowHistoricalBase": true});
    let res = save_on(&ctx, ctx.base_id, SCRIPT, &mine, historical.clone()).await;
    assert_eq!(res.status, 200, "{}", res.text());
    assert!(matches(
        &res.json(),
        &json!({"status": "ok", "versionNo": 4})
    ));
    let id = int(&res.json(), "versionId");
    assert_eq!(ctx.columns_of(id).await, ["id", "name", "x"]);
    // 최신 기준 버전에 보내도 그대로 저장된다
    let next = preview(&ctx, id, ADD_Y).await;
    let latest = save_on(&ctx, id, ADD_Y, &next, historical).await;
    assert!(matches(
        &latest.json(),
        &json!({"status": "ok", "versionNo": 5})
    ));
}

/// allowHistoricalBase 도 기준 버전 지문 대조는 건너뛰지 않는다 — 지운 기준 버전의 ID 를 다른 버전이 물려받으면 409
#[tokio::test]
async fn allow_historical_base_still_checks_the_fingerprint() {
    let ctx = setup().await;
    let stale = preview(&ctx, ctx.base_id, SCRIPT).await;
    assert_eq!(ctx.delete_version(ctx.base_id).await.status, 200);
    let again = ctx.ingest("shop", "shop.sql", &replacement());
    assert_eq!(again.version_id, ctx.base_id);
    let historical = json!({"allowHistoricalBase": true});
    let res = save_on(&ctx, ctx.base_id, SCRIPT, &stale, historical).await;
    assert_eq!(res.status, 409, "{}", res.text());
    assert!(error_of(&res).contains("기준 버전이 바뀌었습니다"));
    assert_eq!(ctx.version_count(), 1);
}

/// allowHistoricalBase 는 참·거짓만 받는다 (미리보기도 같다)
#[tokio::test]
async fn allow_historical_base_accepts_only_booleans() {
    let ctx = setup().await;
    for allow in [json!("true"), json!(1), Value::Null] {
        for dry_run in [true, false] {
            let body = json!({"script": SCRIPT, "dryRun": dry_run, "expectedBase": ctx.fingerprint(ctx.base_id), "allowHistoricalBase": allow});
            let res = ctx.alter(ctx.base_id, body).await;
            assert_eq!(res.status, 400, "{allow} dryRun {dry_run}: {}", res.text());
            assert_eq!(res.json()["details"][0]["path"], "allowHistoricalBase");
        }
    }
    assert_eq!(ctx.version_count(), 1);
}

/// 같은 expectedBase 로 다시 저장하면 지금처럼 duplicate 로 처음 저장한 버전을 돌려준다.
/// 중복 판정이 먼저고 새 버전을 만들 때만 기준 버전이 최신인지 본다
#[tokio::test]
async fn saving_again_with_the_same_expected_base_is_duplicate() {
    let ctx = setup().await;
    let mine = preview(&ctx, ctx.base_id, SCRIPT).await;
    let other_tab = preview(&ctx, ctx.base_id, SCRIPT).await;
    let first = save_on(&ctx, ctx.base_id, SCRIPT, &mine, json!({})).await;
    assert!(matches(
        &first.json(),
        &json!({"status": "ok", "versionNo": 2})
    ));
    let first_id = int(&first.json(), "versionId");
    for expected in [&mine, &other_tab] {
        let again = save_on(&ctx, ctx.base_id, SCRIPT, expected, json!({})).await;
        assert_eq!(again.status, 200, "{}", again.text());
        let duplicate = json!({"status": "duplicate", "versionId": first_id, "versionNo": 2});
        assert!(matches(&again.json(), &duplicate), "{}", again.text());
    }
    assert_eq!(ctx.version_count(), 2);
    assert_eq!(ctx.derivation_count(), 1);
    // 결과가 다르면(다른 스크립트) 중복이 아니라, 기준 버전이 최신이 아니어서 막는다
    let res = save_on(&ctx, ctx.base_id, ADD_Y, &mine, json!({})).await;
    expect_newer(&res, 1, &latest_of(&first.json()));
}

/// 미리보기는 expectedBase 의 지문만 대조한다 — 기준 버전이 최신인지는 저장이 새 버전을 만들 때 본다. 새 미리보기는 지금의 최신 SQL 버전 번호를 돌려준다
#[tokio::test]
async fn preview_checks_only_the_fingerprint_and_reports_the_latest_number() {
    let ctx = setup().await;
    let mine = preview(&ctx, ctx.base_id, SCRIPT).await;
    // v2
    let uploaded = ctx.ingest("shop", "shop.sql", &replacement());
    let body = json!({"script": SCRIPT, "dryRun": true, "expectedBase": mine});
    let dry = ctx.alter(ctx.base_id, body).await;
    assert_eq!(dry.status, 200, "{}", dry.text());
    assert_eq!(
        dry.json()["base"],
        merged(mine.clone(), json!({"latestVersionNo": 2}))
    );
    let res = save_on(&ctx, ctx.base_id, SCRIPT, &mine, json!({})).await;
    expect_newer(&res, 1, &json!({"id": uploaded.version_id, "versionNo": 2}));
    assert_eq!(ctx.version_count(), 2);
}
