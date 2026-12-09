//! migration-diff.test.ts: diff 에 DMS 전환 매핑을 반영한다
mod common;

use common::{LoggedIn, Put, Res, dms_fixture, logged_in_app, matches};
use serde_json::{Value, json};

/// `setup()`: As-Is(legacy)·To-Be(newapp) 버전을 하나씩 올린 앱
struct Setup {
    s: LoggedIn,
    as_is: Put,
    to_be: Put,
}

async fn setup() -> Setup {
    let s = logged_in_app().await;
    let as_is = s.t.put("legacy", "as-is.sql", &dms_fixture("as-is.sql"));
    let to_be = s.t.put("newapp", "to-be.sql", &dms_fixture("to-be.sql"));
    Setup { s, as_is, to_be }
}

impl Setup {
    /// `getDiff(base, target)`: viewer 가 본 diff 응답
    async fn get_diff(&self, base: i64, target: i64) -> Value {
        let url = format!("/api/diff?base={base}&target={target}");
        let res = self.get(&url).await;
        assert_eq!(res.status, 200, "{}", res.text());
        res.json()
    }

    /// `getDiff()`: As-Is → To-Be
    async fn forward(&self) -> Value {
        self.get_diff(self.as_is.version_id, self.to_be.version_id)
            .await
    }

    /// To-Be → As-Is
    async fn reverse(&self) -> Value {
        self.get_diff(self.to_be.version_id, self.as_is.version_id)
            .await
    }

    async fn get(&self, url: &str) -> Res {
        self.s
            .t
            .inject("GET", url)
            .logged_in(&self.s.viewer)
            .send()
            .await
    }

    /// `upload()`: admin 이 mapping.json 을 As-Is → To-Be 쌍에 올린 매핑 id
    async fn upload(&self) -> Value {
        let payload = json!({
            "fromSchemaId": self.as_is.schema_id,
            "toSchemaId": self.to_be.schema_id,
            "filename": "mapping.json",
            "source": dms_fixture("mapping.json"),
        });
        let res = self
            .s
            .t
            .inject("POST", "/api/migrations")
            .logged_in(&self.s.admin)
            .json(payload)
            .send()
            .await;
        assert_eq!(res.status, 201, "{}", res.text());
        res.json()["migration"]["id"].clone()
    }

    async fn delete_mapping(&self, id: &Value) {
        let res = self
            .s
            .t
            .inject("DELETE", &format!("/api/migrations/{id}"))
            .logged_in(&self.s.admin)
            .send()
            .await;
        assert_eq!(res.status, 200);
    }

    /// `put(s, renames)`: dba 가 As-Is → To-Be 쌍에 rename 을 저장한다
    async fn put(&self, renames: Value) -> Res {
        let payload = json!({"base": self.as_is.version_id, "target": self.to_be.version_id, "renames": renames});
        self.s
            .t
            .inject("PUT", "/api/diff/renames")
            .logged_in(&self.s.dba)
            .json(payload)
            .send()
            .await
    }
}

/// `tableOps(body)`: `op:name` 을 정렬한 목록
fn table_ops(body: &Value) -> Vec<String> {
    let mut ops: Vec<String> = body["diff"]["tables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            format!(
                "{}:{}",
                t["op"].as_str().unwrap(),
                t["name"].as_str().unwrap()
            )
        })
        .collect();
    ops.sort();
    ops
}

fn ddl(body: &Value) -> &str {
    body["ddl"].as_str().unwrap()
}

fn items(list: &Value) -> &Vec<Value> {
    list.as_array().unwrap()
}

/// 배열 항목 가운데 `item[key] == value` 인 것
fn having(list: &Value, key: &str, value: &str) -> Vec<Value> {
    items(list)
        .iter()
        .filter(|item| item[key] == value)
        .cloned()
        .collect()
}

/// `{...r, source}`
fn sourced(rename: &Value, source: &str) -> Value {
    let mut out = rename.clone();
    out["source"] = source.into();
    out
}

