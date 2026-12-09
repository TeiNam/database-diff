//! 덤프 업로드 (routes/uploads.ts, 정찰 §1.1 #13). 파일마다 따로 처리해 파일별 결과를 돌려준다
use std::collections::HashSet;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::Response;
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::app::{ApiError, AppContext, Req, Scope, err_json, json_reply};
use crate::auth::plugin::{Guard, require_login};
use crate::errors::AppError;
use crate::json_body::{Parsed, parse_json};
use crate::limits::{MAX_UPLOAD_FILES, MultipartLimits, UPLOAD_BODY_LIMIT};
use crate::multipart::{FieldValue, Part};
use crate::schemas::{name_schema, note_schema, safe_filename};
use crate::server::Level;
use crate::services::ingest::{IngestInput, IngestStatus, ingest};
use crate::validate::{Schema, array, js_string, object, parse};
use crate::well_formed::assert_well_formed;

/// 받은 파일: (파일명, 내용). 파일명이 없는 파트는 None 이다 (Node Map 의 undefined 키)
type Files = Vec<(Option<String>, Vec<u8>)>;

/// meta 필드: (`String(part.value)`, JSON 필드 값에 짝 없는 서로게이트가 있었나)
pub(crate) type MetaText = (String, bool);

/// routes/uploads.ts `uploadRoutes` (`/api/uploads`)
pub fn routes(scope: &mut Scope<'_>) {
    // 파일 크기는 multipart 한도(파일당 20MB)로 막는다. JSON 기본 bodyLimit(1MB)이 업로드에 걸리지 않도록 라우트 한도를 넓힌다.
    // 권한은 본문을 읽기 전(onRequest)에 확인한다. 익명 요청이 큰 본문을 보내 파싱까지 가지 않도록
    scope
        .post("/", upload)
        .guard(Guard::Editor)
        .body_limit(UPLOAD_BODY_LIMIT);
}

fn bad_request(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, message)
}

/// `MetaSchema`: `FileMetaSchema` 배열
fn meta_schema() -> Schema {
    let file_meta = object([
        ("filename", safe_filename()),
        ("databaseName", name_schema()),
        ("schemaName", name_schema()),
        ("note", note_schema().optional()),
    ]);
    array(file_meta).min(1).max(MAX_UPLOAD_FILES)
}

async fn upload(ctx: Arc<AppContext>, mut req: Req) -> Result<Response, ApiError> {
    if !req.is_multipart() {
        return Err(bad_request("multipart/form-data 요청이어야 합니다").into());
    }
    let (files, meta_text) = read_parts(&mut req).await?;
    let meta = parse_meta(meta_text)?;
    let user_id = require_login(req.user.as_ref())?.id;
    let mut results: Vec<Value> = {
        // 파일을 차례로 처리하는 동안 연결을 놓지 않는다 (Node 처럼 같은 요청의 파일 사이에 다른 요청이 끼지 않는다)
        let conn = ctx.db.lock();
        meta.iter()
            .map(|m| upload_one(&conn, &ctx, &req.request_id, user_id, m, &files))
            .collect()
    };
    let described: HashSet<&str> = meta.iter().filter_map(|m| m["filename"].as_str()).collect();
    for (filename, _) in &files {
        if !filename.as_deref().is_some_and(|f| described.contains(f)) {
            results.push(failed(filename.as_deref(), "메타 정보가 없는 파일입니다"));
        }
    }
    Ok(json_reply(json!({"results": results})))
}

/// `for await (const part of req.parts())`: 파일은 이름별로 모으고(같은 이름이 두 번이면 400), meta 필드는 마지막 것을 쓴다
async fn read_parts(req: &mut Req) -> Result<(Files, Option<MetaText>), ApiError> {
    let mut parts = req.multipart(MultipartLimits::DEFAULT)?;
    let mut files: Files = Vec::new();
    let mut meta = None;
    while let Some(part) = parts.next_part().await? {
        match part {
            Part::File(file) => {
                if files.iter().any(|(name, _)| *name == file.filename) {
                    let shown = file.filename.as_deref().unwrap_or("undefined");
                    let message = format!("같은 파일명이 두 번 포함되었습니다: {shown}");
                    return Err(bad_request(message).into());
                }
                let data = parts.file_to_vec().await?;
                files.push((file.filename, data));
            }
            Part::Field(field) if field.name.as_deref() == Some("meta") => {
                meta = Some(field_text(field.value)?);
            }
            Part::Field(_) => {}
        }
    }
    Ok((files, meta))
}

/// `String(part.value)`: JSON 필드(Content-Type application/json)는 읽은 값을 JS 처럼 문자열로 바꾼다. 바꿀 수 없는 값은 Node 처럼 TypeError(500)다
pub(crate) fn field_text(value: FieldValue) -> Result<MetaText, ApiError> {
    match value {
        FieldValue::Text(text) => Ok((text, false)),
        FieldValue::Json(parsed) => js_string(&parsed.value)
            .map(|text| (text, parsed.has_lone_surrogate))
            .ok_or_else(|| ApiError::Unhandled("Cannot convert object to primitive value".into())),
    }
}

