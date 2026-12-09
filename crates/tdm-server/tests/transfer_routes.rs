//! transfer-routes.test.ts: Database 내보내기·가져오기 API.
//!
//! 옮기지 않은 TS 경우와 그 자리:
//! - '한도를 넘은 파일은 413': TS 는 MAX_TRANSFER_BYTES 를 1024 로 낮춘다. Rust 상수는 바꿀 수 없어 routes/transfer.rs 의 단위 시험이 작은 한도로 받는다
//! - '내보낸 파일이 가져오기 한도보다 크면 413': 검사는 encrypt_bundle 안에 있다(carry §2). transfer_crypto.rs 가 빈(sparse) 파일로 본다
//! - '클라이언트 파일명은 경로에 쓰이지 않는다' 의 쓴 경로 기록(createWriteStream mock): 받은 파일·풀린 파일 경로는 routes/transfer.rs 의 단위 시험이 본다.
//!   여기서는 임시 폴더 밖에 아무것도 생기지 않고 요청 폴더가 지워지는지 본다
//! - 'diff 캐시를 비운다' 의 spy: 대상의 캐시에 넣어 둔 항목이 미리보기 뒤에는 남고 가져오기 뒤에는 사라지는지 본다
mod common;

use std::fs;

use common::{LoggedIn, denied_sessions, dms_fixture, logged_in_app, matches};
use rusqlite::Connection;
use serde_json::{Value, json};
use tdm_server::services::ingest::{IngestInput, ingest};
use tdm_server::services::migration_service::{
    MigrationUpload, parsed_migration, upload_migration,
};
use tdm_server::services::transfer::export::export_databases;
use tdm_server::time::now_ms;
use tokio::sync::{Mutex, MutexGuard};

const PASS: &str = "Passw0rd!x";
const BLOCKED: &str = "가져오지 못했습니다 — 미리보기에서 사유를 확인하세요";
const EXPORT: &str = "/api/databases/export";
const LINKS: &str = "/api/databases/links";
const PREVIEW: &str = "/api/databases/import/preview";
const IMPORT: &str = "/api/databases/import";

/// 시험을 하나씩 돌린다 (vitest 는 파일 안 시험을 차례로 돈다). 키 생성은 프로세스 전체에서 동시 2개까지라 병렬 시험끼리 503 을 받고,
/// 임시 폴더 수를 세는 시험이 다른 시험의 요청과 겹친다
static SERIAL: Mutex<()> = Mutex::const_new(());

async fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().await
}

fn as_is() -> String {
    dms_fixture("as-is.sql")
}

/// OS 임시 폴더의 `tdm-import-*` 수
fn import_tmp() -> usize {
    fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("tdm-import-"))
        .count()
}

fn put(conn: &Connection, db_name: &str, schema: &str, text: &str) {
    let filename = format!("{schema}.sql");
    let input = IngestInput {
        database_name: db_name,
        schema_name: schema,
        filename: &filename,
        text,
        user_id: 1,
        ..IngestInput::default()
    };
    ingest(conn, &input).unwrap();
}

fn id_of(s: &LoggedIn, name: &str) -> i64 {
    s.t.ctx
        .db
        .lock()
        .query_row("SELECT id FROM databases WHERE name = ?", [name], |r| {
            r.get(0)
        })
        .unwrap()
}

fn schema_id_of(conn: &Connection, db_name: &str) -> i64 {
    conn.query_row(
        "SELECT s.id FROM schemas s JOIN databases d ON d.id = s.database_id WHERE d.name = ?",
        [db_name],
        |r| r.get(0),
    )
    .unwrap()
}

fn upload_dms(conn: &Connection, from: &str, to: &str) -> i64 {
    let source = dms_fixture("mapping.json");
    let input = MigrationUpload {
        from_schema_id: schema_id_of(conn, from),
        to_schema_id: schema_id_of(conn, to),
        filename: "mapping.json",
        source: &source,
        user_id: 1,
        ..MigrationUpload::default()
    };
    upload_migration(conn, &input).unwrap()["migration"]["id"]
        .as_i64()
        .unwrap()
}

