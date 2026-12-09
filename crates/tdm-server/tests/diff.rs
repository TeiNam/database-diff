//! diff.test.ts. 'LruCache' 시험은 services/cache.rs 의 단위 시험이다(Task 9).
//! 끝의 경우는 TS 대응이 없다: 거부되는 세션의 rename 저장·diff 읽기 (ARCC 음성 시험, 판정 S11)
mod common;

use common::{LoggedIn, Res, SAMPLE_SQL, denied_sessions, logged_in_app, matches, sample_text};
use serde_json::{Value, json};
use tdm_core::diff::RenameMapping;
use tdm_server::repos::renames::replace_renames;

/// `upload(ctx, filename, content, schemaName = 'sample-app')`: admin 이 Database 'db' 에 올린 버전 id
async fn upload(s: &LoggedIn, filename: &str, content: &str, schema_name: &str) -> i64 {
    let meta = json!([{"filename": filename, "databaseName": "db", "schemaName": schema_name}])
        .to_string();
    let res =
        s.t.inject("POST", "/api/uploads")
            .logged_in(&s.admin)
            .multipart(&[("meta", &meta)], &[(filename, content.as_bytes())])
            .send()
            .await;
    let id = res.json()["results"][0]["versionId"].as_i64();
    id.unwrap_or_else(|| panic!("업로드 실패: {}", res.text()))
}

fn sql() -> String {
    sample_text(SAMPLE_SQL)
}

/// `SQL.replace('`feature` varchar(50) NOT NULL', …)` (JS 의 문자열 replace 는 첫 자리만 바꾼다)
fn sql_v2() -> String {
    sql().replacen(
        "`feature` varchar(50) NOT NULL",
        "`feature` varchar(80) NOT NULL",
        1,
    )
}

async fn get_res(s: &LoggedIn, url: &str) -> Res {
    s.t.inject("GET", url).logged_in(&s.viewer).send().await
}

/// `get(ctx, base, target)`: viewer 가 본 diff 응답
async fn get(s: &LoggedIn, base: i64, target: i64) -> Value {
    let res = get_res(s, &format!("/api/diff?base={base}&target={target}")).await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()
}

/// `put(ctx, base, target, renames)`: dba 의 rename 저장
async fn put(s: &LoggedIn, base: i64, target: i64, renames: Value) -> Res {
    s.t.inject("PUT", "/api/diff/renames")
        .logged_in(&s.dba)
        .json(json!({"base": base, "target": target, "renames": renames}))
        .send()
        .await
}

/// 배열 항목마다 `item[key]`
fn pluck(list: &Value, key: &str) -> Vec<Value> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item[key].clone())
        .collect()
}

fn ddl(body: &Value) -> &str {
    body["ddl"].as_str().unwrap()
}

