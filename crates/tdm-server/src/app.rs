//! HTTP 셸 (app.ts `buildApp`, 정찰 §2): 라우트 등록과 요청 처리 순서. 처리 순서는 [`pipeline`] 이 맡는다.
//! 라우트 모듈은 `fn(&mut Scope)` 로 경로·권한 가드·본문 한도·rate limit 을 적는다 (Fastify 플러그인 `routes(scope, ctx)` 자리)
pub(crate) mod headers;
mod helmet;
mod pipeline;
mod proxy;
mod rate_limit;
mod respond;
mod router;
mod uri;

use std::error::Error;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;

pub use rate_limit::RateLimitRule;
pub(crate) use respond::err_json;
pub use respond::json_reply;

use crate::auth::plugin::Guard;
use crate::config::{Config, TrustProxy};
use crate::db::connection::Db;
use crate::desktop::{self, DesktopState};
use crate::errors::AppError;
use crate::json_body::{BodyError, Json};
use crate::limits::{JSON_BODY_LIMIT, MultipartLimits};
use crate::multipart::{Multipart, MultipartError};
use crate::repos::users::User;
use crate::routes::ROUTES;
use crate::server::{Logger, RequestIds};
use crate::services::cache::AppCache;
use crate::static_files::{self, Web};
use rate_limit::RateLimiter;
use router::Table;

/// 라우트가 함께 쓰는 상태 (app.ts `AppContext`)
pub struct AppContext {
    pub db: Db,
    pub config: Config,
    pub logger: Logger,
    pub cache: AppCache,
}

impl AppContext {
    pub fn new(db: Db, config: Config, logger: Logger) -> Self {
        Self {
            db,
            config,
            logger,
            cache: AppCache::default(),
        }
    }

    /// `config.sessionTtlMs`
    pub fn session_ttl_ms(&self) -> i64 {
        i64::try_from(self.config.session_ttl.as_millis()).unwrap_or(i64::MAX)
    }
}

/// 앱이 받는 리스너 (3단계 계획 Task 2). 서버판은 [`Listener::Server`] 다
#[derive(Clone)]
pub enum Listener {
    /// 서버판: 2단계 동작 그대로
    Server,
    /// 데스크톱 창 (127.0.0.1): Host 검사·실행 토큰 쿠키, 신원은 늘 로컬 사용자, 로그인·로그아웃 없음, `/api/desktop/*`
    DesktopLocal(Arc<DesktopState>),
    /// 데스크톱 LAN: 서버판 로그인이고 admin 신원이 없다. `/api/desktop/*` 가 없다
    DesktopLan(Arc<DesktopState>),
}

impl Listener {
    /// 데스크톱 리스너(로컬·LAN)의 상태
    pub fn desktop(&self) -> Option<&Arc<DesktopState>> {
        match self {
            Listener::Server => None,
            Listener::DesktopLocal(state) | Listener::DesktopLan(state) => Some(state),
        }
    }
}

/// app.ts `RouteModule`: 접두사 아래에 라우트를 적는다
pub type RouteModule = fn(&mut Scope<'_>);

/// 핸들러가 내는 오류
#[derive(Debug)]
pub enum ApiError {
    /// 사용자에게 보여 줄 수 있는 오류 (AppError·zod)
    App(AppError),
    /// 상태 코드가 붙은 프레임워크 오류: 문구는 clientMessage 가 고른다. 코드는 413 문구를 고르는 데 쓴다
    Status(StatusCode, Option<&'static str>),
    /// 본문 단계의 거부
    Body(BodyError),
    /// 처리되지 않은 오류: 500 이고 원인은 로그에만 남는다
    Unhandled(Box<dyn Error + Send + Sync>),
}

/// 로그에 남기는 문구 (Node 의 `e.message`)
impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::App(err) => err.fmt(f),
            ApiError::Status(status, _) => status.fmt(f),
            ApiError::Body(err) => write!(f, "{err:?}"),
            ApiError::Unhandled(err) => err.fmt(f),
        }
    }
}

impl From<AppError> for ApiError {
    fn from(err: AppError) -> Self {
        ApiError::App(err)
    }
}

