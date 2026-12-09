//! Database Diff 데스크톱 앱 (3단계 계획 Task 4): `tdm-server` 를 프로세스 안에서 돌리는 Tauri 셸.
//! 셸은 데이터 폴더·창·트레이·앱 수명을 맡는다. 창은 로컬 리스너(127.0.0.1)만 열고, LAN 리스너는 사용자가 웹 화면에서 켤 때만 열린다
#![forbid(unsafe_code)]

mod menu;
mod tray;
mod update;
mod window;

use std::fmt::Display;
use std::fs;
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::{App, AppHandle, Manager, RunEvent};
use tdm_server::app::{AppContext, Listener, build_app_for};
use tdm_server::auth::password::dummy_hash;
use tdm_server::auth::session::delete_all_sessions;
use tdm_server::config::Config;
use tdm_server::db::connection::{Db, open_db};
use tdm_server::desktop::DesktopState;
use tdm_server::desktop::config_file::{self, DesktopConfig};
use tdm_server::desktop::lan::LAN_IP;
use tdm_server::desktop::local_user::ensure_local_user;
use tdm_server::limits::HEADER_READ_TIMEOUT;
use tdm_server::server::{self, Level, Logger};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tracing_appender::rolling::{RollingFileAppender, Rotation};

/// 남기는 로그 파일 수 (UTC 날짜마다 하나)
const LOG_FILES: usize = 7;
/// 앱이 끝날 때 기다리는 한도. LAN 작업이 앱 상태를 놓기를 먼저 기다리고, 남은 시간 동안 로컬 서버가 처리 중인 요청을
/// 마치고 DB 를 닫기를 기다린다
const EXIT_WAIT: Duration = Duration::from_secs(5);
/// 그 가운데 LAN 을 기다리는 몫. LAN 이 늦어도 로컬 서버가 체크포인트(`server::run`)를 마칠 시간을 남긴다
const LAN_EXIT_WAIT: Duration = Duration::from_secs(4);
const START_FAILED: &str = "앱을 시작하지 못했습니다";

/// 창이 닫히거나 트레이로 서버를 끈 뒤의 차례
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Next {
    /// 앱이 남는다 (트레이·Dock)
    Stay,
    /// 앱이 끝난다
    Exit,
}

/// 마지막 창이 닫힌 뒤 (`ExitRequested { code: None }`): 서버가 켜져 있으면 트레이에 남고, 꺼져 있으면 끝난다 (설계 §6.4)
pub(crate) fn after_window_closed(lan_on: bool) -> Next {
    if lan_on { Next::Stay } else { Next::Exit }
}

/// 셸이 Tauri 상태로 쥐는 것
struct Shell {
    /// 앱 상태. 주인은 로컬 서버 작업이다: 셸이 붙잡지 않아야 그 작업이 끝날 때 DB 를 닫을 수 있다 (`server::run`)
    ctx: Weak<AppContext>,
    state: Arc<DesktopState>,
    /// 끝낼 때 한 번 꺼낸다
    local: Mutex<Option<LocalServer>>,
    /// 창이 없을 때 "정보"를 눌렀다. 새 창이 다 불러온 뒤 한 번 알린다
    about_pending: AtomicBool,
    /// 시작할 때 찾은 새 데스크톱 버전 (X.Y.Z). 창을 새로 불러올 때마다 다시 알린다
    update: OnceLock<String>,
}

/// 떠 있는 로컬 리스너 서버
struct LocalServer {
    stop: oneshot::Sender<()>,
    /// 서버 작업이 끝나면 온다
    done: mpsc::Receiver<()>,
}

impl Shell {
    fn set_about_pending(&self) {
        self.about_pending.store(true, Ordering::Relaxed);
    }

    fn take_about_pending(&self) -> bool {
        self.about_pending.swap(false, Ordering::Relaxed)
    }

    fn set_update(&self, version: String) {
        let _ = self.update.set(version);
    }

    fn update(&self) -> Option<&str> {
        self.update.get().map(String::as_str)
    }