/// `body.statements.filter((st) => !st.comment)`
fn runnable(body: &Value) -> Vec<Value> {
    body["statements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|st| st["comment"] != true)
        .cloned()
        .collect()
}

/// 테이블 하나(`id int NOT NULL` 과 컬럼 하나, PK id)의 CREATE 문
fn keyed_table(name: &str, column: &str) -> String {
    format!(
        "CREATE TABLE `{name}` (\n  `id` int NOT NULL,\n  `{column}` varchar(20) NOT NULL,\n  PRIMARY KEY (`id`)\n);"
    )
}

/// `CREATE TABLE \`name\` (\n  \`id\` int NOT NULL\n);` 를 줄바꿈으로 이은 덤프
fn id_tables(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("CREATE TABLE `{name}` (\n  `id` int NOT NULL\n);"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// legacy.members 의 DMS 룰: selection·테이블 rename members→member, `column` 이면 컬럼 rename nick→nickname 도
fn members_rules(column: bool) -> Value {
    let locator = json!({"schema-name": "legacy", "table-name": "members"});
    let mut rules = vec![
        json!({"rule-type": "selection", "rule-id": "1", "rule-name": "1", "object-locator": locator, "rule-action": "include"}),
        json!({"rule-type": "transformation", "rule-id": "2", "rule-name": "2", "rule-target": "table", "object-locator": locator, "rule-action": "rename", "value": "member"}),
    ];
    if column {
        rules.push(json!({"rule-type": "transformation", "rule-id": "3", "rule-name": "3", "rule-target": "column", "object-locator": {"schema-name": "legacy", "table-name": "members", "column-name": "nick"}, "rule-action": "rename", "value": "nickname"}));
    }
    Value::Array(rules)
}

/// admin 이 (from, to) Schema 쌍에 `{rules}` 매핑을 올린다
async fn upload_mapping(s: &LoggedIn, diff: &Value, rules: Value) {
    let payload = json!({
        "fromSchemaId": diff["base"]["schemaId"],
        "toSchemaId": diff["target"]["schemaId"],
        "filename": "m.json",
        "source": json!({"rules": rules}).to_string(),
    });
    let res =
        s.t.inject("POST", "/api/migrations")
            .logged_in(&s.admin)
            .json(payload)
            .send()
            .await;
    assert_eq!(res.status, 201, "{}", res.text());
}

// describe('GET /api/diff')

/// 두 버전의 diff·문장·DDL·양쪽 모델
#[tokio::test]
async fn diff_statements_ddl_and_both_models_of_two_versions() {
    let s = logged_in_app().await;
    let v1 = upload(&s, SAMPLE_SQL, &sql(), "sample-app").await;
    let v2 = upload(&s, SAMPLE_SQL, &sql_v2(), "sample-app").await;
    let res = get_res(&s, &format!("/api/diff?base={v1}&target={v2}")).await;
    assert_eq!(res.status, 200);
    let body = res.json();
    assert_eq!(body["base"]["versionNo"], 1);
    assert_eq!(body["target"]["versionNo"], 2);
    assert_eq!(
        pluck(&body["diff"]["tables"], "name"),
        [json!("ai_usage_log")]
    );
    assert!(ddl(&body).contains("MODIFY COLUMN `feature` varchar(80) NOT NULL"));
    let first =
        json!({"object": "ai_usage_log", "kind": "table", "op": "modify", "comment": false});
    assert!(
        matches(&body["statements"][0], &first),
        "{}",
        body["statements"][0]
    );
    assert_eq!(body["baseModel"]["tables"].as_array().unwrap().len(), 33);
    assert_eq!(body["renames"], json!([]));
}

/// 다른 Schema의 버전과도 비교하고, 없는 버전은 404, 잘못된 쿼리는 400
#[tokio::test]
async fn compares_across_schemas_missing_version_is_404_and_bad_query_is_400() {
    let s = logged_in_app().await;
    let a = upload(&s, "a.sql", "CREATE TABLE `t` (\n  `x` int\n);", "stg").await;
    let b = upload(&s, "b.sql", "CREATE TABLE `t` (\n  `x` bigint\n);", "prod").await;
    assert!(ddl(&get(&s, a, b).await).contains("MODIFY COLUMN `x` bigint"));
    let missing = get_res(&s, &format!("/api/diff?base={a}&target=999")).await;
    assert_eq!(missing.status, 404);
    assert_eq!(get_res(&s, "/api/diff?base=x").await.status, 400);
}

// describe('PUT /api/diff/renames')

/// rename 매핑을 저장하면 diff가 다시 계산되고, 잘못된 매핑은 400
#[tokio::test]
async fn saving_renames_recomputes_the_diff_and_bad_mappings_are_400() {
    let s = logged_in_app().await;
    let members = "CREATE TABLE `members` (\n  `id` int NOT NULL,\n  PRIMARY KEY (`id`)\n);";
    let member = "CREATE TABLE `member` (\n  `id` int NOT NULL,\n  PRIMARY KEY (`id`)\n);";
    let v1 = upload(&s, "s.sql", members, "sample-app").await;
    let v2 = upload(&s, "s.sql", member, "sample-app").await;
    let before = get(&s, v1, v2).await;
    let table_rename = json!([{"kind": "table", "from": "members", "to": "member"}]);
    assert_eq!(before["diff"]["renameCandidates"], table_rename);

    let denied =
        s.t.inject("PUT", "/api/diff/renames")
            .logged_in(&s.viewer)
            .json(json!({"base": v1, "target": v2, "renames": table_rename}))
            .send()
            .await;
    assert_eq!(denied.status, 403); // viewer 는 읽기 전용

    let bad = put(
        &s,
        v1,
        v2,
        json!([{"kind": "column", "from": "a", "to": "b"}]),
    )
    .await;
    assert_eq!(bad.status, 400);

    let saved = put(&s, v1, v2, table_rename).await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    assert_eq!(
        pluck(&saved.json()["diff"]["tables"], "op"),
        [json!("rename")]
    );
    assert!(ddl(&saved.json()).contains("RENAME TABLE `members` TO `member`"));

    let reloaded = get(&s, v1, v2).await;
    assert_eq!(
        reloaded["renames"],
        json!([{"kind": "table", "from": "members", "to": "member", "source": "manual"}])
    );

    let cleared = put(&s, v1, v2, json!([])).await;
    assert_eq!(
        pluck(&cleared.json()["diff"]["tables"], "op"),
        [json!("drop"), json!("add")]
    );
}

// describe('Database 이름 변경과 diff 캐시')

/// PATCH 로 이름을 바꾸면 캐시된 diff 응답 메타도 새 이름이다
#[tokio::test]
async fn renaming_the_database_renames_the_cached_diff_meta() {
    let s = logged_in_app().await;
    let v1 = upload(&s, SAMPLE_SQL, &sql(), "sample-app").await;
    let v2 = upload(&s, SAMPLE_SQL, &sql_v2(), "sample-app").await;
    let before = get(&s, v1, v2).await;
    assert_eq!(before["base"]["databaseName"], "db");
    let url = format!("/api/databases/{}", before["base"]["databaseId"]);
    let patched =
        s.t.inject("PATCH", &url)
            .logged_in(&s.admin)
            .json(json!({"name": "db-renamed"}))
            .send()
            .await;
    assert_eq!(patched.status, 200);
    let after = get(&s, v1, v2).await;
    assert_eq!(
        [
            &after["base"]["databaseName"],
            &after["target"]["databaseName"]
        ],
        [&json!("db-renamed"), &json!("db-renamed")]
    );
}

// describe('수동 rename 의 역방향 적용')

/// (v1,v2) 에 저장한 테이블·컬럼 rename 을 (v2,v1) 에서는 뒤집어 적용한다 (column 의 table 은 TARGET 쪽 이름)
#[tokio::test]
async fn renames_saved_for_v1_v2_are_inverted_for_v2_v1_with_target_table_names() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "s.sql", &keyed_table("members", "nick"), "sample-app").await;
    let v2 = upload(
        &s,
        "s.sql",
        &keyed_table("member", "nickname"),
        "sample-app",
    )
    .await;
    get(&s, v2, v1).await; // 저장 전 역방향 결과가 캐시에 남아도 저장 뒤에는 다시 계산된다
    let renames = json!([
        {"kind": "table", "from": "members", "to": "member"},
        {"kind": "column", "table": "member", "from": "nick", "to": "nickname"},
    ]);
    assert_eq!(put(&s, v1, v2, renames).await.status, 200);

    let rev = get(&s, v2, v1).await;
    assert_eq!(
        rev["renames"],
        json!([
            {"kind": "table", "from": "member", "to": "members", "source": "manual", "reversed": true},
            {"kind": "column", "table": "members", "from": "nickname", "to": "nick", "source": "manual", "reversed": true},
        ])
    );
    assert_eq!(rev["diff"]["ignoredRenames"], json!([]));
    assert!(ddl(&rev).contains("RENAME TABLE `member` TO `members`"));
    assert!(ddl(&rev).contains("RENAME COLUMN `nickname` TO `nick`"));
    assert!(!ddl(&rev).contains("DROP"));
}

/// 정방향 쌍에 수동 매핑이 있으면 역쌍 매핑은 쓰지 않는다
#[tokio::test]
async fn reverse_pair_renames_are_unused_when_the_pair_has_its_own() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "s.sql", &id_tables(&["a", "c"]), "sample-app").await;
    let v2 = upload(&s, "s.sql", &id_tables(&["b", "d"]), "sample-app").await;
    put(
        &s,
        v1,
        v2,
        json!([{"kind": "table", "from": "a", "to": "b"}]),
    )
    .await;
    put(
        &s,
        v2,
        v1,
        json!([{"kind": "table", "from": "d", "to": "c"}]),
    )
    .await;
    assert_eq!(
        get(&s, v2, v1).await["renames"],
        json!([{"kind": "table", "from": "d", "to": "c", "source": "manual"}])
    );
}

