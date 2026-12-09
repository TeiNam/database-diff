//! 통합 테스트 공용 도우미 (apps/server/test/helpers.ts). HTTP 는 `tower::ServiceExt::oneshot` 으로 프로세스 안의 라우터를 부른다 (app.inject 자리)
// 테스트 파일마다 쓰는 도우미가 달라 안 쓰는 항목 경고를 끈다
#![allow(dead_code)]

use std::fs;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, HeaderValue, Method, Request, header};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, Params};
use serde_json::{Map, Value, json};
use tdm_server::app::{AppContext, RouteModule, build_app_with};
use tdm_server::auth::password::hash_password;
use tdm_server::auth::session::create_session;
use tdm_server::config::{Config, TrustProxy};
use tdm_server::db::connection::open_db;
use tdm_server::repos::renames::write_renames;
use tdm_server::repos::users::{UserPatch, create_user, update_user};
use tdm_server::repos::versions::get_version_meta;
use tdm_server::server::Logger;
use tdm_server::services::ingest::{IngestInput, IngestResult, IngestStatus, ingest};
use tdm_server::time::now_ms;
use tower::ServiceExt;

// 골든 G6 KAT 도우미는 src 의 단위 테스트와 같은 파일을 쓴다
#[path = "../../src/test_support.rs"]
pub mod kat;

/// 로그를 모으는 출력 (`Logger::new(buf.clone())`)
#[derive(Clone, Default)]
pub struct Buf(pub Arc<Mutex<Vec<u8>>>);

