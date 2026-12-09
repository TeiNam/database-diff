//! well-formed.test.ts. Rust 문자열은 짝 없는 서로게이트를 담지 못하므로, 서로게이트는 JSON 텍스트의 `\uXXXX` 이스케이프로만 들어온다.
//! 그래서 `hasLoneSurrogate(값)` 은 `parse_json(텍스트).has_lone_surrogate` 로 옮겼다.
//! HTTP 경우(`app.inject`)는 본문·필드를 읽는 함수까지만 옮겼다. 라우트를 거치는 확인은 HTTP 셸(Task 6)·업로드·가져오기 라우트 Task 가 이 파일에 더한다.
//! 가져오기(Task 13)가 multipart 필드 경우를 라우트로 더했다 ([`multipart_json_fields_choices_and_meta_over_http`])
mod common;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use common::{dms_fixture, logged_in_app};
use serde_json::json;
use tdm_server::app::ApiError;
use tdm_server::json_body::{BodyKind, Json, body_kind, parse_body, parse_json};
use tdm_server::services::migration_service::parse_or_reject;
use tdm_server::validate::{array, object, record, safe_parse, string};
use tdm_server::well_formed::{LONE_SURROGATE_MESSAGE, assert_well_formed};

/// 짝 없는 서로게이트: 높은 것만, 낮은 것만, 순서가 뒤바뀐 쌍 (JSON 이스케이프)
const LONE: [&str; 3] = [r"\ud800", r"a\udc00b", r"\ude00\ud83d"];

fn has_lone_surrogate(json: &str) -> bool {
    parse_json(json).expect("올바른 JSON").has_lone_surrogate
}

fn json_headers() -> HeaderMap {
    HeaderMap::from_iter([(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    )])
}

/// JSON 본문을 읽고 짝 없는 서로게이트를 거른다 (app.ts 의 본문 파서 → preValidation)
fn read_json_body(body: &str) -> Result<Option<Json>, StatusCode> {
    let headers = json_headers();
    let kind = body_kind(&headers).map_err(|e| e.status())?;
    let parsed = parse_body(kind, &headers, body.as_bytes()).map_err(|e| e.status())?;
    parsed.map(assert_well_formed).transpose().map_err(|e| {
        assert_eq!(e.message, LONE_SURROGATE_MESSAGE);
        e.status
    })
}

// describe('hasLoneSurrogate')

