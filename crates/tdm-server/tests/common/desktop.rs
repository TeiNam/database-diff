//! 데스크톱 모드 시험 도우미 (3단계 계획 Task 2): 메모리 DB 에 로컬 사용자를 두고 로컬·LAN 라우터를 만든다.
//! 로컬 라우터는 oneshot 이라 포트를 열지 않는다(Host 검사에만 [`LOCAL_PORT`] 를 쓴다). LAN 은 127.0.0.1 에만 연다
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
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
/// 뒤에서 도는 일(포트 닫힘·세션 정리)과 교착 시험을 기다리는 한도
const WAIT: Duration = Duration::from_secs(10);

/// `on_lan_change` 가 기록한 뒤 부르는 것. 시험이 상태를 만든 뒤에 건다 (콜백 안에서 DesktopState 를 다시 부르는 시험)
pub type Hook = Arc<dyn Fn(LanStatus) + Send + Sync>;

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
    /// `on_lan_change` 가 기록한 뒤 부르는 것 ([`Hook`])
    pub hook: Arc<Mutex<Option<Hook>>>,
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
    let hook: Arc<Mutex<Option<Hook>>> = Arc::default();
    let (seen, react) = (Arc::clone(&changes), Arc::clone(&hook));
    let on_lan_change = move |status: LanStatus| {
        seen.lock().unwrap().push(status);
        // 꺼내서 잠금 밖에서 부른다 (그 안에서 알림이 다시 와도 이 잠금에 막히지 않게)
        let hook = react.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(status);
        }
    };
    let state = Arc::new(DesktopState::new(
        LOCAL_PORT,
        local_id,
        dir.path().join("desktop.json"),
        DesktopConfig::default(),
        LOOPBACK,
        Arc::new(on_lan_change),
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
        hook,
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

/// `done` 이 참이 될 때까지 기다린다 (뒤에서 도는 LAN 작업). [`WAIT`] 을 넘기면 `what` 으로 실패한다
pub async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done().await {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 멈춘 LAN 리스너가 포트를 닫을 때까지 기다린다 (stop 은 끝을 기다리지 않는다)
pub async fn wait_closed(port: u16) {
    let what = format!("포트 {port} 이 닫히지 않았다");
    wait_until(&what, async || !accepts(port).await).await;
}

/// 127.0.0.1:port 에 연 소켓 (읽기에 한도를 둔다). 작은 요청은 서버 작업을 기다리지 않고 바로 써진다
pub fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect((LOOPBACK, port)).expect("연결");
    stream.set_read_timeout(Some(WAIT)).expect("시간 제한");
    stream
}

/// 서버가 닫을 때까지 받은 것 (서버 작업이 시험 런타임에서 돌도록 읽기는 따로 스레드에서 한다)
pub async fn read_all(mut stream: TcpStream) -> String {
    tokio::task::spawn_blocking(move || {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).expect("받기");
        String::from_utf8_lossy(&bytes).into_owned()
    })
    .await
    .expect("받기")
}

/// 실제 소켓으로 요청 하나를 보내고 서버가 닫을 때까지 받은 것
pub async fn http(port: u16, request: String) -> String {
    let mut stream = connect(port);
    stream.write_all(request.as_bytes()).expect("보내기");
    read_all(stream).await
}

/// 교착하면 매달리지 않고 실패하는 시험: 따로 스레드의 런타임에서 돌리고 [`WAIT`] 까지만 기다린다
/// (시험 런타임에서 돌리면 교착한 스레드가 시간 제한까지 함께 멈춘다)
pub fn within_deadline<F, Fut>(test: F)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = ()>,
{
    let (done, finished) = mpsc::channel();
    let worker = thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("런타임");
        runtime.block_on(test());
        let _ = done.send(());
    });
    if let Err(RecvTimeoutError::Timeout) = finished.recv_timeout(WAIT) {
        panic!("{WAIT:?} 안에 끝나지 않았다 (교착)");
    }
    if let Err(panic) = worker.join() {
        std::panic::resume_unwind(panic);
    }
}
