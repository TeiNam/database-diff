//! 골든 G4(`testdata/golden/g4-transfer.json`·`g4-single.tdm`·`g4-multi.tdm`)를 Rust 앱에 다시 보낸다 (Node 가 만든 `.tdm` 을 Rust 가 읽는다).
//!
//! - `exports`: G1 사본에서 내보낸다. 200 이면 받은 파일을 풀어 Node 파일을 푼 것과 논리 내용(표 구조와 모든 행, `transfer_meta.exportedAt` 만 뺀다)이
//!   같은지 본다. 파일 바이트는 salt·IV·페이지 배치가 달라 비교하지 않는다(README: `bytes` 는 Node 파일의 크기)
//! - `importOnG1`: G1 사본에 Node 파일을 넣는다. 적용되는 요청이 없으므로 끝난 뒤 G1 의 행이 그대로인지도 본다(로그인이 더한 세션 빼고)
//! - `importOnEmpty`: 빈 DB + admin 에 가져오고, 가져온 내용을 읽기 API 로 본다
//!
//! 헤더는 생성 스크립트의 관련 헤더(RELEVANT_HEADERS)를 이름마다 비교한다. connection 은 oneshot 응답에 없어 뺀다.
//! 가린 값(`<UID:이름>`·`<ISO>`·`-<YYYYMMDD-HHmm>.tdm`·`tdm_session=<TOKEN>`·`<RESET>`)은 실제 값을 같은 규칙으로 가려 비교한다
//! 수는 값으로 비교한다: core 의 f64 필드(전환 표 totals 등)는 `3.0` 으로 나간다 (Task 10/11 보고서 §6-1 의 의도한 차이)
mod common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{Res, TestApp, all, insert_user, test_app, test_config};
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use tdm_server::app::{AppContext, build_app_with};
use tdm_server::auth::password::hash_password;
use tdm_server::db::connection::open_db;
use tdm_server::server::Logger;
use tdm_server::services::transfer::bundle::open_bundle;
use tdm_server::services::transfer::crypto::decrypt_bundle;
use tempfile::TempDir;
use tokio::sync::{Mutex, MutexGuard};

const PASSPHRASE: &str = "Golden-Pass#2026";
const BOUNDARY: &str = "----tdmgolden";
const RELEVANT_HEADERS: [&str; 7] = [
    "content-type",
    "content-disposition",
    "set-cookie",
    "x-ratelimit-limit",
    "x-ratelimit-remaining",
    "x-ratelimit-reset",
    "retry-after",
];
/// 레코드에 없는 로그인 (README: `exports`·`importOnG1` 은 서버 A 의 세션을 썼다)
const G1_ACCOUNTS: [(&str, &str); 2] = [("dba", "golden-dba-1"), ("viewer", "golden-viewer-1")];

/// 시험을 하나씩 돌린다: 키 생성은 프로세스 전체에서 동시 2개까지다(넘으면 503)
static SERIAL: Mutex<()> = Mutex::const_new(());

async fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().await
}

fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/golden")
        .join(name)
}

fn golden_records(key: &str) -> Vec<Value> {
    let path = golden_path("g4-transfer.json");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let golden: Value = serde_json::from_str(&text).expect("g4-transfer.json");
    golden[key].as_array().expect("레코드 배열").clone()
}

/// G1 사본으로 띄운 앱 (원본은 열지 않는다)
struct G1App {
    t: TestApp,
    _dir: TempDir,
}

fn g1_app() -> G1App {
    let dir = TempDir::with_prefix("tdm-golden-g4-").unwrap();
    let path = dir.path().join("tdm.db");
    fs::copy(golden_path("g1-tdm.sqlite"), &path).unwrap();
    let db = open_db(&path).unwrap();
    let ctx = Arc::new(AppContext::new(
        db,
        test_config(),
        Logger::new(std::io::sink()),
    ));
    let app = build_app_with(Arc::clone(&ctx), &[]).unwrap();
    G1App {
        t: TestApp { app, ctx },
        _dir: dir,
    }
}