// describe('수동 rename 역방향 적용 — DMS 테이블 rename·중복 대상·해제')

/// DMS 테이블 rename(members→member) + 수동 컬럼 rename 의 역방향은 DMS 대응 테이블 이름으로 뒤집는다
#[tokio::test]
async fn reverse_of_dms_table_rename_plus_manual_column_rename_uses_dms_table_names() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "a.sql", &keyed_table("members", "nick"), "legacy").await;
    let v2 = upload(&s, "b.sql", &keyed_table("member", "nickname"), "newapp").await;
    let forward = get(&s, v1, v2).await;
    get(&s, v2, v1).await;
    upload_mapping(&s, &forward, members_rules(false)).await;
    let column = json!([{"kind": "column", "table": "member", "from": "nick", "to": "nickname"}]);
    assert_eq!(put(&s, v1, v2, column).await.status, 200);

    let rev = get(&s, v2, v1).await;
    let inverted = json!({"kind": "column", "table": "members", "from": "nickname", "to": "nick", "source": "manual", "reversed": true});
    assert!(
        rev["renames"].as_array().unwrap().contains(&inverted),
        "{}",
        rev["renames"]
    );
    assert!(ddl(&rev).contains("RENAME COLUMN `nickname` TO `nick`"));
    assert!(!ddl(&rev).contains("DROP"));
}