/// 원본 앱: '고객/A:1' 과 C 를 올리고 DMS 매핑으로 잇는다
async fn source() -> LoggedIn {
    let s = logged_in_app().await;
    {
        let conn = s.t.ctx.db.lock();
        put(&conn, "고객/A:1", "legacy", &as_is());
        put(&conn, "C", "newapp", &dms_fixture("to-be.sql"));
        upload_dms(&conn, "고객/A:1", "C");
    }
    s
}

/// admin 이 내보낸 응답
async fn export_bytes(s: &LoggedIn, ids: &[i64]) -> common::Res {
    s.t.inject("POST", EXPORT)
        .logged_in(&s.admin)
        .json(json!({"ids": ids, "passphrase": PASS}))
        .send()
        .await
}

/// 내보낸 C 파일 (`exportBytes(src, String(idOf(src.db, 'C')))`)
async fn exported_c() -> Vec<u8> {
    let src = source().await;
    let res = export_bytes(&src, &[id_of(&src, "C")]).await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.body
}

/// 필드를 먼저, 파일 `../evil.tdm` 을 나중에 쓴 multipart (helpers.ts multipart)
async fn upload_with(
    s: &LoggedIn,
    url: &str,
    cookie: &str,
    content: &[u8],
    fields: &[(&str, &str)],
) -> common::Res {
    s.t.inject("POST", url)
        .logged_in(cookie)
        .multipart(fields, &[("../evil.tdm", content)])
        .send()
        .await
}

async fn upload(s: &LoggedIn, url: &str, cookie: &str, content: &[u8]) -> common::Res {
    upload_with(s, url, cookie, content, &[("passphrase", PASS)]).await
}

