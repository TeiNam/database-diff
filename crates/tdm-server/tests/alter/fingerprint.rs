//! describe('POST /versions/:id/alter — 기준 버전 지문')
use serde_json::{Value, json};
use tdm_server::time::{iso_from_ms, ms_from_iso};

use super::{Ctx, Res, dump, dump_with, error_of, int, matches, patched, setup, table_replacing};

const SCRIPT: &str = "ALTER TABLE member ADD x INT;";

/// `REPLACEMENT`: name 컬럼을 title 로 바꾼 shop 덤프
fn replacement() -> String {
    dump_with("shop", &table_replacing("`name`", "`title`"))
}

async fn remove_schema(ctx: &Ctx) -> Res {
    ctx.s
        .t
        .inject("DELETE", &format!("/api/schemas/{}", ctx.schema_id))
        .logged_in(ctx.admin())
        .json(json!({"confirmName": "shop"}))
        .send()
        .await
}

/// 미리보기를 낸 상태. stale 은 그때 받은 지문이다
async fn previewed() -> (Ctx, Value) {
    let ctx = setup().await;
    let preview = ctx
        .alter(ctx.base_id, json!({"script": SCRIPT, "dryRun": true}))
        .await;
    assert_eq!(preview.status, 200);
    let stale = preview.json()["base"].clone();
    assert!(stale.is_object(), "미리보기가 기준 버전 지문을 돌려준다");
    (ctx, stale)
}

fn expect_stale(res: &Res, stale: &Value) {
    assert_eq!(res.status, 409, "{}", res.text());
    let error = error_of(res);
    assert!(error.contains("기준 버전이 바뀌었습니다"), "{error}");
    assert!(error.contains("미리보기를 다시 실행"));
    // 저장된 값을 알려 주지 않는다
    assert!(!res.text().contains(stale["modelHash"].as_str().unwrap()));
}

/// `{ script: SCRIPT, expectedBase }` 로 저장한다
async fn save_with(ctx: &Ctx, expected_base: &Value) -> Res {
    ctx.alter(
        ctx.base_id,
        json!({"script": SCRIPT, "expectedBase": expected_base}),
    )
    .await
}

/// 미리보기가 돌려주는 지문은 저장된 스키마 ID·버전 번호·모델 해시·버전을 만든 시각과 데이터베이스·스키마 이름이다
#[tokio::test]
async fn preview_fingerprint_is_the_stored_identity_of_the_base() {
    let (ctx, stale) = previewed().await;
    let stored = ctx.fingerprint_of(ctx.base_id);
    assert_eq!(
        stale,
        json!({"schemaId": ctx.schema_id, "versionNo": 1, "modelHash": stored["modelHash"], "uploadedAt": stored["uploadedAt"],
               "databaseName": "db-01", "schemaName": "shop", "latestVersionNo": 1})
    );
}

/// 미리보기가 돌려준 지문을 그대로 보내면 저장된다 (그 사이 더 새 버전이 생긴 경우는 historical.rs)
#[tokio::test]
async fn the_preview_fingerprint_saves() {
    let (ctx, stale) = previewed().await;
    let res = save_with(&ctx, &stale).await;
    assert_eq!(res.status, 200, "{}", res.text());
    assert!(matches(
        &res.json(),
        &json!({"status": "ok", "versionNo": 2})
    ));
    let columns = ctx.columns_of(int(&res.json(), "versionId")).await;
    assert_eq!(columns, ["id", "name", "x"]);
}

/// 가장 큰 ID 의 기준 버전을 지우고 다시 올려 ID 가 재사용되면, 미리보기의 지문으로 저장할 때 409 이고 새 버전은 만들어지지 않는다
#[tokio::test]
async fn a_reused_version_id_is_409_until_a_fresh_preview() {
    let (ctx, stale) = previewed().await;
    assert_eq!(ctx.delete_version(ctx.base_id).await.status, 200);
    let again = ctx.ingest("shop", "shop.sql", &replacement());
    // 행 ID 는 같고, 버전 번호는 이어진다
    assert_eq!((again.version_id, again.version_no), (ctx.base_id, 2));
    expect_stale(&save_with(&ctx, &stale).await, &stale);
    assert_eq!(ctx.version_count(), 1);
    assert_eq!(ctx.derivation_count(), 0);
    // 새 미리보기가 돌려주는 지문으로는 저장된다: 바뀐 기준(id, title) 위에 적용한 결과다
    let fresh = ctx
        .alter(ctx.base_id, json!({"script": SCRIPT, "dryRun": true}))
        .await
        .json()["base"]
        .clone();
    assert!(matches(
        &fresh,
        &json!({"schemaId": stale["schemaId"], "versionNo": 2})
    ));
    assert_ne!(fresh["modelHash"], stale["modelHash"]);
    let saved = save_with(&ctx, &fresh).await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    let columns = ctx.columns_of(int(&saved.json(), "versionId")).await;
    assert_eq!(columns, ["id", "title", "x"]);
}

