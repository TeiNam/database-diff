//! 골든 G7(`testdata/golden/g7-headers.json`)을 Rust 앱에 다시 보내 헤더 묶음·쿠키 문자열·rate limit 을 대조한다.
//!
//! Ruling(G7 헤더 계약): 이름은 대소문자를 무시하고 순서는 보지 않는다. Connection·Keep-Alive·Transfer-Encoding·Date·Content-Length 는 빼고,
//! 나머지 헤더는 값이 같아야 한다. 가린 값(`<TOKEN>`·`<RESET>`·`<REQ_ID>`)은 모양을 보고 바꿔 비교한다.
//! 재생에 필요한 것: 생성 스크립트(makeWebDist)와 같은 WEB_DIST 파일 6개·mtime, 세션 연장·만료 레코드 앞의 DB 수정(README:186),
//! 아직 옮기지 않은 라우트 셋의 대역(POST /api/databases·GET /api/schemas/:id·POST /api/uploads)
mod common;

use std::fs::{self, File};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use axum::http::StatusCode;
use axum::response::Response;
use common::{TestApp, test_app_with, test_config};
use serde_json::{Value, json};
use tdm_server::app::{ApiError, AppContext, Req, RouteModule, Scope, json_reply};
use tdm_server::auth::plugin::Guard;
use tdm_server::config::Config;
use tdm_server::errors::AppError;
use tdm_server::limits::{MultipartLimits, UPLOAD_BODY_LIMIT};
use tdm_server::time::{iso_from_ms, now_ms};

/// 2026-01-01T00:00:00Z (golden-capture.mjs WEB_MTIME)
const WEB_MTIME_MS: u64 = 1_767_225_600_000;
const EXCLUDED: [&str; 5] = [
    "connection",
    "keep-alive",
    "transfer-encoding",
    "date",
    "content-length",
];
const HOUR_MS: i64 = 60 * 60 * 1000;
const EXTEND_LABEL: &str = "연장 응답 — 남은 시간 1시간(Set-Cookie 없음)";
const EXPIRE_LABEL: &str = "만료 세션 401(행 삭제, Set-Cookie 없음)";
/// 키의 첫 요청이지만 골든이 reset 을 가린 레코드 (생성 스크립트는 ghost 1회만 60 으로 남겼다)
const FIRST_OF_KEY: [&str; 2] = ["ghost2(다른 키) 1회", "빈 사용자명 zod 400 은 ip 키로 센다"];

fn golden() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/golden/g7-headers.json"
    );
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).expect("g7-headers.json")
}

fn unhex(hex: &str) -> Vec<u8> {
    common::kat::unhex(hex)
}

/// golden-capture.mjs `makeWebDist`
fn make_web_dist(root: &Path) {
    let index = "<!doctype html>\n<html lang=\"ko\"><head><meta charset=\"utf-8\"><title>tdm golden</title><link rel=\"stylesheet\" href=\"/assets/app.css\"><script type=\"module\" src=\"/assets/app.js\"></script></head><body><div id=\"app\"></div></body></html>\n";
    let files: [(&str, Vec<u8>); 6] = [
        ("index.html", index.into()),
        ("assets/app.js", "console.log('tdm golden');\n".into()),
        ("assets/app.css", "body { margin: 0; }\n".into()),
        (
            "assets/icon.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>\n".into(),
        ),
        ("assets/font.woff", unhex("774f4646000100000000")),
        ("assets/font.woff2", unhex("774f4632000100000000")),
    ];
    let mtime = UNIX_EPOCH + Duration::from_millis(WEB_MTIME_MS);
    for (name, content) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("부모 폴더")).unwrap();
        fs::write(&path, content).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
    }
}

async fn ok(_ctx: Arc<AppContext>, _req: Req) -> Result<Response, ApiError> {
    Ok(json_reply(json!({})))
}

/// uploads.ts 의 앞부분: multipart 가 아니면 400, 파트를 끝까지 읽는다(boundary 가 없으면 500)
async fn upload(_ctx: Arc<AppContext>, mut req: Req) -> Result<Response, ApiError> {
    if !req.is_multipart() {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "multipart/form-data 요청이어야 합니다",
        )
        .into());
    }
    let mut parts = req.multipart(MultipartLimits::DEFAULT)?;
    while parts.next_part().await?.is_some() {}
    Ok(json_reply(json!([])))
}