/// 파일 part 를 먼저, 필드를 나중에 쓰는 multipart 본문 (헬퍼는 필드를 먼저 쓴다)
fn file_first(fields: &[(&str, &str)], content: &[u8], filenames: &[&str]) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "----tdmfilefirst";
    let mut body = Vec::new();
    for filename in filenames {
        let head = format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    for (name, value) in fields {
        let part = format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
        body.extend_from_slice(part.as_bytes());
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

async fn send_file_first(
    s: &LoggedIn,
    url: &str,
    (content_type, body): (String, Vec<u8>),
) -> common::Res {
    s.t.inject("POST", url)
        .logged_in(&s.admin)
        .header("content-type", content_type)
        .payload(body)
        .send()
        .await
}

async fn tree(s: &LoggedIn) -> Value {
    s.t.inject("GET", "/api/tree")
        .cookie(&s.viewer)
        .send()
        .await
        .json()
}

/// `/^attachment; filename="[^"]*"; filename\*=UTF-8''/`
fn is_rfc5987(disposition: &str) -> bool {
    disposition
        .strip_prefix("attachment; filename=\"")
        .and_then(|rest| rest.split_once('"'))
        .is_some_and(|(_, rest)| rest.starts_with("; filename*=UTF-8''"))
}

// describe('Database 내보내기·가져오기 API')

/// export → import 왕복 (HTTP), 한글·특수문자 이름은 RFC 5987 로 내려간다
#[tokio::test]
async fn export_import_round_trip_over_http_with_rfc5987_filename() {
    let _serial = serial().await;
    let src = source().await;
    let res = export_bytes(&src, &[id_of(&src, "고객/A:1"), id_of(&src, "C")]).await;
    assert_eq!(res.status, 200);
    assert_eq!(
        res.header("content-type").as_deref(),
        Some("application/octet-stream")
    );
    let disposition = res.header("content-disposition").unwrap();
    assert!(is_rfc5987(&disposition), "{disposition}");

    let tgt = logged_in_app().await;
    let preview = upload(&tgt, PREVIEW, &tgt.dba, &res.body).await;
    assert_eq!(preview.status, 200);
    assert_eq!(preview.json()["databases"][0]["mode"], "create");
    assert_eq!(preview.json()["applied"], false);
    assert_eq!(tree(&tgt).await, json!([]));

    let done = upload(&tgt, IMPORT, &tgt.admin, &res.body).await;
    assert_eq!(done.status, 200);
    assert_eq!(done.json()["applied"], true);
    let mut names: Vec<String> = tree(&tgt)
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["C", "고객/A:1"]);
}

/// ids 가 비었거나 숫자가 아니거나 100개를 넘으면 400
#[tokio::test]
async fn ids_empty_non_numeric_or_over_100_are_400() {
    let _serial = serial().await;
    let s = logged_in_app().await;
    let post = |payload: Value| {
        s.t.inject("POST", EXPORT)
            .logged_in(&s.admin)
            .json(payload)
            .send()
    };
    let too_many: Vec<i64> = (1..=101).collect();
    for ids in [
        json!([]),
        json!(["a"]),
        json!([0]),
        json!([-1]),
        json!([1.5]),
        json!(too_many),
        json!("1,2"),
    ] {
        let status = post(json!({"ids": ids, "passphrase": PASS})).await.status;
        assert_eq!(status, 400, "ids={ids}");
    }
    // ids: undefined 는 JSON 에서 빠진다
    assert_eq!(post(json!({"passphrase": PASS})).await.status, 400);
    assert_eq!(
        post(json!({"ids": [999], "passphrase": PASS})).await.status,
        404
    );
}

/// 익명은 401, viewer 는 403 (네 경로 모두), CSRF 헤더가 없으면 403, dba·admin 은 성공
#[tokio::test]
async fn anonymous_401_viewer_403_no_csrf_403_and_dba_admin_succeed() {
    let _serial = serial().await;
    let body = exported_c().await;
    let s = logged_in_app().await;
    for (method, url) in [
        ("POST", EXPORT),
        ("GET", LINKS),
        ("POST", PREVIEW),
        ("POST", IMPORT),
    ] {
        // (쿠키, CSRF 헤더) → 상태
        let send = |cookie: &str, csrf: bool| {
            let mut request = s.t.inject(method, url);
            if !cookie.is_empty() {
                request = request.cookie(cookie);
            }
            if csrf {
                request = request.csrf();
            }
            let request = match (method, url) {
                (_, EXPORT) => request.json(json!({"ids": [1], "passphrase": PASS})),
                ("POST", _) => request.multipart(&[("passphrase", PASS)], &[("a.tdm", &body)]),
                _ => request,
            };
            request.send()
        };
        assert_eq!(send("", true).await.status, 401, "anon {url}");
        assert_eq!(send(&s.viewer, true).await.status, 403, "viewer {url}");
        if method == "POST" {
            assert_eq!(send(&s.admin, false).await.status, 403, "no csrf {url}");
        }
    }
    let links = s.t.inject("GET", LINKS).cookie(&s.dba).send().await;
    assert_eq!(links.status, 200);
    assert_eq!(upload(&s, PREVIEW, &s.dba, &body).await.status, 200);
    assert_eq!(upload(&s, IMPORT, &s.admin, &body).await.status, 200);
}

/// 세션 없음·viewer·만료된 세션·비활성 사용자는 네 경로 모두 거부되고(가져온 것도 내려받은 파일도 없다), dba 는 모두 할 수 있다 (ARCC 음성 시험, 판정 S11, TS 대응 없음)
#[tokio::test]
async fn denied_sessions_cannot_export_read_links_or_import() {
    let _serial = serial().await;
    let body = exported_c().await;
    let s = logged_in_app().await;
    let send = |url: &'static str, cookie: String| {
        let request =
            s.t.inject(if url == LINKS { "GET" } else { "POST" }, url)
                .logged_in(&cookie);
        let request = match url {
            EXPORT => request.json(json!({"ids": [1], "passphrase": PASS})),
            LINKS => request,
            _ => request.multipart(&[("passphrase", PASS)], &[("a.tdm", &body)]),
        };
        request.send()
    };
    for (label, cookie, status) in denied_sessions(&s) {
        for url in [EXPORT, LINKS, PREVIEW, IMPORT] {
            let res = send(url, cookie.clone()).await;
            assert_eq!(res.status, status, "{label} {url}");
            assert_ne!(
                res.header("content-type").as_deref(),
                Some("application/octet-stream")
            );
        }
    }
    assert_eq!(tree(&s).await, json!([]));
    assert_eq!(send(LINKS, s.dba.clone()).await.status, 200);
    assert_eq!(send(PREVIEW, s.dba.clone()).await.status, 200);
    assert_eq!(tree(&s).await, json!([]));
    assert_eq!(send(IMPORT, s.dba.clone()).await.status, 200);
    assert_eq!(tree(&s).await.as_array().map(Vec::len), Some(1));
    let exported = send(EXPORT, s.dba.clone()).await;
    assert_eq!(exported.status, 200);
    assert!(exported.body.starts_with(b"TDME"));
}