/// `parseMeta`: meta 가 없으면 null 로 읽어 zod 가 거부한다
fn parse_meta(text: Option<MetaText>) -> Result<Vec<Value>, ApiError> {
    let (text, had_lone_surrogate) = text.unwrap_or_else(|| ("null".to_owned(), false));
    let parsed =
        parse_json(&text).map_err(|_| bad_request("meta 필드가 올바른 JSON이 아닙니다"))?;
    // JSON 필드의 짝 없는 서로게이트는 U+FFFD 로 바뀌어 문자열로 넘어왔다. 다시 읽기가 성공했다면 Node 에서는 그 글자가 meta 안 문자열에 남아 거부된다
    let parsed = Parsed {
        has_lone_surrogate: parsed.has_lone_surrogate || had_lone_surrogate,
        ..parsed
    };
    let value = assert_well_formed(parsed)?;
    let meta = match parse(&meta_schema(), Some(&value))? {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    let filenames: HashSet<&str> = meta.iter().filter_map(|m| m["filename"].as_str()).collect();
    if filenames.len() != meta.len() {
        return Err(bad_request("같은 파일명이 meta에 두 번 들어 있습니다").into());
    }
    Ok(meta)
}

/// 실패한 파일의 결과. 파일명이 없으면 키를 넣지 않는다 (JSON 직렬화가 undefined 를 뺀다)
fn failed(filename: Option<&str>, message: &str) -> Value {
    match filename {
        Some(filename) => {
            json!({"filename": filename, "status": "error", "warnings": [], "message": message})
        }
        None => json!({"status": "error", "warnings": [], "message": message}),
    }
}

/// `uploadOne`: AppError 는 그 파일의 결과로, 예기치 않은 오류는 로그를 남기고 격리한다 (다른 파일 처리를 막지 않는다)
fn upload_one(
    conn: &Connection,
    ctx: &AppContext,
    request_id: &str,
    user_id: i64,
    meta: &Value,
    files: &Files,
) -> Value {
    let field = |key: &str| meta.get(key).and_then(Value::as_str);
    let filename = field("filename").unwrap_or_default();
    let Some((_, buffer)) = files
        .iter()
        .find(|(name, _)| name.as_deref() == Some(filename))
    else {
        return failed(Some(filename), "파일이 첨부되지 않았습니다");
    };
    let input = IngestInput {
        database_name: field("databaseName").unwrap_or_default(),
        schema_name: field("schemaName").unwrap_or_default(),
        filename,
        note: field("note"),
        user_id,
        ..IngestInput::default()
    };
    match ingest_file(conn, input, buffer) {
        Ok(result) => result,
        Err(ApiError::App(e)) => failed(Some(filename), &e.message),
        Err(e) => {
            let fields =
                json!({"reqId": request_id, "err": err_json(&e.to_string()), "filename": filename});
            ctx.logger
                .log(Level::Error, "업로드 파일 처리 중 오류", fields);
            failed(Some(filename), "파일을 처리하지 못했습니다")
        }
    }
}

/// 원문을 읽어 ingest 하고 결과를 `{filename, status, versionId, versionNo, warnings, message?}` 로
fn ingest_file(
    conn: &Connection,
    input: IngestInput<'_>,
    buffer: &[u8],
) -> Result<Value, ApiError> {
    let text = decode_utf8(buffer)?;
    let r = ingest(conn, &IngestInput { text, ..input })?;
    let warnings =
        serde_json::to_value(&r.warnings).map_err(|e| ApiError::Unhandled(Box::new(e)))?;
    let mut result = json!({
        "filename": input.filename,
        "status": r.status.as_str(),
        "versionId": r.version_id,
        "versionNo": r.version_no,
        "warnings": warnings,
    });
    if r.status == IngestStatus::Duplicate {
        result["message"] = format!("v{}와 내용이 같습니다", r.version_no).into();
    }
    Ok(result)
}

/// `new TextDecoder('utf-8', {fatal: true})`: 앞의 BOM 하나는 뗀다 (H8)
fn decode_utf8(buffer: &[u8]) -> Result<&str, AppError> {
    let text = std::str::from_utf8(buffer)
        .map_err(|_| bad_request("UTF-8로 인코딩된 파일만 올릴 수 있습니다"))?;
    Ok(text.strip_prefix('\u{FEFF}').unwrap_or(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TextDecoder(fatal) 처럼 앞의 BOM 하나만 떼고, 잘못된 UTF-8 은 거부한다
    #[test]
    fn decode_strips_one_leading_bom_and_rejects_invalid_utf8() {
        assert_eq!(
            decode_utf8("\u{FEFF}\u{FEFF}a".as_bytes()).ok(),
            Some("\u{FEFF}a")
        );
        assert_eq!(decode_utf8("a\u{FEFF}".as_bytes()).ok(), Some("a\u{FEFF}"));
        assert_eq!(decode_utf8(b"").ok(), Some(""));
        for bad in [&b"\xff\xfe"[..], b"\xef\xbb\xbf\xc3", b"\xed\xa0\x80"] {
            assert!(decode_utf8(bad).is_err(), "{bad:?}");
        }
    }
}