impl Buf {
    /// 지금까지 쓴 줄들
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl Write for Buf {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// helpers.ts `TEST_CONFIG`: 메모리 DB, 쿠키 Secure 끔. 프록시는 믿지 않고 웹 dist 는 없다(API 만)
pub fn test_config() -> Config {
    Config {
        host: "127.0.0.1".into(),
        port: 0,
        data_dir: PathBuf::from(":memory:"),
        cookie_secure: false,
        session_ttl: Duration::from_secs(12 * 60 * 60),
        trust_proxy: TrustProxy::Off,
        web_dist: None,
    }
}

/// 정수 값 하나 (connection.ts `one` 으로 PRAGMA·COUNT 를 읽던 자리)
pub fn int(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// 첫 열의 문자열 목록
pub fn strings(conn: &Connection, sql: &str, params: impl Params) -> Vec<String> {
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt.query_map(params, |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// connection.ts `all`: 행마다 `{열 이름: 값}` 객체. TS 의 `toEqual([{…}])` 처럼 JSON 값으로 비교한다
pub fn all(conn: &Connection, sql: &str) -> Value {
    let mut stmt = conn.prepare(sql).unwrap();
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let rows = stmt
        .query_map([], |row| {
            let mut object = Map::new();
            for (i, name) in names.iter().enumerate() {
                let value = match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => n.into(),
                    ValueRef::Real(x) => x.into(),
                    ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
                    ValueRef::Blob(bytes) => bytes.into(),
                };
                object.insert(name.clone(), value);
            }
            Ok(Value::Object(object))
        })
        .unwrap();
    rows.map(Result::unwrap).collect()
}

/// helpers.ts `seedUser` 의 createUser: 만든 사용자의 id
pub fn insert_user(conn: &Connection, username: &str, password_hash: &str, role: &str) -> i64 {
    create_user(conn, username, password_hash, role)
        .expect("사용자를 만든다")
        .id
}

/// helpers.ts `PASSWORD`: seed_user 가 만드는 계정의 비밀번호
pub const PASSWORD: &str = "password-1234";

/// helpers.ts `testApp()` 의 `{ app, db }`. 라우터와 그 앱이 쓰는 상태(DB 포함)
pub struct TestApp {
    pub app: Router,
    pub ctx: Arc<AppContext>,
}

/// helpers.ts `testApp()`: 메모리 DB 와 TEST_CONFIG, 로그는 버린다
pub fn test_app() -> TestApp {
    test_app_with(test_config(), &[])
}

/// 설정을 바꾸거나 테스트용 라우트 모듈(`app.get('/api/boom')` 자리)을 더한 앱
pub fn test_app_with(config: Config, extra: &[(&'static str, RouteModule)]) -> TestApp {
    let db = open_db(":memory:").expect("메모리 DB");
    let ctx = Arc::new(AppContext::new(db, config, Logger::new(std::io::sink())));
    let app = build_app_with(Arc::clone(&ctx), extra).expect("앱을 만든다");
    TestApp { app, ctx }
}

impl TestApp {
    /// helpers.ts `seedUser`: 비밀번호는 [`PASSWORD`]
    pub fn seed_user(&self, username: &str, role: &str) -> i64 {
        let hash = hash_password(PASSWORD);
        insert_user(&self.ctx.db.lock(), username, &hash, role)
    }

    pub fn inject(&self, method: &str, uri: &str) -> Inject {
        inject(&self.app, method, uri)
    }

    /// helpers.ts `login`: `tdm_session=<값>` 쿠키 문자열
    pub async fn login(&self, username: &str) -> String {
        self.login_with(username, PASSWORD).await
    }

    /// helpers.ts `login(app, username, password)`
    pub async fn login_with(&self, username: &str, password: &str) -> String {
        let res = self
            .inject("POST", "/api/auth/login")
            .csrf()
            .json(json!({"username": username, "password": password}))
            .send()
            .await;
        assert_eq!(res.status, 200, "로그인 실패: {}", res.text());
        let token = res.cookie("tdm_session").expect("tdm_session 쿠키");
        format!("tdm_session={token}")
    }

    /// 첫 열의 정수 (COUNT 등)
    pub fn count(&self, sql: &str) -> i64 {
        int(&self.ctx.db.lock(), sql)
    }

    /// 시험 파일마다 둔 `put(schemaName, file)`: Database 'db' 에 admin(id 1) 으로 ingest 한 버전과 그 Schema
    pub fn put(&self, schema_name: &str, filename: &str, text: &str) -> Put {
        let conn = self.ctx.db.lock();
        let input = IngestInput {
            database_name: "db",
            schema_name,
            filename,
            text,
            user_id: 1,
            ..IngestInput::default()
        };
        let version_id = ingest(&conn, &input).expect("ingest").version_id;
        let schema_id = get_version_meta(&conn, version_id).unwrap().schema_id;
        Put {
            version_id,
            schema_id,
        }
    }
}

/// [`TestApp::put`] 의 결과 `{ versionId, schemaId }`
#[derive(Debug, Clone, Copy)]
pub struct Put {
    pub version_id: i64,
    pub schema_id: i64,
}

/// 거부되는 세션 (ARCC 음성 시험, 판정 S11): (이름, 쿠키, 쓰기 요청의 상태).
/// 세션 없음·viewer·admin(id 1) 의 만료된 세션·비활성 admin 의 아직 유효한 세션이다. 읽기 요청은 viewer 만 통과한다
pub fn denied_sessions(s: &LoggedIn) -> Vec<(&'static str, String, u16)> {
    let ttl = s.t.ctx.session_ttl_ms();
    let conn = s.t.ctx.db.lock();
    let off = create_user(&conn, "off", "h", "admin").unwrap();
    let patch = UserPatch {
        disabled: Some(true),
        ..UserPatch::default()
    };
    update_user(&conn, off.id, &patch).unwrap();
    let expired = create_session(&conn, 1, ttl, now_ms() - 2 * ttl).unwrap();
    let disabled = create_session(&conn, off.id, ttl, now_ms()).unwrap();
    vec![
        ("세션 없음", String::new(), 401),
        ("viewer", s.viewer.clone(), 403),
        ("만료", format!("tdm_session={expired}"), 401),
        ("비활성", format!("tdm_session={disabled}"), 401),
    ]
}

/// vitest `toMatchObject`: expected 의 객체 키만 본다(재귀). 배열은 길이와 항목이 맞아야 한다. 수는 JS 처럼 값으로 비교한다 (3 과 3.0)
pub fn matches(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(a), Value::Object(e)) => e
            .iter()
            .all(|(key, value)| a.get(key).is_some_and(|got| matches(got, value))),
        (Value::Array(a), Value::Array(e)) => {
            a.len() == e.len() && a.iter().zip(e).all(|(got, value)| matches(got, value))
        }
        (Value::Number(a), Value::Number(e)) => a.as_f64() == e.as_f64(),
        _ => actual == expected,
    }
}

/// helpers.ts `loggedInApp` 의 결과: 앱과 admin·viewer·dba 의 쿠키 문자열 (`as()` 는 [`Inject::logged_in`])
pub struct LoggedIn {
    pub t: TestApp,
    pub admin: String,
    pub viewer: String,
    pub dba: String,
}

/// helpers.ts `loggedInApp`: admin·viewer·dba 계정을 만들고 각각 로그인한 앱 (admin 의 id 는 1)
pub async fn logged_in_app() -> LoggedIn {
    logged_in_app_with(&[]).await
}

/// 테스트용 라우트 모듈을 더한 [`logged_in_app`]
pub async fn logged_in_app_with(extra: &[(&'static str, RouteModule)]) -> LoggedIn {
    let t = test_app_with(test_config(), extra);
    assert_eq!(t.seed_user("admin", "admin"), 1);
    t.seed_user("viewer", "viewer");
    t.seed_user("dba", "dba");
    let admin = t.login("admin").await;
    let viewer = t.login("viewer").await;
    let dba = t.login("dba").await;
    LoggedIn {
        t,
        admin,
        viewer,
        dba,
    }
}

/// helpers.ts `SAMPLE_SQL`·`SAMPLE_MD`: 업로드 파일명은 td-export 0.1.15 형식이다
pub const SAMPLE_SQL: &str = "sample-app(10.0.0.15).sql";
pub const SAMPLE_MD: &str = "sample-app(10.0.0.15).md";

/// core 테스트 픽스처 `packages/core/test/fixtures/<rel>` (readFileSync utf8)
pub fn fixture(rel: &str) -> String {
    let path = format!(
        "{}/../../packages/core/test/fixtures/{rel}",
        env!("CARGO_MANIFEST_DIR")
    );
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// helpers.ts `sampleText`: 내용은 core 픽스처 td-export-0115 의 sample-app 이다
pub fn sample_text(name: &str) -> String {
    let kind = if name.ends_with(".md") { "md" } else { "sql" };
    fixture(&format!("td-export-0115/sample-app.{kind}"))
}

/// helpers.ts `dmsFixture`: DMS 전환 매핑 픽스처 (core 테스트와 공유) mapping.json, as-is.sql, to-be.sql
pub fn dms_fixture(name: &str) -> String {
    fixture(&format!("dms/{name}"))
}

/// helpers.ts `multipart`: (content-type 값, 본문). 파일은 `name="files"`·application/octet-stream 이다
pub fn multipart(fields: &[(&str, &str)], files: &[(&str, &[u8])]) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "----tdmtestboundary";
    let mut body = Vec::new();
    for (name, value) in fields {
        let part = format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
        body.extend_from_slice(part.as_bytes());
    }
    for (filename, content) in files {
        let head = format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

/// helpers.ts `ingestLegacy`: 옛 스키마(user_version < 7)에서 올린 것처럼 저장한다. 지금의 ingest 는 완전성 증거(007·008)와
/// databases.uid(010)를 쓰므로 그 표·열을 잠시 만들었다가 지워 옛 앱이 남긴 상태(증거 행 없음)로 되돌린다
pub fn ingest_legacy(conn: &Connection, input: &IngestInput<'_>) -> IngestResult {
    conn.execute_batch(
        "CREATE TABLE schema_version_evidence (version_id INTEGER PRIMARY KEY, level TEXT NOT NULL, evidence_json TEXT NOT NULL, judged_by TEXT NOT NULL, judge_rev INTEGER NOT NULL DEFAULT 0, stale_reason TEXT) STRICT",
    )
    .unwrap();
    let columns = strings(conn, "SELECT name FROM pragma_table_info('databases')", []);
    let needs_uid = !columns.iter().any(|name| name == "uid");
    if needs_uid {
        conn.execute_batch("ALTER TABLE databases ADD COLUMN uid TEXT NOT NULL DEFAULT ''")
            .unwrap();
    }
    let result = ingest(conn, input);
    conn.execute_batch("DROP TABLE schema_version_evidence")
        .unwrap();
    if needs_uid {
        conn.execute_batch("ALTER TABLE databases DROP COLUMN uid")
            .unwrap();
    }
    result.expect("ingest")
}

/// helpers.ts `deriveVersion` 자리. ALTER 적용(Task 12)을 아직 옮기지 않아 그 저장이 남기는 행을 흉내 낸다:
/// ALTER 를 적용한 덤프 `text` 를 기준 버전과 같은 Schema 에 `alter.sql` 로 ingest 하고, 파생 기록(스크립트 `script`)과
/// ALTER 저장이 쓰는 빈 rename set 을 쓴다
pub fn derive_version(conn: &Connection, base_id: i64, text: &str, script: &str) -> IngestResult {
    let base = get_version_meta(conn, base_id).expect("기준 버전");
    let input = IngestInput {
        database_name: &base.database_name,
        schema_name: &base.schema_name,
        filename: "alter.sql",
        text,
        user_id: 1,
        ..IngestInput::default()
    };
    let saved = ingest(conn, &input).expect("ingest");
    assert_eq!(
        saved.status,
        IngestStatus::Ok,
        "새 버전을 만들지 않았습니다"
    );
    conn.execute(
        "INSERT INTO schema_version_derivations (version_id, base_version_id, base_version_no, script, statement_count, default_charset, default_collation)
         VALUES (?, ?, ?, ?, 1, 'utf8mb4', 'utf8mb4_0900_ai_ci')",
        (saved.version_id, base_id, base.version_no, script),
    )
    .unwrap();
    write_renames(conn, base_id, saved.version_id, &[], 1).unwrap();
    saved
}

/// app.inject 요청. light-my-request 처럼 본문이 있으면 content-length 를 붙이고 host 는 `localhost:80` 이다
pub struct Inject {
    app: Router,
    method: String,
    uri: String,
    headers: Vec<(String, Vec<u8>)>,
    body: Option<Vec<u8>>,
    chunked: bool,
    remote: SocketAddr,
}

pub fn inject(app: &Router, method: &str, uri: &str) -> Inject {
    Inject {
        app: app.clone(),
        method: method.to_owned(),
        uri: uri.to_owned(),
        headers: Vec::new(),
        body: None,
        chunked: false,
        remote: SocketAddr::from(([127, 0, 0, 1], 41234)),
    }
}

impl Inject {
    /// 같은 이름을 여러 번 주면 헤더 줄이 여러 개가 된다. 값은 바이트 그대로다(latin1)
    pub fn header(mut self, name: &str, value: impl AsRef<[u8]>) -> Self {
        self.headers
            .push((name.to_owned(), value.as_ref().to_vec()));
        self
    }

    /// helpers.ts `CSRF`
    pub fn csrf(self) -> Self {
        self.header("x-requested-with", "tdm")
    }

    pub fn cookie(self, cookie: &str) -> Self {
        self.header("cookie", cookie)
    }

    /// helpers.ts `as(cookie)`: 쿠키와 CSRF 헤더
    pub fn logged_in(self, cookie: &str) -> Self {
        self.cookie(cookie).csrf()
    }

    /// 객체 payload: JSON 문자열로 보내고 content-type 이 없으면 application/json 을 붙인다
    pub fn json(self, value: Value) -> Self {
        let this = if self.has_header("content-type") {
            self
        } else {
            self.header("content-type", "application/json")
        };
        this.payload(value.to_string())
    }

    /// 문자열·바이트 payload: content-type 은 붙이지 않는다
    pub fn payload(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// helpers.ts `multipart` 본문과 그 content-type
    pub fn multipart(self, fields: &[(&str, &str)], files: &[(&str, &[u8])]) -> Self {
        let (content_type, body) = multipart(fields, files);
        self.header("content-type", content_type).payload(body)
    }

    /// content-length 없이 `transfer-encoding: chunked` 로 보낸다
    pub fn chunked(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = Some(body.into());
        self.chunked = true;
        self.header("transfer-encoding", "chunked")
    }

    /// 소켓 주소 (Node 의 req.socket.remoteAddress)
    pub fn remote(mut self, ip: &str) -> Self {
        self.remote = SocketAddr::new(ip.parse().expect("IP"), 41234);
        self
    }

    fn has_header(&self, name: &str) -> bool {
        self.headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(name))
    }

    pub async fn send(self) -> Res {
        let mut builder = Request::builder()
            .method(Method::from_bytes(self.method.as_bytes()).expect("메서드"))
            .uri(self.uri.as_str());
        if !self.has_header("host") {
            builder = builder.header(header::HOST, "localhost:80");
        }
        for (name, value) in &self.headers {
            builder = builder.header(
                name.as_str(),
                HeaderValue::from_bytes(value).expect("헤더 값"),
            );
        }
        if let (Some(body), false) = (&self.body, self.chunked) {
            builder = builder.header(header::CONTENT_LENGTH, body.len());
        }
        let body = self.body.map_or_else(Body::empty, Body::from);
        let mut request = builder.body(body).expect("요청");
        request.extensions_mut().insert(ConnectInfo(self.remote));
        let response = self.app.oneshot(request).await.expect("응답");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("본문")
            .to_vec();
        Res {
            status,
            headers,
            body,
        }
    }
}

/// inject 응답
#[derive(Debug)]
pub struct Res {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Res {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("JSON 이 아닙니다({e}): {}", self.text()))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// 첫 값 (latin1)
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .map(|v| v.as_bytes().iter().map(|&b| char::from(b)).collect())
    }

    pub fn set_cookies(&self) -> Vec<String> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .collect()
    }

    /// `res.cookies.find(c => c.name === name)?.value`
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.set_cookies().iter().find_map(|line| {
            let pair = line.split(';').next()?;
            let (key, value) = pair.split_once('=')?;
            (key == name).then(|| value.to_owned())
        })
    }

    /// Set-Cookie 의 속성 이름 (소문자) → 값
    pub fn cookie_attributes(&self, name: &str) -> Option<Vec<(String, String)>> {
        let line = self
            .set_cookies()
            .into_iter()
            .find(|line| line.starts_with(&format!("{name}=")))?;
        Some(
            line.split(';')
                .skip(1)
                .map(|part| {
                    let (key, value) = part.trim().split_once('=').unwrap_or((part.trim(), ""));
                    (key.to_ascii_lowercase(), value.to_owned())
                })
                .collect(),
        )
    }
}
