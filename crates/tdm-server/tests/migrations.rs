//! migrations.test.ts. 끝의 경우는 TS 대응이 없다: 거부되는 세션의 매핑 올리기·삭제·읽기 (ARCC 음성 시험, 판정 S11)
mod common;

use common::{LoggedIn, Put, Res, denied_sessions, dms_fixture, logged_in_app, matches};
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
    /// `body(s, extra)`: extra 의 키가 기본 본문의 같은 키를 덮는다
    fn body(&self, extra: Value) -> Value {
        let mut body = json!({
            "fromSchemaId": self.as_is.schema_id,
            "toSchemaId": self.to_be.schema_id,
            "filename": "mapping.json",
            "source": dms_fixture("mapping.json"),
        });
        if let (Some(fields), Value::Object(extra)) = (body.as_object_mut(), extra) {
            fields.extend(extra);
        }
        body
    }

    /// `post(ctx, headers, payload)`
    async fn post(&self, cookie: &str, payload: Value) -> Res {
        self.s
            .t
            .inject("POST", "/api/migrations")
            .logged_in(cookie)
            .json(payload)
            .send()
            .await
    }

    async fn call(&self, method: &str, url: &str, cookie: &str) -> Res {
        self.s.t.inject(method, url).logged_in(cookie).send().await
    }

    fn list_url(&self) -> String {
        format!(
            "/api/migrations?from={}&to={}",
            self.as_is.schema_id, self.to_be.schema_id
        )
    }

    fn flow_url(&self) -> String {
        format!(
            "/api/migration-flow?base={}&target={}",
            self.as_is.version_id, self.to_be.version_id
        )
    }

    fn count(&self) -> i64 {
        self.s
            .t
            .count("SELECT COUNT(*) AS n FROM migration_mappings")
    }
}

fn error_of(res: &Res) -> (u16, Value) {
    (res.status, res.json()["error"].clone())
}

// describe('POST /api/migrations')

/// admin 만 올리고, 같은 쌍에 다시 올리면 리비전이 늘며, 경고를 돌려준다
#[tokio::test]
async fn editors_upload_and_reuploading_the_pair_bumps_the_revision_and_returns_warnings() {
    let s = setup().await;
    assert_eq!(s.post(&s.s.viewer, s.body(json!({}))).await.status, 403);
    let first = s.post(&s.s.admin, s.body(json!({"note": "1차"}))).await;
    assert_eq!(first.status, 201, "{}", first.text());
    let expected = json!({"revision": 1, "ruleCount": 19, "filename": "mapping.json", "note": "1차", "uploadedBy": "admin"});
    assert!(
        matches(&first.json()["migration"], &expected),
        "{}",
        first.text()
    );
    assert_eq!(
        first.json()["warnings"],
        json!([{"ruleId": "50", "code": "unsupported", "message": "column / convert-lowercase 룰은 반영하지 않습니다"}])
    );
    let second = s.post(&s.s.admin, s.body(json!({}))).await;
    assert_eq!(second.json()["migration"]["revision"], 2);

    let list = s.call("GET", &s.list_url(), &s.s.viewer).await.json();
    let revisions: Vec<&Value> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["revision"])
        .collect();
    assert_eq!(revisions, [&json!(2), &json!(1)]);
    assert!(list[0].get("source").is_none());
}