/// `strip(rs)`: source 를 뺀 rename
fn strip(renames: &Value) -> Vec<Value> {
    items(renames)
        .iter()
        .map(|r| {
            let mut out = r.clone();
            if let Some(fields) = out.as_object_mut() {
                fields.remove("source");
            }
            out
        })
        .collect()
}

fn manual_column() -> Value {
    json!({"kind": "column", "table": "promotion", "from": "reg_dt", "to": "registered_at"})
}

const FORWARD_OPS: [&str; 5] = [
    "add:audit_log",
    "drop:tb_tmp_bak",
    "rename:customer",
    "rename:promotion",
    "rename:promotion_condition",
];

// describe('diff 에 DMS 매핑 반영')

/// 매핑을 올리면 drop+add 가 rename 이 되고, 지우면 되돌아간다 (캐시 무효화)
#[tokio::test]
async fn uploading_a_mapping_turns_drop_add_into_rename_and_deleting_reverts() {
    let s = setup().await;
    let before = s.forward().await;
    assert!(table_ops(&before).contains(&"drop:tb_prm".to_owned()));
    assert_eq!(before["renames"], json!([]));

    let id = s.upload().await;
    let after = s.forward().await;
    assert_eq!(table_ops(&after), FORWARD_OPS);
    assert_eq!(items(&after["renames"]).len(), 11);
    assert_eq!(
        after["renames"][0],
        json!({"kind": "table", "from": "tb_cust", "to": "customer", "source": "dms"})
    );
    assert!(ddl(&after).contains("RENAME TABLE `tb_prm` TO `promotion`"));

    s.delete_mapping(&id).await;
    assert_eq!(s.forward().await["renames"], json!([]));
}

/// 같은 대상이면 수동 매핑이 이기고, 출처를 붙인다
#[tokio::test]
async fn manual_mapping_wins_on_the_same_target_and_carries_its_source() {
    let s = setup().await;
    s.upload().await;
    let manual = manual_column();
    let saved = s.put(json!([manual])).await;
    let renames = &saved.json()["renames"];
    assert_eq!(items(renames).len(), 11);
    assert_eq!(
        having(renames, "from", "reg_dt"),
        [sourced(&manual, "manual")]
    );
    assert_eq!(having(renames, "source", "dms").len(), 10);
}

/// 역방향(To-Be → As-Is) 비교에는 매핑을 뒤집어 rename 으로 반영하고, 정방향은 그대로다
#[tokio::test]
async fn reverse_comparison_inverts_the_mapping_and_forward_stays() {
    let s = setup().await;
    let reverse_before = s.reverse().await;
    assert!(ddl(&reverse_before).contains("DROP TABLE `promotion`"));
    s.upload().await;
    let forward = s.forward().await;
    let reverse = s.reverse().await;

    assert_eq!(
        table_ops(&reverse),
        [
            "add:tb_tmp_bak",
            "drop:audit_log",
            "rename:tb_cust",
            "rename:tb_prm",
            "rename:tb_prm_cnd"
        ]
    );
    assert_eq!(items(&reverse["renames"]).len(), 11);
    assert!(
        items(&reverse["renames"])
            .iter()
            .all(|r| r["source"] == "dms")
    );
    assert_eq!(
        reverse["renames"][0],
        json!({"kind": "table", "from": "customer", "to": "tb_cust", "source": "dms"})
    );
    assert_eq!(reverse["diff"]["ignoredRenames"], json!([]));
    assert!(ddl(&reverse).contains("RENAME TABLE `promotion` TO `tb_prm`"));
    for t in ["customer", "promotion", "promotion_condition"] {
        assert!(!ddl(&reverse).contains(&format!("DROP TABLE `{t}`")), "{t}");
    }
    let columns = [
        "promotion_id",
        "promotion_name",
        "created_at",
        "customer_id",
        "customer_name",
        "condition_seq",
        "condition_value",
    ];
    for c in columns {
        assert!(
            !ddl(&reverse).contains(&format!("DROP COLUMN `{c}`")),
            "{c}"
        );
    }
    // remove-column 은 역방향에서 ADD COLUMN 이 된다 (diff 에 맡긴다)
    assert!(ddl(&reverse).contains("ADD COLUMN `max_dc_cnt`"));

    assert!(ddl(&forward).contains("RENAME TABLE `tb_prm` TO `promotion`"));
    assert_eq!(table_ops(&forward), FORWARD_OPS);
    assert_eq!(
        forward["renames"][0],
        json!({"kind": "table", "from": "tb_cust", "to": "customer", "source": "dms"})
    );
}