impl From<BodyError> for ApiError {
    fn from(err: BodyError) -> Self {
        ApiError::Body(err)
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(err: rusqlite::Error) -> Self {
        ApiError::Unhandled(Box::new(err))
    }
}

/// 저장 모델·core 값을 JSON 으로 바꾸지 못함 (손상된 DB 에서만 생긴다)
impl From<serde_json::Error> for ApiError {
    fn from(err: serde_json::Error) -> Self {
        ApiError::Unhandled(Box::new(err))
    }
}

/// 사용자 오류가 아닌 core 예외: 500 이고 원인은 로그에만 남는다
impl From<tdm_core::error::CoreError> for ApiError {
    fn from(err: tdm_core::error::CoreError) -> Self {
        ApiError::Unhandled(err.message.into())
    }
}

impl From<Box<dyn Error + Send + Sync>> for ApiError {
    fn from(err: Box<dyn Error + Send + Sync>) -> Self {
        ApiError::Unhandled(err)
    }
}

/// multipart 오류: 500 은 처리되지 않은 오류, 나머지는 상태·코드가 붙은 오류다
impl From<MultipartError> for ApiError {
    fn from(err: MultipartError) -> Self {
        if err.status().is_server_error() {
            ApiError::Unhandled(Box::new(err))
        } else {
            ApiError::Status(err.status(), err.code())
        }
    }
}

/// 핸들러가 받는 요청. `user` 는 서버가 세션 쿠키로 찾은 사용자뿐이다
pub struct Req {
    pub method: Method,
    pub headers: HeaderMap,
    /// 읽은 본문 (없거나 multipart 면 None, Node 의 undefined)
    pub body: Option<Json>,
    /// 경로 매개변수 객체
    pub params: Json,
    /// 쿼리 객체 (fast-querystring)
    pub query: Json,
    pub user: Option<User>,
    /// `req.ip` (TRUST_PROXY 를 따른다)
    pub ip: String,
    pub request_id: String,
    /// 요청이 들어온 리스너
    pub listener: Listener,
    cookies: Vec<(String, String)>,
    is_multipart: bool,
    multipart: Option<Body>,
}

impl Req {
    /// `req.isMultipart()`
    pub fn is_multipart(&self) -> bool {
        self.is_multipart
    }

    /// `req.parts()`: multipart 가 아니거나 이미 읽었으면 406 이다
    pub fn multipart(&mut self, limits: MultipartLimits) -> Result<Multipart, MultipartError> {
        let body = self.multipart.take().ok_or(MultipartError::NotMultipart)?;
        Multipart::new(&self.headers, body, limits)
    }

    /// `req.cookies[name]`
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

type BoxFuture = Pin<Box<dyn Future<Output = Result<Response, ApiError>> + Send>>;
type Handler = Arc<dyn Fn(Arc<AppContext>, Req) -> BoxFuture + Send + Sync>;

/// 라우트 하나의 선언. 가드는 scope 가드 뒤에 돈다
pub struct RouteDef {
    method: Method,
    paths: Vec<String>,
    handler: Handler,
    guards: Vec<Guard>,
    body_limit: usize,
    rate_limit: Option<RateLimitRule>,
}

impl RouteDef {
    /// 라우트의 onRequest 가드 (requireLogin 등)
    pub fn guard(&mut self, guard: Guard) -> &mut Self {
        self.guards.push(guard);
        self
    }

    /// 라우트 `bodyLimit`
    pub fn body_limit(&mut self, limit: usize) -> &mut Self {
        self.body_limit = limit;
        self
    }

    /// 라우트 `config.rateLimit`
    pub fn rate_limit(&mut self, rule: RateLimitRule) -> &mut Self {
        self.rate_limit = Some(rule);
        self
    }
}

/// 접두사 하나의 라우트 모음 (Fastify 플러그인 scope)
pub struct Scope<'a> {
    prefix: &'a str,
    listener: &'a Listener,
    guards: Vec<Guard>,
    routes: Vec<RouteDef>,
}

impl Scope<'_> {
    /// 이 앱의 리스너 (리스너마다 다는 라우트가 다를 때)
    pub fn listener(&self) -> &Listener {
        self.listener
    }