/// 같은 내용을 다시 올려 모델 해시가 같아도 버전 번호가 다르면 다른 버전이다 — 409
#[tokio::test]
async fn same_model_hash_with_another_version_number_is_409() {
    let (ctx, stale) = previewed().await;
    assert_eq!(ctx.delete_version(ctx.base_id).await.status, 200);
    let again = ctx.ingest("shop", "shop.sql", &dump("shop"));
    assert_eq!((again.version_id, again.version_no), (ctx.base_id, 2));
    assert!(matches(
        &ctx.fingerprint_of(ctx.base_id),
        &json!({"schemaId": stale["schemaId"], "modelHash": stale["modelHash"]})
    ));
    expect_stale(&save_with(&ctx, &stale).await, &stale);
    assert_eq!(ctx.version_count(), 1);
}

/// 다른 스키마가 그 행 ID 를 물려받아도 409 — 미리보기한 스키마가 아닌 곳에 파생 버전을 만들지 않는다
#[tokio::test]
async fn another_schema_inheriting_the_row_id_is_409() {
    let (ctx, stale) = previewed().await;
    assert_eq!(ctx.delete_version(ctx.base_id).await.status, 200);
    let other = ctx.ingest("other", "other.sql", &dump("other"));
    assert_eq!(other.version_id, ctx.base_id);
    assert_ne!(
        ctx.fingerprint_of(other.version_id)["schemaId"],
        stale["schemaId"]
    );
    expect_stale(&save_with(&ctx, &stale).await, &stale);
    assert_eq!(ctx.version_count(), 1);
    assert_eq!(ctx.derivation_count(), 0);
}

/// 스키마를 통째로 지우고 같은 이름으로 다시 올려 스키마 ID·버전 번호·행 ID 가 모두 같아져도, 모델이 다르면 409 — 지문의 모델 해시가 가린다
#[tokio::test]
async fn recreated_schema_with_another_model_is_409() {
    let (ctx, stale) = previewed().await;
    let removed = remove_schema(&ctx).await;
    assert_eq!(removed.status, 200, "{}", removed.text());
    let again = ctx.ingest("shop", "shop.sql", &replacement());
    assert_eq!((again.version_id, again.version_no), (ctx.base_id, 1));
    // 모델 해시만 다르다
    assert!(matches(
        &ctx.fingerprint_of(ctx.base_id),
        &json!({"schemaId": stale["schemaId"], "versionNo": stale["versionNo"]})
    ));
    expect_stale(&save_with(&ctx, &stale).await, &stale);
    assert_eq!(ctx.version_count(), 1);
}

/// 스키마를 통째로 지우고 같은 구조를 다른 이름의 스키마에 올려 스키마 ID·버전 번호·행 ID·모델 해시가 모두 같아져도 409 — 다른 스키마에 파생 버전을 만들지 않는다
#[tokio::test]
async fn same_structure_under_another_schema_name_is_409() {
    let (ctx, stale) = previewed().await;
    assert_eq!(remove_schema(&ctx).await.status, 200);
    let other = ctx.ingest("other", "other.sql", &dump("other"));
    assert_eq!((other.version_id, other.version_no), (ctx.base_id, 1));
    let same = json!({"schemaId": stale["schemaId"], "versionNo": stale["versionNo"], "modelHash": stale["modelHash"]});
    assert!(matches(&ctx.fingerprint_of(ctx.base_id), &same));
    expect_stale(&save_with(&ctx, &stale).await, &stale);
    assert_eq!(ctx.version_count(), 1);
    assert_eq!(ctx.derivation_count(), 0);
}

/// 같은 데이터베이스·같은 이름·같은 구조로 다시 만들어 이름까지 같아져도, 버전을 만든 시각이 달라 409.
/// TS 는 가짜 시계로 다시 올리는 시각을 미룬다. 여기서는 다시 올린 뒤 그 시각을 같은 값(미리보기한 버전의 시각 + 1분)으로 고친다
#[tokio::test]
async fn recreated_identical_schema_differs_by_creation_time() {
    let (ctx, stale) = previewed().await;
    assert_eq!(remove_schema(&ctx).await.status, 200);
    let later = ms_from_iso(stale["uploadedAt"].as_str().unwrap()).unwrap() + 60_000;
    let again = ctx.ingest("shop", "shop.sql", &dump("shop"));
    ctx.run(
        "UPDATE schema_versions SET uploaded_at = ? WHERE id = ?",
        (iso_from_ms(later), again.version_id),
    );
    assert_eq!((again.version_id, again.version_no), (ctx.base_id, 1));
    let fingerprint = ctx.fingerprint_of(ctx.base_id);
    assert_eq!(
        patched(&fingerprint, "uploadedAt", None),
        patched(
            &patched(&stale, "uploadedAt", None),
            "latestVersionNo",
            None
        )
    );
    assert_eq!(fingerprint["uploadedAt"], iso_from_ms(later));
    expect_stale(&save_with(&ctx, &stale).await, &stale);
    assert_eq!(ctx.version_count(), 1);
    assert_eq!(ctx.derivation_count(), 0);
}

