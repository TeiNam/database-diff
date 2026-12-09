//! 데스크톱 LAN 리스너 (3단계 계획 Task 2, 설계 §6.3·판정 D14): 서버판과 같은 로그인이고 admin 은 로그인할 수 없다.
//! `/api/desktop/*` 가 없고 실행 토큰·로컬 사용자를 쓰지 않는다. 쿠키 Secure·HSTS·upgrade-insecure-requests·TRUST_PROXY 는 끈다.
//! 실제 소켓은 127.0.0.1 에만 연다
mod common;

use std::fs;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use common::desktop::{
    LOCAL_PORT, LOOPBACK, connect, desktop, desktop_with, free_port, http, read_all, wait_closed,
    wait_until,
};
use common::{Buf, PASSWORD, test_app, test_config};
use serde_json::{Value, json};
use tdm_server::app::{ApiError, AppContext, Listener, build_app_for};
use tdm_server::auth::password::dummy_hash;
use tdm_server::auth::session::create_session;
use tdm_server::config::{Config, TrustProxy};
use tdm_server::db::connection::{DbError, open_db};
use tdm_server::desktop::config_file::DesktopConfig;
use tdm_server::desktop::lan::LanServer;
use tdm_server::desktop::local_user::ensure_local_user;
use tdm_server::desktop::{DesktopState, LanStatus};
use tdm_server::limits::HEADER_READ_TIMEOUT;
use tdm_server::routes::auth::login_user;
use tdm_server::server::{Logger, run};
use tdm_server::time::now_ms;
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const LOGIN_FAILED: &str = "사용자명 또는 비밀번호가 올바르지 않습니다";
/// 앱 종료 시험에서 끝나지 않을 LAN 작업을 기다리는 한도 (셸은 `LAN_EXIT_WAIT` 4 s)
const SHORT: Duration = Duration::from_millis(300);
/// 끝나야 하는 일을 기다리는 한도
const GENEROUS: Duration = Duration::from_secs(10);
const ME: &[u8] = b"GET /api/auth/me HTTP/1.1\r\nHost: t\r\n\r\n";

/// Host 를 로컬 리스너로 속이고 실행 토큰 쿠키를 보내도 LAN 에서는 익명이다
#[tokio::test]
async fn spoofed_local_host_and_launch_cookie_stay_anonymous() {
    let d = desktop();
    for uri in ["/api/auth/me", "/api/users"] {
        let res = d
            .lan
            .inject("GET", uri)
            .header("host", format!("127.0.0.1:{LOCAL_PORT}"))
            .cookie(&d.cookie())
            .send()
            .await;
        assert_eq!(
            (res.status, res.json()),
            (401, json!({"error": "로그인이 필요합니다"})),
            "{uri}"
        );
    }
}

/// LAN 에는 `/api/desktop/*` 가 없다 (창을 여는 주소도 없다)
#[tokio::test]
async fn lan_has_no_desktop_api() {
    let d = desktop();
    for (method, uri) in [
        ("GET", "/api/desktop/server".to_owned()),
        ("PUT", "/api/desktop/server".to_owned()),
        ("GET", d.launch_path()),
    ] {
        let res = d
            .lan
            .inject(method, &uri)
            .header("host", format!("127.0.0.1:{LOCAL_PORT}"))
            .cookie(&d.cookie())
            .csrf()
            .json(json!({"on": true, "port": free_port()}))
            .send()
            .await;
        assert_eq!(
            (res.status, res.json()),
            (404, json!({"error": "요청한 경로를 찾을 수 없습니다"})),
            "{method} {uri}"
        );
        assert!(res.set_cookies().is_empty(), "{method} {uri}");
    }
    assert!(!d.state.lan_status().on);
}

/// admin 은 비밀번호가 맞아도 틀린 계정과 같은 401 이다. 로컬 사용자도 로그인할 수 없다(dummy 비밀번호로도). dba·viewer 는 된다
#[tokio::test]
async fn admins_and_the_local_user_cannot_log_in_on_lan() {
    let d = desktop();
    d.lan.seed_user("boss", "admin");
    d.lan.seed_user("dba", "dba");
    d.lan.seed_user("viewer", "viewer");
    let login = |username: &str, password: &str| {
        d.lan
            .inject("POST", "/api/auth/login")
            .csrf()
            .json(json!({"username": username, "password": password}))
            .send()
    };
    let wrong = login("dba", "wrong-password-123").await;
    assert_eq!(
        (wrong.status, wrong.json()),
        (401, json!({"error": LOGIN_FAILED}))
    );
    for (username, password) in [
        ("boss", PASSWORD),
        ("desktop", PASSWORD),
        ("desktop", "dummy-password-for-timing"),
    ] {
        let res = login(username, password).await;
        assert_eq!((res.status, res.json()), (401, wrong.json()), "{username}");
        assert!(res.set_cookies().is_empty(), "{username}");
    }
    assert_eq!(d.sessions(), 0);
    d.lan.login("dba").await;
    d.lan.login("viewer").await;
    assert_eq!(d.sessions(), 2);
}