/// choices 가 파일 앞·뒤 어느 쪽에 와도 동작하고, 파일이 없거나 choices 가 깨지면 400
#[tokio::test]
async fn choices_work_before_or_after_the_file_and_missing_file_or_broken_choices_are_400() {
    let _serial = serial().await;
    let src = source().await;
    let body = export_bytes(&src, &[id_of(&src, "C")]).await.body;
    let tgt = logged_in_app().await;
    let uid: String = src
        .t
        .ctx
        .db
        .lock()
        .query_row("SELECT uid FROM databases WHERE name = 'C'", [], |r| {
            r.get(0)
        })
        .unwrap();
    put(&tgt.t.ctx.db.lock(), "C", "other", &as_is()); // 이름이 겹쳐 새 이름이 필요하다
    let choices = json!({&uid: {"mode": "create", "name": "새이름"}}).to_string();
    let first = upload(&tgt, PREVIEW, &tgt.admin, &body).await;
    assert_eq!(first.json()["databases"][0]["status"], "needs-name");
    let fields = [("choices", choices.as_str()), ("passphrase", PASS)];
    let res = upload_with(&tgt, PREVIEW, &tgt.admin, &body, &fields).await;
    assert!(
        matches(&res.json()["databases"][0], &json!({"status": "ok"})),
        "{}",
        res.text()
    );

    // 파일 뒤에 온 choices 도 반영된다
    let after = send_file_first(&tgt, PREVIEW, file_first(&fields, &body, &["a.tdm"])).await;
    assert_eq!(after.json()["databases"][0]["status"], "ok");

    let no_file = tgt
        .t
        .inject("POST", IMPORT)
        .logged_in(&tgt.admin)
        .multipart(&[("choices", "{}"), ("passphrase", PASS)], &[])
        .send()
        .await;
    assert_eq!(no_file.status, 400);
    assert_eq!(no_file.json()["error"], "가져올 파일(.tdm)을 올리세요");

    let broken = [("choices", "{not json"), ("passphrase", PASS)];
    let bad = upload_with(&tgt, IMPORT, &tgt.admin, &body, &broken).await;
    assert_eq!(bad.status, 400);
    assert_eq!(bad.json()["error"], "선택 정보가 올바른 JSON 이 아닙니다");
}

/// 파일 part 가 둘이면 400
#[tokio::test]
async fn two_file_parts_are_400() {
    let _serial = serial().await;
    let body = exported_c().await;
    let tgt = logged_in_app().await;
    let two = file_first(&[("passphrase", PASS)], &body, &["a.tdm", "b.tdm"]);
    let res = send_file_first(&tgt, IMPORT, two).await;
    assert_eq!(res.status, 400);
    assert_eq!(res.json()["error"], "가져올 파일은 하나만 올릴 수 있습니다");
}