/// 문자열·배열·객체의 키와 값에서 찾는다
#[test]
fn finds_in_strings_arrays_and_object_keys_and_values() {
    for s in LONE {
        assert!(has_lone_surrogate(&format!(r#""{s}""#)), "{s}");
        assert!(
            has_lone_surrogate(&format!(r#"[1, {{"a": [null, "{s}"]}}]"#)),
            "{s}"
        );
        assert!(
            has_lone_surrogate(&format!(r#"{{"ok": 1, "{s}": "v"}}"#)),
            "{s}"
        );
    }
}

/// 짝을 이룬 서로게이트(이모지)와 다른 값은 통과한다
#[test]
fn passes_paired_surrogates_and_other_values() {
    // 😀 은 날 글자로도, 이스케이프 쌍으로도 짝이 맞는다. undefined 는 JSON 에 없어 본문이 없는 경우로 본다
    assert!(!has_lone_surrogate(
        r#"{"😀": ["😀 한글", 1, true, null, "😀"], "n": {"m": []}}"#
    ));
    assert_eq!(
        read_json_body(r#"{"a": "😀"}"#),
        Ok(Some(Json::Object(vec![(
            "a".into(),
            Json::String("😀".into())
        )])))
    );
    let none = HeaderMap::new();
    assert_eq!(body_kind(&none), Ok(BodyKind::Empty));
    assert!(matches!(parse_body(BodyKind::Empty, &none, b""), Ok(None)));
}

/// 깊게 중첩돼도 스택이 넘치지 않는다
#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    // TS 는 [{x: …}] 로 100_000 번 감싼다
    let depth = 100_000;
    let deep = format!(
        r#"{}"\ud800"{}"#,
        r#"[{"x":"#.repeat(depth),
        "}]".repeat(depth)
    );
    assert!(has_lone_surrogate(&deep));
    let flat = format!(r#"{}"ok"{}"#, r#"[{"x":"#.repeat(depth), "}]".repeat(depth));
    assert!(!has_lone_surrogate(&flat));
}

// describe('신뢰 경계에서 짝 없는 서로게이트를 거른다')

/// JSON 본문: 400 으로 거부하고, 정상 요청은 그대로 처리한다
#[test]
fn json_body_is_rejected_with_400_and_normal_requests_pass() {
    let login = |username: &str| {
        read_json_body(&format!(
            r#"{{"username": "{username}", "password": "Passw0rd!x"}}"#
        ))
    };
    for s in LONE {
        assert_eq!(
            login(&format!("admin{s}")),
            Err(StatusCode::BAD_REQUEST),
            "{s}"
        );
    }
    assert!(login("admin").is_ok());
    // 짝을 이룬 서로게이트는 통과해 로그인 검사(없는 계정)까지 간다
    let body = login("admin😀").unwrap();
    assert_eq!(
        body.as_ref().and_then(|b| b.get("username")),
        Some(&Json::String("admin😀".into()))
    );
}

/// multipart 의 JSON 필드: 가져오기 choices 와 업로드 meta
#[test]
fn multipart_json_fields_choices_and_meta() {
    // 필드 값은 JSON.parse → assertWellFormed → zod 순서다 (transfer.ts parseChoices, uploads.ts parseMeta)
    let field = |raw: &str| parse_json(raw).map(assert_well_formed);
    // JSON.stringify 는 짝 없는 서로게이트를 \ud800 이스케이프로 적는다 (본문 바이트는 올바른 UTF-8)
    let choices = r#"{"x":"\ud800"}"#;
    let meta = r#"[{"filename":"a.sql","databaseName":"d\ud800","schemaName":"s"}]"#;
    for raw in [choices, meta] {
        let err = field(raw).unwrap().unwrap_err();
        assert_eq!(
            (err.status, err.message.as_str()),
            (StatusCode::BAD_REQUEST, LONE_SURROGATE_MESSAGE)
        );
    }
    // 짝 없는 서로게이트가 없으면 zod 까지 간다
    let meta_schema = array(object([("filename", string())])).min(1).max(20);
    let meta = field(r#"[{"filename":"a.sql"}]"#).unwrap().unwrap();
    assert_eq!(
        safe_parse(&meta_schema, Some(&meta)),
        Ok(json!([{"filename": "a.sql"}]))
    );
    let choices_schema = record(string(), object([("mode", string())]));
    let choices = field(r#"{"x":{"mode":"create"}}"#).unwrap().unwrap();
    assert_eq!(
        safe_parse(&choices_schema, Some(&choices)),
        Ok(json!({"x": {"mode": "create"}}))
    );
}

/// 전환 매핑: 원문 JSON 의 이스케이프로 생기는 것도 업로드에서 거부한다
#[test]
fn migration_mapping_rejects_lone_surrogates_from_source_escapes() {
    let source = dms_fixture("mapping.json");
    let lone = source.replacen(
        r#""value": "promotion""#,
        r#""value": "promotion\ud800""#,
        1,
    );
    assert_ne!(lone, source);
    // core 의 JSON 파서가 짝 없는 서로게이트 이스케이프를 받지 않는다 (DmsParseError → 400)
    match parse_or_reject(&lone, "legacy") {
        Err(ApiError::App(err)) => assert_eq!(
            (err.status, err.message.as_str()),
            (StatusCode::BAD_REQUEST, "JSON 형식이 아닙니다")
        ),
        other => panic!("400 이어야 한다: {other:?}"),
    }
    let parsed = parse_or_reject(&source, "legacy").unwrap();
    assert!(!parsed.mapping.tables.is_empty());
}

/// multipart 의 JSON 필드: 가져오기 choices 와 업로드 meta (라우트를 거친다). 짝 없는 서로게이트가 든 choices 는 복호화 전에 400 이다
#[tokio::test]
async fn multipart_json_fields_choices_and_meta_over_http() {
    let s = logged_in_app().await;
    let send = |url: &'static str, fields: Vec<(&'static str, &'static str)>| {
        s.t.inject("POST", url)
            .logged_in(&s.admin)
            .multipart(&fields, &[("a.sql", b"x")])
            .send()
    };
    let rejected = json!({"error": LONE_SURROGATE_MESSAGE});
    // JSON.stringify 는 짝 없는 서로게이트를 \ud800 이스케이프로 적는다 (본문 바이트는 올바른 UTF-8)
    let choices = r#"{"x":"\ud800"}"#;
    let res = send(
        "/api/databases/import/preview",
        vec![("passphrase", "Passw0rd!x"), ("choices", choices)],
    )
    .await;
    assert_eq!((res.status, res.json()), (400, rejected.clone()));
    let meta = r#"[{"filename":"a.sql","databaseName":"d\ud800","schemaName":"s"}]"#;
    let res = send("/api/uploads", vec![("meta", meta)]).await;
    assert_eq!((res.status, res.json()), (400, rejected));
}
