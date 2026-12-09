//! 실제 소켓으로 띄운 서버 (server.ts listen·close, 정찰 §2.1 1단계·§2.13). 127.0.0.1 의 빈 포트만 쓴다.
//! 연결의 주소, 헤더 시간 제한과 keep-alive 유휴 제한, 헤더 한도, 멈춘 연결이 있어도 끝나는 종료와 DB 닫기를 본다
mod common;

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Buf, test_config};
use serde_json::Value;
use tdm_server::app::{AppContext, build_app};
use tdm_server::db::connection::{DbError, open_db};
use tdm_server::server::{Logger, run};
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// 시험용 헤더 시간 제한 (운영은 72초)
const SHORT: Duration = Duration::from_millis(300);
/// 이 안에 끝나지 않으면 실패로 본다
const GENEROUS: Duration = Duration::from_secs(10);
const ME: &[u8] = b"GET /api/auth/me HTTP/1.1\r\nHost: t\r\n";

/// 띄운 서버 하나
struct Live {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    server: JoinHandle<Result<(), DbError>>,
    log: Buf,
    dir: TempDir,
}

/// 파일 DB 로 앱을 만들고 `run` 을 띄운다
async fn live(header_timeout: Duration) -> Live {
    let dir = tempfile::tempdir().unwrap();
    let log = Buf::default();
    let db = open_db(dir.path().join("tdm.db")).unwrap();
    let ctx = Arc::new(AppContext::new(db, test_config(), Logger::new(log.clone())));
    let app = build_app(Arc::clone(&ctx)).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let shutdown = async {
        let _ = stopped.await;
    };
    let server = tokio::spawn(run(ctx, app, listener, shutdown, header_timeout));
    Live {
        address,
        stop,
        server,
        log,
        dir,
    }
}

impl Live {
    fn wal_exists(&self) -> bool {
        self.dir.path().join("tdm.db-wal").exists()
    }

    /// 종료 신호를 보내고 `run` 이 Ok 로 끝나기를 기다린다. DB 는 `close_db` 로 닫혀 있어야 한다
    /// (마지막 연결이 닫히면 SQLite 가 WAL 파일을 지운다. 닫지 못한 갈래는 level 40 경고를 쓴다). 로그 줄들을 준다
    async fn stop(self) -> Vec<Value> {
        self.stop.send(()).unwrap();
        let finished = tokio::time::timeout(GENEROUS, self.server).await;
        finished
            .expect("종료 신호 뒤 run 이 끝나지 않았다")
            .unwrap()
            .unwrap();
        assert!(
            !self.dir.path().join("tdm.db-wal").exists(),
            "DB 가 닫히지 않았다"
        );
        let lines: Vec<Value> = self
            .log
            .text()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(lines.iter().all(|line| line["level"] != 40), "{lines:?}");
        lines
    }
}

/// 블로킹 클라이언트로 연결해서 보낸다 (서버 작업은 테스트 런타임에서 돈다)
fn connect_and_send(address: SocketAddr, bytes: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(GENEROUS)).unwrap();
    stream.write_all(bytes).unwrap();
    stream
}

/// 서버가 닫을 때까지 읽는다(RST 도 닫힘이다). 받은 바이트, 첫 바이트를 받은 시각, 닫힌 시각
fn read_until_closed(stream: &mut TcpStream) -> (Vec<u8>, Option<Instant>, Instant) {
    let mut bytes = Vec::new();
    let mut first = None;
    let mut chunk = [0; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                first.get_or_insert_with(Instant::now);
                bytes.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("서버가 {GENEROUS:?} 안에 닫지 않았다: {e}"),
        }
    }
    (bytes, first, Instant::now())
}

/// 요청 하나를 보내고 서버가 닫을 때까지 받은 것
async fn exchange(address: SocketAddr, request: Vec<u8>) -> String {
    tokio::task::spawn_blocking(move || {
        let mut stream = connect_and_send(address, &request);
        String::from_utf8_lossy(&read_until_closed(&mut stream).0).into_owned()
    })
    .await
    .unwrap()
}

/// 연결의 주소가 remoteAddress 가 되고, 종료 신호면 요청을 마친 뒤 DB 를 닫는다
#[tokio::test]
async fn run_serves_a_socket_and_closes_the_db_on_shutdown() {
    let server = live(GENEROUS).await;
    let address = server.address;
    let (client_port, response) = tokio::task::spawn_blocking(move || {
        let mut stream = connect_and_send(
            address,
            b"GET /api/auth/me HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n",
        );
        let port = stream.local_addr().unwrap().port();
        (
            port,
            String::from_utf8_lossy(&read_until_closed(&mut stream).0).into_owned(),
        )
    })
    .await
    .unwrap();
    assert!(response.starts_with("HTTP/1.1 401 "), "{response}");
    assert!(server.wal_exists());
    let lines = server.stop().await;
    assert_eq!(
        lines[0]["msg"],
        format!("Server listening at http://{address}")
    );
    assert_eq!(lines[1]["req"]["remoteAddress"], "127.0.0.1");
    assert_eq!(lines[1]["req"]["remotePort"], client_port);
}

