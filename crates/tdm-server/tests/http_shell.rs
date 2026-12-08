//! HTTP 셸의 경계 동작 (TS 테스트에 없음). 정찰 §2.1 처리 순서·§2.9 라우팅 경계(판정 S7)·H8–H14 본문 단계를
//! 라우트 대역(echo)으로 본다. Task 4 가 함수로 시험한 Content-Type 30 경우·H9 바이트 경우를 연결한 라우터로 다시 본다
mod common;

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use axum::response::Response;
use common::{Inject, Res, TestApp, inject, test_app_with, test_config};
use serde_json::{Value, json};
use tdm_server::app::{ApiError, AppContext, Req, Scope, build_app_with, json_reply};
use tdm_server::db::connection::open_db;
use tdm_server::json_body::Json;
use tdm_server::server::{Logger, run};

/// 받은 것을 그대로 돌려준다: 본문·경로 매개변수·쿼리(Debug 문자열)와 multipart 여부
async fn echo(_ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    Ok(json_reply(json!({
        "body": format!("{:?}", req.body),
        "params": format!("{:?}", req.params),
        "query": format!("{:?}", req.query),
        "multipart": req.is_multipart(),
    })))
}

fn echo_routes(scope: &mut Scope<'_>) {
    scope.post("/echo", echo);
    scope.get("/echo/fixed", echo);
    scope.get("/echo/:id", echo);
    scope.get("/echo/:id/tail", echo);
}

fn app() -> TestApp {
    test_app_with(test_config(), &[("/api", echo_routes)])
}

fn debug(value: Option<Json>) -> Value {
    Value::String(format!("{value:?}"))
}

/// 경로 매개변수·쿼리는 늘 객체다
fn debug_object(value: Json) -> Value {
    Value::String(format!("{value:?}"))
}

fn object(entries: Vec<(&str, Json)>) -> Json {
    Json::Object(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    )
}

fn text(s: &str) -> Json {
    Json::String(s.to_owned())
}

const NOT_FOUND: &str = "요청한 경로를 찾을 수 없습니다";
const HELMET_NAMES: [&str; 11] = [
    "content-security-policy",
    "cross-origin-opener-policy",
    "cross-origin-resource-policy",
    "origin-agent-cluster",
    "referrer-policy",
    "x-content-type-options",
    "x-dns-prefetch-control",
    "x-download-options",
    "x-frame-options",
    "x-permitted-cross-domain-policies",
    "x-xss-protection",
];

fn has_helmet(res: &Res) -> bool {
    HELMET_NAMES.iter().all(|name| res.header(name).is_some())
}

// 라우팅 경계 (§2.9)

/// 메서드가 다르면 405 가 아니라 404 JSON 이다. HEAD 는 GET 라우트를 쓰고 본문이 없다
#[tokio::test]
async fn method_mismatch_is_404_and_head_uses_get_routes() {
    let t = app();
    for (method, url) in [
        ("DELETE", "/api/auth/me"),
        ("OPTIONS", "/api/auth/login"),
        ("GET", "/api/auth/login"),
        ("PROPFIND", "/api/auth/me"),
    ] {
        let res = t.inject(method, url).csrf().send().await;
        assert_eq!(res.status, 404, "{method} {url}");
        assert_eq!(res.json(), json!({"error": NOT_FOUND}));
        assert!(has_helmet(&res), "{method} {url}");
    }
    let head = t.inject("HEAD", "/api/auth/me").send().await;
    assert_eq!(head.status, 401);
    assert!(head.body.is_empty());
    assert_eq!(head.header("content-length").as_deref(), Some("40"));
    assert!(has_helmet(&head));
}