    /// LAN 끄기 (트레이 "서버 끄기"·앱 종료): 리스너를 멈추고 세션을 모두 지운다. 켜져 있었으면 트레이가 알림으로 사라진다
    fn stop_lan(&self) {
        let Some(ctx) = self.ctx.upgrade() else {
            return;
        };
        if let Err(e) = self.state.stop_lan(&ctx.db) {
            let fields = json!({"err": e.to_string()});
            ctx.logger
                .log(Level::Error, "LAN 을 끄며 세션을 지우지 못했습니다", fields);
        }
    }

    /// `RunEvent::Exit`: LAN 을 멈추고 세션을 지운 뒤, 멈춘 LAN 작업이 모두 앱 상태를 놓기를 기다렸다가 로컬 서버를 닫는다.
    /// 그래야 로컬 서버가 DB 를 닫는다. LAN 이 [`LAN_EXIT_WAIT`] 안에 끝나지 않으면 로컬 서버는 DB 를 닫지 못하고 WAL 을 체크포인트한다
    /// (최종 리뷰 Important 1)
    fn shutdown(&self) {
        self.stop_lan();
        // 기한은 stop_lan 뒤부터 잰다: stop_lan 은 DB 잠금(가져오기 등)을 기다릴 수 있고, 그 시간을 로컬 서버 몫에서 깎지 않는다
        let started = Instant::now();
        self.state.wait_lan_closed(started + LAN_EXIT_WAIT);
        let local = self
            .local
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(LocalServer { stop, done }) = local {
            let _ = stop.send(());
            // 한도를 넘으면 기다리지 않고 끝낸다. WAL 이라 커밋된 것은 남는다
            let _ =
                done.recv_timeout((started + EXIT_WAIT).saturating_duration_since(Instant::now()));
        }
    }
}

/// 앱을 띄운다. 이벤트 루프가 끝나면 프로세스도 끝난다
pub fn run() {
    let built = tauri::Builder::default()
        // 맨 먼저 등록한다 (플러그인 README). 둘째 실행은 이 앱의 창을 열고 끝난다
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            window::open_in_background(app);
        }))
        .menu(menu::build)
        // 메뉴 막대·트레이 메뉴 처리기는 여기서 한 번만 단다. TrayIconBuilder::on_menu_event 는 트레이를 만들 때마다 처리기를 더 쌓는다
        .on_menu_event(|app, event| match event.id().as_ref() {
            menu::ABOUT => menu::show_about(app),
            _ => tray::on_menu_event(app, event),
        })
        // setup 이 Err 를 내면 Tauri 가 panic 한다. 까닭을 남기고 종료 코드 1 로 끝낸다
        .setup(|app| {
            if let Err(message) = start(app) {
                report_start_failure(app.handle(), &message);
                app.handle().exit(1);
            }
            Ok(())
        })
        .build(tauri::generate_context!());
    match built {
        Ok(app) => app.run(on_run_event),
        Err(e) => {
            let _ = writeln!(io::stderr(), "{START_FAILED}: {e}");
            std::process::exit(1);
        }
    }
}

/// 시작 순서 (Task 4 brief): 데이터 폴더·로그 → DB·로컬 사용자·세션 정리 → desktop.json·로컬 포트 → 로컬 서버 → 창
fn start(app: &mut App) -> Result<(), String> {
    let data = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("데이터 폴더 위치를 알 수 없습니다: {e}"))?;
    let logger = file_logger(&data.join("logs"))?;
    let (db, local_user_id) = open_store(&data)?;
    let config_path = data.join("desktop.json");
    let (listener, local_port, config) = open_local_listener(&config_path, &logger)?;
    let ctx = Arc::new(AppContext::new(db, server_config(app, &data)?, logger));
    let state = Arc::new(DesktopState::new(
        local_port,
        local_user_id,
        config_path,
        config,
        LAN_IP,
        tray::on_lan_change(app.handle().clone()),
    ));
    let local = start_local(&ctx, &state, listener)?;
    // 없는 사용자 로그인의 비교 해시를 첫 LAN 로그인 전에 만든다 (server::serve 와 같다)
    tauri::async_runtime::spawn_blocking(|| {
        dummy_hash();
    });
    app.manage(Shell {
        ctx: Arc::downgrade(&ctx),
        state,
        local: Mutex::new(Some(local)),
        about_pending: AtomicBool::new(false),
        update: OnceLock::new(),
    });
    update::check_in_background(app.handle());
    window::open(app.handle())
}

