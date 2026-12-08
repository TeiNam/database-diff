//! 신뢰 경계 검사: 짝이 맞지 않는 UTF-16 서로게이트가 든 문자열은 받지 않는다 (well-formed.ts)
//!
//! Rust 문자열은 짝 없는 서로게이트를 담지 못한다. 그래서 JSON 텍스트를 읽을 때([`crate::json_body::parse_json`]) 표시해 두고 여기서 거부한다.
//! JSON 본문(app.ts preValidation)과 multipart 의 JSON 필드(uploads meta, transfer choices)가 이것을 지난 뒤 zod 로 간다
use axum::http::StatusCode;

use crate::errors::AppError;
use crate::json_body::{Json, Parsed};

pub const LONE_SURROGATE_MESSAGE: &str = "입력값에 짝이 맞지 않는 유니코드 문자가 있습니다";

/// `assertWellFormed(JSON.parse(text))`: 짝 없는 서로게이트가 있었으면 400 이다
pub fn assert_well_formed(parsed: Parsed) -> Result<Json, AppError> {
    if parsed.has_lone_surrogate {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            LONE_SURROGATE_MESSAGE,
        ));
    }
    Ok(parsed.value)
}