/// 끝 슬래시는 다른 경로다. 쿼리는 경로가 아니고, 디코딩한 경로로 찾는다
#[tokio::test]
async fn trailing_slash_query_and_encoded_paths() {
    let t = app();
    let app = &t.app;
    let status = |url: &'static str| async move { inject(app, "GET", url).send().await.status };
    assert_eq!(status("/api/auth/me/").await, 404);
    assert_eq!(status("/api/auth/me?x=1").await, 401);
    assert_eq!(status("/%61pi/auth/me").await, 401);
    assert_eq!(status("/api/auth/%6De").await, 401);
    assert_eq!(status("/API/auth/me").await, 404);
    assert_eq!(status("//api/auth/me").await, 404);
    assert_eq!(status("/api%2Fauth/me").await, 404);
}

/// 경로 매개변수: 고정 경로가 먼저이고, 빈 값도 매개변수이며, 예약 문자 이스케이프는 매개변수에서만 푼다
#[tokio::test]
async fn path_params_follow_find_my_way() {
    let t = app();
    let app = &t.app;
    let params = |url: &'static str| async move {
        let res = inject(app, "GET", url).send().await;
        assert_eq!(res.status, 200, "{url}");
        res.json()["params"].clone()
    };
    let one = |value: &str| debug_object(object(vec![("id", text(value))]));
    assert_eq!(
        params("/api/echo/fixed").await,
        debug_object(object(vec![]))
    );
    assert_eq!(params("/api/echo/1").await, one("1"));
    assert_eq!(params("/api/echo/").await, one(""));
    assert_eq!(params("/api/echo/a%2Fb").await, one("a/b"));
    assert_eq!(params("/api/echo/%61%3a%25").await, one("a:%"));
    assert_eq!(params("/api/echo/%2520").await, one("%20"));
    assert_eq!(params("/api/echo//tail").await, one(""));
    assert_eq!(params("/api/echo/%ED%95%9C").await, one("한"));
}

/// 쿼리: 같은 키는 배열, `+` 는 공백, 잘못된 이스케이프는 원문, `=` 없는 키는 빈 값
#[tokio::test]
async fn query_follows_fast_querystring() {
    let t = app();
    let res = t
        .inject(
            "GET",
            "/api/echo/1?a=1&a=2&b=x+y&c=%zz&d&=e&f=%41=&&g%5B%5D=1",
        )
        .send()
        .await;
    let expected = object(vec![
        ("a", Json::Array(vec![text("1"), text("2")])),
        ("b", text("x y")),
        ("c", text("%zz")),
        ("d", text("")),
        ("", text("e")),
        ("f", text("A=")),
        ("g[]", text("1")),
    ]);
    assert_eq!(res.json()["query"], debug_object(expected));
}

/// 매개변수가 100자를 넘으면 보안 헤더 없는 414 다. 100자는 받는다
#[tokio::test]
async fn param_over_100_chars_is_raw_414() {
    let t = app();
    let ok = t
        .inject("GET", &format!("/api/echo/{}", "1".repeat(100)))
        .send()
        .await;
    assert_eq!(ok.status, 200);
    let path = format!("/api/echo/{}", "1".repeat(101));
    let res = t.inject("GET", &format!("{path}?x=1")).send().await;
    assert_eq!(res.status, 414);
    assert_eq!(
        res.header("content-type").as_deref(),
        Some("application/json")
    );
    assert!(!has_helmet(&res));
    assert_eq!(
        res.json(),
        json!({"error": "Bad Request", "code": "FST_ERR_MAX_PARAM_LENGTH", "message": format!("'{path}' is exceeding the max param length"), "statusCode": 414})
    );
    // 디코딩한 길이로 잰다: %31 셋은 한 글자씩
    let encoded = t
        .inject("GET", &format!("/api/echo/{}", "%31".repeat(100)))
        .send()
        .await;
    assert_eq!(encoded.status, 200);
}