fn api_stand_ins(scope: &mut Scope<'_>) {
    scope.post("/databases", ok).guard(Guard::Editor);
    scope.get("/schemas/:id", ok).guard(Guard::Login);
}

fn uploads_stand_in(scope: &mut Scope<'_>) {
    scope
        .post("/", upload)
        .guard(Guard::Editor)
        .body_limit(UPLOAD_BODY_LIMIT);
}

const STAND_INS: &[(&str, RouteModule)] =
    &[("/api", api_stand_ins), ("/api/uploads", uploads_stand_in)];

/// 빈 DB + admin/golden-admin-1 (seedAdmin)
fn golden_app(cookie_secure: bool, web_dist: &Path) -> TestApp {
    let config = Config {
        cookie_secure,
        web_dist: Some(web_dist.to_path_buf()),
        ..test_config()
    };
    let t = test_app_with(config, STAND_INS);
    let hash = tdm_server::auth::password::hash_password("golden-admin-1");
    common::insert_user(&t.ctx.db.lock(), "admin", &hash, "admin");
    t
}

struct Replay<'a> {
    t: &'a TestApp,
    token: String,
    failures: Vec<String>,
}

impl Replay<'_> {
    async fn run(&mut self, records: &[Value]) {
        for record in records {
            self.record(record).await;
        }
    }

    async fn record(&mut self, record: &Value) {
        let label = record["label"].as_str().unwrap_or_default();
        self.before(label);
        let request = &record["request"];
        let mut inject = self
            .t
            .inject(text(&request["method"]), text(&request["path"]));
        if let Some(headers) = request["headers"].as_object() {
            for (name, value) in headers {
                inject = inject.header(name, text(value).replace("<TOKEN>", &self.token));
            }
        }
        inject = match &request["body"] {
            Value::Null => inject,
            Value::String(body) => inject.payload(body.as_str()),
            body => inject.payload(body.to_string()),
        };
        let res = inject.send().await;
        if res.status != record["status"] {
            self.failures.push(format!(
                "{label}: 상태 {} (기대 {})",
                res.status, record["status"]
            ));
        }
        self.compare_headers(label, record, &res);
        self.compare_body(label, &record["body"], &res);
        if label.starts_with("쿠키 발급") {
            self.token = res.cookie("tdm_session").unwrap_or_default();
        }
        self.after(label);
    }

    /// README:186 의 DB 수정
    fn before(&self, label: &str) {
        let offset = match label {
            EXTEND_LABEL => HOUR_MS,
            EXPIRE_LABEL => -1000,
            _ => return,
        };
        let conn = self.t.ctx.db.lock();
        conn.execute(
            "UPDATE sessions SET expires_at = ?",
            [iso_from_ms(now_ms() + offset)],
        )
        .unwrap();
    }

    fn after(&mut self, label: &str) {
        let conn = self.t.ctx.db.lock();
        if label == EXTEND_LABEL {
            let expires: String = conn
                .query_row("SELECT expires_at FROM sessions", [], |r| r.get(0))
                .unwrap();
            let extended = tdm_server::time::ms_from_iso(&expires)
                .is_some_and(|ms| ms > now_ms() + 11 * HOUR_MS);
            if !extended {
                self.failures
                    .push(format!("{label}: 연장되지 않았습니다 {expires}"));
            }
        }
        if label == EXPIRE_LABEL {
            let rows: i64 = conn
                .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
                .unwrap();
            if rows != 0 {
                self.failures.push(format!("{label}: 세션 행 {rows}"));
            }
        }
    }

    fn compare_headers(&mut self, label: &str, record: &Value, res: &common::Res) {
        let expected = contract_headers(
            record["rawHeaders"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|pair| (text(&pair[0]).to_owned(), text(&pair[1]).to_owned())),
        );
        let actual = contract_headers(res.headers.iter().map(|(name, value)| {
            let value: String = value.as_bytes().iter().map(|&b| char::from(b)).collect();
            (name.as_str().to_owned(), value)
        }));
        let actual = self.mask(label, &expected, actual);
        if actual != expected {
            self.failures.push(format!(
                "{label}: 헤더\n  기대 {expected:?}\n  실제 {actual:?}"
            ));
        }
    }

    /// 실제 값을 골든의 가림 모양으로 바꾼다. 가리기 전에 모양(토큰 43자, reset 1–60초, retry-after = reset)을 본다
    fn mask(
        &mut self,
        label: &str,
        expected: &[(String, String)],
        actual: Vec<(String, String)>,
    ) -> Vec<(String, String)> {
        let masked = |name: &str| expected.iter().any(|(n, v)| n == name && v == "<RESET>");
        let reset = actual
            .iter()
            .find(|(n, _)| n == "x-ratelimit-reset")
            .map(|(_, v)| v.clone());
        if FIRST_OF_KEY.contains(&label) && reset.as_deref() != Some("60") {
            self.failures
                .push(format!("{label}: 키의 첫 요청 reset {reset:?}"));
        }
        let mut out = Vec::new();
        for (name, value) in actual {
            let value = match name.as_str() {
                "set-cookie" => mask_token(&value),
                "x-ratelimit-reset" | "retry-after" if masked(&name) => {
                    let seconds = value.parse::<u32>().ok().filter(|s| (1..=60).contains(s));
                    if seconds.is_none() || Some(&value) != reset.as_ref() {
                        self.failures
                            .push(format!("{label}: {name} {value} (reset {reset:?})"));
                    }
                    "<RESET>".to_owned()
                }
                _ => value,
            };
            out.push((name, value));
        }
        out.sort();
        out
    }

    fn compare_body(&mut self, label: &str, expected: &Value, res: &common::Res) {
        let same = match expected {
            Value::Null => res.body.is_empty(),
            Value::String(body) => res.text() == *body,
            Value::Object(o) if o.len() == 1 && o.contains_key("bytes") => {
                Some(res.body.len() as u64) == o["bytes"].as_u64()
            }
            _ => {
                let mut actual: Value = serde_json::from_slice(&res.body).unwrap_or(Value::Null);
                if let Some(id) = actual.get_mut("requestId")
                    && id.as_str().is_some_and(|s| s.starts_with("req-"))
                {
                    *id = "<REQ_ID>".into();
                }
                actual == *expected
            }
        };
        if !same {
            self.failures
                .push(format!("{label}: 본문 {} (기대 {expected})", res.text()));
        }
    }
}

fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("문자열이 아닙니다: {value}"))
}

/// 계약에 드는 헤더 (이름 소문자, 정렬)
fn contract_headers(pairs: impl Iterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = pairs
        .map(|(name, value)| (name.to_ascii_lowercase(), value))
        .filter(|(name, _)| !EXCLUDED.contains(&name.as_str()))
        .collect();
    out.sort();
    out
}

/// `tdm_session=<43자 base64url>;…` 의 토큰을 `<TOKEN>` 으로
fn mask_token(cookie: &str) -> String {
    let Some(rest) = cookie.strip_prefix("tdm_session=") else {
        return cookie.to_owned();
    };
    let (token, tail) = rest.split_once(';').unwrap_or((rest, ""));
    let base64url = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if token.len() == 43 && token.bytes().all(base64url) {
        format!("tdm_session=<TOKEN>;{tail}")
    } else {
        cookie.to_owned()
    }
}

async fn replay_mode(mode: &str, cookie_secure: bool, with_rate_limit: bool) -> Vec<String> {
    let golden = golden();
    let dir = tempfile::tempdir().unwrap();
    make_web_dist(dir.path());
    let t = golden_app(cookie_secure, dir.path());
    let mut replay = Replay {
        t: &t,
        token: String::new(),
        failures: Vec::new(),
    };
    let records = golden[mode].as_array().expect("레코드");
    assert_eq!(records.len(), 26, "{mode}");
    replay.run(records).await;
    if with_rate_limit {
        // rateLimit 은 insecure 서버에서 이어 기록했다
        let records = golden["rateLimit"].as_array().expect("rateLimit");
        assert_eq!(records.len(), 10);
        replay.run(records).await;
    }
    replay.failures
}

/// 보안 모드(COOKIE_SECURE 기본): HSTS·upgrade-insecure-requests·Secure 쿠키
#[tokio::test]
async fn secure_mode_matches_golden_g7() {
    let failures = replay_mode("secure", true, false).await;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// HTTP 모드(COOKIE_SECURE=false)와 이어지는 로그인 rate limit 레코드
#[tokio::test]
async fn insecure_mode_and_rate_limit_match_golden_g7() {
    let failures = replay_mode("insecure", false, true).await;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