/// 파싱 불가·rules 없음은 400, 같은 Schema 는 400, 없는 Schema 는 404
#[tokio::test]
async fn unparsable_or_ruleless_and_same_schema_are_400_and_missing_schema_is_404() {
    let s = setup().await;
    let admin = &s.s.admin;
    let bad = s.post(admin, s.body(json!({"source": "{ not json"}))).await;
    assert_eq!(error_of(&bad), (400, json!("JSON 형식이 아닙니다")));
    let ruleless = s.post(admin, s.body(json!({"source": r#"{"x":1}"#}))).await;
    assert_eq!(ruleless.json()["error"], "rules 배열이 없습니다");
    let same = s.body(json!({"toSchemaId": s.as_is.schema_id}));
    assert_eq!(s.post(admin, same).await.status, 400);
    let missing = s.body(json!({"toSchemaId": 9999}));
    assert_eq!(s.post(admin, missing).await.status, 404);
    let traversal = s.body(json!({"filename": "../x.json"}));
    assert_eq!(s.post(admin, traversal).await.status, 400);
}

/// 파일의 schema 이름이 Schema 이름과 달라도 올리고 경고한다
#[tokio::test]
async fn uploads_with_a_warning_when_the_file_schema_name_differs() {
    let s = setup().await;
    let source = dms_fixture("mapping.json").replace(r#""legacy""#, r#""astore""#);
    let res = s.post(&s.s.admin, s.body(json!({"source": source}))).await;
    assert_eq!(res.status, 201, "{}", res.text());
    assert_eq!(
        res.json()["warnings"][0],
        json!({"ruleId": "", "code": "invalid", "message": "파일의 As-Is schema-name 'astore' 이 BASE Schema 'legacy' 과 다릅니다"})
    );
}

// describe('POST /api/migrations: 다중 스키마 파일')

/// `other(id)`: 다른 스키마(other)의 테이블 rename 룰
fn other(id: u32) -> Value {
    json!({
        "rule-type": "transformation",
        "rule-id": id.to_string(),
        "rule-name": id.to_string(),
        "rule-target": "table",
        "object-locator": {"schema-name": "other", "table-name": "tb_prm"},
        "rule-action": "rename",
        "value": "wrong",
    })
}

/// `withOtherFirst()`: mapping.json 의 룰 앞에 other(900) 을 둔 원문
fn with_other_first() -> String {
    let fixture: Value = serde_json::from_str(&dms_fixture("mapping.json")).unwrap();
    let rules = fixture["rules"].as_array().unwrap();
    let all: Vec<Value> = std::iter::once(other(900))
        .chain(rules.iter().cloned())
        .collect();
    json!({"rules": all}).to_string()
}

/// 다른 스키마 룰이 앞에 있어도 BASE Schema(legacy) 룰을 쓴다
#[tokio::test]
async fn uses_base_schema_rules_even_when_another_schema_comes_first() {
    let s = setup().await;
    let res = s
        .post(&s.s.admin, s.body(json!({"source": with_other_first()})))
        .await;
    assert_eq!(res.status, 201, "{}", res.text());
    let rule_ids: Vec<Value> = res.json()["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["ruleId"].clone())
        .collect();
    assert_eq!(rule_ids, [json!("900"), json!("50")]);
    let flow = s.call("GET", &s.flow_url(), &s.s.viewer).await.json();
    assert!(
        matches(
            &flow["flow"]["totals"],
            &json!({"inScope": 3, "verified": 2})
        ),
        "{}",
        flow["flow"]["totals"]
    );
}

/// 여러 스키마가 있는데 BASE Schema 룰이 하나도 없으면 400
#[tokio::test]
async fn multiple_schemas_without_base_schema_rules_are_400() {
    let s = setup().await;
    let mut third = other(2);
    third["object-locator"] = json!({"schema-name": "third", "table-name": "t"});
    let source = json!({"rules": [other(1), third]}).to_string();
    let res = s.post(&s.s.admin, s.body(json!({"source": source}))).await;
    assert_eq!(
        error_of(&res),
        (400, json!("매핑에 'legacy' 스키마 룰이 없습니다"))
    );
}

// describe('원문·삭제·연쇄 삭제')

/// 원문을 그대로 내려받고, 삭제하면 그 리비전만 빠진다
#[tokio::test]
async fn downloads_the_source_as_is_and_deleting_drops_only_that_revision() {
    let s = setup().await;
    let admin = &s.s.admin;
    let r1 = s.post(admin, s.body(json!({}))).await.json()["migration"]["id"].clone();
    let r2 = s
        .post(admin, s.body(json!({"filename": "v2.json"})))
        .await
        .json()["migration"]["id"]
        .clone();
    let src = s
        .call("GET", &format!("/api/migrations/{r2}/source"), &s.s.viewer)
        .await;
    assert_eq!(src.text(), dms_fixture("mapping.json"));
    assert!(
        src.header("content-disposition")
            .unwrap()
            .contains(r#"filename="v2.json""#)
    );
    let url = format!("/api/migrations/{r2}");
    assert_eq!(s.call("DELETE", &url, &s.s.viewer).await.status, 403);
    assert_eq!(s.call("DELETE", &url, admin).await.status, 200);
    assert_eq!(s.call("DELETE", &url, admin).await.status, 404);
    let list = s.call("GET", &s.list_url(), &s.s.viewer).await.json();
    let pairs: Vec<(Value, Value)> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["id"].clone(), m["revision"].clone()))
        .collect();
    assert_eq!(pairs, [(r1, json!(1))]);
}

/// Schema 를 지우면 매핑도 연쇄 삭제된다
#[tokio::test]
async fn deleting_a_schema_cascades_to_its_mappings() {
    let s = setup().await;
    s.post(&s.s.admin, s.body(json!({}))).await;
    assert_eq!(s.count(), 1);
    let del =
        s.s.t
            .inject("DELETE", &format!("/api/schemas/{}", s.to_be.schema_id))
            .logged_in(&s.s.admin)
            .json(json!({"confirmName": "newapp"}))
            .send()
            .await;
    assert_eq!(del.status, 200);
    assert_eq!(s.count(), 0);
}

/// 세션 없음·viewer·만료된 세션·비활성 사용자는 올바른 본문이어도 매핑을 올리거나 지우지 못한다(아무것도 바뀌지 않는다).
/// 목록·원문·전환 표 읽기는 viewer 가 할 수 있고 나머지는 401 이다 (ARCC 음성 시험, 판정 S11, TS 대응 없음)
#[tokio::test]
async fn denied_sessions_cannot_upload_or_delete_mappings() {
    let s = setup().await;
    let created = s.post(&s.s.admin, s.body(json!({}))).await;
    assert_eq!(created.status, 201);
    let id = created.json()["migration"]["id"].clone();
    let reads = [
        s.list_url(),
        format!("/api/migrations/{id}/source"),
        s.flow_url(),
    ];
    for (label, cookie, status) in denied_sessions(&s.s) {
        let posted = s.post(&cookie, s.body(json!({}))).await;
        assert_eq!(posted.status, status, "{label} POST");
        let deleted = s
            .call("DELETE", &format!("/api/migrations/{id}"), &cookie)
            .await;
        assert_eq!(deleted.status, status, "{label} DELETE");
        let read_status = if label == "viewer" { 200 } else { 401 };
        for url in &reads {
            assert_eq!(
                s.call("GET", url, &cookie).await.status,
                read_status,
                "{label} GET {url}"
            );
        }
    }
    assert_eq!(s.count(), 1);
    let list = s.call("GET", &s.list_url(), &s.s.viewer).await.json();
    assert_eq!(list[0]["id"], id);
}
