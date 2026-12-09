//! LAN 서버가 켜져 있는 동안의 트레이 (설계 §6.4): 열기·서버 끄기·종료. 켜고 끄는 것은 DesktopState 의 알림으로 안다
use std::sync::Arc;

use tauri::menu::{Menu, MenuEvent, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};
use tdm_server::desktop::OnLanChange;
use tdm_server::server::Level;

use crate::{Next, Shell, in_background, log_failure, window};

const TRAY: &str = "lan";
const OPEN: &str = "lan-open";
const SERVER_OFF: &str = "lan-server-off";
const QUIT: &str = "lan-quit";

/// DesktopState 의 on_lan_change: "LAN 상태가 바뀌었다" 는 신호다. tokio 작업 스레드에서도 불리므로 main thread 로
/// 넘기기만 하고 기다리지 않는다 (트레이 setter 는 main thread 를 기다린다, Task 2 리뷰 I1). main thread 에서 불리면 바로 돈다
pub(crate) fn on_lan_change(app: AppHandle) -> OnLanChange {
    Arc::new(move |_| {
        let main = app.clone();
        // 실패하면 이벤트 루프가 이미 끝났다
        let _ = app.run_on_main_thread(move || sync(&main));
    })
}

/// 트레이를 지금 LAN 상태에 맞춘다 (main thread). 알림 순서가 뒤바뀔 수 있어 받은 값 대신 상태를 다시 읽는다
fn sync(app: &AppHandle) {
    let Some(shell) = app.try_state::<Shell>() else {
        return;
    };
    let status = shell.state.lan_status();
    if !status.on {
        // 돌려받은 트레이를 버리면 아이콘이 사라진다
        let _ = app.remove_tray_by_id(TRAY);
        return;
    }
    let text = tooltip(&app.package_info().name, status.port);
    let shown = match app.tray_by_id(TRAY) {
        Some(tray) => tray.set_tooltip(Some(text)),
        None => build(app, text),
    };
    if let Err(e) = shown {
        log_failure(app, Level::Error, "트레이를 만들지 못했습니다", &e);
    }
}

/// 메뉴 처리기는 따로 단다 ([`on_menu_event`]). 아이콘은 앱 아이콘이다 (판정 D16)
fn build(app: &AppHandle, tooltip: String) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, OPEN, "열기", true, None::<&str>)?,
            &MenuItem::with_id(app, SERVER_OFF, "서버 끄기", true, None::<&str>)?,
            &MenuItem::with_id(app, QUIT, "종료", true, None::<&str>)?,
        ],
    )?;
    let tray = TrayIconBuilder::with_id(TRAY).menu(&menu).tooltip(tooltip);
    let tray = match app.default_window_icon() {
        Some(icon) => tray.icon(icon.clone()),
        None => tray,
    };
    tray.build(app)?;
    Ok(())
}

/// 트레이 메뉴. `Builder::on_menu_event` 로 한 번만 단다
pub(crate) fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        OPEN => window::open_in_background(app),
        SERVER_OFF => in_background(app, "서버를 끄지 못했습니다", turn_server_off),
        QUIT => app.exit(0),
        _ => {}
    }
}

/// 트레이 "서버 끄기": PUT `{on:false}` 와 같다. 트레이는 알림이 지운다. 창이 없으면 앱도 끝난다 (판정 D7)
fn turn_server_off(app: &AppHandle) -> Result<(), String> {
    if let Some(shell) = app.try_state::<Shell>() {
        shell.stop_lan();
    }
    let has_window = app.get_webview_window(window::MAIN).is_some();
    if after_tray_server_off(has_window) == Next::Exit {
        app.exit(0);
    }
    Ok(())
}

/// 트레이 "서버 끄기" 뒤: 창이 없으면 앱도 끝난다 (판정 D7)
pub(crate) fn after_tray_server_off(has_window: bool) -> Next {
    if has_window { Next::Stay } else { Next::Exit }
}

/// 트레이 툴팁
fn tooltip(app_name: &str, port: u16) -> String {
    format!("{app_name} — 서버 켜짐 (포트 {port})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_the_server_off_from_the_tray_ends_the_app_only_without_a_window() {
        assert_eq!(after_tray_server_off(true), Next::Stay);
        assert_eq!(after_tray_server_off(false), Next::Exit);
    }

    #[test]
    fn tooltip_names_the_app_and_the_port() {
        assert_eq!(
            tooltip("Database Diff", 3000),
            "Database Diff — 서버 켜짐 (포트 3000)"
        );
    }
}
