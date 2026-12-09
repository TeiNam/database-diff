//! 서버 실행: [`serve`](server.ts: 설정 → DB → 앱 → listen → 신호에 닫기), pino 와 같은 JSON 로그(판정 S6, 정찰 §2.12),
//! Fastify 와 같은 요청 ID(H25)
use std::future::Future;
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ConnectInfo;
use axum::serve::Listener;
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde_json::{Map, Value};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::app::{AppContext, build_app};
use crate::auth::password::dummy_hash;
use crate::config::{Config, db_path};
use crate::db::connection::{DbError, close_db, open_db};
use crate::limits::{HEADER_READ_TIMEOUT, MAX_HEADER_BYTES, MAX_HEADERS};

/// 종료 때 DB 를 닫지 못한 경우의 경고 (Node 에는 없는 갈래)
const DB_STILL_IN_USE: &str = "DB 를 아직 쓰는 곳이 있어 닫지 못했습니다. 통계만 갱신합니다";

/// server.ts: DB 를 열고 앱을 띄운다. SIGINT·SIGTERM 이면 새 연결을 받지 않고 처리 중인 요청을 끝낸 뒤
/// DB 를 닫는다(PRAGMA optimize). 신호로 멈추면 Ok 다
pub async fn serve(config: Config) -> Result<(), DbError> {
    let db = open_db(db_path(&config))?;
    let ctx = Arc::new(AppContext::new(db, config, Logger::new(std::io::stdout())));
    let app = build_app(Arc::clone(&ctx))?;
    // 없는 사용자 로그인의 비교 해시를 첫 요청 전에 만든다 (routes/auth.ts 는 모듈을 읽을 때 만든다)
    tokio::task::spawn_blocking(|| {
        dummy_hash();
    })
    .await?;
    let shutdown = shutdown_signal()?;
    let listener = TcpListener::bind((ctx.config.host.as_str(), ctx.config.port)).await?;
    run(ctx, app, listener, shutdown, HEADER_READ_TIMEOUT).await
}

/// listen 한 소켓으로 `shutdown` 이 끝날 때까지 서빙하고 DB 를 닫는다. 연결의 주소가 `req.ip` 의 바탕이다.
/// `header_timeout` 은 요청 헤더를 다 받기까지와 쉬는 keep-alive 연결의 한도다 (운영 값 [`HEADER_READ_TIMEOUT`])
pub async fn run(
    ctx: Arc<AppContext>,
    app: Router,
    listener: TcpListener,
    shutdown: impl Future<Output = ()>,
    header_timeout: Duration,
) -> Result<(), DbError> {
    let address = listener.local_addr()?;
    let listening = format!("Server listening at http://{address}");
    ctx.logger.log(Level::Info, &listening, Value::Null);
    serve_connections(listener, app, shutdown, header_timeout).await;
    match Arc::try_unwrap(ctx) {
        Ok(ctx) => close_db(ctx.db),
        // 연결은 모두 끝났으니 핸들러가 띄운 작업(데스크톱은 기한 안에 끝나지 않은 LAN 리스너도)만 붙잡고 있을 수 있다.
        // 닫지 않고 통계만 갱신하되, 커밋된 것을 먼저 DB 파일로 옮긴다. 통계 갱신도 WAL 에 쓰므로 끝에 한 번 더 비운다
        // (프로세스가 곧 끝난다)
        Err(ctx) => {
            ctx.logger.log(Level::Warn, DB_STILL_IN_USE, Value::Null);
            Ok(ctx.db.lock().execute_batch(
                "PRAGMA wal_checkpoint(TRUNCATE); PRAGMA optimize; PRAGMA wal_checkpoint(TRUNCATE)",
            )?)
        }
    }
}