// describe('GET /api/migration-flow')

/// 매핑이 없으면 mapping: null, 있으면 메타·전환 표·경고
#[tokio::test]
async fn flow_is_null_without_a_mapping_and_has_meta_table_and_warnings_with_one() {
    let s = setup().await;
    let url = format!(
        "/api/migration-flow?base={}&target={}",
        s.as_is.version_id, s.to_be.version_id
    );
    assert_eq!(s.get(&url).await.json(), json!({"mapping": null}));
    s.upload().await;
    let res = s.get(&url).await.json();
    assert!(matches(
        &res["mapping"],
        &json!({"revision": 1, "ruleCount": 19})
    ));
    assert!(res["mapping"].get("source").is_none());
    assert!(
        matches(
            &res["flow"]["totals"],
            &json!({"inScope": 3, "verified": 2})
        ),
        "{}",
        res["flow"]["totals"]
    );
    let rule_ids: Vec<&Value> = items(&res["warnings"])
        .iter()
        .map(|w| &w["ruleId"])
        .collect();
    assert_eq!(rule_ids, [&json!("50")]);
}

/// 역방향(To-Be → As-Is) 비교에는 적용하지 않는다
#[tokio::test]
async fn flow_is_not_applied_to_reverse_comparison() {
    let s = setup().await;
    s.upload().await;
    let url = format!(
        "/api/migration-flow?base={}&target={}",
        s.to_be.version_id, s.as_is.version_id
    );
    assert_eq!(s.get(&url).await.json(), json!({"mapping": null}));
}

// describe('PUT /api/diff/renames 와 DMS rename')

/// DMS rename 을 되돌려 보내도 수동으로 저장하지 않는다
#[tokio::test]
async fn dms_renames_sent_back_are_not_saved_as_manual() {
    let s = setup().await;
    let id = s.upload().await;
    let mut renames = strip(&s.forward().await["renames"]);
    let manual = manual_column();
    renames.push(manual.clone());
    let res = s.put(Value::Array(renames)).await;
    assert_eq!(res.status, 200, "{}", res.text());
    let saved = &res.json()["renames"];
    assert_eq!(
        having(saved, "source", "manual"),
        [sourced(&manual, "manual")]
    );
    assert_eq!(items(saved).len(), 11);

    s.delete_mapping(&id).await;
    assert_eq!(
        s.forward().await["renames"],
        json!([sourced(&manual, "manual")])
    );
}

/// DMS 와 같은 대상이라도 to 가 다르면 수동 override 로 저장한다
#[tokio::test]
async fn same_target_as_dms_with_another_to_is_saved_as_manual_override() {
    let s = setup().await;
    s.upload().await;
    let override_rename = json!({"kind": "table", "from": "tb_cust", "to": "customer_x"});
    let res = s.put(json!([override_rename])).await;
    assert_eq!(
        having(&res.json()["renames"], "from", "tb_cust"),
        [sourced(&override_rename, "manual")]
    );
}

/// `kind: table`, `x{i}` → `y{i}` 인 rename n 개
fn filler(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| json!({"kind": "table", "from": format!("x{i}"), "to": format!("y{i}")}))
        .collect()
}

/// DMS 와 같은 항목을 빼면 수동 500개 초과가 아니고, 진짜 수동 500개 초과는 400
#[tokio::test]
async fn dms_items_do_not_count_toward_the_500_manual_limit() {
    let s = setup().await;
    s.upload().await;
    let dms = strip(&s.forward().await["renames"]);
    let within = [dms.clone(), filler(495)].concat();
    assert_eq!(s.put(Value::Array(within)).await.status, 200);
    let over = [dms, filler(501)].concat();
    assert_eq!(s.put(Value::Array(over)).await.status, 400);
}