    /// `scope.addHook('onRequest', guard)`: 이 scope 의 모든 라우트에 (적은 순서와 상관없이) 라우트 가드보다 먼저 건다
    pub fn require(&mut self, guard: Guard) {
        self.guards.push(guard);
    }

    pub fn get<H, F>(&mut self, path: &str, handler: H) -> &mut RouteDef
    where
        H: Fn(Arc<AppContext>, Req) -> F + Send + Sync + 'static,
        F: Future<Output = Result<Response, ApiError>> + Send + 'static,
    {
        self.route(Method::GET, path, handler)
    }

    pub fn post<H, F>(&mut self, path: &str, handler: H) -> &mut RouteDef
    where
        H: Fn(Arc<AppContext>, Req) -> F + Send + Sync + 'static,
        F: Future<Output = Result<Response, ApiError>> + Send + 'static,
    {
        self.route(Method::POST, path, handler)
    }

    pub fn put<H, F>(&mut self, path: &str, handler: H) -> &mut RouteDef
    where
        H: Fn(Arc<AppContext>, Req) -> F + Send + Sync + 'static,
        F: Future<Output = Result<Response, ApiError>> + Send + 'static,
    {
        self.route(Method::PUT, path, handler)
    }

    pub fn patch<H, F>(&mut self, path: &str, handler: H) -> &mut RouteDef
    where
        H: Fn(Arc<AppContext>, Req) -> F + Send + Sync + 'static,
        F: Future<Output = Result<Response, ApiError>> + Send + 'static,
    {
        self.route(Method::PATCH, path, handler)
    }

    pub fn delete<H, F>(&mut self, path: &str, handler: H) -> &mut RouteDef
    where
        H: Fn(Arc<AppContext>, Req) -> F + Send + Sync + 'static,
        F: Future<Output = Result<Response, ApiError>> + Send + 'static,
    {
        self.route(Method::DELETE, path, handler)
    }

    fn route<H, F>(&mut self, method: Method, path: &str, handler: H) -> &mut RouteDef
    where
        H: Fn(Arc<AppContext>, Req) -> F + Send + Sync + 'static,
        F: Future<Output = Result<Response, ApiError>> + Send + 'static,
    {
        let handler: Handler =
            Arc::new(move |ctx, req| -> BoxFuture { Box::pin(handler(ctx, req)) });
        self.routes.push(RouteDef {
            method,
            paths: join_paths(self.prefix, path),
            handler,
            guards: Vec::new(),
            body_limit: JSON_BODY_LIMIT,
            rate_limit: None,
        });
        let last = self.routes.len() - 1;
        &mut self.routes[last]
    }
}

/// Fastify 접두사 규칙: 라우트 `/` 는 접두사와 접두사 + `/` 둘 다다 (prefixTrailingSlash 'both')
fn join_paths(prefix: &str, path: &str) -> Vec<String> {
    match (prefix, path) {
        ("", _) => vec![path.to_owned()],
        (_, "/") => vec![prefix.to_owned(), format!("{prefix}/")],
        _ => vec![format!("{prefix}{path}")],
    }
}

/// 경로 표에 든 것
#[derive(Clone)]
enum Target {
    Api(Arc<Route>),
    /// 웹 빌드 파일 (@fastify/static 의 파일별 GET·HEAD 라우트)
    Static(Arc<PathBuf>),
}

/// 등록된 API 라우트 하나. rate limit 저장소는 경로마다 따로다 (@fastify/rate-limit `store.child`)
struct Route {
    handler: Handler,
    /// scope 가드 다음 라우트 가드
    guards: Vec<Guard>,
    body_limit: usize,
    limiter: Option<RateLimiter>,
}

/// 기동 때 정해지는 앱 상태
struct Shell {
    ctx: Arc<AppContext>,
    listener: Listener,
    table: Table<Target>,
    trust: proxy::Trust,
    /// 모든 라우팅된 응답에 붙는 helmet 헤더
    helmet: HeaderMap,
    web: Option<Web>,
    ids: RequestIds,
}

