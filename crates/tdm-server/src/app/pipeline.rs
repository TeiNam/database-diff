//! 요청 한 건의 처리 순서 (정찰 §2.1): 라우팅(날 400·414) → 시작 로그 → onRequest(보안 헤더, CSRF, 세션, 라우트 권한)
//! → 본문 → preValidation(서로게이트) → preHandler(rate limit) → 핸들러 → 오류 처리 → 끝 로그.
//! 권한은 본문을 읽기 전에 본다. 신원은 서버가 세션으로 찾은 사용자뿐이다
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use serde_json::{Map, json};
use tdm_core::js::to_number;
use tokio::sync::Semaphore;

use super::headers::{node_header, parse_cookies};
use super::router::Lookup;
use super::uri::{parse_query, safe_decode_uri};
use super::{ApiError, Listener, Req, Route, Shell, Target, proxy, respond};
use crate::auth::plugin::{CSRF_MESSAGE, csrf_ok, is_mutating};
use crate::auth::session::{SESSION_COOKIE, resolve_session};
use crate::blocking::run_limited;
use crate::desktop::launch;
use crate::errors::AppError;
use crate::json_body::{BodyError, BodyKind, Json, Parsed, body_kind, is_empty_body, parse_body};
use crate::limits::JSON_BODY_LIMIT;
use crate::repos::users::{User, get_user};
use crate::server::Level;
use crate::static_files::{self, Sent};
use crate::time::now_ms;
use crate::well_formed::assert_well_formed;

const NOT_FOUND_MESSAGE: &str = "요청한 경로를 찾을 수 없습니다";
const BASIC_NOT_FOUND_WARNING: &str =
    "Trying to send a NotFound error inside a 404 handler. Sending basic 404 response.";
/// SPA 폴백의 `reply.type('text/html')`
const HTML_TYPE: &str = "text/html";
/// Fastify bodywith 메서드: 본문을 읽는다 (GET·HEAD·TRACE 와 나머지는 읽지 않는다)
const BODY_METHODS: [&str; 6] = ["DELETE", "OPTIONS", "PATCH", "PUT", "POST", "QUERY"];
const MS_PER_SECOND: f64 = 1000.0;
/// 이보다 큰 본문은 blocking 스레드에서 읽는다
const INLINE_PARSE_BYTES: usize = 64 * 1024;
/// 큰 본문 파싱은 한 번에 하나만 한다 (Node 는 이벤트 루프 하나에서 읽는다)
static LARGE_PARSE: Semaphore = Semaphore::const_new(1);

/// 요청 한 건에서 여러 단계가 함께 보는 것
struct Exchange {
    method: Method,
    headers: HeaderMap,
    raw_url: String,
    ip: String,
    request_id: String,
}

/// onRequest·본문 단계가 정한 것
struct Prepared {
    user: Option<User>,
    cookies: Vec<(String, String)>,
    body: Option<Json>,
    multipart: Option<Body>,
}

/// 앱 Router 의 유일한 처리기
pub(crate) async fn handle(shell: Arc<Shell>, request: Request) -> Response {
    let started = Instant::now();
    let (parts, body) = request.into_parts();
    let raw_url = parts
        .uri
        .path_and_query()
        .map_or("/", |pq| pq.as_str())
        .to_owned();
    let Ok(decoded) = safe_decode_uri(&raw_url) else {
        return respond::raw_bad_url(&raw_url);
    };
    let found = match shell
        .table
        .find(&parts.method, &decoded.path, decoded.should_decode_param)
    {
        Lookup::TooLong => return respond::raw_too_long(&decoded.path),
        Lookup::Route(target, params) => Some((target.clone(), params)),
        Lookup::NotFound => None,
    };
    let socket = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)), |info| info.0);
    let forwarded_for = node_header(&parts.headers, "x-forwarded-for");
    let ex = Exchange {
        ip: proxy::client_ip(&shell.trust, socket.ip(), forwarded_for.as_deref()),
        method: parts.method,
        headers: parts.headers,
        raw_url,
        request_id: shell.ids.next_id(),
    };
    log_incoming(&shell, &ex, socket.port());
    let request_id = ex.request_id.clone();
    let response = run(&shell, ex, found, &decoded.query, body).await;
    let fields = json!({
        "reqId": request_id,
        "res": {"statusCode": response.status().as_u16()},
        "responseTime": started.elapsed().as_secs_f64() * MS_PER_SECOND,
    });
    shell
        .ctx
        .logger
        .log(Level::Info, "request completed", fields);
    response
}