/// 클라이언트 파일명(../evil.tdm)은 경로에 쓰이지 않는다
#[tokio::test]
async fn client_filename_is_not_used_in_paths() {
    let _serial = serial().await;
    let body = exported_c().await;
    let tgt = logged_in_app().await;
    // upload() 는 파일명을 '../evil.tdm' 으로 보낸다 — 임시 디렉터리 밖에 아무것도 만들지 않는다
    let evil = std::env::temp_dir().join("evil.tdm");
    let before = import_tmp();
    assert_eq!(upload(&tgt, PREVIEW, &tgt.admin, &body).await.status, 200);
    assert!(!evil.exists());
    // 받은 파일과 풀린 파일이 든 요청 디렉터리를 지웠다
    assert_eq!(import_tmp(), before);
}

/// 거부(409)는 report 를 details 로 돌려주고, 실패해도 임시 디렉터리를 지운다
#[tokio::test]
async fn rejection_409_returns_the_report_as_details_and_removes_the_temp_dir() {
    let _serial = serial().await;
    let body = exported_c().await;
    let tgt = logged_in_app().await;
    // 가져올 Database 의 이름이 이미 다른 uid 로 있으면 create 가 거부된다
    put(&tgt.t.ctx.db.lock(), "C", "other", &as_is());
    let before = import_tmp();
    let res = upload(&tgt, IMPORT, &tgt.admin, &body).await;
    assert_eq!(res.status, 409);
    assert_eq!(res.json()["error"], BLOCKED);
    let expected = json!({"applied": false, "databases": [{"status": "needs-name"}]});
    assert!(matches(&res.json()["details"], &expected), "{}", res.text());
    let not_sqlite = upload(&tgt, IMPORT, &tgt.admin, b"not a sqlite file").await;
    assert_eq!(not_sqlite.status, 400);
    assert_eq!(import_tmp(), before);
}

/// 가져오면 diff 캐시를 비우고, 미리보기는 비우지 않는다
#[tokio::test]
async fn import_clears_the_diff_cache_and_preview_does_not() {
    let _serial = serial().await;
    let body = exported_c().await;
    let tgt = logged_in_app().await;
    // 대상의 캐시에 매핑 파싱 결과를 하나 넣어 둔다 (TS 는 AppCache.prototype.clear 를 엿본다)
    let key = {
        let conn = tgt.t.ctx.db.lock();
        put(&conn, "X", "legacy", &as_is());
        put(&conn, "Y", "newapp", &dms_fixture("to-be.sql"));
        let id = upload_dms(&conn, "X", "Y");
        parsed_migration(&conn, &tgt.t.ctx.cache, id).unwrap();
        id.to_string()
    };
    let cached = || tgt.t.ctx.cache.parsed.get(&key).is_some();
    assert!(cached());
    assert_eq!(upload(&tgt, PREVIEW, &tgt.admin, &body).await.status, 200);
    assert!(cached());
    assert_eq!(upload(&tgt, IMPORT, &tgt.admin, &body).await.status, 200);
    assert!(!cached());
}

/// GET 내보내기는 없다
#[tokio::test]
async fn get_export_does_not_exist() {
    let _serial = serial().await;
    let s = source().await; // 실제 id 로 불러도 경로 자체가 없어야 한다 (200 이면 암호 없는 내보내기가 남은 것)
    let url = format!("{EXPORT}?ids={}", id_of(&s, "C"));
    let res = s.t.inject("GET", &url).logged_in(&s.admin).send().await;
    assert_eq!(res.status, 404);
}

/// 내보내기는 암호가 없거나 8자 미만이면 400 이고, 결과는 TDME 로 시작한다
#[tokio::test]
async fn export_without_or_with_a_short_passphrase_is_400_and_the_result_starts_with_tdme() {
    let _serial = serial().await;
    let src = source().await;
    let id = id_of(&src, "C");
    let post = |passphrase: Option<&str>| {
        let payload = match passphrase {
            Some(p) => json!({"ids": [id], "passphrase": p}),
            None => json!({"ids": [id]}),
        };
        src.t
            .inject("POST", EXPORT)
            .logged_in(&src.admin)
            .json(payload)
            .send()
    };
    for p in [None, Some(""), Some("short7!"), Some("has space1")] {
        assert_eq!(post(p).await.status, 400, "pass={p:?}");
    }
    let ok = post(Some(PASS)).await;
    assert_eq!(ok.status, 200);
    assert_eq!(&ok.body[..4], b"TDME");
}