/// 로컬 사용자는 없는 사용자처럼 dummy 해시와 비교한다: 로그인할 수 없고 검증 시간도 같다 (판정 D13·D14)
#[tokio::test]
async fn the_local_user_is_verified_against_the_dummy_hash() {
    let d = desktop();
    let seen = Arc::new(Mutex::new(None));
    let record = Arc::clone(&seen);
    let result = login_user(
        &d.lan.ctx,
        "desktop",
        PASSWORD,
        move |_password, stored| async move {
            *record.lock().unwrap() = Some(stored);
            Ok(true)
        },
    )
    .await;
    assert!(
        matches!(&result, Err(ApiError::App(e)) if e.status == StatusCode::UNAUTHORIZED),
        "{result:?}"
    );
    assert_eq!(seen.lock().unwrap().as_deref(), Some(dummy_hash()));
    assert_eq!(d.sessions(), 0);
}

/// LAN 은 설정과 상관없이 HTTP 다: 쿠키 Secure·HSTS·upgrade-insecure-requests 가 없고 X-Forwarded-For 를 믿지 않는다.
/// 로컬 리스너의 헤더도 같다
#[tokio::test]
async fn lan_is_plain_http_whatever_the_config_says() {
    let d = desktop_with(Config {
        cookie_secure: true,
        trust_proxy: TrustProxy::All,
        ..test_config()
    });
    d.lan.seed_user("dba", "dba");
    let res = d
        .lan
        .inject("POST", "/api/auth/login")
        .csrf()
        .header("x-forwarded-for", "203.0.113.9")
        .json(json!({"username": "dba", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(res.status, 200, "{}", res.text());
    let attributes = res.cookie_attributes("tdm_session").expect("세션 쿠키");
    assert!(!attributes.iter().any(|(name, _)| name == "secure"));
    let local = d.local("GET", "/api/auth/me").send().await;
    for headers in [&res, &local] {
        assert!(headers.header("strict-transport-security").is_none());
        let csp = headers.header("content-security-policy").expect("CSP");
        assert!(!csp.contains("upgrade-insecure-requests"), "{csp}");
    }
    let log = d.log.text();
    assert!(log.contains(r#""remoteAddress":"127.0.0.1""#), "{log}");
    assert!(!log.contains("203.0.113.9"), "{log}");
}

/// me 에는 desktop 키가 아예 없다 (LAN·서버판)
#[tokio::test]
async fn me_has_no_desktop_key_on_lan_or_the_server_edition() {
    let d = desktop();
    let id = d.lan.seed_user("dba", "dba");
    let cookie = d.lan.login("dba").await;
    let me = d
        .lan
        .inject("GET", "/api/auth/me")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(
        me.json(),
        json!({"id": id, "username": "dba", "role": "dba"})
    );
    let t = test_app();
    t.seed_user("kim", "admin");
    let cookie = t.login("kim").await;
    let me = t.inject("GET", "/api/auth/me").cookie(&cookie).send().await;
    assert_eq!(
        me.json(),
        json!({"id": 1, "username": "kim", "role": "admin"})
    );
}

/// LAN 에는 admin 신원이 없다: admin(로컬 사용자 포함)의 세션이 있어도 익명이다
#[tokio::test]
async fn admin_sessions_are_anonymous_on_lan() {
    let d = desktop();
    let boss = d.lan.seed_user("boss", "admin");
    let ttl = d.lan.ctx.session_ttl_ms();
    for id in [boss, d.local_id] {
        let token = create_session(&d.lan.ctx.db.lock(), id, ttl, now_ms()).unwrap();
        let res = d
            .lan
            .inject("GET", "/api/auth/me")
            .cookie(&format!("tdm_session={token}"))
            .send()
            .await;
        assert_eq!(res.status, 401, "{id}");
    }
}

/// `LanServer` 를 127.0.0.1 의 빈 포트로 켰다 끄면 그 포트에 연결할 수 없다
#[tokio::test]
async fn stopped_lan_server_closes_its_port() {
    let d = desktop();
    let server = LanServer::start(Arc::clone(&d.lan.ctx), Arc::clone(&d.state), LOOPBACK, 0)
        .expect("LAN 리스너");
    let port = server.port();
    assert_ne!(port, 0);
    let response = http(
        port,
        "GET /api/auth/me HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n".to_owned(),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 401 "), "{response}");
    server.stop();
    wait_closed(port).await;
}

/// 켰다(PUT) 실제 소켓으로 로그인한 뒤 끄면 포트가 닫히고 세션 수가 0이다
#[tokio::test]
async fn turning_lan_off_closes_the_port_and_leaves_no_session() {
    let d = desktop();
    d.lan.seed_user("dba", "dba");
    let port = free_port();
    assert_eq!(
        d.put_server(json!({"on": true, "port": port})).await.status,
        200
    );
    let body = json!({"username": "dba", "password": PASSWORD}).to_string();
    let request = format!(
        "POST /api/auth/login HTTP/1.1\r\nHost: 192.0.2.1:{port}\r\nX-Requested-With: tdm\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let response = http(port, request).await;
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    assert!(
        response
            .to_ascii_lowercase()
            .contains("set-cookie: tdm_session="),
        "{response}"
    );
    assert_eq!(d.sessions(), 1);
    let res = d.put_server(json!({"on": false})).await;
    assert_eq!(
        res.json(),
        json!({"on": false, "port": port, "addresses": []})
    );
    wait_closed(port).await;
    assert_eq!(d.sessions(), 0);
    assert_eq!(
        d.changes(),
        [LanStatus { on: true, port }, LanStatus { on: false, port },]
    );
    let me: Value = d.local("GET", "/api/auth/me").send().await.json();
    assert_eq!(me["desktop"], json!({"lanOn": false}));
}

/// 끄는 순간 처리 중이던 로그인은 끈 뒤에 세션을 만든다. 멈춘 리스너가 연결을 모두 끝내면 LAN 이 꺼져 있으니 그 세션도 지운다
#[tokio::test]
async fn a_login_in_flight_when_lan_turns_off_leaves_no_session() {
    let d = desktop();
    d.lan.seed_user("dba", "dba");
    let port = free_port();
    assert_eq!(
        d.put_server(json!({"on": true, "port": port})).await.status,
        200
    );
    let body = json!({"username": "dba", "password": PASSWORD}).to_string();
    let head = format!(
        "POST /api/auth/login HTTP/1.1\r\nHost: t\r\nX-Requested-With: tdm\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    // 머리만 보낸다. 요청 기록이 남으면 서버는 본문을 기다리는 중이다
    let mut stream = connect(port);
    stream.write_all(head.as_bytes()).unwrap();
    let arrived = r#""url":"/api/auth/login""#;
    wait_until("로그인 요청이 닿지 않았다", async || {
        d.log.text().contains(arrived)
    })
    .await;
    assert_eq!(d.put_server(json!({"on": false})).await.status, 200);
    assert_eq!(d.sessions(), 0);
    stream.write_all(body.as_bytes()).unwrap();
    let response = read_all(stream).await;
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    wait_until("끈 뒤에 만든 세션이 남았다", async || {
        d.sessions() == 0
    })
    .await;
}

/// 앱 종료 시험의 앱: 파일 DB, 실제 소켓의 로컬 서버(`server::run`), 켠 LAN.
/// 시험은 셸처럼 앱 상태를 Weak 으로만 쥔다 (쥐고 있으면 로컬 서버가 DB 를 닫지 못한다)
struct Quitting {
    ctx: Weak<AppContext>,
    state: Arc<DesktopState>,
    lan_port: u16,
    stop_local: oneshot::Sender<()>,
    local: JoinHandle<Result<(), DbError>>,
    log: Buf,
    dir: TempDir,
}

async fn quitting() -> Quitting {
    let dir = tempfile::tempdir().unwrap();
    let db = open_db(dir.path().join("tdm.db")).unwrap();
    let local_id = ensure_local_user(&db.lock(), None).unwrap();
    let log = Buf::default();
    let ctx = Arc::new(AppContext::new(db, test_config(), Logger::new(log.clone())));
    let state = Arc::new(DesktopState::new(
        LOCAL_PORT,
        local_id,
        dir.path().join("desktop.json"),
        DesktopConfig::default(),
        LOOPBACK,
        Arc::new(|_| {}),
    ));
    let app = build_app_for(Arc::clone(&ctx), Listener::DesktopLocal(Arc::clone(&state))).unwrap();
    let listener = tokio::net::TcpListener::bind((LOOPBACK, 0)).await.unwrap();
    state.start_lan(&ctx, Some(free_port())).unwrap();
    let lan_port = state.lan_status().port;
    let (stop_local, stopped) = oneshot::channel::<()>();
    let shutdown = async move {
        let _ = stopped.await;
    };
    let weak = Arc::downgrade(&ctx);
    let local = tokio::spawn(run(ctx, app, listener, shutdown, HEADER_READ_TIMEOUT));
    Quitting {
        ctx: weak,
        state,
        lan_port,
        stop_local,
        local,
        log,
        dir,
    }
}

/// 종료 순서를 마친 뒤
struct Quit {
    /// LAN 작업이 기한 안에 끝났는지
    lan_closed: bool,
    log: String,
    /// `server::run` 이 끝난 뒤 `tdm.db-wal` 의 크기 (없으면 None)
    wal: Option<u64>,
}

fn wal_len(dir: &TempDir) -> Option<u64> {
    fs::metadata(dir.path().join("tdm.db-wal"))
        .ok()
        .map(|meta| meta.len())
}

impl Quitting {
    /// 셸의 종료 순서 (apps/desktop `Shell::shutdown`): LAN 을 끄고 세션을 지운 뒤 LAN 작업을 `lan_wait` 까지 기다리고,
    /// 로컬 서버를 멈춘다. 셸처럼 런타임 밖(blocking 스레드)에서 기다린다. 시험은 `server::run` 이 끝날 때까지 기다린다
    async fn quit(self, lan_wait: Duration) -> Quit {
        let Quitting {
            ctx,
            state,
            stop_local,
            local,
            log,
            dir,
            ..
        } = self;
        let lan_closed = tokio::task::spawn_blocking(move || {
            state.stop_lan(&ctx.upgrade().expect("앱 상태").db).unwrap();
            // 셸처럼 기한은 stop_lan 뒤부터 잰다
            state.wait_lan_closed(Instant::now() + lan_wait)
        })
        .await
        .unwrap();
        stop_local.send(()).unwrap();
        tokio::time::timeout(GENEROUS, local)
            .await
            .expect("로컬 서버가 끝나지 않았다")
            .unwrap()
            .unwrap();
        Quit {
            lan_closed,
            log: log.text(),
            wal: wal_len(&dir),
        }
    }
}

/// LAN 을 켠 채 끝내면 LAN 작업이 앱 상태를 놓기를 기다리므로 로컬 서버가 DB 를 닫는다 (최종 리뷰 Important 1).
/// 첫 요청을 보내지 않은 연결과 응답 뒤 쉬는 keep-alive 연결은 멈출 때 hyper 가 바로 닫는다 (hyper 1.13.1 `Dispatcher::disable_keep_alive`)
#[tokio::test(flavor = "multi_thread")]
async fn quitting_with_lan_on_waits_for_the_lan_and_closes_the_db() {
    let q = quitting().await;
    let port = q.lan_port;
    let streams = tokio::task::spawn_blocking(move || {
        let silent = connect(port);
        // 뒤 연결이 응답을 받았으면 앞 연결도 받아들여졌다 (accept 는 들어온 순서다)
        let mut idle = connect(port);
        idle.write_all(ME).unwrap();
        let mut status = [0; 12];
        idle.read_exact(&mut status).unwrap();
        assert_eq!(&status, b"HTTP/1.1 401");
        (silent, idle)
    })
    .await
    .unwrap();
    let quit = q.quit(GENEROUS).await;
    assert!(quit.lan_closed);
    assert!(!quit.log.contains(r#""level":40"#), "{}", quit.log);
    // close_db 가 마지막 연결을 닫아 SQLite 가 WAL 을 지웠다
    assert_eq!(quit.wal, None);
    drop(streams);
}

/// LAN 요청이 끝나지 않아 LAN 작업이 기한을 넘겨도 WAL 이 비어 있다: 로컬 서버는 DB 를 닫지 못하지만 체크포인트를 한다
/// (최종 리뷰 Important 1). 본문을 기다리는 요청은 hyper 가 멈출 때 닫지 않는다
#[tokio::test(flavor = "multi_thread")]
async fn quitting_while_a_lan_request_is_unfinished_leaves_an_empty_wal() {
    let q = quitting().await;
    let mut stream = connect(q.lan_port);
    stream
        .write_all(b"POST /api/auth/login HTTP/1.1\r\nHost: t\r\nX-Requested-With: tdm\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n")
        .unwrap();
    // 요청 기록이 남으면 서버는 본문을 기다리는 중이다
    let arrived = r#""url":"/api/auth/login""#;
    wait_until("로그인 요청이 닿지 않았다", async || {
        q.log.text().contains(arrived)
    })
    .await;
    assert!(wal_len(&q.dir).is_some_and(|len| len > 0));
    let quit = q.quit(SHORT).await;
    assert!(!quit.lan_closed);
    // DB 를 닫지 못한 갈래 (DB_STILL_IN_USE)
    assert!(quit.log.contains(r#""level":40"#), "{}", quit.log);
    assert_eq!(quit.wal, Some(0), "WAL 이 남았다");
    drop(stream);
}