/// G1 의 databases.uid → 이름 (가져오기 보고서와 choices 키에 나온다)
fn g1_uids() -> Vec<(String, String)> {
    let conn = Connection::open_with_flags(
        golden_path("g1-tdm.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut stmt = conn.prepare("SELECT uid, name FROM databases").unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// 세션 표를 뺀 모든 행
fn dump_without_sessions(conn: &Connection) -> Value {
    let tables = common::strings(
        conn,
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> 'sessions' ORDER BY name",
        [],
    );
    tables
        .into_iter()
        .map(|t| {
            let rows = all(conn, &format!("SELECT * FROM {t} ORDER BY rowid"));
            (t, rows)
        })
        .collect::<Map<_, _>>()
        .into()
}

/// `template` 의 `0` 자리는 ASCII 숫자, 나머지는 같은 바이트인 구간을 `mask` 로 바꾼다
fn mask_pattern(s: &str, template: &str, mask: &str) -> String {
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

struct Replay<'a> {
    t: &'a TestApp,
    uids: Vec<(String, String)>,
    cookies: HashMap<String, String>,
    failures: Vec<String>,
}

impl Replay<'_> {
    fn new(t: &TestApp) -> Replay<'_> {
        Replay {
            t,
            uids: g1_uids(),
            cookies: HashMap::new(),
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
        mask_pattern(&out, "-00000000-0000.tdm", "-<YYYYMMDD-HHmm>.tdm")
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

    async fn login(&mut self, role: &str, password: &str) {
        let cookie = self.t.login_with(role, password).await;
        self.cookies.insert(role.to_owned(), cookie);
    }

    async fn run(&mut self, records: &[Value]) {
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
            Value::Object(body) if body.contains_key("multipart") => {
                inject.payload(self.multipart_body(&body["multipart"]))
            }
            body => inject.payload(self.unmask(&body.to_string())),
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
    }

    /// 생성 스크립트 `multipartBody`: 필드는 {name, value}, 파일은 {name, filename, golden|text}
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
                    match part["golden"].as_str() {
                        Some(golden) => body.extend(fs::read(golden_path(golden)).unwrap()),
                        None => body.extend_from_slice(text(&part["text"]).as_bytes()),
                    }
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
        let actual = serde_json::from_slice::<Value>(&res.body)
            .map(|v| self.mask(&v))
            .unwrap_or(Value::Null);
        if numbers_as_f64(&actual) != numbers_as_f64(expected) {
            self.failures
                .push(format!("{label}: 본문\n  실제 {actual}\n  기대 {expected}"));
        }
    }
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

/// G1 사본에서 내보낸다 (dba·viewer 로 먼저 로그인한다)
#[tokio::test]
async fn exports_match_golden_g4() {
    let _serial = serial().await;
    let g1 = g1_app();
    let mut replay = Replay::new(&g1.t);
    for (role, password) in G1_ACCOUNTS {
        replay.login(role, password).await;
    }
    let records = golden_records("exports");
    assert_eq!(records.len(), 5);
    replay.run(&records).await;
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
}

/// G1 사본에 Node 가 만든 `.tdm` 을 넣는다 (미리보기·거부만, 적용되는 요청은 없다)
#[tokio::test]
async fn import_on_g1_matches_golden_g4_and_changes_nothing() {
    let _serial = serial().await;
    let g1 = g1_app();
    let mut replay = Replay::new(&g1.t);
    for (role, password) in G1_ACCOUNTS {
        replay.login(role, password).await;
    }
    let before = dump_without_sessions(&g1.t.ctx.db.lock());
    let records = golden_records("importOnG1");
    assert_eq!(records.len(), 16);
    replay.run(&records).await;
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
    assert_eq!(dump_without_sessions(&g1.t.ctx.db.lock()), before);
}

/// 빈 DB + admin(`golden-admin-1`)에 가져오고 가져온 내용을 읽는다
#[tokio::test]
async fn import_on_empty_matches_golden_g4() {
    let _serial = serial().await;
    let t = test_app();
    insert_user(
        &t.ctx.db.lock(),
        "admin",
        &hash_password("golden-admin-1"),
        "admin",
    );
    let mut replay = Replay::new(&t);
    let records = golden_records("importOnEmpty");
    assert_eq!(records.len(), 16);
    replay.run(&records).await;
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
}