/// pino req 직렬화: 값이 없는 version·host 는 빠진다. 데스크톱 로컬 리스너는 창을 여는 주소의 쿼리(실행 토큰)를 적지 않는다
fn log_incoming(shell: &Shell, ex: &Exchange, remote_port: u16) {
    let mut req = Map::new();
    req.insert("method".into(), ex.method.as_str().into());
    let url = match shell.listener {
        Listener::DesktopLocal(_) => launch::loggable_url(&ex.raw_url),
        Listener::Server | Listener::DesktopLan(_) => &ex.raw_url,
    };
    req.insert("url".into(), url.into());
    if let Some(version) = node_header(&ex.headers, "accept-version") {
        req.insert("version".into(), version.into());
    }
    if let Some(host) = node_header(&ex.headers, "host") {
        req.insert("host".into(), host.into());
    }
    req.insert("remoteAddress".into(), ex.ip.as_str().into());
    req.insert("remotePort".into(), remote_port.into());
    let fields = json!({"reqId": ex.request_id, "req": req});
    shell
        .ctx
        .logger
        .log(Level::Info, "incoming request", fields);
}

/// 훅·핸들러를 돌리고 오류를 응답으로 바꾼다. 보안 헤더와 rate limit 헤더는 오류 응답에도 남는다
async fn run(
    shell: &Shell,
    ex: Exchange,
    found: Option<(Target, Json)>,
    query: &str,
    body: Body,
) -> Response {
    let request_id = ex.request_id.clone();
    let mut extra = shell.helmet.clone();
    let result = match prepare(shell, &ex, found.as_ref(), body).await {
        Err(err) => Err(err),
        Ok(prepared) => {
            let limited = api_route(found.as_ref())
                .and_then(|route| route.limiter.as_ref())
                .map(|limiter| limiter.hit(&ex.ip, prepared.body.as_ref(), now_ms()));
            match limited {
                Some((headers, exceeded)) => {
                    extra.extend(headers);
                    if exceeded {
                        Err(ApiError::Status(StatusCode::TOO_MANY_REQUESTS, None))
                    } else {
                        dispatch(shell, ex, found, query, prepared).await
                    }
                }
                None => dispatch(shell, ex, found, query, prepared).await,
            }
        }
    };
    let response =
        result.unwrap_or_else(|err| respond::error_response(err, &shell.ctx.logger, &request_id));
    respond::finish(response, &extra)
}

fn api_route(found: Option<&(Target, Json)>) -> Option<&Route> {
    match found {
        Some((Target::Api(route), _)) => Some(route),
        _ => None,
    }
}

/// onRequest(CSRF → 세션 → 라우트 권한) → 본문 → preValidation. 404 도 CSRF·세션·본문·서로게이트 검사를 거친다.
/// 데스크톱 로컬 리스너는 CSRF 앞에서 Host 와 실행 토큰 쿠키를 본다 (판정 D3)
async fn prepare(
    shell: &Shell,
    ex: &Exchange,
    found: Option<&(Target, Json)>,
    body: Body,
) -> Result<Prepared, ApiError> {
    let cookies = node_header(&ex.headers, "cookie")
        .map(|cookie| parse_cookies(&cookie))
        .unwrap_or_default();
    if let Listener::DesktopLocal(state) = &shell.listener {
        launch::admit(state, &ex.headers, &cookies, &ex.raw_url)?;
    }
    if is_mutating(&ex.method) && !csrf_ok(&ex.headers) {
        return Err(AppError::new(StatusCode::FORBIDDEN, CSRF_MESSAGE).into());
    }
    let user = current_user(shell, &cookies)?;
    let route = api_route(found);
    for guard in route.map_or(&[][..], |route| route.guards.as_slice()) {
        guard.check(user.as_ref())?;
    }
    let limit = route.map_or(JSON_BODY_LIMIT, |route| route.body_limit);
    let (parsed, multipart) = read_body(ex, limit, found.is_none(), body).await?;
    let body = parsed.map(assert_well_formed).transpose()?;
    Ok(Prepared {
        user,
        cookies,
        body,
        multipart,
    })
}

/// `tdm_session` 쿠키(같은 이름이면 처음 것)가 비지 않았을 때만 세션을 찾는다.
/// 데스크톱 로컬 창은 세션을 보지 않고 늘 로컬 사용자다. LAN 에는 admin 신원이 없다 (판정 D14)
fn current_user(shell: &Shell, cookies: &[(String, String)]) -> Result<Option<User>, ApiError> {
    if let Listener::DesktopLocal(state) = &shell.listener {
        return Ok(get_user(&shell.ctx.db.lock(), state.local_user_id)?);
    }
    let token = cookies
        .iter()
        .find(|(name, _)| name == SESSION_COOKIE)
        .map(|(_, value)| value.as_str())
        .filter(|token| !token.is_empty());
    let Some(token) = token else {
        return Ok(None);
    };
    let ttl_ms = shell.ctx.session_ttl_ms();
    let user = resolve_session(&shell.ctx.db.lock(), token, ttl_ms, now_ms())?;
    let is_lan = matches!(shell.listener, Listener::DesktopLan(_));
    Ok(user.filter(|user| !(is_lan && user.is_admin())))
}