// describe('DMS 목적지 다대일')
// 17회차 2: 서로 다른 원본이 같은 목적지로 가는 DMS 매핑(a→c, b→c). DMS 에서도 두 원본의 데이터가 한 대상에 합쳐지는 충돌이다

const HEADER: &str = "SET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n";
const TRAILER: &str =
    "SET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n";

/// `table(name, cols)`: int NOT NULL 컬럼만 있는 InnoDB 테이블
fn table(name: &str, cols: &[&str]) -> String {
    let columns: Vec<String> = cols
        .iter()
        .map(|c| format!("  `{c}` int NOT NULL"))
        .collect();
    format!(
        "/* Table : {name} */\nCREATE TABLE `{name}` (\n{}\n) ENGINE=InnoDB;\n",
        columns.join(",\n")
    )
}

/// `dump(db, ...tables)`: td-export 헤더·트레일러가 있는 완전한 덤프 (부재 기반 DROP 이 증거 보류가 아니라 매핑 충돌로 막히는지 본다)
fn dump(db: &str, tables: &[String]) -> String {
    format!(
        "/* Database : {db} */\n{HEADER}{}{TRAILER}",
        tables.join("\n")
    )
}

/// `rule(id, from, to)`: legacy 의 테이블 rename 룰
fn rule(id: &str, from: &str, to: &str) -> Value {
    json!({"rule-id": id, "rule-type": "transformation", "rule-target": "table", "object-locator": {"schema-name": "legacy", "table-name": from}, "rule-action": "rename", "value": to})
}

/// `manyToOne()`: a→c, b→c 매핑을 올린 앱과 업로드 응답
async fn many_to_one() -> (Setup, Value) {
    let s = logged_in_app().await;
    let legacy = dump(
        "legacy",
        &[
            table("a", &["id"]),
            table("b", &["id"]),
            table("u", &["id", "x"]),
        ],
    );
    let newapp = dump("newapp", &[table("c", &["id"]), table("u", &["id", "y"])]);
    let as_is = s.t.put("legacy", "legacy.sql", &legacy);
    let to_be = s.t.put("newapp", "newapp.sql", &newapp);
    let payload = json!({
        "fromSchemaId": as_is.schema_id,
        "toSchemaId": to_be.schema_id,
        "filename": "m.json",
        "source": json!({"rules": [rule("1", "a", "c"), rule("2", "b", "c")]}).to_string(),
    });
    let res =
        s.t.inject("POST", "/api/migrations")
            .logged_in(&s.admin)
            .json(payload)
            .send()
            .await;
    (Setup { s, as_is, to_be }, res.json())
}

/// `runnable(body, names)`: names 의 객체 가운데 실행 문장
fn runnable(body: &Value, names: &[&str]) -> Vec<Value> {
    items(&body["statements"])
        .iter()
        .filter(|st| names.iter().any(|n| st["object"] == *n) && st["comment"] != true)
        .cloned()
        .collect()
}

const ABC: [&str; 3] = ["a", "b", "c"];

/// 업로드 경고(conflict)·전환 표 충돌·정방향/역방향 DDL 의 a·b·c 문장은 수동 확인
#[tokio::test]
async fn many_to_one_warns_marks_flow_conflicts_and_holds_abc_statements() {
    let (s, upload) = many_to_one().await;
    let warnings: Vec<(Value, Value)> = items(&upload["warnings"])
        .iter()
        .map(|w| (w["ruleId"].clone(), w["code"].clone()))
        .collect();
    assert_eq!(
        warnings,
        [
            (json!("1"), json!("conflict")),
            (json!("2"), json!("conflict"))
        ]
    );
    let url = format!(
        "/api/migration-flow?base={}&target={}",
        s.as_is.version_id, s.to_be.version_id
    );
    let flow = s.get(&url).await.json();
    let conflicts: Vec<&Value> = items(&flow["flow"]["tables"])
        .iter()
        .filter(|t| t["status"] == "conflict")
        .map(|t| &t["asIs"])
        .collect();
    assert_eq!(conflicts, [&json!("a"), &json!("b")]);
    let forward = s.forward().await;
    let reverse = s.reverse().await;
    for body in [&forward, &reverse] {
        let touched = items(&body["statements"])
            .iter()
            .filter(|st| ABC.iter().any(|n| st["object"] == *n))
            .count();
        assert!(touched > 0);
        assert_eq!(runnable(body, &ABC), Vec::<Value>::new());
    }
}

