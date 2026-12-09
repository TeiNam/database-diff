//! 데스크톱판의 서버 쪽 (설계 §6.2·6.3, 3단계 계획 Task 2). 한 앱 상태로 리스너 둘을 띄운다 ([`crate::app::Listener`]).
//! - 로컬: 127.0.0.1 에만 연다. 로그인 없이 늘 로컬 사용자(admin)이고, Host 검사와 실행 토큰 쿠키(판정 D3)가 지킨다
//! - LAN: 사용자가 켤 때만 연다. 서버판과 같은 로그인이고 admin 은 로그인할 수 없다(판정 D14). `/api/desktop/*` 가 없다
pub(crate) mod addresses;
pub mod config_file;
pub mod lan;
pub(crate) mod launch;
pub mod local_user;
pub(crate) mod routes;

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use config_file::DesktopConfig;
use lan::LanServer;

/// LAN 리스너의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanStatus {
    pub on: bool,
    /// 켜져 있으면 연 포트, 꺼져 있으면 저장된 `lanPort`
    pub port: u16,
}

/// LAN 이 켜지거나 꺼지거나 포트가 바뀌었다는 신호 (Tauri 트레이). LAN 잠금을 놓은 뒤에 부르므로 안에서 기다리거나
/// DesktopState 를 다시 불러도 된다. 거의 동시에 바뀌면 알림 순서가 실제 순서와 다를 수 있으니, 지금 상태는 `lan_status()` 로 다시 읽는다
pub type OnLanChange = Arc<dyn Fn(LanStatus) + Send + Sync>;

/// 두 리스너가 함께 보는 데스크톱 상태. 실행 토큰을 담으므로 Debug 를 두지 않는다
pub struct DesktopState {
    /// 로컬 리스너가 연 포트 (Host 검사·창 주소)
    pub local_port: u16,
    /// 로컬 사용자 ([`local_user::ensure_local_user`])
    pub local_user_id: i64,
    token: String,
    config_path: PathBuf,
    lan_ip: IpAddr,
    lan: Mutex<Lan>,
    /// 아직 도는 LAN 서빙 작업 수. 멈춘 뒤 연결을 끝내는 중인 것도 센다 ([`Self::wait_lan_closed`])
    lan_tasks: Mutex<usize>,
    lan_task_ended: Condvar,
    on_lan_change: OnLanChange,
}

/// LAN 잠금이 지키는 것: 떠 있는 리스너와 desktop.json 의 값
struct Lan {
    server: Option<LanServer>,
    config: DesktopConfig,
}

impl DesktopState {
    /// 실행 토큰은 여기서 새로 만든다. `config` 는 `config_path`(desktop.json)에서 읽은 값이고, LAN 을 켜면 `lanPort` 를 바꿔 다시 쓴다.
    /// `lan_ip` 는 LAN 을 열 주소다: 데스크톱은 [`lan::LAN_IP`](0.0.0.0), 시험은 127.0.0.1. LAN 은 꺼진 채 시작한다
    pub fn new(
        local_port: u16,
        local_user_id: i64,
        config_path: PathBuf,
        config: DesktopConfig,
        lan_ip: IpAddr,
        on_lan_change: OnLanChange,
    ) -> Self {
        Self {
            local_port,
            local_user_id,
            token: launch::new_token(),
            config_path,
            lan_ip,
            lan: Mutex::new(Lan {
                server: None,
                config,
            }),
            lan_tasks: Mutex::new(0),
            lan_task_ended: Condvar::new(),
            on_lan_change,
        }
    }

    /// 창이 처음 여는 주소. 실행 토큰이 쿼리에 든다
    pub fn launch_url(&self) -> String {
        format!(
            "http://127.0.0.1:{}{}?token={}",
            self.local_port,
            launch::LAUNCH_PATH,
            self.token
        )
    }

    pub fn lan_status(&self) -> LanStatus {
        let lan = self.lock_lan();
        match &lan.server {
            Some(server) => LanStatus {
                on: true,
                port: server.port(),
            },
            None => LanStatus {
                on: false,
                port: lan.config.lan_port,
            },
        }
    }

    /// LAN 잠금. DB 잠금보다 먼저 잡는다 (DB 를 쥔 채 잡지 않는다)
    fn lock_lan(&self) -> MutexGuard<'_, Lan> {
        self.lan.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