impl Shell {
    /// buildApp 순서: 프록시 설정 → 웹 파일 경로 → 라우트 모듈. 잘못된 TRUST_PROXY 목록·겹친 경로는 기동 오류다.
    /// 데스크톱 리스너는 설정과 상관없이 평문 HTTP 다: 프록시를 믿지 않고 HSTS·upgrade-insecure-requests 를 뺀다
    fn new<'a>(
        ctx: Arc<AppContext>,
        listener: Listener,
        modules: impl IntoIterator<Item = &'a (&'static str, RouteModule)>,
    ) -> Result<Self, String> {
        let is_desktop = listener.desktop().is_some();
        let trust_proxy = if is_desktop {
            &TrustProxy::Off
        } else {
            &ctx.config.trust_proxy
        };
        let trust = proxy::compile(trust_proxy)?;
        let web = static_files::scan(ctx.config.web_dist.as_deref())?;
        let mut table = Table::default();
        for (path, file) in web.iter().flat_map(|web| &web.routes) {
            let target = Target::Static(Arc::new(file.clone()));
            table.insert_literal(&Method::GET, path, target)?;
        }
        for (prefix, module) in modules {
            register(&mut table, prefix, *module, &listener)?;
        }
        Ok(Self {
            helmet: helmet::headers(ctx.config.cookie_secure && !is_desktop),
            ctx,
            listener,
            table,
            trust,
            web,
            ids: RequestIds::default(),
        })
    }
}

/// 모듈 하나를 접두사 아래에 등록한다
fn register(
    table: &mut Table<Target>,
    prefix: &str,
    module: RouteModule,
    listener: &Listener,
) -> Result<(), String> {
    let mut scope = Scope {
        prefix,
        listener,
        guards: Vec::new(),
        routes: Vec::new(),
    };
    module(&mut scope);
    for def in scope.routes {
        let guards: Vec<Guard> = scope.guards.iter().chain(&def.guards).copied().collect();
        for path in &def.paths {
            let route = Route {
                handler: Arc::clone(&def.handler),
                guards: guards.clone(),
                body_limit: def.body_limit,
                limiter: def.rate_limit.map(RateLimiter::new),
            };
            table.insert(&def.method, path, Target::Api(Arc::new(route)))?;
        }
    }
    Ok(())
}

/// `buildApp`: app.ts `ROUTES` 를 단 앱
pub fn build_app(ctx: Arc<AppContext>) -> Result<Router, String> {
    build_app_with(ctx, &[])
}

/// ROUTES 뒤에 모듈을 더 단 서버판 앱 (테스트의 대역 라우트)
pub fn build_app_with(
    ctx: Arc<AppContext>,
    extra: &[(&'static str, RouteModule)],
) -> Result<Router, String> {
    build(ctx, Listener::Server, extra)
}

/// 리스너를 정한 앱. `Listener::Server` 는 [`build_app`] 과 같고, 로컬 리스너에는 `/api/desktop` 이 더 붙는다
pub fn build_app_for(ctx: Arc<AppContext>, listener: Listener) -> Result<Router, String> {
    const LOCAL_ONLY: &[(&str, RouteModule)] = &[("/api/desktop", desktop::routes::routes)];
    let extra = match listener {
        Listener::DesktopLocal(_) => LOCAL_ONLY,
        Listener::Server | Listener::DesktopLan(_) => &[],
    };
    build(ctx, listener, extra)
}

fn build(
    ctx: Arc<AppContext>,
    listener: Listener,
    extra: &[(&'static str, RouteModule)],
) -> Result<Router, String> {
    let shell = Arc::new(Shell::new(ctx, listener, ROUTES.iter().chain(extra))?);
    let handler = move |request: Request| pipeline::handle(Arc::clone(&shell), request);
    Ok(Router::new().fallback(handler))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_route_under_a_prefix_is_both_paths() {
        assert_eq!(
            join_paths("/api/uploads", "/"),
            ["/api/uploads", "/api/uploads/"]
        );
        assert_eq!(join_paths("/api", "/schemas/:id"), ["/api/schemas/:id"]);
        assert_eq!(join_paths("", "/x"), ["/x"]);
    }
}
