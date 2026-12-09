//! 데스크톱 모드 시험 도우미 (3단계 계획 Task 2): 메모리 DB 에 로컬 사용자를 두고 로컬·LAN 라우터를 만든다.
//! 로컬 라우터는 oneshot 이라 포트를 열지 않는다(Host 검사에만 [`LOCAL_PORT`] 를 쓴다). LAN 은 127.0.0.1 에만 연다
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use serde_json::Value;
use tdm_server::app::{AppContext, Listener, build_app_for};
use tdm_server::config::Config;
use tdm_server::db::connection::open_db;
use tdm_server::desktop::config_file::DesktopConfig;
use tdm_server::desktop::local_user::ensure_local_user;
use tdm_server::desktop::{DesktopState, LanStatus};
use tdm_server::server::Logger;
use tempfile::TempDir;

use super::{Buf, Inject, Res, TestApp, inject, test_config};

/// 로컬 리스너 포트 (Host 검사에만 쓴다)
pub const LOCAL_PORT: u16 = 47_123;
/// 시험이 LAN 을 여는 주소. 0.0.0.0 은 열지 않는다
pub const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
/// 포트가 닫히기를 기다리는 한도
const CLOSE_WAIT: Duration = Duration::from_secs(10);

/// 데스크톱 앱 하나: 로컬·LAN 라우터와 상태
pub struct Desktop {
    /// LAN 라우터 (`seed_user`·`login`·`count` 는 LAN 에서 한다)
    pub lan: TestApp,
    pub local: Router,
    pub state: Arc<DesktopState>,
    pub local_id: i64,
    /// 실행 토큰 (`launch_url` 의 쿼리)
    pub token: String,
    /// `on_lan_change` 가 받은 것
    pub changes: Arc<Mutex<Vec<LanStatus>>>,
    pub log: Buf,
    pub dir: TempDir,
}

/// TEST_CONFIG 의 데스크톱 앱. 로컬 사용자는 `desktop` 이다
pub fn desktop() -> Desktop {
    desktop_with(test_config())
}

pub fn desktop_with(config: Config) -> Desktop {
    let dir = tempfile::tempdir().expect("임시 폴더");
    let log = Buf::default();
    let db = open_db(":memory:").expect("메모리 DB");
    let local_id = ensure_local_user(&db.lock(), None).expect("로컬 사용자");
    let ctx = Arc::new(AppContext::new(db, config, Logger::new(log.clone())));
    let changes = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&changes);
    let state = Arc::new(DesktopState::new(
        LOCAL_PORT,
        local_id,
        dir.path().join("desktop.json"),
        DesktopConfig::default(),
        LOOPBACK,
        Arc::new(move |status| seen.lock().unwrap().push(status)),
    ));
    let local = build_app_for(Arc::clone(&ctx), Listener::DesktopLocal(Arc::clone(&state)))
        .expect("로컬 앱");
    let lan =
        build_app_for(Arc::clone(&ctx), Listener::DesktopLan(Arc::clone(&state))).expect("LAN 앱");
    let url = state.launch_url();
    let token = url.split_once("?token=").expect("토큰").1.to_owned();
    Desktop {
        lan: TestApp { app: lan, ctx },
        local,
        state,
        local_id,
        token,
        changes,
        log,
        dir,
    }
}

impl Desktop {
    /// 창이 쓰는 `Host`
    pub fn host(&self) -> String {
        format!("127.0.0.1:{LOCAL_PORT}")
    }

    /// 실행 토큰 쿠키 (`tdm_desktop=<토큰>`)
    pub fn cookie(&self) -> String {
        format!("tdm_desktop={}", self.token)
    }

    /// 창의 요청: 로컬 Host, 실행 토큰 쿠키, CSRF 헤더
    pub fn local(&self, method: &str, uri: &str) -> Inject {
        inject(&self.local, method, uri)
            .header("host", self.host())
            .cookie(&self.cookie())
            .csrf()
    }

    /// `launch_url` 의 경로와 쿼리
    pub fn launch_path(&self) -> String {
        let url = self.state.launch_url();
        let prefix = format!("http://127.0.0.1:{LOCAL_PORT}");
        url.strip_prefix(&prefix).expect("로컬 주소").to_owned()
    }

    pub async fn put_server(&self, body: Value) -> Res {
        self.local("PUT", "/api/desktop/server")
            .json(body)
            .send()
            .await
    }

    pub async fn server(&self) -> Value {
        self.local("GET", "/api/desktop/server").send().await.json()
    }

    pub fn changes(&self) -> Vec<LanStatus> {
        self.changes.lock().unwrap().clone()
    }

    pub fn config_path(&self) -> PathBuf {
        self.dir.path().join("desktop.json")
    }

    /// 저장된 desktop.json (없으면 None)
    pub fn saved(&self) -> Option<Value> {
        let text = fs::read_to_string(self.config_path()).ok()?;
        Some(serde_json::from_str(&text).expect("desktop.json 은 JSON 이다"))
    }

    pub fn sessions(&self) -> i64 {
        self.lan.count("SELECT COUNT(*) FROM sessions")
    }
}

/// 지금 비어 있는 127.0.0.1 포트 (열었다 바로 닫는다)
pub fn free_port() -> u16 {
    let listener = TcpListener::bind((LOOPBACK, 0)).expect("빈 포트");
    listener.local_addr().expect("주소").port()
}

/// 127.0.0.1:port 에 연결할 수 있는지
pub async fn accepts(port: u16) -> bool {
    tokio::net::TcpStream::connect((LOOPBACK, port))
        .await
        .is_ok()
}

/// 멈춘 LAN 리스너가 포트를 닫을 때까지 기다린다 (stop 은 끝을 기다리지 않는다)
pub async fn wait_closed(port: u16) {
    let deadline = Instant::now() + CLOSE_WAIT;
    while accepts(port).await {
        assert!(Instant::now() < deadline, "포트 {port} 이 닫히지 않았다");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 실제 소켓으로 요청 하나를 보내고 서버가 닫을 때까지 받은 것 (서버 작업은 시험 런타임에서 돈다)
pub async fn http(port: u16, request: String) -> String {
    tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect((LOOPBACK, port)).expect("연결");
        stream
            .set_read_timeout(Some(CLOSE_WAIT))
            .expect("시간 제한");
        stream.write_all(request.as_bytes()).expect("보내기");
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).expect("받기");
        String::from_utf8_lossy(&bytes).into_owned()
    })
    .await
    .expect("요청")
}
