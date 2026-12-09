//! 사용자에게 그대로 보여 줄 수 있는 오류 (errors.ts)와 그 응답 (app.ts:86-96, 정찰 §2.2)
use std::fmt;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};

/// JSON 응답의 content-type. Fastify 는 charset 을 붙이고 axum `Json` 은 붙이지 않는다
pub const JSON_CONTENT_TYPE: &str = "application/json; charset=utf-8";

/// 사용자에게 보여 줄 수 있는 오류. 응답 본문은 `{"error": message, ..extra}` 다
#[derive(Debug, Clone, PartialEq)]
pub struct AppError {
    pub status: StatusCode,
    pub message: String,
    /// `error` 뒤에 붙는 키: `details`(AppError 의 details, zod 이슈) 또는 `requestId`(500)
    pub extra: Map<String, Value>,
}

impl AppError {
    /// `{error}`
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            extra: Map::new(),
        }
    }

    /// `{error, details}`: alter·import 의 409 와 zod 의 400 이 쓴다
    pub fn with_details(mut self, details: Value) -> Self {
        self.extra.insert("details".into(), details);
        self
    }

    /// 처리되지 않은 오류의 500 `{error, requestId}`. 원인은 응답에 싣지 않고 로그(level 50)에만 남긴다
    pub fn internal(request_id: &str) -> Self {
        let mut err = Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "서버 오류가 발생했습니다",
        );
        err.extra.insert("requestId".into(), request_id.into());
        err
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let mut body = Map::new();
        body.insert("error".into(), self.message.into());
        body.extend(self.extra);
        let headers = [(header::CONTENT_TYPE, JSON_CONTENT_TYPE)];
        (self.status, headers, Value::Object(body).to_string()).into_response()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// 상태, content-type(한 개여야 한다), JSON 본문
    async fn parts(err: AppError) -> (StatusCode, String, Value) {
        let res = err.into_response();
        let content_types: Vec<_> = res.headers().get_all(header::CONTENT_TYPE).iter().collect();
        assert_eq!(content_types.len(), 1);
        let content_type = content_types[0].to_str().unwrap().to_owned();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            content_type,
            serde_json::from_slice(&bytes).unwrap(),
        )
    }

    #[tokio::test]
    async fn app_error_body_is_error_only() {
        let (status, content_type, body) = parts(AppError::new(
            StatusCode::NOT_FOUND,
            "버전을 찾을 수 없습니다",
        ))
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(content_type, "application/json; charset=utf-8");
        assert_eq!(body, json!({"error": "버전을 찾을 수 없습니다"}));
    }

    #[tokio::test]
    async fn details_go_next_to_error() {
        let latest = json!({"latestVersion": {"id": 7, "versionNo": 3}});
        let err = AppError::new(
            StatusCode::CONFLICT,
            "기준 버전(v2)보다 더 새 버전(v3)이 있습니다",
        )
        .with_details(latest.clone());
        let (status, content_type, body) = parts(err).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(content_type, "application/json; charset=utf-8");
        assert_eq!(
            body,
            json!({"error": "기준 버전(v2)보다 더 새 버전(v3)이 있습니다", "details": latest})
        );
    }

    #[tokio::test]
    async fn unhandled_error_is_500_with_request_id_only() {
        let (status, content_type, body) = parts(AppError::internal("req-1y")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(content_type, "application/json; charset=utf-8");
        assert_eq!(
            body,
            json!({"error": "서버 오류가 발생했습니다", "requestId": "req-1y"})
        );
    }

    #[test]
    fn display_is_the_message() {
        let err = AppError::new(StatusCode::CONFLICT, "이미 존재하는 사용자명입니다");
        assert_eq!(err.to_string(), "이미 존재하는 사용자명입니다");
    }
}
