//! 골든 자료(`testdata/golden`)를 Rust 앱에 다시 보내는 재생기. README 의 "다시 보내는 법"·"비교하는 법"을 따른다 (golden.rs·golden_g4.rs·golden_g7.rs 가 함께 쓴다).
//!
//! - 요청은 기록대로 보낸다: `request.as` 역할의 세션 쿠키, 본문(JSON 값·문자열·multipart 파트). 가린 값은 같은 실행에서 받은 실제 값으로 바꾼다
//!   (`<TOKEN>`·`<UID:이름>`·ALTER 저장의 `expectedBase`)
//! - 비교: 상태, 관련 헤더(RELEVANT_HEADERS)의 값, 본문(생성 스크립트 decodeBody 규칙으로 읽고 같은 규칙으로 가린 뒤 값으로).
//!   connection 은 oneshot 응답에 없어 뺀다
//! - 수는 값으로 비교한다: core 의 f64 필드(전환 표 totals 등)는 `3.0` 으로 나간다 (Task 10/11 보고서 §6-1 의 의도한 차이)
// 시험 파일마다 쓰는 항목이 다르다
#![allow(dead_code)]

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::Connection;
use serde_json::{Map, Value, json};
use tdm_server::app::{AppContext, build_app_with};
use tdm_server::config::Config;
use tdm_server::db::connection::{migrate, open_db};
use tdm_server::server::Logger;
use tdm_server::services::transfer::bundle::open_bundle;
use tdm_server::services::transfer::crypto::decrypt_bundle;
use tempfile::TempDir;

use crate::common::{self, Res, TestApp, all};

pub const PASSPHRASE: &str = "Golden-Pass#2026";
const BOUNDARY: &str = "----tdmgolden";
const BOM: &[u8] = b"\xEF\xBB\xBF";
const RELEVANT_HEADERS: [&str; 7] = [
    "content-type",
    "content-disposition",
    "set-cookie",
    "x-ratelimit-limit",
    "x-ratelimit-remaining",
    "x-ratelimit-reset",
    "retry-after",
];
/// 2026-01-01T00:00:00Z (생성 스크립트 WEB_MTIME)
const WEB_MTIME_MS: u64 = 1_767_225_600_000;
/// ALTER 저장의 expectedBase 를 가져올 미리보기 (README "다시 보내는 법")
const PREVIEW: &str = "ALTER 미리보기";
const OLD_BASE_PREVIEW: &str = "ALTER 미리보기 — 옛 기준 버전(latestVersionNo 2)";
const NEWER_VERSION_SAVE: &str = "ALTER 저장 — 더 새 버전 있음 409";
const FINGERPRINT_SAVE: &str = "ALTER 저장 — 지문 다름 409";

pub fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/golden")
        .join(name)
}