/// 헤더를 끝내지 않는 연결은 제한 시간 뒤 닫힌다. Node 는 408 JSON 을 쓰고 닫지만 hyper 는 쓰지 않고 닫는다(보고서 §5)
#[tokio::test(flavor = "multi_thread")]
async fn unfinished_headers_are_closed_after_the_limit_without_408() {
    let server = live(SHORT).await;
    let address = server.address;
    let (bytes, elapsed) = tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let mut stream = connect_and_send(address, ME);
        let (bytes, _, closed) = read_until_closed(&mut stream);
        (bytes, closed - started)
    })
    .await
    .unwrap();
    assert!(bytes.is_empty(), "{}", String::from_utf8_lossy(&bytes));
    assert!(elapsed >= SHORT, "{elapsed:?}");
    server.stop().await;
}

/// 응답 뒤 다음 요청 없이 쉬는 keep-alive 연결도 같은 제한 뒤 닫힌다 (Node keepAliveTimeout)
#[tokio::test(flavor = "multi_thread")]
async fn idle_keep_alive_connection_is_closed_after_the_limit() {
    let server = live(SHORT).await;
    let address = server.address;
    let (response, idle) = tokio::task::spawn_blocking(move || {
        let mut stream = connect_and_send(address, &[ME, b"\r\n"].concat());
        let (bytes, first, closed) = read_until_closed(&mut stream);
        let idle = closed - first.expect("응답");
        (String::from_utf8_lossy(&bytes).into_owned(), idle)
    })
    .await
    .unwrap();
    assert!(response.starts_with("HTTP/1.1 401 "), "{response}");
    assert!(!response.contains("connection: close"), "{response}");
    assert!(idle >= SHORT / 2, "{idle:?}");
    server.stop().await;
}

/// 헤더를 끝내지 않은 연결이 열려 있어도 종료 신호 뒤 run 이 끝나고 close_db 가 DB 를 닫는다.
/// multi-thread 런타임에서 연결 작업이 앱 사본을 늦게 놓는 경합이 없는지 여러 번 본다
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_waits_out_a_stalled_connection_and_closes_the_db() {
    for _ in 0..3 {
        let server = live(SHORT).await;
        let address = server.address;
        let streams = tokio::task::spawn_blocking(move || {
            let stalled = connect_and_send(address, ME);
            // 뒤 연결이 응답을 받았으면 앞 연결도 받아들여졌다 (accept 는 들어온 순서다)
            let mut idle = connect_and_send(address, &[ME, b"\r\n"].concat());
            let mut status = [0; 12];
            idle.read_exact(&mut status).unwrap();
            assert_eq!(&status, b"HTTP/1.1 401");
            (stalled, idle)
        })
        .await
        .unwrap();
        server.stop().await;
        drop(streams);
    }
}

/// 요청 줄과 헤더가 16 KiB 를 넘거나 헤더가 2000 줄을 넘으면 431 이다 (hyper 기본 100 줄 한도는 2000 으로 올렸다)
#[tokio::test(flavor = "multi_thread")]
async fn headers_over_16_kib_or_2000_lines_are_431() {
    let server = live(GENEROUS).await;
    let address = server.address;
    let request = |extra: &str| {
        format!("GET /api/auth/me HTTP/1.1\r\nHost: t\r\nConnection: close\r\n{extra}\r\n")
            .into_bytes()
    };
    let big = |len: usize| format!("x-big: {}\r\n", "a".repeat(len));
    let status = |response: String| response.get(..12).unwrap_or_default().to_owned();
    assert_eq!(
        status(exchange(address, request(&big(15 * 1024))).await),
        "HTTP/1.1 401"
    );
    assert_eq!(
        status(exchange(address, request(&big(16 * 1024))).await),
        "HTTP/1.1 431"
    );
    // Host·Connection 과 합쳐 2000 줄은 받고 2001 줄은 431 이다
    let lines = |count: usize| "a:\r\n".repeat(count);
    assert_eq!(
        status(exchange(address, request(&lines(1998))).await),
        "HTTP/1.1 401"
    );
    assert_eq!(
        status(exchange(address, request(&lines(1999))).await),
        "HTTP/1.1 431"
    );
    server.stop().await;
}