/// 같은 대상으로 가는 매핑(c→b, a→b)은 저장 단계에서 거부한다
#[tokio::test]
async fn mappings_sharing_a_target_are_rejected_on_save() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "s.sql", &id_tables(&["a", "c"]), "sample-app").await;
    let v2 = upload(&s, "s.sql", &id_tables(&["b"]), "sample-app").await;
    let renames = json!([
        {"kind": "table", "from": "c", "to": "b"},
        {"kind": "table", "from": "a", "to": "b"},
    ]);
    let res = put(&s, v1, v2, renames).await;
    assert_eq!(res.status, 400);
    let error = res.json()["error"].as_str().unwrap().to_owned();
    assert!(error.contains("같은 이름(b)"), "{error}");
}

/// 역쌍 매핑 사본을 이 쌍에 저장했다가 모두 해제하면 역쌍 매핑이 되살아나지 않는다
#[tokio::test]
async fn clearing_a_saved_copy_of_reverse_pair_renames_does_not_revive_them() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "s.sql", &id_tables(&["members"]), "sample-app").await;
    let v2 = upload(&s, "s.sql", &id_tables(&["member"]), "sample-app").await;
    put(
        &s,
        v1,
        v2,
        json!([{"kind": "table", "from": "members", "to": "member"}]),
    )
    .await;
    assert_eq!(
        get(&s, v2, v1).await["renames"],
        json!([{"kind": "table", "from": "member", "to": "members", "source": "manual", "reversed": true}])
    );
    // 후보 처리 때 이 쌍에 사본 저장
    put(
        &s,
        v2,
        v1,
        json!([{"kind": "table", "from": "member", "to": "members"}]),
    )
    .await;
    assert_eq!(put(&s, v2, v1, json!([])).await.status, 200);
    let rev = get(&s, v2, v1).await;
    assert_eq!(rev["renames"], json!([]));
    assert_eq!(
        pluck(&rev["diff"]["tables"], "op"),
        [json!("drop"), json!("add")]
    );
}

// describe('rename 3회차 — 역방향은 적용된 매핑만, 수동 테이블 rename 과 DMS 컬럼 대응')

