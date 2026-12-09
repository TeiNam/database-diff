//! describe('POST /versions/:id/alter — CREATE·DROP·RENAME TABLE·루틴')
use serde_json::{Value, json};
use tdm_core::model::EvidenceLevel;

use super::{fixture, int, matches, names, setup};

/// 테이블 이름 변경은 테이블·컬럼 rename 매핑으로 저장되고, 기준과 비교하면 RENAME 으로 나온다
#[tokio::test]
async fn table_rename_is_saved_as_rename_mappings_and_diffs_as_rename() {
    let ctx = setup().await;
    let script =
        "RENAME TABLE member TO customer;\nALTER TABLE customer RENAME COLUMN name TO full_name;";
    let res = ctx.save(ctx.base_id, json!({"script": script})).await;
    assert!(
        matches(
            &res.json(),
            &json!({"status": "ok", "applied": 2, "changes": [{"kind": "table", "name": "customer", "op": "rename"}]})
        ),
        "{}",
        res.text()
    );
    let id = int(&res.json(), "versionId");
    assert_eq!(
        ctx.renames(ctx.base_id, id),
        json!([
            {"kind": "table", "from": "member", "to": "customer"},
            {"kind": "column", "table": "customer", "from": "name", "to": "full_name"},
        ])
    );
    let diff = ctx
        .get_json(&format!("/api/diff?base={}&target={id}", ctx.base_id))
        .await;
    assert_eq!(
        diff["renames"],
        json!([
            {"kind": "table", "from": "member", "to": "customer", "source": "manual"},
            {"kind": "column", "table": "customer", "from": "name", "to": "full_name", "source": "manual"},
        ])
    );
    let ddl = diff["ddl"].as_str().unwrap();
    assert!(ddl.contains("RENAME TABLE"));
    assert!(!ddl.contains("DROP TABLE") && !ddl.contains("CREATE TABLE"));
}

/// 테이블 생성·삭제는 add·drop 으로 나오고, 기준의 완전한 판정을 물려받아 삭제 문장이 실행 문장이 된다
#[tokio::test]
async fn create_and_drop_table_inherit_complete_evidence_so_drops_execute() {
    let ctx = setup().await;
    let script = "CREATE TABLE orders (id INT NOT NULL AUTO_INCREMENT, PRIMARY KEY (id));\nDROP TABLE member;";
    let preview = ctx
        .alter(ctx.base_id, json!({"script": script, "dryRun": true}))
        .await;
    let changes = json!([
        {"kind": "table", "name": "member", "op": "drop"},
        {"kind": "table", "name": "orders", "op": "add"},
    ]);
    assert_eq!(
        preview.json(),
        json!({"status": "preview", "applied": 2, "renames": [], "changes": changes, "base": ctx.fingerprint(ctx.base_id)})
    );
    let saved = ctx
        .save(
            ctx.base_id,
            json!({"script": script, "expectedBase": preview.json()["base"]}),
        )
        .await;
    let id = int(&saved.json(), "versionId");
    assert_eq!(
        ctx.evidence(id).map(|e| e.level),
        Some(EvidenceLevel::Complete)
    );
    let diff = ctx
        .get_json(&format!("/api/diff?base={}&target={id}", ctx.base_id))
        .await;
    let executed: Vec<&str> = diff["statements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| !truthy(s.get("comment")))
        .map(|s| s["sql"].as_str().unwrap())
        .collect();
    assert!(executed.contains(&"DROP TABLE `member`"), "{executed:?}");
}

/// 루틴을 만들고 지우는 스크립트: 파생 버전에 루틴이 실리고, 재판정에서도 stale 이 아니다
#[tokio::test]
async fn routine_scripts_carry_routines_into_the_derived_version() {
    let ctx = setup().await;
    let shop = ctx.ingest("shop_full", "shop.sql", &fixture("td-export-0152/shop.sql"));
    let script = "DELIMITER ;;\nCREATE FUNCTION fn_double(x INT) RETURNS INT DETERMINISTIC\nBEGIN\n  RETURN x * 2;\nEND;;\nDELIMITER ;\nDROP PROCEDURE mark_paid;";
    let res = ctx.save(shop.version_id, json!({"script": script})).await;
    assert!(
        matches(&res.json(), &json!({"status": "ok", "applied": 2})),
        "{}",
        res.text()
    );
    let changes = res.json()["changes"].as_array().unwrap().clone();
    for expected in [
        json!({"kind": "function", "name": "fn_double", "op": "add"}),
        json!({"kind": "procedure", "name": "mark_paid", "op": "drop"}),
    ] {
        assert!(changes.contains(&expected), "{changes:?}");
    }
    let id = int(&res.json(), "versionId");
    let detail = ctx.get_json(&format!("/api/versions/{id}")).await;
    let mut routines = names(&detail["model"]["routines"]);
    routines.sort();
    assert_eq!(routines, ["fn_double", "tax"]);
    let mut functions: Vec<String> = detail["objects"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["kind"] == "function")
        .map(|o| o["name"].as_str().unwrap().to_owned())
        .collect();
    functions.sort();
    assert_eq!(functions, ["fn_double", "tax"]);
    let source = ctx.get(&format!("/api/versions/{id}/source")).await.text();
    assert!(source.contains("FUNCTION `fn_double`"));
    assert!(!source.contains("mark_paid"));
    assert_eq!(ctx.evidence(id), ctx.evidence(shop.version_id));
    ctx.run("UPDATE schema_version_evidence SET judge_rev = 0", []);
    ctx.backfill();
    assert_eq!(ctx.stale_reason(id), None);
    assert_eq!(
        ctx.evidence(id).map(|e| e.level),
        Some(EvidenceLevel::Complete)
    );
}

/// JS 의 참: 없음·null·false·0·빈 문자열이 아니다
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(_) => true,
    }
}