/// accept 루프 (Node http 서버 + Fastify close). 종료 신호가 오면 새 연결을 받지 않고, 쉬는 연결은 바로,
/// 요청을 처리 중인 연결은 그 응답 뒤에 닫는다. 헤더를 끝내지 않는 연결은 `header_timeout` 이 끊으므로 기다림에 끝이 있다.
/// 연결 작업이 모두 끝나 앱 사본을 놓은 뒤에 돌아온다 (그래야 DB 를 닫을 수 있다). 데스크톱 LAN 리스너도 이것으로 서빙한다
pub(crate) async fn serve_connections(
    mut listener: TcpListener,
    app: Router,
    shutdown: impl Future<Output = ()>,
    header_timeout: Duration,
) {
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(header_timeout)
        .max_header_size(MAX_HEADER_BYTES)
        .max_headers(MAX_HEADERS);
    // 보내는 쪽을 버리면 연결 작업마다 graceful shutdown 을 건다
    let (stop, stopping) = watch::channel(());
    let mut connections = JoinSet::new();
    tokio::pin!(shutdown);
    loop {
        // axum 의 accept: 연결 하나의 오류는 넘기고, 파일 수 한도 같은 오류는 1초 쉬고 다시 받는다
        let (stream, remote) = tokio::select! {
            accepted = Listener::accept(&mut listener) => accepted,
            // 끝난 연결 작업은 바로 거둔다 (JoinSet 에 쌓이지 않게)
            Some(_) = connections.join_next() => continue,
            () = &mut shutdown => break,
        };
        let service = app.clone().layer(Extension(ConnectInfo(remote)));
        let conn =
            builder.serve_connection(TokioIo::new(stream), TowerToHyperService::new(service));
        let mut stopping = stopping.clone();
        connections.spawn(async move {
            tokio::pin!(conn);
            tokio::select! {
                _ = conn.as_mut() => return,
                _ = stopping.changed() => conn.as_mut().graceful_shutdown(),
            }
            // 헤더 시간 초과·끊긴 연결은 Fastify 처럼 기록하지 않는다 (trace 수준)
            let _ = conn.await;
        });
    }
    drop(listener);
    drop(stop);
    while connections.join_next().await.is_some() {}
}

/// SIGINT·SIGTERM 을 기다린다. 처리기는 listen 전에 걸고, 걸지 못하면 기동하지 않는다
#[cfg(unix)]
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

/// shortcut: unix 가 아니면 Ctrl-C 만 기다리고 처리기를 걸지 못하면 바로 멈춘다, 데스크톱판이 Windows 를 지원할 때 다시 본다
#[cfg(not(unix))]
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}

/// pino level 숫자
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info = 30,
    Warn = 40,
    Error = 50,
}

/// pino redact 자리 (app.ts:60). 지금은 헤더·본문을 찍는 곳이 없지만 찍게 되어도 값이 남지 않게 한다
const REDACT: [[&str; 3]; 3] = [
    ["req", "headers", "cookie"],
    ["req", "body", "password"],
    ["req", "body", "passphrase"],
];

/// JSON 로그를 한 줄씩 쓴다. 줄마다 `level`·`time`(epoch ms)·`pid`·`hostname`·`msg` 가 있다.
/// 쓰는 대상은 인자로 받는다: 서버판은 stdout, 데스크톱판은 `<데이터 폴더>/logs/` 파일, 테스트는 `io::sink()`
pub struct Logger {
    out: Mutex<Box<dyn Write + Send>>,
    pid: u32,
    hostname: String,
}

