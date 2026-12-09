//! Database 내보내기·가져오기 API (routes/transfer.ts, 정찰 §5)
//!
//! 키 생성·복호화·가져오기는 동기 작업이라 `spawn_blocking` 에서 돌린다. 가져오기는 DB guard 를 잡은 채 판정·쓰기·캐시 비우기를 한다 (판정 S9, 잠금 차례 DB → 캐시).
//! 암호·키·파일 평문은 로그에 남기지 않는다
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::app::{ApiError, AppContext, Req, Scope, json_reply};
use crate::auth::plugin::{Guard, require_login};
use crate::errors::AppError;
use crate::http::attachment;
use crate::json_body::{Json, Parsed, parse_json};
use crate::limits::{MAX_TRANSFER_BYTES, MultipartLimits};
use crate::multipart::{Multipart, MultipartError, Part};
use crate::repos::catalog::database_links;
use crate::routes::uploads::{MetaText, field_text};
use crate::server::Level;
use crate::services::transfer::crypto::{
    CryptoError, decrypt_bundle, encrypt_bundle, passphrase_issues,
};
use crate::services::transfer::export::export_file;
use crate::services::transfer::import::{
    ImportChoice, ImportOptions, choices_from_json, import_bundle, import_choices_schema,
};
use crate::time::now_ms;
use crate::validate::{
    INVALID_INPUT_MESSAGE, Schema, array, number, object, parse, safe_parse, string,
};
use crate::well_formed::assert_well_formed;

const MAX_EXPORT_IDS: usize = 100;
const TOO_LARGE: &str = "파일이 너무 큽니다";
/// 요청마다 만드는 임시 폴더의 접두어 (Node mkdtempSync 와 같다)
const IMPORT_DIR_PREFIX: &str = "tdm-import-";
/// 받은 암호문과 풀린 평문 (클라이언트 파일명은 경로에 쓰지 않는다)
const UPLOAD_FILE: &str = "upload.enc";
const PLAIN_FILE: &str = "upload.tdm";
const EXPORT_ENCRYPTED: &str = "export.enc";
/// `req.parts({limits: {fileSize: MAX_TRANSFER_BYTES, files: 1, fields: 2}})`
const TRANSFER_LIMITS: MultipartLimits = MultipartLimits {
    file_size: MAX_TRANSFER_BYTES,
    files: 1,
    fields: 2,
    ..MultipartLimits::DEFAULT
};

/// routes/transfer.ts `transferRoutes` (`/api`)
pub fn routes(scope: &mut Scope<'_>) {
    // 권한은 본문을 읽기 전(onRequest)에 확인한다. 암호는 본문으로만 받는다 (URL·로그에 남지 않게 GET 은 두지 않는다)
    scope.post("/databases/export", export).guard(Guard::Editor);
    scope.get("/databases/links", links).guard(Guard::Editor);
    scope
        .post("/databases/import/preview", |ctx, req| {
            import(ctx, req, true)
        })
        .guard(Guard::Editor);
    scope
        .post("/databases/import", |ctx, req| import(ctx, req, false))
        .guard(Guard::Editor);
}

fn bad_request(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, message)
}

fn unhandled(err: impl std::error::Error + Send + Sync + 'static) -> ApiError {
    ApiError::Unhandled(Box::new(err))
}

/// 파일·암호 오류(400·413·503)는 그대로, 디스크 오류는 500 이다 (carry §2)
fn crypto_error(err: CryptoError) -> ApiError {
    match err {
        CryptoError::App(err) => err.into(),
        CryptoError::Io(err) => unhandled(err),
    }
}

/// 동기 작업을 blocking 스레드에서 돌린다. 작업이 panic 하면 500 이다
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work).await.map_err(unhandled)?
}

/// `ExportBody`: ids 는 1–100 개의 양의 정수. passphrase 는 문자열이면 암호 규칙 이슈를 ids 이슈 뒤에 잇는다 (zod 키 순서 H2, Task 5 보고 §6-3)
fn export_schema() -> Schema {
    object([
        (
            "ids",
            array(number().int().positive()).min(1).max(MAX_EXPORT_IDS),
        ),
        ("passphrase", string()),
    ])
}