/// 본문 단계 (handle-request.js·content-type-parser.js). multipart 는 읽지 않고 라우트에 넘긴다
async fn read_body(
    ex: &Exchange,
    limit: usize,
    is_404: bool,
    body: Body,
) -> Result<(Option<Parsed>, Option<Body>), ApiError> {
    let method = ex.method.as_str();
    if !BODY_METHODS.contains(&method) {
        return Ok((None, None));
    }
    let has_type = ex.headers.contains_key(header::CONTENT_TYPE);
    if method == "QUERY" && (!has_type || is_empty_body(&ex.headers)) {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST, None));
    }
    let kind = match body_kind(&ex.headers) {
        Ok(kind) => kind,
        Err(err) if is_404 && err.skips_on_404() => return Ok((None, None)),
        Err(err) => return Err(err.into()),
    };
    match kind {
        BodyKind::Empty => Ok((None, None)),
        BodyKind::Multipart => Ok((None, Some(body))),
        BodyKind::Json | BodyKind::Text => {
            Ok((read_and_parse(kind, &ex.headers, limit, body).await?, None))
        }
    }
}

/// rawBody: content-length 가 한도를 넘으면 읽기 전에, 읽은 바이트를 UTF-8 로 바꾼 길이가 넘어도 413 이다
async fn read_and_parse(
    kind: BodyKind,
    headers: &HeaderMap,
    limit: usize,
    body: Body,
) -> Result<Option<Parsed>, ApiError> {
    let declared = node_header(headers, "content-length").map_or(f64::NAN, |v| to_number(&v));
    if declared > limit as f64 {
        return Err(BodyError::TooLarge.into());
    }
    let bytes = read_limited(body, limit).await?;
    if String::from_utf8_lossy(&bytes).len() > limit {
        return Err(BodyError::TooLarge.into());
    }
    if bytes.len() <= INLINE_PARSE_BYTES {
        return Ok(parse_body(kind, headers, &bytes)?);
    }
    let headers = headers.clone();
    let parsed = run_limited(&LARGE_PARSE, move || parse_body(kind, &headers, &bytes))
        .await
        .map_err(ApiError::Unhandled)?;
    Ok(parsed?)
}

/// 본문을 한도까지 모은다. 받은 바이트가 이미 한도를 넘으면(바꾼 길이는 더 길다) 413, 읽다 끊기면 400 이다
async fn read_limited(mut body: Body, limit: usize) -> Result<Vec<u8>, BodyError> {
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| BodyError::Invalid)?;
        if let Ok(data) = frame.into_data() {
            if bytes.len() + data.len() > limit {
                return Err(BodyError::TooLarge);
            }
            bytes.extend_from_slice(&data);
        }
    }
    Ok(bytes)
}

/// 핸들러·정적 파일·404 처리기
async fn dispatch(
    shell: &Shell,
    ex: Exchange,
    found: Option<(Target, Json)>,
    query: &str,
    prepared: Prepared,
) -> Result<Response, ApiError> {
    match found {
        Some((Target::Api(route), params)) => {
            let req = Req {
                method: ex.method,
                headers: ex.headers,
                body: prepared.body,
                params,
                query: parse_query(query),
                user: prepared.user,
                ip: ex.ip,
                request_id: ex.request_id,
                listener: shell.listener.clone(),
                cookies: prepared.cookies,
                is_multipart: prepared.multipart.is_some(),
                multipart: prepared.multipart,
            };
            (route.handler)(Arc::clone(&shell.ctx), req).await
        }
        Some((Target::Static(file), _)) => {
            match static_files::serve(&file, &ex.method, &ex.headers, None).await? {
                Sent::Response(response) => Ok(response),
                Sent::NotFound => not_found(shell, &ex).await,
            }
        }
        None => not_found(shell, &ex).await,
    }
}

/// app.ts setNotFoundHandler: 웹이 있으면 GET 의 /api 밖 경로(원문 URL 로 본다)는 index.html, 나머지는 404 JSON
async fn not_found(shell: &Shell, ex: &Exchange) -> Result<Response, ApiError> {
    let spa = shell
        .web
        .as_ref()
        .filter(|_| ex.method == Method::GET && !is_api_url(&ex.raw_url));
    let Some(web) = spa else {
        return Ok(AppError::new(StatusCode::NOT_FOUND, NOT_FOUND_MESSAGE).into_response());
    };
    match static_files::serve(&web.index, &ex.method, &ex.headers, Some(HTML_TYPE)).await? {
        Sent::Response(response) => Ok(response),
        Sent::NotFound => {
            let fields = json!({"reqId": ex.request_id});
            shell
                .ctx
                .logger
                .log(Level::Warn, BASIC_NOT_FOUND_WARNING, fields);
            Ok(respond::basic_not_found())
        }
    }
}

/// app.ts `isApiUrl`: `/api` 자체, `/api/…`, `/api?…`
fn is_api_url(url: &str) -> bool {
    url.strip_prefix("/api")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_url_is_raw_prefix_match() {
        for url in ["/api", "/api/", "/api?x=1", "/api/auth/me"] {
            assert!(is_api_url(url), "{url}");
        }
        for url in ["/apix", "/API", "//api", "/%61pi", "/"] {
            assert!(!is_api_url(url), "{url}");
        }
    }
}