/// 미리보기에 expectedBase 를 보내도 대조한다 — 맞으면 지문을 돌려주고, 어긋나면 409
#[tokio::test]
async fn preview_with_expected_base_checks_it_too() {
    let (ctx, stale) = previewed().await;
    let dry = |expected: Value| json!({"script": SCRIPT, "dryRun": true, "expectedBase": expected});
    let ok = ctx.alter(ctx.base_id, dry(stale.clone())).await;
    assert_eq!(ok.status, 200, "{}", ok.text());
    assert_eq!(ok.json()["base"], stale);
    let version_no = int(&stale, "versionNo");
    let schema_id = int(&stale, "schemaId");
    let wrong = [
        ("modelHash", json!("0".repeat(64))),
        ("versionNo", json!(version_no + 1)),
        ("schemaId", json!(schema_id + 1)),
        ("uploadedAt", json!("2000-01-01T00:00:00.000Z")),
        ("databaseName", json!("db-02")),
        ("schemaName", json!("other")),
    ];
    for (key, value) in wrong {
        let res = ctx
            .alter(ctx.base_id, dry(patched(&stale, key, Some(value))))
            .await;
        expect_stale(&res, &stale);
    }
}

/// 저장에는 expectedBase 가 필요하다 — 없으면 400 이고 아무것도 만들지 않는다. 미리보기에는 필요 없다
#[tokio::test]
async fn saving_requires_expected_base_but_preview_does_not() {
    let (ctx, _) = previewed().await;
    for payload in [
        json!({"script": SCRIPT}),
        json!({"script": SCRIPT, "dryRun": false}),
    ] {
        let res = ctx.alter(ctx.base_id, payload.clone()).await;
        assert_eq!(res.status, 400, "{payload}");
        assert!(error_of(&res).contains("expectedBase"));
    }
    assert_eq!(ctx.version_count(), 1);
    let preview = ctx
        .alter(ctx.base_id, json!({"script": SCRIPT, "dryRun": true}))
        .await;
    assert_eq!(preview.status, 200);
}

/// expectedBase 의 형식이 틀리면 400 (미리보기도 같다)
#[tokio::test]
async fn malformed_expected_base_is_400() {
    let (ctx, stale) = previewed().await;
    let with = |key: &str, value: Option<Value>| patched(&stale, key, value);
    let malformed = [
        ("객체가 아님", json!("x")),
        ("null", Value::Null),
        ("필드 없음", json!({"schemaId": 1})),
        ("소수 스키마 ID", with("schemaId", Some(json!(1.5)))),
        ("0 버전 번호", with("versionNo", Some(json!(0)))),
        ("문자열 버전 번호", with("versionNo", Some(json!("1")))),
        ("빈 해시", with("modelHash", Some(json!("")))),
        ("숫자 해시", with("modelHash", Some(json!(5)))),
        (
            "너무 긴 해시",
            with("modelHash", Some(json!("a".repeat(129)))),
        ),
        ("시각 없음", with("uploadedAt", None)),
        ("숫자 시각", with("uploadedAt", Some(json!(0)))),
        (
            "너무 긴 시각",
            with("uploadedAt", Some(json!("a".repeat(257)))),
        ),
        (
            "빈 데이터베이스 이름",
            with("databaseName", Some(json!(""))),
        ),
        ("스키마 이름 없음", with("schemaName", None)),
        (
            "너무 긴 스키마 이름",
            with("schemaName", Some(json!("s".repeat(257)))),
        ),
        ("최신 버전 번호 없음", with("latestVersionNo", None)),
        (
            "소수 최신 버전 번호",
            with("latestVersionNo", Some(json!(1.5))),
        ),
        (
            "문자열 최신 버전 번호",
            with("latestVersionNo", Some(json!("1"))),
        ),
    ];
    for (label, expected_base) in malformed {
        for dry_run in [true, false] {
            let body = json!({"script": SCRIPT, "dryRun": dry_run, "expectedBase": expected_base});
            let res = ctx.alter(ctx.base_id, body).await;
            assert_eq!(res.status, 400, "{label} dryRun {dry_run}: {}", res.text());
            let path = res.json()["details"][0]["path"].clone();
            assert!(
                path.as_str().is_some_and(|p| p.starts_with("expectedBase")),
                "{label}: {path}"
            );
        }
    }
    assert_eq!(ctx.version_count(), 1);
}