/// 이미 저장된 c→b, a→b 는 매핑 충돌 — 정방향·역방향 모두 적용하지 않고 a·b·c 문장을 실행하지 않는다.
/// 17회차 2 개정: 서로 다른 원본이 같은 목적지로 가는 매핑은 어느 것도 적용하지 않고 관련 문장을 수동 확인으로 돌린다
#[tokio::test]
async fn saved_c_to_b_and_a_to_b_conflict_in_both_directions_and_run_nothing() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "s.sql", &id_tables(&["a", "c"]), "sample-app").await;
    let v2 = upload(&s, "s.sql", &id_tables(&["b"]), "sample-app").await;
    // 2회차 저장 검증 이전에 남은 데이터 (라우트를 거치지 않고 저장)
    let saved: Vec<RenameMapping> = serde_json::from_value(json!([
        {"kind": "table", "from": "c", "to": "b"},
        {"kind": "table", "from": "a", "to": "b"},
    ]))
    .unwrap();
    replace_renames(&s.t.ctx.db.lock(), v1, v2, &saved, 1).unwrap();
    let fwd = get(&s, v1, v2).await;
    let renamed: Vec<&Value> = fwd["diff"]["tables"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["op"] == "rename")
        .collect();
    assert_eq!(renamed, Vec::<&Value>::new());
    assert_eq!(
        pluck(&fwd["diff"]["ignoredRenames"], "reason"),
        [json!("매핑 충돌"), json!("매핑 충돌")]
    );
    assert_eq!(runnable(&fwd), Vec::<Value>::new());
    let rev = get(&s, v2, v1).await;
    assert_eq!(
        rev["renames"],
        json!([
            {"kind": "table", "from": "b", "to": "c", "source": "manual", "reversed": true},
            {"kind": "table", "from": "b", "to": "a", "source": "manual", "reversed": true},
        ])
    );
    assert_eq!(runnable(&rev), Vec::<Value>::new());
}

/// To-Be: member(id, nickname) 와 `other`(id, nickname)
fn member_and(other: &str) -> String {
    [
        keyed_table("member", "nickname"),
        keyed_table(other, "nickname"),
    ]
    .join("\n")
}

/// DMS members→member·nick→nickname 의 테이블만 수동 members→customer 로 덮으면 DMS 컬럼 rename 은 customer 에 붙는다
#[tokio::test]
async fn manual_table_override_moves_dms_column_renames_to_the_new_table() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "a.sql", &keyed_table("members", "nick"), "legacy").await;
    let v2 = upload(&s, "b.sql", &member_and("customer"), "newapp").await;
    let d0 = get(&s, v1, v2).await;
    upload_mapping(&s, &d0, members_rules(true)).await;
    let renames = json!([{"kind": "table", "from": "members", "to": "customer"}]);
    assert_eq!(put(&s, v1, v2, renames).await.status, 200);

    let fwd = get(&s, v1, v2).await;
    let moved = json!({"kind": "column", "table": "customer", "from": "nick", "to": "nickname", "source": "dms"});
    assert!(
        fwd["renames"].as_array().unwrap().contains(&moved),
        "{}",
        fwd["renames"]
    );
    assert_eq!(fwd["diff"]["ignoredRenames"], json!([]));
    assert!(ddl(&fwd).contains("RENAME TABLE `members` TO `customer`"));
    assert!(ddl(&fwd).contains("RENAME COLUMN `nick` TO `nickname`"));
    assert!(!ddl(&fwd).contains("DROP COLUMN"));
}

// describe('rename 4회차 — 역방향은 정방향에서 최종 적용된 rename 만 뒤집는다')

/// DMS members→member 를 수동 members→zcustomer 로 덮으면 역방향은 DMS member→members 를 뒤집지 않는다
#[tokio::test]
async fn reverse_does_not_invert_dms_table_rename_overridden_by_manual() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "a.sql", &keyed_table("members", "nick"), "legacy").await;
    let v2 = upload(&s, "b.sql", &member_and("zcustomer"), "newapp").await;
    let d0 = get(&s, v1, v2).await;
    upload_mapping(&s, &d0, members_rules(true)).await;
    let renames = json!([{"kind": "table", "from": "members", "to": "zcustomer"}]);
    assert_eq!(put(&s, v1, v2, renames).await.status, 200);
    let fwd = get(&s, v1, v2).await;
    assert!(ddl(&fwd).contains("RENAME TABLE `members` TO `zcustomer`"));

    let rev = get(&s, v2, v1).await;
    assert!(ddl(&rev).contains("RENAME TABLE `zcustomer` TO `members`"));
    assert!(ddl(&rev).contains("RENAME COLUMN `nickname` TO `nick`"));
    assert!(ddl(&rev).contains("DROP TABLE `member`"));
    assert!(!ddl(&rev).contains("DROP TABLE `zcustomer`"));
    assert!(!ddl(&rev).contains("RENAME TABLE `member` TO"));
}

// describe('GET /api/objects/:id/history')