pub fn golden_json(name: &str) -> Value {
    let path = golden_path(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// 골든 G1 원본을 읽기 전용으로 (journal_mode delete 라 파일을 바꾸지 않는다)
pub fn g1_original() -> Connection {
    Connection::open_with_flags(
        golden_path("g1-tdm.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

/// G1 사본으로 띄운 앱 (원본은 열지 않는다)
pub struct G1App {
    pub t: TestApp,
    _dir: TempDir,
}

/// open_db 가 기동 때처럼 G1 사본을 연다 (v10 이라 011 만 돈다, 재판정은 할 일이 없다)
pub fn g1_app(config: Config) -> G1App {
    let dir = TempDir::with_prefix("tdm-golden-").unwrap();
    let path = dir.path().join("tdm.db");
    fs::copy(golden_path("g1-tdm.sqlite"), &path).unwrap();
    let db = open_db(&path).unwrap();
    let ctx = Arc::new(AppContext::new(db, config, Logger::new(std::io::sink())));
    let app = build_app_with(Arc::clone(&ctx), &[]).unwrap();
    G1App {
        t: TestApp { app, ctx },
        _dir: dir,
    }
}

/// G1 의 databases.uid → 이름 (가져오기 보고서와 choices 키에 나온다)
fn g1_uids() -> Vec<(String, String)> {
    let conn = g1_original();
    let mut stmt = conn.prepare("SELECT uid, name FROM databases").unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// 세션 표를 뺀 모든 행. 표마다 모든 열로 정렬한다 (VACUUM INTO 는 정수 기본 키가 없는 표의 rowid 를 다시 매길 수 있다).
/// 골든은 v10 이라 011 의 databases.dialect 가 없다: 값이 mysql 인 그 키만 뺀다 (다른 값이면 비교에서 드러난다)
pub fn dump_without_sessions(conn: &Connection) -> Value {
    let tables = common::strings(
        conn,
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> 'sessions' ORDER BY name",
        [],
    );
    tables
        .into_iter()
        .map(|t| {
            let select = format!("SELECT * FROM \"{t}\"");
            let columns = conn.prepare(&select).unwrap().column_count();
            let order: Vec<String> = (1..=columns).map(|i| i.to_string()).collect();
            let rows = all(conn, &format!("{select} ORDER BY {}", order.join(", ")));
            let rows = if t == "databases" {
                without_mysql_dialect(&rows)
            } else {
                rows
            };
            (t, rows)
        })
        .collect::<Map<_, _>>()
        .into()
}

fn without_mysql_dialect(rows: &Value) -> Value {
    let rows = rows.as_array().expect("행 목록");
    rows.iter()
        .map(|row| -> Value {
            let row = row.as_object().expect("행");
            row.iter()
                .filter(|(column, value)| {
                    !(*column == "dialect" && value.as_str() == Some("mysql"))
                })
                .map(|(column, value)| (column.clone(), value.clone()))
                .collect::<Map<_, _>>()
                .into()
        })
        .collect()
}

/// `template` 의 `0` 자리는 ASCII 숫자, 나머지는 같은 바이트인 구간을 `mask` 로 바꾼다
pub fn mask_pattern(s: &str, template: &str, mask: &str) -> String {
    let (bytes, pattern) = (s.as_bytes(), template.as_bytes());
    let fits = |at: usize| {
        bytes.get(at..at + pattern.len()).is_some_and(|window| {
            window.iter().zip(pattern).all(|(b, p)| {
                if *p == b'0' {
                    b.is_ascii_digit()
                } else {
                    b == p
                }
            })
        })
    };
    let mut out = String::new();
    let mut at = 0;
    let mut copied = 0;
    while at < bytes.len() {
        if fits(at) {
            out.push_str(&s[copied..at]);
            out.push_str(mask);
            at += pattern.len();
            copied = at;
        } else {
            at += 1;
        }
    }
    out.push_str(&s[copied..]);
    out
}

/// `tdm_session=<43자 base64url>` 를 `tdm_session=<TOKEN>` 으로 (뒤에 base64url 글자가 이어지면 두지 않는다)
fn mask_token(s: &str) -> String {
    const PREFIX: &str = "tdm_session=";
    let base64url = |b: &u8| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_';
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find(PREFIX) {
        let tail = &rest[at + PREFIX.len()..];
        let len = tail.bytes().take_while(base64url).count();
        out.push_str(&rest[..at + PREFIX.len()]);
        if len == 43 {
            out.push_str("<TOKEN>");
            rest = &tail[len..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

pub struct Replay<'a> {
    t: &'a TestApp,
    uids: Vec<(String, String)>,
    cookies: HashMap<String, String>,
    /// 미리보기 label → 그 응답의 base
    bases: HashMap<String, Value>,
    pub failures: Vec<String>,
}

impl Replay<'_> {
    pub fn new(t: &TestApp) -> Replay<'_> {
        Replay {
            t,
            uids: g1_uids(),
            cookies: HashMap::new(),
            bases: HashMap::new(),
            failures: Vec::new(),
        }
    }

    /// 생성 스크립트 `maskString`
    fn mask_string(&self, s: &str) -> String {
        let out = self.uids.iter().fold(s.to_owned(), |out, (uid, name)| {
            out.replace(uid.as_str(), &format!("<UID:{name}>"))
        });
        let out = mask_token(&out);
        let out = mask_pattern(&out, "0000-00-00T00:00:00.000Z", "<ISO>");
        let out = mask_pattern(&out, "-00000000-0000.tdm", "-<YYYYMMDD-HHmm>.tdm");
        // /^req-[0-9a-z]+$/
        let request_id = out.strip_prefix("req-").is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        });
        if request_id {
            "<REQ_ID>".to_owned()
        } else {
            out
        }
    }

    fn mask(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => self.mask_string(s).into(),
            Value::Array(items) => items.iter().map(|v| self.mask(v)).collect(),
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| (self.mask_string(k), self.mask(v)))
                .collect::<Map<_, _>>()
                .into(),
            other => other.clone(),
        }
    }

    /// 가린 uid 를 실제 값으로 (G4 `importOnG1` 의 choices 키)
    fn unmask(&self, s: &str) -> String {
        self.uids.iter().fold(s.to_owned(), |out, (uid, name)| {
            out.replace(&format!("<UID:{name}>"), uid)
        })
    }

    /// 기록에 없는 로그인 (G4 `exports`·`importOnG1` 은 생성 때 서버 A 의 세션을 썼다)
    pub async fn login(&mut self, role: &str, password: &str) {
        let cookie = self.t.login_with(role, password).await;
        self.cookies.insert(role.to_owned(), cookie);
    }

    pub async fn run(&mut self, records: &[Value]) {
        for record in records {
            self.record(record).await;
        }
    }

    async fn record(&mut self, record: &Value) {
        let label = record["label"].as_str().unwrap_or_default().to_owned();
        let request = &record["request"];
        let mut inject = self
            .t
            .inject(text(&request["method"]), text(&request["path"]));
        for (name, value) in request["headers"].as_object().into_iter().flatten() {
            let value = match (name.as_str(), request["as"].as_str()) {
                ("cookie", Some(role)) => self.cookies.get(role).cloned().unwrap_or_default(),
                _ => text(value).to_owned(),
            };
            inject = inject.header(name, value);
        }
        inject = match &request["body"] {
            Value::Null => inject,
            Value::String(body) => inject.payload(body.as_str()),
            Value::Object(body) if body.contains_key("multipart") => {
                inject.payload(self.multipart_body(&body["multipart"]))
            }
            body => inject.payload(self.unmask(&self.with_expected_base(&label, body).to_string())),
        };
        let res = inject.send().await;
        if res.status != record["status"] {
            self.failures.push(format!(
                "{label}: 상태 {} (기대 {}) {}",
                res.status,
                record["status"],
                res.text()
            ));
        }
        self.compare_headers(&label, &record["headers"], &res);
        self.compare_body(&label, &record["body"], &res);
        if let Some(role) = record["session"].as_str() {
            let token = res.cookie("tdm_session").unwrap_or_default();
            self.cookies
                .insert(role.to_owned(), format!("tdm_session={token}"));
        }
        if label.starts_with(PREVIEW) && res.status == 200 {
            self.bases.insert(label, res.json()["base"].clone());
        }
    }

    /// ALTER 저장의 expectedBase(`uploadedAt` 이 `<ISO>`)는 미리보기 응답의 base 다.
    /// `더 새 버전 있음 409` 는 `옛 기준 버전` 미리보기의 base, `지문 다름 409` 는 modelHash 만 `0` 64개로 바꾼 base 다
    fn with_expected_base(&self, label: &str, body: &Value) -> Value {
        if body.get("expectedBase").is_none() {
            return body.clone();
        }
        let from = if label == NEWER_VERSION_SAVE {
            OLD_BASE_PREVIEW
        } else {
            PREVIEW
        };
        let mut base = self.bases.get(from).cloned().unwrap_or(Value::Null);
        if label == FINGERPRINT_SAVE {
            base["modelHash"] = "0".repeat(64).into();
        }
        let mut body = body.clone();
        body["expectedBase"] = base;
        body
    }

    /// 생성 스크립트 `multipartBody`: 필드는 {name, value}, 파일은 {name, filename, source|golden|hex|text, bom?}
    fn multipart_body(&self, parts: &Value) -> Vec<u8> {
        let mut body = Vec::new();
        for part in parts.as_array().expect("파트 배열") {
            let name = text(&part["name"]);
            match part["filename"].as_str() {
                None => {
                    let value = self.unmask(text(&part["value"]));
                    let field = format!(
                        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                    );
                    body.extend_from_slice(field.as_bytes());
                }
                Some(filename) => {
                    let head = format!(
                        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
                    );
                    body.extend_from_slice(head.as_bytes());
                    if part["bom"] == true {
                        body.extend_from_slice(BOM);
                    }
                    body.extend(part_bytes(part));
                    body.extend_from_slice(b"\r\n");
                }
            }
        }
        body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
        body
    }

    fn compare_headers(&mut self, label: &str, expected: &Value, res: &Res) {
        for name in RELEVANT_HEADERS {
            let want = &expected[name];
            let got: Value = match name {
                "set-cookie" if !res.set_cookies().is_empty() => res
                    .set_cookies()
                    .iter()
                    .map(|c| self.mask_string(c))
                    .collect(),
                "set-cookie" => Value::Null,
                _ => res
                    .header(name)
                    .map_or(Value::Null, |v| self.mask_string(&v).into()),
            };
            let same = match (want.as_str(), got.as_str()) {
                (Some("<RESET>"), Some(seconds)) => {
                    seconds.parse::<u32>().is_ok_and(|s| (1..=60).contains(&s))
                }
                _ => *want == got,
            };
            if !same {
                self.failures
                    .push(format!("{label}: 헤더 {name} {got} (기대 {want})"));
            }
        }
    }

    fn compare_body(&mut self, label: &str, expected: &Value, res: &Res) {
        if let Some(golden) = expected["golden"].as_str() {
            if let Err(why) = same_export(golden, &res.body) {
                self.failures.push(format!("{label}: 내보낸 파일 {why}"));
            }
            return;
        }
        let actual = self.mask(&decode_body(res));
        if numbers_as_f64(&actual) != numbers_as_f64(expected) {
            self.failures
                .push(format!("{label}: 본문\n  실제 {actual}\n  기대 {expected}"));
        }
    }
}

/// 생성 스크립트 `partBytes`: 저장소 경로(source)·골든 폴더 파일(golden)·16진(hex)·UTF-8(text) 중 하나
fn part_bytes(part: &Value) -> Vec<u8> {
    if let Some(source) = part["source"].as_str() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(source);
        return fs::read(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    }
    if let Some(golden) = part["golden"].as_str() {
        return fs::read(golden_path(golden)).unwrap();
    }
    if let Some(hex) = part["hex"].as_str() {
        return common::kat::unhex(hex);
    }
    part["text"]
        .as_str()
        .unwrap_or_default()
        .as_bytes()
        .to_vec()
}

/// 생성 스크립트 `decodeBody`: 빈 본문은 null, 내려받기가 아닌 JSON 은 값, 텍스트·charset 이 있는 타입·svg 는 문자열, 그 밖은 크기만
fn decode_body(res: &Res) -> Value {
    if res.body.is_empty() {
        return Value::Null;
    }
    let content_type = res.header("content-type").unwrap_or_default();
    if content_type.starts_with("application/json") && res.header("content-disposition").is_none() {
        return serde_json::from_slice(&res.body).unwrap_or(Value::Null);
    }
    if content_type.starts_with("text/")
        || content_type.contains("charset=")
        || content_type.starts_with("image/svg+xml")
    {
        return res.text().into();
    }
    json!({"bytes": res.body.len()})
}

/// 모든 수를 f64 로 바꾼 사본 (3 과 3.0 을 같게 본다)
fn numbers_as_f64(value: &Value) -> Value {
    match value {
        Value::Number(n) => n.as_f64().map_or(Value::Null, Value::from),
        Value::Array(items) => items.iter().map(numbers_as_f64).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| (k.clone(), numbers_as_f64(v)))
            .collect::<Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}

fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("문자열이 아닙니다: {value}"))
}

/// Rust 가 내보낸 `.tdm` 과 Node 의 골든 파일을 풀어 논리 내용을 비교한다. Rust 파일은 받는 쪽 검사(open_bundle)도 통과해야 한다
fn same_export(golden: &str, body: &[u8]) -> Result<(), String> {
    if !body.starts_with(b"TDME") {
        return Err(format!("TDME 로 시작하지 않습니다 ({} 바이트)", body.len()));
    }
    let dir = TempDir::with_prefix("tdm-golden-g4-").unwrap();
    let rust_enc = dir.path().join("rust.enc");
    fs::write(&rust_enc, body).unwrap();
    let (rust, node) = (dir.path().join("rust.tdm"), dir.path().join("node.tdm"));
    decrypt_bundle(&rust_enc, &rust, PASSPHRASE).map_err(|e| format!("Rust 파일 복호화 {e}"))?;
    decrypt_bundle(&golden_path(golden), &node, PASSPHRASE)
        .map_err(|e| format!("Node 파일 복호화 {e}"))?;
    open_bundle(&rust).map_err(|e| format!("open_bundle {}", e.message))?;
    // Node 파일은 v10 이다: 받는 쪽(open_bundle 의 verify)처럼 이 앱의 마이그레이션으로 최신까지 올려 비교한다
    // (011 이 databases.dialect 를 mysql 로 채우고 objects 를 같은 행으로 다시 만든다. 골든 파일 자체는 그대로 둔다)
    let upgraded = Connection::open(&node).map_err(|e| format!("Node 파일 열기 {e}"))?;
    migrate(&upgraded, None).map_err(|e| format!("Node 파일 마이그레이션 {e}"))?;
    drop(upgraded);
    let (rust, node) = (logical(&rust), logical(&node));
    if rust == node {
        Ok(())
    } else {
        Err(format!(
            "논리 내용이 다릅니다\n  Rust {rust}\n  Node {node}"
        ))
    }
}

/// application_id·user_version, 표 구조(sqlite_schema), 표마다 모든 행 (`transfer_meta.exportedAt` 은 내보낸 시각이라 뺀다)
fn logical(path: &Path) -> Value {
    let conn = Connection::open(path).unwrap();
    let tables = common::strings(
        &conn,
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        [],
    );
    let rows: Map<String, Value> = tables
        .into_iter()
        .map(|t| {
            let filter = if t == "transfer_meta" {
                "WHERE key <> 'exportedAt'"
            } else {
                ""
            };
            let rows = all(&conn, &format!("SELECT * FROM {t} {filter} ORDER BY rowid"));
            (t, rows)
        })
        .collect();
    json!({
        "applicationId": common::int(&conn, "PRAGMA application_id"),
        "userVersion": common::int(&conn, "PRAGMA user_version"),
        "schema": all(&conn, "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name"),
        "rows": rows,
    })
}

/// 생성 스크립트 `makeWebDist`: 정적 파일 여섯 개. mtime 을 고정해 ETag·Last-Modified 가 실행마다 같다
pub fn make_web_dist(root: &Path) {
    let index = "<!doctype html>\n<html lang=\"ko\"><head><meta charset=\"utf-8\"><title>tdm golden</title><link rel=\"stylesheet\" href=\"/assets/app.css\"><script type=\"module\" src=\"/assets/app.js\"></script></head><body><div id=\"app\"></div></body></html>\n";
    let files: [(&str, Vec<u8>); 6] = [
        ("index.html", index.into()),
        ("assets/app.js", "console.log('tdm golden');\n".into()),
        ("assets/app.css", "body { margin: 0; }\n".into()),
        (
            "assets/icon.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>\n".into(),
        ),
        (
            "assets/font.woff",
            common::kat::unhex("774f4646000100000000"),
        ),
        (
            "assets/font.woff2",
            common::kat::unhex("774f4632000100000000"),
        ),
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
