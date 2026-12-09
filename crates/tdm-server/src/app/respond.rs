//! 응답 만들기: 핸들러의 JSON, 오류 처리(app.ts handleError·clientMessage), 라우터가 바로 쓰는 400·414,
//! 404 처리기 안의 404, 라우팅된 응답에 붙는 헤더(보안·rate limit).
//! HEAD 본문 비우기와 content-length 는 axum 이 한다(RouteFuture: 길이를 정한 뒤 HEAD 면 본문을 비운다)
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::ApiError;
use crate::errors::{AppError, JSON_CONTENT_TYPE};
use crate::limits::{MAX_UPLOAD_BYTES, MAX_UPLOAD_FILES};
use crate::server::{Level, Logger};

const UNHANDLED_MESSAGE: &str = "처리되지 않은 오류";
const BYTES_PER_MIB: u64 = 1024 * 1024;

/// `reply.send(obj)`: JSON 과 `application/json; charset=utf-8`
pub fn json_reply(value: Value) -> Response {
    (
        [(header::CONTENT_TYPE, JSON_CONTENT_TYPE)],
        value.to_string(),
    )
        .into_response()
}

/// app.ts `clientMessage`: 프레임워크 오류의 영어 문구 대신 쓰는 한국어 문구
fn client_message(status: StatusCode, code: Option<&str>) -> String {
    let message = match (status, code) {
        (StatusCode::TOO_MANY_REQUESTS, _) => "요청이 너무 많습니다. 잠시 후 다시 시도하세요",
        (StatusCode::PAYLOAD_TOO_LARGE, Some("FST_REQ_FILE_TOO_LARGE")) => {
            return format!(
                "파일이 너무 큽니다 (최대 {}MB)",
                MAX_UPLOAD_BYTES / BYTES_PER_MIB
            );
        }
        (StatusCode::PAYLOAD_TOO_LARGE, Some("FST_FILES_LIMIT")) => {
            return format!("파일은 한 번에 최대 {MAX_UPLOAD_FILES}개까지 올릴 수 있습니다");
        }
        (StatusCode::PAYLOAD_TOO_LARGE, _) => "요청 본문이 너무 큽니다",
        (StatusCode::BAD_REQUEST, _) => "요청 형식이 올바르지 않습니다",
        (StatusCode::UNSUPPORTED_MEDIA_TYPE, _) => "지원하지 않는 Content-Type입니다",
        _ => "요청을 처리할 수 없습니다",
    };
    message.to_owned()
}

/// app.ts `handleError`. 500 이상은 원인을 로그(level 50)에만 남기고 `{error, requestId}` 로 답한다
pub(crate) fn error_response(err: ApiError, logger: &Logger, request_id: &str) -> Response {
    match err {
        ApiError::App(err) => err.into_response(),
        ApiError::Body(err) => {
            let mut response = framework_error(err.status(), None);
            // 파서가 낸 오류는 연결을 닫는다 (content-type-parser.js onDone)
            if err.closes_connection() {
                response
                    .headers_mut()
                    .insert(header::CONNECTION, HeaderValue::from_static("close"));
            }
            response
        }
        ApiError::Status(status, code) if !status.is_server_error() => {
            framework_error(status, code)
        }
        ApiError::Status(status, _) => unhandled(logger, request_id, &status.to_string()),
        ApiError::Unhandled(cause) => unhandled(logger, request_id, &cause.to_string()),
    }
}

/// 상태 코드가 붙은 프레임워크 오류 (`err.statusCode < 500`)
fn framework_error(status: StatusCode, code: Option<&str>) -> Response {
    AppError::new(status, client_message(status, code)).into_response()
}

/// pino err 직렬화 `{type, message, stack}`
pub(crate) fn err_json(message: &str) -> Value {
    json!({"type": "Error", "message": message, "stack": format!("Error: {message}")})
}

/// 원인은 로그에만 남기고 응답에 싣지 않는다
fn unhandled(logger: &Logger, request_id: &str, message: &str) -> Response {
    logger.log(
        Level::Error,
        UNHANDLED_MESSAGE,
        json!({"reqId": request_id, "err": err_json(message)}),
    );
    AppError::internal(request_id).into_response()
}

/// find-my-way 가 라우팅 전에 내는 오류 (fastify.js onBadUrl·onMaxParamLength): 훅·보안 헤더·로그 없이 바로 쓴다
fn raw_router_error(status: StatusCode, code: &str, message: String) -> Response {
    let body = json!({
        "error": "Bad Request",
        "code": code,
        "message": message,
        "statusCode": status.as_u16(),
    });
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

/// 디코딩할 수 없는 URL (문구에는 쿼리까지 든 원문)
pub(crate) fn raw_bad_url(url: &str) -> Response {
    let message = format!("'{url}' is not a valid url component");
    raw_router_error(StatusCode::BAD_REQUEST, "FST_ERR_BAD_URL", message)
}

/// 100자를 넘는 경로 매개변수 (문구에는 디코딩한 경로, 쿼리 없음)
pub(crate) fn raw_too_long(path: &str) -> Response {
    let message = format!("'{path}' is exceeding the max param length");
    raw_router_error(
        StatusCode::URI_TOO_LONG,
        "FST_ERR_MAX_PARAM_LENGTH",
        message,
    )
}

/// 404 처리기 안에서 또 404 를 내면 Fastify 가 보내는 기본 응답 (reply.js notFound). SPA 가 고른 text/html 에 charset 이 붙는다
pub(crate) fn basic_not_found() -> Response {
    let content_type = [(header::CONTENT_TYPE, "text/html; charset=utf-8")];
    (StatusCode::NOT_FOUND, content_type, "404 Not Found").into_response()
}

/// 앞 단계(onRequest 의 helmet, preHandler 의 rate limit)가 정한 헤더를 붙인다. 응답이 이미 정한 이름은 그대로 둔다
pub(crate) fn finish(mut response: Response, extra: &HeaderMap) -> Response {
    let headers = response.headers_mut();
    for (name, value) in extra {
        if !headers.contains_key(name) {
            headers.insert(name, value.clone());
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_messages_follow_app_ts() {
        let message = |status: u16, code: Option<&str>| {
            client_message(StatusCode::from_u16(status).unwrap(), code)
        };
        assert_eq!(
            message(413, Some("FST_REQ_FILE_TOO_LARGE")),
            "파일이 너무 큽니다 (최대 20MB)"
        );
        assert_eq!(
            message(413, Some("FST_FILES_LIMIT")),
            "파일은 한 번에 최대 20개까지 올릴 수 있습니다"
        );
        assert_eq!(
            message(413, Some("FST_PARTS_LIMIT")),
            "요청 본문이 너무 큽니다"
        );
        assert_eq!(
            message(429, None),
            "요청이 너무 많습니다. 잠시 후 다시 시도하세요"
        );
        assert_eq!(
            message(406, Some("FST_INVALID_MULTIPART_CONTENT_TYPE")),
            "요청을 처리할 수 없습니다"
        );
    }

    /// 앞 단계 헤더는 응답이 정하지 않은 이름만 붙는다
    #[test]
    fn finish_keeps_headers_the_response_set() {
        let mut extra = HeaderMap::new();
        extra.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        extra.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        let res = finish(json_reply(json!({})), &extra);
        assert_eq!(res.headers()["x-frame-options"], "SAMEORIGIN");
        assert_eq!(res.headers()[header::CONTENT_TYPE], JSON_CONTENT_TYPE);
    }
}