fn export_body(body: Option<&Json>) -> Result<(Vec<i64>, String), AppError> {
    let parsed = safe_parse(&export_schema(), body);
    let engine_issues = parsed
        .as_ref()
        .err()
        .into_iter()
        .flatten()
        .map(|issue| json!({"path": issue.path.join("."), "message": issue.message}));
    let rule_issues = match body.and_then(|b| b.get("passphrase")) {
        Some(Json::String(passphrase)) => passphrase_issues(passphrase),
        _ => Vec::new(),
    };
    let rule_issues = rule_issues
        .into_iter()
        .map(|message| json!({"path": "passphrase", "message": message}));
    let details: Vec<Value> = engine_issues.chain(rule_issues).collect();
    let value = match parsed {
        Ok(value) if details.is_empty() => value,
        _ => {
            let err = AppError::new(StatusCode::BAD_REQUEST, INVALID_INPUT_MESSAGE);
            return Err(err.with_details(Value::Array(details)));
        }
    };
    let ids = value["ids"].as_array().into_iter().flatten();
    let ids = ids.filter_map(Value::as_i64).collect();
    let passphrase = value["passphrase"].as_str().unwrap_or_default().to_owned();
    Ok((ids, passphrase))
}

async fn export(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let (ids, passphrase) = export_body(req.body.as_ref())?;
    let (filename, data) = blocking(move || {
        // 사본을 만드는 동안만 DB 를 잡는다. 413(가져오기 한도)은 키 생성 전에 encrypt_bundle 이 낸다
        let file = export_file(&ctx.db.lock(), &ids, now_ms())?;
        let encrypted = file.dir().join(EXPORT_ENCRYPTED);
        encrypt_bundle(&file.path(), &encrypted, &passphrase).map_err(crypto_error)?;
        let data = std::fs::read(&encrypted).map_err(unhandled)?;
        Ok((file.filename.clone(), data))
    })
    .await?;
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
        (header::CONTENT_DISPOSITION, attachment(&filename)),
    ];
    Ok((headers, data).into_response())
}

async fn links(ctx: Arc<AppContext>, _req: Req) -> Result<Response, ApiError> {
    Ok(json_reply(database_links(&ctx.db.lock())?))
}

/// multipart 로 받은 것. 암호가 들어 있어 Debug 는 암호를 가려 찍는다(로그·panic 메시지로 새지 않게)
#[derive(Default)]
struct Received {
    path: Option<PathBuf>,
    choices: Option<MetaText>,
    passphrase: Option<String>,
}