/// 역쌍 수동 매핑을 뒤집어 쓰는 역방향 비교도 충돌한 DMS 매핑을 빼지 않고 막는다
#[tokio::test]
async fn reverse_with_inverted_manual_renames_keeps_conflicting_dms_mappings_held() {
    let (s, _) = many_to_one().await;
    let saved = s
        .put(json!([{"kind": "column", "table": "u", "from": "x", "to": "y"}]))
        .await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    let reverse = s.reverse().await;
    let inverted = items(&reverse["renames"])
        .iter()
        .any(|r| r["kind"] == "column" && r["from"] == "y" && r["to"] == "x");
    assert!(inverted, "{}", reverse["renames"]);
    assert_eq!(runnable(&reverse, &ABC), Vec::<Value>::new());
    let reasons: Vec<&Value> = items(&reverse["diff"]["ignoredRenames"])
        .iter()
        .map(|r| &r["reason"])
        .collect();
    assert_eq!(reasons, [&json!("매핑 충돌"), &json!("매핑 충돌")]);
}

/// 수동 매핑의 같은 목적지 거부는 대소문자를 무시한다
#[tokio::test]
async fn manual_shared_target_rejection_ignores_case() {
    let (s, _) = many_to_one().await;
    let res = s
        .put(json!([
            {"kind": "column", "table": "u", "from": "x", "to": "y"},
            {"kind": "column", "table": "u", "from": "id", "to": "Y"},
        ]))
        .await;
    assert_eq!(res.status, 400);
}

/// docs/server-0.2-differences.md 와 두 README 가 운영자에게 알려 주는 GLOB 질의. 문서와 같은 문자열이어야 한다
const LONE_SURROGATE_QUERY: &str = r"SELECT migration_id FROM migration_mapping_sources WHERE source GLOB '*\[uU][dD][89a-fA-F][0-9a-fA-F][0-9a-fA-F]*';";

/// 0.1.x 가 받아 저장한 외짝 서로게이트(`\ud800`) 원문은 0.2 에서 읽을 수 없다: 문서의 GLOB 질의가 그 행을 찾고,
/// 그 쌍의 diff 는 500 이다(저장 데이터 손상은 로그를 남기고 닫는다). 문서와 코드가 함께 움직이도록 현재 동작을 고정한다
#[tokio::test]
async fn stored_lone_surrogate_source_is_found_by_documented_query_and_fails_diff_with_500() {
    let s = setup().await;
    let id = s.upload().await;
    let legacy = dms_fixture("mapping.json").replacen('{', r#"{"note":"\ud800","#, 1);
    {
        let conn = s.s.t.ctx.db.lock();
        conn.execute(
            "UPDATE migration_mapping_sources SET source = ? WHERE migration_id = ?",
            rusqlite::params![legacy, id.as_i64().unwrap()],
        )
        .unwrap();
        let mut stmt = conn.prepare(LONE_SURROGATE_QUERY).unwrap();
        let hits: Vec<i64> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(hits, [id.as_i64().unwrap()]);
    }
    // 업로드가 채운 파싱 캐시를 비워 저장된 원문을 다시 읽게 한다
    s.s.t.ctx.cache.clear();
    let url = format!(
        "/api/diff?base={}&target={}",
        s.as_is.version_id, s.to_be.version_id
    );
    assert_eq!(s.get(&url).await.status, 500);
    // 원문 내려받기는 그대로 200 이라 운영자가 받아 고칠 수 있다
    let source = s.get(&format!("/api/migrations/{id}/source")).await;
    assert_eq!(source.status, 200);
}
