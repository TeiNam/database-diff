//! LAN 리스너 (설계 §6.3, 판정 D14): 사용자가 켤 때만 연다. 서버판과 같은 로그인이고 admin 은 로그인할 수 없다.
//! 켜고 끄기는 [`DesktopState::start_lan`]·[`DesktopState::stop_lan`] 이 한다 (`PUT /api/desktop/server`·트레이·앱 종료)
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::Instant;

use axum::http::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::config_file::{self, DesktopConfig};
use super::{DesktopState, LanStatus};
use crate::app::{ApiError, AppContext, Listener, build_app_for};
use crate::auth::session::delete_all_sessions;
use crate::db::connection::Db;
use crate::errors::AppError;
use crate::limits::HEADER_READ_TIMEOUT;
use crate::server::{Level, serve_connections};

/// 데스크톱이 LAN 을 여는 주소 0.0.0.0. 사용자가 켤 때만 쓴다 (평문 HTTP 는 사용자 결정, 2026-12-08). 시험은 127.0.0.1 을 쓴다
pub const LAN_IP: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);

/// 떠 있는 LAN 리스너. 멈추거나 버리면 새 연결을 받지 않고 포트를 닫는다
pub struct LanServer {
    port: u16,
    stop: oneshot::Sender<()>,
}

impl LanServer {
    /// `ip:port` 에 열고 서빙을 시작한다(port 0 이면 OS 가 고른다). tokio 런타임 안에서 부른다
    pub fn start(
        ctx: Arc<AppContext>,
        state: Arc<DesktopState>,
        ip: IpAddr,
        port: u16,
    ) -> io::Result<LanServer> {
        let runtime = Handle::try_current().map_err(io::Error::other)?;
        let app = build_app_for(Arc::clone(&ctx), Listener::DesktopLan(Arc::clone(&state)))
            .map_err(io::Error::other)?;
        let listener = std::net::TcpListener::bind((ip, port))?;
        listener.set_nonblocking(true)?;
        let listener = {
            let _runtime = runtime.enter();
            TcpListener::from_std(listener)?
        };
        let address = listener.local_addr()?;
        let listening = format!("Server listening at http://{address}");
        ctx.logger.log(Level::Info, &listening, Value::Null);
        let (stop, stopped) = oneshot::channel::<()>();
        let shutdown = async {
            let _ = stopped.await;
        };
        *state.lock_lan_tasks() += 1;
        runtime.spawn(async move {
            serve_connections(listener, app, shutdown, HEADER_READ_TIMEOUT).await;
            state.after_lan_closed(&ctx);
            // 앱 상태를 놓은 뒤에 센다: 앱 종료는 이것을 기다린 뒤 로컬 서버가 DB 를 닫게 한다
            drop(ctx);
            state.end_lan_task();
        });
        Ok(LanServer {
            port: address.port(),
            stop,
        })
    }

    /// 연 포트
    pub fn port(&self) -> u16 {
        self.port
    }

    /// graceful shutdown 을 시작한다: 새 연결을 받지 않고 포트를 닫으며, 처리 중인 요청은 응답한 뒤 닫는다.
    /// 끝을 기다리지 않는다 (앱 종료는 [`DesktopState::wait_lan_closed`] 로 기다린다)
    pub fn stop(self) {
        let _ = self.stop.send(());
    }
}