impl std::fmt::Debug for Received {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Received")
            .field("path", &self.path)
            .field("choices", &self.choices)
            .field(
                "passphrase",
                &self.passphrase.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// 업로드 본문을 dir 의 upload.enc 로 흘려 받는다. 한도를 넘은 파일은 413, 파일이 둘이면 400 이다
async fn receive(parts: &mut Multipart, dir: &Path) -> Result<Received, ApiError> {
    let mut received = Received::default();
    while let Some(part) = parts.next_part().await.map_err(receive_error)? {
        match part {
            Part::File(_) => {
                let target = dir.join(UPLOAD_FILE);
                let mut file = File::create(&target).map_err(unhandled)?;
                // shortcut: 조각마다 동기 쓰기(페이지 캐시)다. tokio io-util 없이 받는다 — 느린 디스크에서 문제가 되면 spawn_blocking 으로 옮긴다
                while let Some(chunk) = parts.file_chunk().await.map_err(receive_error)? {
                    file.write_all(&chunk).map_err(unhandled)?;
                }
                if parts.file_truncated() {
                    return Err(AppError::new(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE).into());
                }
                received.path = Some(target);
            }
            Part::Field(field) => match field.name.as_deref() {
                Some("choices") => received.choices = Some(field_text(field.value)?),
                Some("passphrase") => received.passphrase = Some(field_text(field.value)?.0),
                _ => {}
            },
        }
    }
    Ok(received)
}

fn receive_error(err: MultipartError) -> ApiError {
    match err {
        MultipartError::FileTooLarge => {
            AppError::new(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE).into()
        }
        MultipartError::FilesLimit => bad_request("가져올 파일은 하나만 올릴 수 있습니다").into(),
        other => other.into(),
    }
}

/// `parseChoices`: 없거나 빈 값은 `{}`. JSON 필드의 짝 없는 서로게이트는 U+FFFD 로 바뀌어 문자열로 넘어왔다 (uploads 의 meta 와 같다)
fn parse_choices(raw: Option<MetaText>) -> Result<HashMap<String, ImportChoice>, ApiError> {
    let Some((text, had_lone_surrogate)) = raw.filter(|(text, _)| !text.is_empty()) else {
        return Ok(HashMap::new());
    };
    let parsed =
        parse_json(&text).map_err(|_| bad_request("선택 정보가 올바른 JSON 이 아닙니다"))?;
    let parsed = Parsed {
        has_lone_surrogate: parsed.has_lone_surrogate || had_lone_surrogate,
        ..parsed
    };
    let value = assert_well_formed(parsed)?;
    Ok(choices_from_json(&parse(
        &import_choices_schema(),
        Some(&value),
    )?))
}

/// 임시 폴더를 명시적으로 지운다. 지우지 못하면 그 경로를 돌려준다(drop 은 오류를 삼켜 복호된 평문이 소리 없이 남는다)
fn close_import_dir(dir: TempDir) -> Option<PathBuf> {
    let path = dir.path().to_path_buf();
    dir.close().err().map(|_| path)
}

/// 미리보기(dry_run)와 가져오기
async fn import(ctx: Arc<AppContext>, mut req: Req, dry_run: bool) -> Result<Response, ApiError> {
    if !req.is_multipart() {
        return Err(bad_request("multipart/form-data 요청이어야 합니다").into());
    }
    // 받은 파일과 풀린 파일이 든 폴더는 TempDir 이 drop 될 때(실패해도) 지운다
    let dir = TempDir::with_prefix(IMPORT_DIR_PREFIX).map_err(unhandled)?;
    let mut parts = req.multipart(TRANSFER_LIMITS)?;
    let received = receive(&mut parts, dir.path()).await?;
    let upload = received
        .path
        .ok_or_else(|| bad_request("가져올 파일(.tdm)을 올리세요"))?;
    let passphrase = received
        .passphrase
        .filter(|p| !p.is_empty())
        .ok_or_else(|| bad_request("파일 암호를 입력하세요"))?;
    // 화면과 같은 규칙. 어긴 암호로는 키 생성 없이 바로 규칙 문구를 돌려준다
    if let Some(issue) = passphrase_issues(&passphrase).first() {
        return Err(bad_request(*issue).into());
    }
    let choices = parse_choices(received.choices)?;
    let importer_id = require_login(req.user.as_ref())?.id;
    let report = blocking(move || {
        // 비싼 키 생성은 값싼 검사 뒤에 한다. 풀린 파일은 같은 임시 폴더에 둔다
        let plain = dir.path().join(PLAIN_FILE);
        decrypt_bundle(&upload, &plain, &passphrase).map_err(crypto_error)?;
        let opts = ImportOptions {
            choices,
            importer_id,
            dry_run,
        };
        let conn = ctx.db.lock();
        // 완전성 증거 재판정 실패 경고는 Node 의 console.warn 처럼 stderr 로
        let report = import_bundle(&conn, &plain, &opts, &mut |line| {
            let _ = writeln!(std::io::stderr(), "{line}");
        })?;
        if report.applied {
            ctx.cache.clear();
        }
        drop(conn);
        if let Some(path) = close_import_dir(dir) {
            // 경로만 남긴다. 복호된 평문이 남았을 수 있으니 운영자가 지울 수 있게 한다
            let fields = json!({"path": path.to_string_lossy()});
            ctx.logger.log(
                Level::Warn,
                "가져오기 임시 폴더를 지우지 못했습니다",
                fields,
            );
        }
        Ok(report)
    })
    .await?;
    Ok(json_reply(report.to_json()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::HeaderMap;

    const BOUNDARY: &str = "----tdmunit";

    /// 필드 다음에 파일들을 담은 multipart 본문으로 만든 Multipart
    fn multipart(
        fields: &[(&str, &str)],
        files: &[(&str, &[u8])],
        limits: MultipartLimits,
    ) -> Multipart {
        let mut body = Vec::new();
        for (name, value) in fields {
            body.extend_from_slice(
                format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes(),
            );
        }
        for (filename, content) in files {
            body.extend_from_slice(
                format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
            );
            body.extend_from_slice(content);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
        let mut headers = HeaderMap::new();
        let content_type = format!("multipart/form-data; boundary={BOUNDARY}");
        headers.insert(header::CONTENT_TYPE, content_type.parse().unwrap());
        Multipart::new(&headers, Body::from(body), limits).unwrap()
    }

    fn app_error(err: ApiError) -> (StatusCode, String) {
        match err {
            ApiError::App(e) => (e.status, e.message),
            other => panic!("AppError 가 아닙니다: {other}"),
        }
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// 'TS: 한도를 넘은 파일은 413': 상수 한도를 바꿀 수 없어 같은 받기 함수에 작은 한도를 준다
    #[tokio::test]
    async fn file_over_the_limit_is_413() {
        let dir = TempDir::with_prefix(IMPORT_DIR_PREFIX).unwrap();
        let limits = MultipartLimits {
            file_size: 1024,
            ..TRANSFER_LIMITS
        };
        let mut parts = multipart(
            &[("passphrase", "Passw0rd!x")],
            &[("a.tdm", &[7; 1025])],
            limits,
        );
        let err = receive(&mut parts, dir.path()).await.unwrap_err();
        assert_eq!(
            app_error(err),
            (StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE.to_owned())
        );
        let mut parts = multipart(&[], &[("a.tdm", &[7; 1024])], limits);
        assert!(
            receive(&mut parts, dir.path())
                .await
                .unwrap()
                .path
                .is_some()
        );
    }

    /// 파일 part 가 둘이면 400 (files 한도 1)
    #[tokio::test]
    async fn two_files_are_400() {
        let dir = TempDir::with_prefix(IMPORT_DIR_PREFIX).unwrap();
        let mut parts = multipart(&[], &[("a.tdm", b"a"), ("b.tdm", b"b")], TRANSFER_LIMITS);
        let err = receive(&mut parts, dir.path()).await.unwrap_err();
        let expected = (
            StatusCode::BAD_REQUEST,
            "가져올 파일은 하나만 올릴 수 있습니다".to_owned(),
        );
        assert_eq!(app_error(err), expected);
    }

    /// 'TS: 클라이언트 파일명은 경로에 쓰이지 않는다' 의 쓴 경로: 받은 파일은 요청 폴더의 upload.enc 하나뿐이다
    #[tokio::test]
    async fn received_file_is_upload_enc_in_the_request_dir() {
        let dir = TempDir::with_prefix(IMPORT_DIR_PREFIX).unwrap();
        let fields = [("passphrase", "Passw0rd!x"), ("choices", "{}")];
        let mut parts = multipart(&fields, &[("../evil.tdm", b"TDME...")], TRANSFER_LIMITS);
        let received = receive(&mut parts, dir.path()).await.unwrap();
        assert_eq!(received.path, Some(dir.path().join(UPLOAD_FILE)));
        assert_eq!(received.passphrase.as_deref(), Some("Passw0rd!x"));
        assert_eq!(received.choices, Some(("{}".to_owned(), false)));
        assert_eq!(entries(dir.path()), [UPLOAD_FILE]);
        assert_eq!(
            std::fs::read(dir.path().join(UPLOAD_FILE)).unwrap(),
            b"TDME..."
        );
        // 요청 폴더는 OS 임시 폴더 바로 아래의 tdm-import-* 다
        assert_eq!(dir.path().parent(), Some(std::env::temp_dir().as_path()));
        let name = dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with(IMPORT_DIR_PREFIX), "{name}");
    }

    #[test]
    fn received_debug_redacts_the_passphrase() {
        let received = Received {
            passphrase: Some("s3cret-phrase".to_owned()),
            ..Received::default()
        };
        let shown = format!("{received:?}");
        assert!(!shown.contains("s3cret"));
        assert!(shown.contains("<redacted>"));
    }

    /// 폴더가 이미 없어 지우기가 실패하면 경로를 돌려주고, 지워지면 None 이다
    #[test]
    fn close_import_dir_reports_only_the_path_on_failure() {
        let dir = TempDir::with_prefix(IMPORT_DIR_PREFIX).unwrap();
        let path = dir.path().to_path_buf();
        assert_eq!(close_import_dir(dir), None);
        assert!(!path.exists());

        let dir = TempDir::with_prefix(IMPORT_DIR_PREFIX).unwrap();
        let path = dir.path().to_path_buf();
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(close_import_dir(dir), Some(path));
    }

    /// ExportBody: 이슈는 ids 뒤에 passphrase 규칙 이슈 (암호 값은 싣지 않는다)
    #[test]
    fn export_body_lists_ids_issues_before_passphrase_rule_issues() {
        let body = parse_json(r#"{"ids": [], "passphrase": "a b"}"#)
            .unwrap()
            .value;
        let err = export_body(Some(&body)).unwrap_err();
        let details = &err.extra["details"];
        let paths: Vec<&str> = details
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, ["ids", "passphrase", "passphrase"]);
        assert!(!details.to_string().contains("a b"));
        let ok = parse_json(r#"{"ids": [2, 1], "passphrase": "Passw0rd!x"}"#)
            .unwrap()
            .value;
        assert_eq!(
            export_body(Some(&ok)).unwrap(),
            (vec![2, 1], "Passw0rd!x".to_owned())
        );
    }
}
