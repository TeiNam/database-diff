//! 메뉴 막대. macOS 는 Tauri 기본 메뉴를 한국어로 옮기고 "정보"만 앱 안 대화상자로 바꾼다 (링크를 누를 수 있게).
//! Windows 는 기본 메뉴가 없어 파일·도움말만 둔다
#[cfg(target_os = "macos")]
use tauri::menu::{HELP_SUBMENU_ID, WINDOW_SUBMENU_ID};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Manager};
use tdm_server::server::Level;

use crate::{Shell, log_failure, window};

/// "정보" 메뉴 id. 트레이 id(`lan-*`)와 겹치지 않는다
pub(crate) const ABOUT: &str = "about";
/// 웹(AppShell)에 정보 창을 열라고 알리는 고정된 JS. 창이 아직 그 화면을 띄우지 않았어도 놓치지 않게 표시를 남긴다.
/// 이름은 웹 `api/client.ts` 의 `ABOUT_EVENT`·`ABOUT_FLAG` 다
pub(crate) const ABOUT_SCRIPT: &str =
    "window.__tdmAbout=true;window.dispatchEvent(new CustomEvent('tdm:about'))";

pub(crate) fn build(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let name = &app.package_info().name;
    let about = MenuItemBuilder::with_id(ABOUT, format!("{name} 정보")).build(app)?;
    #[cfg(target_os = "macos")]
    {
        let app_menu = SubmenuBuilder::new(app, name)
            .item(&about)
            .separator()
            .services_with_text("서비스")
            .separator()
            .hide_with_text(format!("{name} 가리기"))
            .hide_others_with_text("기타 가리기")
            .show_all_with_text("모두 보기")
            .separator()
            .quit_with_text(format!("{name} 종료"))
            .build()?;
        let file = SubmenuBuilder::new(app, "파일")
            .close_window_with_text("윈도우 닫기")
            .build()?;
        let edit = SubmenuBuilder::new(app, "편집")
            .undo_with_text("실행 취소")
            .redo_with_text("실행 복귀")
            .separator()
            .cut_with_text("오려두기")
            .copy_with_text("복사하기")
            .paste_with_text("붙여넣기")
            .select_all_with_text("전체 선택")
            .build()?;
        let view = SubmenuBuilder::new(app, "보기")
            .fullscreen_with_text("전체 화면")
            .build()?;
        // 예약 id 라야 macOS 가 창 목록·도움말 검색을 채운다 (Menu::default 와 같다)
        let window = SubmenuBuilder::with_id(app, WINDOW_SUBMENU_ID, "윈도우")
            .minimize_with_text("최소화")
            .maximize_with_text("확대/축소")
            .separator()
            .close_window_with_text("윈도우 닫기")
            .build()?;
        let help = SubmenuBuilder::with_id(app, HELP_SUBMENU_ID, "도움말").build()?;
        MenuBuilder::new(app)
            .items(&[&app_menu, &file, &edit, &view, &window, &help])
            .build()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let file = SubmenuBuilder::new(app, "파일")
            .quit_with_text("종료")
            .build()?;
        let help = SubmenuBuilder::new(app, "도움말").item(&about).build()?;
        MenuBuilder::new(app).items(&[&file, &help]).build()
    }
}

/// "정보": 창이 있으면 앞으로 가져와 알리고, 없으면 창을 열고 다 불러온 뒤 알린다 ([`window::on_page_loaded`])
pub(crate) fn show_about(app: &AppHandle) {
    let Some(shell) = app.try_state::<Shell>() else {
        return;
    };
    let Some(main) = app.get_webview_window(window::MAIN) else {
        shell.set_about_pending();
        window::open_in_background(app);
        return;
    };
    if let Err(e) = window::bring_to_front(&main) {
        log_failure(app, Level::Warn, "창을 앞으로 가져오지 못했습니다", &e);
    }
    window::run_script(&main, ABOUT_SCRIPT, "정보 창을 열지 못했습니다");
}