/// 디코딩할 수 없는 URL 은 보안 헤더 없는 400 이다(문구에 쿼리까지). 라우트가 없는 메서드도 404 라우터가 디코딩해 같은 400 이다
#[tokio::test]
async fn undecodable_url_is_raw_400() {
    let t = app();
    for (method, url) in [
        ("GET", "/api/%zz"),
        ("GET", "/%E0%A4%A?x=1"),
        ("GET", "/nope/%"),
        ("GET", "/api/echo/%C0%80"),
        ("PROPFIND", "/api/%zz"),
    ] {
        let res = t.inject(method, url).send().await;
        assert_eq!(res.status, 400, "{method} {url}");
        assert_eq!(
            res.header("content-type").as_deref(),
            Some("application/json")
        );
        assert!(!has_helmet(&res));
        assert_eq!(
            res.json(),
            json!({"error": "Bad Request", "code": "FST_ERR_BAD_URL", "message": format!("'{url}' is not a valid url component"), "statusCode": 400})
        );
    }
}

// CSRF·쿠키 (§2.4)

/// 변경 메서드는 x-requested-with 가 정확히 `tdm` 한 개여야 한다(겹치면 Node 가 ", " 로 잇는다). 없는 경로도 같다
#[tokio::test]
async fn csrf_needs_exactly_one_tdm_header() {
    let t = app();
    let post = |headers: &[&'static str]| {
        let mut request = t.inject("POST", "/api/echo").json(json!({}));
        for value in headers {
            request = request.header("x-requested-with", value);
        }
        request.send()
    };
    assert_eq!(post(&["tdm"]).await.status, 200);
    let rejected: [&[&'static str]; 5] = [&[], &["tdm", "tdm"], &["TDM"], &["tdm, tdm"], &["xtdm"]];
    for headers in rejected {
        assert_eq!(post(headers).await.status, 403, "{headers:?}");
    }
    for method in ["PUT", "PATCH", "DELETE", "POST"] {
        let res = t.inject(method, "/api/nope").send().await;
        assert_eq!(res.status, 403, "{method}");
        assert_eq!(res.json(), json!({"error": "허용되지 않은 요청입니다"}));
    }
    for method in ["OPTIONS", "QUERY", "PROPFIND"] {
        let res = t
            .inject(method, "/api/nope")
            .header("content-type", "application/json")
            .payload("{}")
            .send()
            .await;
        assert_eq!(res.status, 404, "{method}");
    }
}

/// 같은 이름의 쿠키는 처음 것을 쓰고, 따옴표는 벗기지 않는다
#[tokio::test]
async fn first_cookie_wins_and_quotes_are_kept() {
    let t = app();
    t.seed_user("kim", "viewer");
    let cookie = t.login("kim").await;
    let me = |cookie: String| t.inject("GET", "/api/auth/me").cookie(&cookie).send();
    assert_eq!(
        me(format!("a=1; {cookie}; tdm_session=x")).await.status,
        200
    );
    assert_eq!(me(format!("tdm_session=x; {cookie}")).await.status, 401);
    let token = cookie.trim_start_matches("tdm_session=");
    assert_eq!(me(format!("tdm_session=\"{token}\"")).await.status, 401);
    let split = t
        .inject("GET", "/api/auth/me")
        .cookie("a=1")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(split.status, 200);
}

// 본문 단계 (§2.1 5·6단계, H8–H13)

fn post_body(t: &TestApp, url: &str, content_type: &str) -> Inject {
    let latin1: Vec<u8> = content_type.chars().map(|c| c as u8).collect();
    t.inject("POST", url)
        .csrf()
        .header("content-type", latin1)
        .payload(r#"{"a":1}"#)
}

/// Task 4 의 Content-Type 30 경우를 라우터로: 라우트에서는 파서가 없으면 415, 404 경로에서는 형식이 깨진 것만 415
#[tokio::test]
async fn content_type_cases_through_the_router() {
    #[derive(Clone, Copy, Debug)]
    enum Kind {
        JsonBody,
        TextBody,
        MultipartBody,
        Unsupported,
        Invalid,
    }
    use Kind::{Invalid, JsonBody, MultipartBody, TextBody, Unsupported};
    let t = app();
    let cases = [
        ("application/json", JsonBody),
        ("Application/JSON; charset=latin1", JsonBody),
        (" application/json ", JsonBody),
        ("\tapplication/json", JsonBody),
        ("\u{a0}application/json", JsonBody),
        ("application/json;", JsonBody),
        ("application/json ; x=1", JsonBody),
        ("application/json; ;;", JsonBody),
        ("application/json; charset=\"utf-8", JsonBody),
        ("TEXT/PLAIN", TextBody),
        ("text/plain;charset=utf-8", TextBody),
        ("multipart/form-data", MultipartBody),
        ("Multipart/Form-Data; boundary=x", MultipartBody),
        ("application/vnd.api+json", Unsupported),
        ("application/xml", Unsupported),
        ("application/jsonx", Unsupported),
        ("text/html", Unsupported),
        ("*/*", Unsupported),
        ("foo", Invalid),
        ("", Invalid),
        ("undefined", Invalid),
        ("/json", Invalid),
        ("application/", Invalid),
        ("application /json", Invalid),
        ("application/ json", Invalid),
        ("application/json x", Invalid),
        ("application/json, text/plain", Invalid),
        ("application/json/x", Invalid),
        (";application/json", Invalid),
        ("\u{85}application/json", Invalid),
    ];
    assert_eq!(cases.len(), 30);
    for (content_type, kind) in cases {
        let res = post_body(&t, "/api/echo", content_type).send().await;
        let body = res.json();
        match kind {
            JsonBody => assert_eq!(
                body["body"],
                debug(Some(object(vec![("a", Json::Number(1.0))]))),
                "{content_type:?}"
            ),
            TextBody => assert_eq!(
                body["body"],
                debug(Some(text(r#"{"a":1}"#))),
                "{content_type:?}"
            ),
            MultipartBody => assert_eq!(
                (body["body"].clone(), body["multipart"].clone()),
                (debug(None), json!(true)),
                "{content_type:?}"
            ),
            Unsupported | Invalid => {
                assert_eq!(res.status, 415, "{content_type:?}");
                assert_eq!(body, json!({"error": "지원하지 않는 Content-Type입니다"}));
            }
        }
        let not_found = post_body(&t, "/api/nope", content_type).send().await;
        let expected = if matches!(kind, Invalid) { 415 } else { 404 };
        assert_eq!(not_found.status, expected, "404 경로 {content_type:?}");
    }
}

fn with_bad_byte(bad: &[u8]) -> Vec<u8> {
    [&b"{\"a\":\""[..], bad, b"\"}"].concat()
}

/// H9: 잘못된 UTF-8 은 U+FFFD 로 바꿔 읽고, 바꾼 길이가 content-length 와 다르면 연결을 닫는 400 이다. chunked 는 바꾼 채 받는다
#[tokio::test]
async fn invalid_utf8_bytes_through_the_router() {
    let t = app();
    let json_post = || {
        t.inject("POST", "/api/echo")
            .csrf()
            .header("content-type", "application/json")
    };
    for bad in [&[0xff][..], &[0xe2, 0x82]] {
        let res = json_post().payload(with_bad_byte(bad)).send().await;
        assert_eq!(res.status, 400, "{bad:?}");
        assert_eq!(
            res.json(),
            json!({"error": "요청 형식이 올바르지 않습니다"})
        );
        assert_eq!(res.header("connection").as_deref(), Some("close"));
    }
    let replaced = debug(Some(object(vec![("a", text("\u{FFFD}"))])));
    let same_length = json_post()
        .payload(with_bad_byte(&[0xf0, 0x9f, 0x98]))
        .send()
        .await;
    assert_eq!(same_length.json()["body"], replaced);
    let chunked = json_post().chunked(with_bad_byte(&[0xff])).send().await;
    assert_eq!(chunked.status, 200);
    assert_eq!(chunked.json()["body"], replaced);
}

/// 413 은 디코딩한 바이트로 세고(content-length 가 넘으면 읽기 전에) 연결을 닫는다. rate limit 헤더도 없다
#[tokio::test]
async fn body_over_limit_is_413_with_connection_close() {
    let t = app();
    let limit = tdm_server::limits::JSON_BODY_LIMIT;
    let at_limit = format!("\"{}\"", "a".repeat(limit - 2));
    let ok = t
        .inject("POST", "/api/echo")
        .csrf()
        .header("content-type", "application/json")
        .payload(at_limit)
        .send()
        .await;
    assert_eq!(ok.status, 200);
    let over = format!("\"{}\"", "a".repeat(limit - 1));
    for url in ["/api/echo", "/api/nope", "/api/auth/login"] {
        let res = t
            .inject("POST", url)
            .csrf()
            .header("content-type", "application/json")
            .payload(over.clone())
            .send()
            .await;
        assert_eq!(res.status, 413, "{url}");
        assert_eq!(res.json(), json!({"error": "요청 본문이 너무 큽니다"}));
        assert_eq!(res.header("connection").as_deref(), Some("close"));
        assert_eq!(res.header("x-ratelimit-limit"), None);
    }
    // 바이트 수는 한도 안이지만 U+FFFD 로 늘어나 넘는다 (chunked)
    let expands = [&b"\""[..], &vec![0xff; limit / 2], b"\""].concat();
    let res = t
        .inject("POST", "/api/echo")
        .csrf()
        .header("content-type", "text/plain")
        .chunked(expands)
        .send()
        .await;
    assert_eq!(res.status, 413);
}

/// QUERY 는 Content-Type 과 본문이 있어야 한다. OPTIONS 도 본문을 읽는다. GET 본문은 읽지 않는다
#[tokio::test]
async fn query_options_and_get_bodies() {
    let t = app();
    let query = t.inject("QUERY", "/api/nope").send().await;
    assert_eq!(query.status, 400);
    assert_eq!(
        query.json(),
        json!({"error": "요청 형식이 올바르지 않습니다"})
    );
    let empty = t
        .inject("QUERY", "/api/nope")
        .header("content-type", "application/json")
        .send()
        .await;
    assert_eq!(empty.status, 400);
    let options = t
        .inject("OPTIONS", "/api/nope")
        .header("content-type", "application/json")
        .payload("{")
        .send()
        .await;
    assert_eq!(options.status, 400);
    assert_eq!(options.header("connection").as_deref(), Some("close"));
    let get = t
        .inject("GET", "/api/echo/1")
        .header("content-type", "application/json")
        .payload("{")
        .send()
        .await;
    assert_eq!(get.status, 200);
    assert_eq!(get.json()["body"], debug(None));
}

/// Content-Type 없이 본문이 있으면 라우트에서는 415, 404 경로에서는 404 다. 빈 본문은 undefined 다
#[tokio::test]
async fn missing_content_type_with_body() {
    let t = app();
    let with_body = t
        .inject("POST", "/api/echo")
        .csrf()
        .payload("x")
        .send()
        .await;
    assert_eq!(with_body.status, 415);
    let not_found = t
        .inject("POST", "/api/nope")
        .csrf()
        .payload("x")
        .send()
        .await;
    assert_eq!(not_found.status, 404);
    let empty = t.inject("POST", "/api/echo").csrf().send().await;
    assert_eq!(empty.json()["body"], debug(None));
    let surrogate = t
        .inject("POST", "/api/nope")
        .csrf()
        .header("content-type", "application/json")
        .payload(r#"["\udfff"]"#)
        .send()
        .await;
    assert_eq!(surrogate.status, 400);
}

/// 깊게 중첩된 본문도 스택을 쓰지 않고 읽고, 찍고(깊이를 줄인 Debug), 버린다
#[tokio::test]
async fn deeply_nested_body_is_stack_safe() {
    let t = app();
    let depth = 500_000;
    let body = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let res = t
        .inject("POST", "/api/echo")
        .csrf()
        .header("content-type", "application/json")
        .payload(body)
        .send()
        .await;
    assert_eq!(res.status, 200);
    let shown = res.json()["body"].as_str().unwrap_or_default().len();
    assert!(shown < 1000, "{shown}");
}

// 로그 (§2.12, 판정 S6)

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

async fn boom(_ctx: Arc<AppContext>, _req: Req) -> Result<Response, ApiError> {
    Err(ApiError::Unhandled("boom detail".into()))
}

fn boom_routes(scope: &mut Scope<'_>) {
    scope.get("/boom", boom);
}

/// 요청마다 시작·끝 줄을 쓰고, 처리되지 않은 오류는 level 50 에 err{type,message,stack} 이다. 쿠키·비밀번호는 쓰지 않는다
#[tokio::test]
async fn request_and_error_log_lines() {
    let buf = Buf::default();
    let ctx = Arc::new(AppContext::new(
        open_db(":memory:").unwrap(),
        test_config(),
        Logger::new(buf.clone()),
    ));
    let app = build_app_with(Arc::clone(&ctx), &[("/api", boom_routes)]).unwrap();
    let res = inject(&app, "GET", "/api/boom?x=1")
        .cookie("tdm_session=secret-cookie")
        .send()
        .await;
    let request_id = res.json()["requestId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    inject(&app, "POST", "/api/auth/login")
        .csrf()
        .json(json!({"username": "kim", "password": "secret-pw"}))
        .send()
        .await;
    let text = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(!text.contains("secret"), "{text}");
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let incoming = &lines[0];
    assert_eq!(incoming["msg"], "incoming request");
    assert_eq!(incoming["level"], 30);
    assert_eq!(incoming["reqId"], request_id.as_str());
    assert_eq!(incoming["req"]["method"], "GET");
    assert_eq!(incoming["req"]["url"], "/api/boom?x=1");
    assert_eq!(incoming["req"]["host"], "localhost:80");
    assert_eq!(incoming["req"]["remoteAddress"], "127.0.0.1");
    assert_eq!(incoming["req"]["remotePort"], 41234);
    let error = &lines[1];
    assert_eq!(error["level"], 50);
    assert_eq!(error["msg"], "처리되지 않은 오류");
    assert_eq!(error["reqId"], request_id.as_str());
    assert_eq!(error["err"]["type"], "Error");
    assert_eq!(error["err"]["message"], "boom detail");
    assert!(
        error["err"]["stack"]
            .as_str()
            .unwrap_or_default()
            .contains("boom detail")
    );
    let completed = &lines[2];
    assert_eq!(completed["msg"], "request completed");
    assert_eq!(completed["res"]["statusCode"], 500);
    assert!(completed["responseTime"].is_number());
    assert_eq!(lines.len(), 5, "{text}");
}

/// 실제 소켓: 연결의 주소가 remoteAddress 가 되고, 종료 신호면 요청을 마친 뒤 DB 를 닫는다 (server.ts 의 listen·close)
#[tokio::test]
async fn run_serves_a_socket_and_closes_the_db_on_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let buf = Buf::default();
    let db = open_db(dir.path().join("tdm.db")).unwrap();
    let ctx = Arc::new(AppContext::new(db, test_config(), Logger::new(buf.clone())));
    let app = build_app_with(Arc::clone(&ctx), &[]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(run(ctx, app, listener, async {
        let _ = stopped.await;
    }));
    // 클라이언트는 블로킹 소켓이다. 서버 작업은 이 테스트의 런타임 스레드에서 돈다
    let (client_port, response) = tokio::task::spawn_blocking(move || {
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        stream
            .write_all(b"GET /api/auth/me HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        (stream.local_addr().unwrap().port(), response)
    })
    .await
    .unwrap();
    assert!(response.starts_with("HTTP/1.1 401 "), "{response}");
    assert!(dir.path().join("tdm.db-wal").exists());
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    let text = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        lines[0]["msg"],
        format!("Server listening at http://{address}")
    );
    assert_eq!(lines[1]["req"]["remoteAddress"], "127.0.0.1");
    assert_eq!(lines[1]["req"]["remotePort"], client_port);
    // 마지막 연결이 닫히면 SQLite 가 WAL 파일을 지운다
    assert!(!dir.path().join("tdm.db-wal").exists());
}