/// desktop.json 을 읽고 로컬 리스너를 연 뒤 정한 포트를 desktop.json 에 남긴다 (판정 D4).
/// 돌려주는 설정을 DesktopState 에도 준다: LAN 을 켜며 desktop.json 을 다시 쓸 때도 localPort 가 남는다
fn open_local_listener(
    config_path: &Path,
    logger: &Logger,
) -> Result<(TcpListener, u16, DesktopConfig), String> {
    let saved = config_file::load(config_path, logger);
    let listener = tauri::async_runtime::block_on(bind_local(saved.local_port))
        .map_err(|e| format!("로컬 포트를 열 수 없습니다: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("로컬 포트를 읽을 수 없습니다: {e}"))?
        .port();
    let config = DesktopConfig {
        local_port: Some(port),
        ..saved
    };
    if config != saved
        && let Err(e) = config_file::save(config_path, &config)
    {
        let fields = json!({"err": e.to_string()});
        logger.log(
            Level::Warn,
            "desktop.json 에 로컬 포트를 저장하지 못했습니다",
            fields,
        );
    }
    Ok((listener, port, config))
}

/// 서버 설정: DB 는 데이터 폴더, 웹은 앱 리소스의 `web/`(tauri.conf.json `bundle.resources`).
/// HOST·PORT 는 쓰지 않는다(리스너는 셸이 연다). 데스크톱 리스너는 COOKIE_SECURE·TRUST_PROXY 와 상관없이 평문 HTTP 다 (Task 2)
fn server_config(app: &App, data: &Path) -> Result<Config, String> {
    let web = app
        .path()
        .resource_dir()
        .map_err(|e| format!("앱 리소스 폴더를 찾을 수 없습니다: {e}"))?
        .join("web");
    Config::from_env([
        ("DATA_DIR", data.as_os_str()),
        ("WEB_DIST", web.as_os_str()),
    ])
}

/// `<logs>/tdm.<UTC 날짜>.log` 에 쓰는 서버 로거. 날마다 새 파일이고 최근 [`LOG_FILES`] 개만 남는다. 폴더가 없으면 만든다
fn file_logger(logs: &Path) -> Result<Logger, String> {
    fs::create_dir_all(logs)
        .map_err(|e| format!("폴더를 만들 수 없습니다 ({}): {e}", logs.display()))?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("tdm")
        .filename_suffix("log")
        .max_log_files(LOG_FILES)
        .build(logs)
        .map_err(|e| format!("로그 파일을 열 수 없습니다 ({}): {e}", logs.display()))?;
    Ok(Logger::new(appender))
}

/// DB 를 열고 로컬 사용자를 찾거나 만든 뒤 지난 실행의 세션을 지운다 (비정상 종료 대비, 판정 D8)
fn open_store(data: &Path) -> Result<(Db, i64), String> {
    let path = data.join("tdm.db");
    let db =
        open_db(&path).map_err(|e| format!("DB 를 열 수 없습니다 ({}): {e}", path.display()))?;
    let local_user_id = {
        let conn = db.lock();
        let id = ensure_local_user(&conn, os_username().as_deref())
            .map_err(|e| format!("로컬 사용자를 준비하지 못했습니다: {e}"))?;
        delete_all_sessions(&conn).map_err(|e| format!("지난 세션을 지우지 못했습니다: {e}"))?;
        id
    };
    Ok((db, local_user_id))
}

/// 로컬 사용자 이름의 첫 후보 (판정 D13): macOS `USER`, Windows `USERNAME`
fn os_username() -> Option<String> {
    std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok()
}

/// 로컬 리스너를 127.0.0.1 에 연다 (판정 D4): 지난번 포트를 먼저 시도하고, 쓸 수 없으면 OS 가 고른 빈 포트다.
/// 포트가 같아야 origin 이 같아 localStorage(테마·사이드바 폭)가 남는다 (정찰 R3)
async fn bind_local(saved: Option<u16>) -> io::Result<TcpListener> {
    if let Some(port) = saved
        && let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
    {
        return Ok(listener);
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await
}

/// 로컬 리스너 서버를 Tauri 의 tokio 런타임에서 띄운다 (판정 D1). 멈춤 신호를 받으면 처리 중인 요청을 마치고 DB 를 닫는다
fn start_local(
    ctx: &Arc<AppContext>,
    state: &Arc<DesktopState>,
    listener: TcpListener,
) -> Result<LocalServer, String> {
    let app = build_app_for(Arc::clone(ctx), Listener::DesktopLocal(Arc::clone(state)))?;
    let ctx = Arc::clone(ctx);
    let (stop, stopped) = oneshot::channel::<()>();
    let (finished, done) = mpsc::channel();
    tauri::async_runtime::spawn(async move {
        let shutdown = async {
            let _ = stopped.await;
        };
        if let Err(e) = server::run(ctx, app, listener, shutdown, HEADER_READ_TIMEOUT).await {
            // 로거는 run 이 ctx 와 함께 가져갔다
            let _ = writeln!(io::stderr(), "로컬 서버가 오류로 끝났습니다: {e}");
        }
        let _ = finished.send(());
    });
    Ok(LocalServer { stop, done })
}

fn on_run_event(app: &AppHandle, event: RunEvent) {
    match event {
        // 마지막 창이 닫혔다 (app.exit(..) 이면 code 가 있다). 창을 닫는 것 자체는 막지 않는다
        RunEvent::ExitRequested {
            code: None, api, ..
        } => {
            let lan_on = app
                .try_state::<Shell>()
                .is_some_and(|shell| shell.state.lan_status().on);
            if after_window_closed(lan_on) == Next::Stay {
                api.prevent_exit();
            }
        }
        // Dock 아이콘을 눌렀다 (판정 D16)
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => window::open_in_background(app),
        // Cmd+Q 는 ExitRequested 없이 여기로만 온다 (판정 D8)
        RunEvent::Exit => {
            if let Some(shell) = app.try_state::<Shell>() {
                shell.shutdown();
            }
        }
        _ => {}
    }
}

/// 이벤트 처리기 밖(따로 스레드)에서 할 일. 창 만들기(Windows 교착, 정찰 R6)와 DB 일을 main thread 에서 하지 않는다
pub(crate) fn in_background(
    app: &AppHandle,
    failure: &'static str,
    work: impl FnOnce(&AppHandle) -> Result<(), String> + Send + 'static,
) {
    let handle = app.clone();
    let spawned = thread::Builder::new().spawn(move || {
        if let Err(e) = work(&handle) {
            log_failure(&handle, Level::Error, failure, &e);
        }
    });
    if let Err(e) = spawned {
        log_failure(app, Level::Error, failure, &e);
    }
}

/// 셸의 실패를 서버 로그에 남긴다. 앱 상태가 없으면(시작 전·끝난 뒤) stderr 다.
/// `err` 에 실행 토큰이 든 창 주소(`launch_url`)를 넣지 않는다
pub(crate) fn log_failure(app: &AppHandle, level: Level, msg: &str, err: &dyn Display) {
    match app
        .try_state::<Shell>()
        .and_then(|shell| shell.ctx.upgrade())
    {
        Some(ctx) => ctx.logger.log(level, msg, json!({"err": err.to_string()})),
        None => {
            let _ = writeln!(io::stderr(), "{msg}: {err}");
        }
    }
}

/// 시작하지 못한 까닭을 stderr 와 로그 파일(열 수 있으면)에 남긴다.
/// 대화상자 플러그인을 쓰지 않으므로(common-rules) 창으로 알릴 길이 없다
fn report_start_failure(app: &AppHandle, message: &str) {
    let _ = writeln!(io::stderr(), "{START_FAILED}: {message}");
    let logger = app
        .path()
        .app_local_data_dir()
        .ok()
        .and_then(|data| file_logger(&data.join("logs")).ok());
    if let Some(logger) = logger {
        logger.log(Level::Error, START_FAILED, json!({"err": message}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_the_last_window_keeps_the_app_only_while_the_server_is_on() {
        assert_eq!(after_window_closed(true), Next::Stay);
        assert_eq!(after_window_closed(false), Next::Exit);
    }
}