impl DesktopState {
    /// LAN 켜기 (`PUT {on:true}`). 포트가 없으면 저장된 `lanPort` 다.
    /// - 이미 그 포트로 켜져 있으면 아무것도 바꾸지 않는다(세션·desktop.json·알림 그대로)
    /// - 새 포트를 먼저 연다. 열지 못하면 409 이고 아무것도 바꾸지 않는다(켜져 있던 리스너도 그대로 돈다)
    /// - 열면 포트를 저장하고 옛 리스너를 멈추고 알린다. 저장하지 못하면 새 리스너를 닫고 500 이다
    pub fn start_lan(
        self: &Arc<Self>,
        ctx: &Arc<AppContext>,
        port: Option<u16>,
    ) -> Result<(), ApiError> {
        let mut lan = self.lock_lan();
        let port = port.unwrap_or(lan.config.lan_port);
        if lan
            .server
            .as_ref()
            .is_some_and(|server| server.port() == port)
        {
            return Ok(());
        }
        let server = LanServer::start(Arc::clone(ctx), Arc::clone(self), self.lan_ip, port)
            .map_err(|e| {
                let fields = json!({"port": port, "err": e.to_string()});
                ctx.logger
                    .log(Level::Warn, "LAN 리스너를 열지 못했습니다", fields);
                AppError::new(
                    StatusCode::CONFLICT,
                    format!("포트 {port} 을(를) 열 수 없습니다"),
                )
            })?;
        let config = DesktopConfig {
            lan_port: port,
            ..lan.config
        };
        if config != lan.config {
            if let Err(e) = config_file::save(&self.config_path, &config) {
                server.stop();
                return Err(ApiError::Unhandled(Box::new(e)));
            }
            lan.config = config;
        }
        let status = LanStatus {
            on: true,
            port: server.port(),
        };
        if let Some(old) = lan.server.replace(server) {
            old.stop();
        }
        drop(lan);
        (self.on_lan_change)(status);
        Ok(())
    }

    /// LAN 끄기 (`PUT {on:false}`·트레이 "서버 끄기"·앱 종료): 리스너를 멈추고 세션을 모두 지운다. 켜져 있었으면 알린다.
    /// 끄는 순간 처리 중이던 로그인이 남긴 세션은 리스너가 연결을 모두 끝낸 뒤에 지운다 ([`Self::after_lan_closed`])
    pub fn stop_lan(&self, db: &Db) -> rusqlite::Result<()> {
        let mut lan = self.lock_lan();
        let port = lan.config.lan_port;
        let stopped = lan.server.take().map(LanServer::stop);
        let deleted = delete_all_sessions(&db.lock());
        drop(lan);
        if stopped.is_some() {
            (self.on_lan_change)(LanStatus { on: false, port });
        }
        deleted
    }

    /// 앱 종료: 도는 LAN 서빙 작업(멈춘 뒤 연결을 끝내는 중인 것 포함)이 모두 앱 상태를 놓기를 `deadline` 까지 기다린다. 다 끝났으면 true.
    /// 끊지(abort) 않는다: 끊어도 연결 작업이 앱 상태를 언제 놓는지 알 수 없다. 기한을 넘기면 로컬 서버는 DB 를 닫지 못하고
    /// 체크포인트만 한다 (`server::run`)
    pub fn wait_lan_closed(&self, deadline: Instant) -> bool {
        let tasks = self.lock_lan_tasks();
        let left = deadline.saturating_duration_since(Instant::now());
        let (tasks, _) = self
            .lan_task_ended
            .wait_timeout_while(tasks, left, |tasks| *tasks > 0)
            .unwrap_or_else(PoisonError::into_inner);
        *tasks == 0
    }

    fn lock_lan_tasks(&self) -> MutexGuard<'_, usize> {
        self.lan_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// LAN 서빙 작업 하나가 앱 상태를 놓고 끝났다
    fn end_lan_task(&self) {
        *self.lock_lan_tasks() -= 1;
        self.lan_task_ended.notify_all();
    }

    /// 멈춘 LAN 리스너가 연결을 모두 끝낸 뒤 부른다. 끄는 순간 처리 중이던 로그인은 끈 뒤에 세션을 만들 수 있으니,
    /// 아직 꺼져 있으면 세션을 한 번 더 지운다 (포트만 바뀌어 켜져 있으면 그대로 둔다)
    fn after_lan_closed(&self, ctx: &AppContext) {
        let lan = self.lock_lan();
        if lan.server.is_some() {
            return;
        }
        if let Err(e) = delete_all_sessions(&ctx.db.lock()) {
            let fields = json!({"err": e.to_string()});
            ctx.logger.log(
                Level::Error,
                "LAN 을 끈 뒤 세션을 지우지 못했습니다",
                fields,
            );
        }
    }
}