/// 미리보기에 틀린 암호를 주면 400 '암호가 틀렸거나 파일이 손상되었습니다' 이고 임시 디렉터리를 지운다
#[tokio::test]
async fn wrong_passphrase_in_preview_is_400_and_removes_the_temp_dir() {
    let _serial = serial().await;
    let body = exported_c().await;
    let tgt = logged_in_app().await;
    let before = import_tmp();
    let wrong = [("passphrase", "Wrong-pass1")];
    let res = upload_with(&tgt, PREVIEW, &tgt.admin, &body, &wrong).await;
    assert_eq!(res.status, 400);
    assert_eq!(res.json()["error"], "암호가 틀렸거나 파일이 손상되었습니다");
    assert!(!res.text().contains("Wrong-pass1"));
    assert_eq!(import_tmp(), before);
}

/// 암호 필드가 없으면 400 '파일 암호를 입력하세요'
#[tokio::test]
async fn missing_passphrase_field_is_400() {
    let _serial = serial().await;
    let body = exported_c().await;
    let tgt = logged_in_app().await;
    for fields in [&[][..], &[("passphrase", "")][..]] {
        let res = upload_with(&tgt, PREVIEW, &tgt.admin, &body, fields).await;
        assert_eq!(res.status, 400);
        assert_eq!(res.json()["error"], "파일 암호를 입력하세요");
    }
}

/// 미리보기도 암호 규칙을 복호화 전에 검사해 규칙 문구로 400 을 낸다
#[tokio::test]
async fn preview_checks_passphrase_rules_before_decrypting() {
    let _serial = serial().await;
    let body = exported_c().await;
    let tgt = logged_in_app().await;
    for (passphrase, error) in [
        (
            "with space1",
            "암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다",
        ),
        ("short1!", "암호는 8자 이상이어야 합니다"),
    ] {
        let fields = [("passphrase", passphrase)];
        let res = upload_with(&tgt, PREVIEW, &tgt.admin, &body, &fields).await;
        assert_eq!(res.status, 400, "{passphrase}");
        assert_eq!(res.json()["error"], error, "{passphrase}");
        assert!(!res.text().contains(passphrase));
    }
}

/// 평문 SQLite 파일을 올리면 400 '암호화된 내보내기 파일(.tdm)이 아닙니다'
#[tokio::test]
async fn plain_sqlite_file_is_400_not_an_encrypted_export() {
    let _serial = serial().await;
    let src = source().await;
    // id_of 도 DB 를 잡으므로 guard 를 잡기 전에 구한다
    let id = id_of(&src, "C");
    let plain = export_databases(&src.t.ctx.db.lock(), &[id], now_ms())
        .unwrap()
        .data;
    let tgt = logged_in_app().await;
    let res = upload(&tgt, PREVIEW, &tgt.admin, &plain).await;
    assert_eq!(res.status, 400);
    assert_eq!(
        res.json()["error"],
        "암호화된 내보내기 파일(.tdm)이 아닙니다"
    );
}

/// 암호 필드가 파일 뒤에 와도 동작한다
#[tokio::test]
async fn passphrase_field_after_the_file_works() {
    let _serial = serial().await;
    let body = exported_c().await;
    let tgt = logged_in_app().await;
    let after = file_first(&[("passphrase", PASS)], &body, &["a.tdm"]);
    assert_eq!(send_file_first(&tgt, PREVIEW, after).await.status, 200);
}

/// links 는 Database 를 넘는 매핑 쌍을 a < b 로 돌려준다
#[tokio::test]
async fn links_return_cross_database_mapping_pairs_as_a_lt_b() {
    let _serial = serial().await;
    let s = source().await;
    let res = s.t.inject("GET", LINKS).cookie(&s.admin).send().await;
    let mut pair = [id_of(&s, "고객/A:1"), id_of(&s, "C")];
    pair.sort_unstable();
    assert_eq!(res.json(), json!([pair]));
}