impl Logger {
    pub fn new(out: impl Write + Send + 'static) -> Self {
        Self {
            out: Mutex::new(Box::new(out)),
            pid: std::process::id(),
            // os.hostname() 이 실패하는 일은 드물다. 그때는 빈 문자열을 남긴다
            hostname: hostname::get()
                .map(|h| h.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    /// `fields`(JSON 객체: reqId·req·res·err 등)는 `msg` 앞에 들어간다. 객체가 아니면 싣지 않는다
    pub fn log(&self, level: Level, msg: &str, fields: Value) {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let mut line = Map::new();
        line.insert("level".into(), (level as u8).into());
        line.insert("time".into(), time.into());
        line.insert("pid".into(), self.pid.into());
        line.insert("hostname".into(), self.hostname.as_str().into());
        if let Value::Object(fields) = fields {
            line.extend(fields);
        }
        line.insert("msg".into(), msg.into());
        let mut line = Value::Object(line);
        for [a, b, c] in REDACT {
            if let Some(v) = line
                .get_mut(a)
                .and_then(|v| v.get_mut(b))
                .and_then(|v| v.get_mut(c))
            {
                *v = "[Redacted]".into();
            }
        }
        let mut text = line.to_string();
        text.push('\n');
        let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
        // 로그를 쓰지 못한 것으로 요청을 실패시키지 않는다
        let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    }
}

/// Fastify 기본 요청 ID: `req-` + 1 부터 센 순번의 36진수. 2^31-1 다음은 0 이다 (fastify/lib/req-id-gen-factory.js).
/// 들어온 request-id 헤더는 보지 않는다. 앱마다 하나를 둔다 (Fastify 인스턴스마다 따로 센다)
#[derive(Debug, Default)]
pub struct RequestIds(AtomicU32);

impl RequestIds {
    pub fn next_id(&self) -> String {
        // fetch_add 는 2^32 에서 돌아가고, 2^31 로 나눈 나머지는 Fastify 의 `(n + 1) & 0x7fffffff` 와 같다
        let n = self.0.fetch_add(1, Ordering::Relaxed).wrapping_add(1) & 0x7FFF_FFFF;
        format!("req-{}", to_base36(n))
    }
}

/// JS `n.toString(36)` (소문자)
fn to_base36(mut n: u32) -> String {
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit(n % 36, 36).unwrap_or('0'));
        n /= 36;
        if n == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    /// 로그 줄을 모으는 쓰기 대상
    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl Write for Buf {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Buf {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }

        fn lines(&self) -> Vec<Value> {
            self.text()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    #[test]
    fn log_lines_are_one_json_object_per_line_with_pino_fields() {
        let buf = Buf::default();
        let logger = Logger::new(buf.clone());
        logger.log(
            Level::Info,
            "incoming request",
            json!({"reqId": "req-1", "req": {"method": "GET", "url": "/api/auth/me"}}),
        );
        logger.log(Level::Warn, "ALTER 안전망", json!({"requestId": "req-2"}));
        logger.log(
            Level::Error,
            "처리되지 않은 오류",
            json!({"reqId": "req-3", "err": {"type": "Error", "message": "boom", "stack": "Error: boom"}}),
        );
        let text = buf.text();
        assert!(text.ends_with('\n'));
        let lines = buf.lines();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines
                .iter()
                .map(|line| line["level"].clone())
                .collect::<Vec<_>>(),
            [30, 40, 50]
        );
        let first = &lines[0];
        assert_eq!(first["msg"], "incoming request");
        assert_eq!(first["reqId"], "req-1");
        assert_eq!(
            first["req"],
            json!({"method": "GET", "url": "/api/auth/me"})
        );
        assert_eq!(first["pid"], std::process::id());
        assert!(first["hostname"].is_string());
        assert!(
            first["time"]
                .as_u64()
                .is_some_and(|ms| ms > 1_700_000_000_000)
        );
        assert_eq!(lines[2]["err"]["message"], "boom");
    }

    #[test]
    fn log_redacts_cookie_password_and_passphrase_like_pino() {
        let buf = Buf::default();
        Logger::new(buf.clone()).log(
            Level::Info,
            "incoming request",
            json!({"req": {
                "headers": {"cookie": "tdm_session=secret-token", "host": "localhost"},
                "body": {"username": "kim", "password": "secret-pw", "passphrase": "secret-pp"},
            }}),
        );
        assert!(!buf.text().contains("secret"));
        let req = &buf.lines()[0]["req"];
        assert_eq!(
            req["headers"],
            json!({"cookie": "[Redacted]", "host": "localhost"})
        );
        assert_eq!(
            req["body"],
            json!({"username": "kim", "password": "[Redacted]", "passphrase": "[Redacted]"})
        );
    }

    #[test]
    fn request_ids_count_from_one_in_base36_and_wrap_like_fastify() {
        let ids = RequestIds::default();
        assert_eq!(ids.next_id(), "req-1");
        assert_eq!(ids.next_id(), "req-2");
        assert_eq!(RequestIds(AtomicU32::new(35)).next_id(), "req-10");
        assert_eq!(RequestIds(AtomicU32::new(69)).next_id(), "req-1y");
        // 2^31-1 다음은 0 이다 (`(n + 1) & 0x7fffffff`)
        let ids = RequestIds(AtomicU32::new(0x7FFF_FFFE));
        assert_eq!(ids.next_id(), "req-zik0zj");
        assert_eq!(ids.next_id(), "req-0");
        assert_eq!(ids.next_id(), "req-1");
    }
}