/// 리비전과 처음 나온 버전
#[tokio::test]
async fn revisions_and_first_versions() {
    let s = logged_in_app().await;
    let v1 = upload(&s, SAMPLE_SQL, &sql(), "sample-app").await;
    upload(&s, SAMPLE_SQL, &sql_v2(), "sample-app").await;
    let detail = get_res(&s, &format!("/api/versions/{v1}")).await.json();
    let object = detail["objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "ai_usage_log")
        .unwrap();
    let url = format!("/api/objects/{}/history", object["objectId"]);
    let history = get_res(&s, &url).await.json();
    assert!(matches(
        &history["object"],
        &json!({"kind": "table", "name": "ai_usage_log"})
    ));
    let pairs: Vec<(Value, Value)> = history["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["revisionNo"].clone(),
                r["firstVersion"]["versionNo"].clone(),
            )
        })
        .collect();
    assert_eq!(pairs, [(json!(1), json!(1)), (json!(2), json!(2))]);
    assert_eq!(get_res(&s, "/api/objects/9999/history").await.status, 404);
}

// describe('삭제 후 diff 캐시')

/// `cachedPair(ctx)`: diff 를 한 번 불러 캐시에 넣은 두 버전 (v1, url)
async fn cached_pair(s: &LoggedIn) -> (i64, String) {
    let v1 = upload(s, SAMPLE_SQL, &sql(), "sample-app").await;
    let v2 = upload(s, SAMPLE_SQL, &sql_v2(), "sample-app").await;
    let url = format!("/api/diff?base={v1}&target={v2}");
    assert_eq!(get_res(s, &url).await.status, 200);
    (v1, url)
}

/// 버전을 삭제하면 캐시된 diff도 404
#[tokio::test]
async fn deleting_a_version_makes_the_cached_diff_404() {
    let s = logged_in_app().await;
    let (v1, url) = cached_pair(&s).await;
    let deleted =
        s.t.inject("DELETE", &format!("/api/versions/{v1}"))
            .logged_in(&s.admin)
            .send()
            .await;
    assert_eq!(deleted.status, 200);
    assert_eq!(get_res(&s, &url).await.status, 404);
}

/// Database를 삭제하면 캐시된 diff도 404
#[tokio::test]
async fn deleting_a_database_makes_the_cached_diff_404() {
    let s = logged_in_app().await;
    let (_, url) = cached_pair(&s).await;
    let tree = get_res(&s, "/api/tree").await.json();
    let del =
        s.t.inject("DELETE", &format!("/api/databases/{}", tree[0]["id"]))
            .logged_in(&s.admin)
            .json(json!({"confirmName": tree[0]["name"]}))
            .send()
            .await;
    assert_eq!(del.status, 200);
    assert_eq!(get_res(&s, &url).await.status, 404);
}

/// 세션 없음·viewer·만료된 세션·비활성 사용자는 올바른 본문이어도 rename 을 저장하지 못한다(아무것도 바뀌지 않는다). dba 는 저장한다.
/// diff 읽기는 viewer 가 할 수 있고 나머지는 401 이다 (ARCC 음성 시험, 판정 S11, TS 대응 없음)
#[tokio::test]
async fn denied_sessions_cannot_save_renames() {
    let s = logged_in_app().await;
    let v1 = upload(&s, "s.sql", &id_tables(&["members"]), "sample-app").await;
    let v2 = upload(&s, "s.sql", &id_tables(&["member"]), "sample-app").await;
    let body = json!({"base": v1, "target": v2, "renames": [{"kind": "table", "from": "members", "to": "member"}]});
    let url = format!("/api/diff?base={v1}&target={v2}");
    for (label, cookie, status) in denied_sessions(&s) {
        let saved =
            s.t.inject("PUT", "/api/diff/renames")
                .logged_in(&cookie)
                .json(body.clone())
                .send()
                .await;
        assert_eq!(saved.status, status, "{label} PUT");
        let read = s.t.inject("GET", &url).logged_in(&cookie).send().await;
        let read_status = if label == "viewer" { 200 } else { 401 };
        assert_eq!(read.status, read_status, "{label} GET");
    }
    let saved_rows = "SELECT (SELECT COUNT(*) FROM rename_mappings) + (SELECT COUNT(*) FROM rename_mapping_sets)";
    assert_eq!(s.t.count(saved_rows), 0);
    let renames = body["renames"].clone();
    assert_eq!(put(&s, v1, v2, renames).await.status, 200);
    assert_eq!(s.t.count(saved_rows), 2);
}
