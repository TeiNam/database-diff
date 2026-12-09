//! 창 (설계 §6.4, 3단계 계획 Task 4): 로컬 리스너 주소만 창 안에서 열고, 바깥 주소는 기본 브라우저로 넘긴다
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tdm_server::server::Level;

use crate::{Shell, in_background, log_failure, menu, update};

/// 창은 하나다
pub(crate) const MAIN: &str = "main";
/// 처음 창 크기 (논리 픽셀). 스키마를 연 상단바의 고정 항목만 약 1,300px 이라 1280 이면 오른쪽이 잘린다 (`.topbar` 는 overflow: hidden)
const PREFERRED_WIDTH: f64 = 1600.0;
const PREFERRED_HEIGHT: f64 = 1000.0;
/// 화면이 작으면 주 모니터 작업 영역의 이 비율까지만 차지한다
const SCREEN_FRACTION: f64 = 0.95;
/// 창을 이보다 줄이지 못한다. 상단바는 이 너비까지 버전 선택을 줄여 오른쪽 단추(테마 등)를 남긴다.
/// 1280×720 화면을 125% 로 쓰는 보조 모니터(논리 1024×576)로 옮겨도 화면 안에 들어가는 크기다
const MIN_WIDTH: f64 = 900.0;
const MIN_HEIGHT: f64 = 560.0;
const OPEN_FAILED: &str = "창을 열지 못했습니다";
/// 내려받기에 실패했다고 웹(AppShell)에 알리는 고정된 JS. 사용자 값을 끼우지 않는다. 이벤트 이름은 웹 `api/client.ts` 의 `DOWNLOAD_FAILED_EVENT` 다
#[cfg(target_os = "macos")]
const DOWNLOAD_FAILED_SCRIPT: &str = "window.dispatchEvent(new CustomEvent('tdm:download-failed'))";

/// 이벤트 처리기(트레이·single-instance·Reopen)에서 창을 연다. Windows 는 처리기 안에서 창을 만들면 교착하므로
/// 따로 스레드에서 만든다 (정찰 R6, `WebviewWindowBuilder::new` 문서)
pub(crate) fn open_in_background(app: &AppHandle) {
    in_background(app, OPEN_FAILED, open);
}

/// 창이 있으면 앞으로 가져오고, 없으면 실행 토큰이 든 주소로 만든다 (판정 D1·D3). 앱 상태가 없으면(시작 전·끝나는 중) 하지 않는다
pub(crate) fn open(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(MAIN) {
        return bring_to_front(&window).map_err(|e| e.to_string());
    }
    let Some(shell) = app.try_state::<Shell>() else {
        return Ok(());
    };
    let port = shell.state.local_port;
    // 실행 토큰이 든 주소라 오류 문구에 싣지 않는다 (url::ParseError 의 문구에는 입력이 없다)
    let url = Url::parse(&shell.state.launch_url())
        .map_err(|e| format!("창 주소가 올바르지 않습니다: {e}"))?;
    let navigating = app.clone();
    let opening = app.clone();
    let (width, height) = initial_size(primary_work_area(app));
    let (min_width, min_height) = min_size((width, height));
    let builder = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::External(url))
        .title(&app.package_info().name)
        .inner_size(width, height)
        .min_inner_size(min_width, min_height)
        // 큰 창이 화면 밖에 걸쳐 열리지 않게 가운데에 둔다
        .center()
        // 업로드 상자의 HTML5 끌어 놓기를 웹뷰에 남긴다 (정찰 B5)
        .disable_drag_drop_handler()
        .on_navigation(move |url| {
            let stays = is_local_url(url, port);
            if !stays {
                open_outside(&navigating, url);
            }
            stays
        })
        // target=_blank 는 on_navigation 으로 오지 않는다 (정찰 B4)
        .on_new_window(move |url, _features| {
            open_outside(&opening, &url);
            NewWindowResponse::Deny
        })
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished {
                on_page_loaded(&window);
            }
        });
    // macOS 는 처리기가 없으면 내려받기를 취소한다. 목적지는 기본값인 다운로드 폴더다 (판정 D9).
    // 실패는 내보내기 대화상자가 닫힌 뒤에 오고 웹의 catch 에도 닿지 않으므로 셸이 알린다
    #[cfg(target_os = "macos")]
    let builder = builder.on_download(|webview, event| {
        if let tauri::webview::DownloadEvent::Finished { success: false, .. } = event {
            report_download_failure(&webview);
        }
        true
    });
    builder.build().map(|_| ()).map_err(|e| e.to_string())
}

/// macOS 내려받기 실패를 로그에 남기고 창에 알린다. 주소는 싣지 않는다 (실행 토큰이 든 창 주소일 수 있다)
#[cfg(target_os = "macos")]
fn report_download_failure(webview: &tauri::Webview) {
    let app = webview.app_handle();
    // wry 는 실패 까닭(NSError)을 넘기지 않는다
    log_failure(
        app,
        Level::Warn,
        "내려받기에 실패했습니다",
        &"WKDownload didFailWithError",
    );
    if let Err(e) = webview.eval(DOWNLOAD_FAILED_SCRIPT) {
        log_failure(
            app,
            Level::Warn,
            "내려받기 실패를 창에 알리지 못했습니다",
            &e,
        );
    }
}

/// 주 모니터의 작업 영역(메뉴 막대·Dock·작업 표시줄을 뺀 곳) 크기 (논리 픽셀). 알 수 없으면 None 이고 원하는 크기를 그대로 쓴다
fn primary_work_area(app: &AppHandle) -> Option<(f64, f64)> {
    let monitor = app.primary_monitor().ok().flatten()?;
    let size = monitor
        .work_area()
        .size
        .to_logical::<f64>(monitor.scale_factor());
    Some((size.width, size.height))
}

/// 처음 창 크기: 원하는 크기를 작업 영역의 [`SCREEN_FRACTION`] 안으로 줄인다. 작업 영역을 모르면 원하는 크기 그대로다
fn initial_size(work_area: Option<(f64, f64)>) -> (f64, f64) {
    let Some((width, height)) = work_area else {
        return (PREFERRED_WIDTH, PREFERRED_HEIGHT);
    };
    (
        PREFERRED_WIDTH.min(width * SCREEN_FRACTION),
        PREFERRED_HEIGHT.min(height * SCREEN_FRACTION),
    )
}

/// 최소 크기. 화면이 아주 작아도 처음 창보다 크게 잡지 않는다 (창이 화면 밖으로 넘치지 않게)
fn min_size((width, height): (f64, f64)) -> (f64, f64) {
    (MIN_WIDTH.min(width), MIN_HEIGHT.min(height))
}

/// 화면을 다 불러오면 셸이 쥔 알림(정보 창·새 버전)을 다시 보낸다. 앞서 보낸 것은 그 전 화면과 함께 사라졌다
fn on_page_loaded(window: &WebviewWindow) {
    let Some(shell) = window.try_state::<Shell>() else {
        return;
    };
    if let Some(version) = shell.update() {
        run_script(
            window,
            &update::update_script(version),
            "새 버전을 창에 알리지 못했습니다",
        );
    }
    if shell.take_about_pending() {
        run_script(window, menu::ABOUT_SCRIPT, "정보 창을 열지 못했습니다");
    }
}

/// 셸이 만든 고정된 JS 를 창에서 돌린다. 실패는 로그에만 남긴다
pub(crate) fn run_script(window: &WebviewWindow, script: &str, failure: &str) {
    if let Err(e) = window.eval(script) {
        log_failure(window.app_handle(), Level::Warn, failure, &e);
    }
}

pub(crate) fn bring_to_front(window: &WebviewWindow) -> tauri::Result<()> {
    window.unminimize()?;
    window.show()?;
    window.set_focus()
}

/// 바깥 주소를 기본 브라우저(메일 앱)로 연다. 로컬 리스너 밖의 주소라 실행 토큰이 없다
fn open_outside(app: &AppHandle, url: &Url) {
    if !is_outside_link(url) {
        return;
    }
    if let Err(e) = tauri_plugin_opener::open_url(url.as_str(), None::<&str>) {
        log_failure(app, Level::Warn, "바깥 링크를 열지 못했습니다", &e);
    }
}

/// 창 안에서 열어도 되는 주소: 로컬 리스너(`http://127.0.0.1:<로컬 포트>`)·`about:`·`blob:`
pub(crate) fn is_local_url(url: &Url, port: u16) -> bool {
    match url.scheme() {
        "about" | "blob" => true,
        "http" => url.host_str() == Some("127.0.0.1") && url.port_or_known_default() == Some(port),
        _ => false,
    }
}

/// 기본 브라우저(메일 앱)로 넘겨도 되는 주소: http·https·mailto.
/// 그 밖의 스킴은 OS 가 아무 앱이나 띄울 수 있어 넘기지 않는다 (정찰 B4 의 제안)
fn is_outside_link(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "mailto")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 51_234;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn only_the_local_listener_about_and_blob_stay_in_the_window() {
        for text in [
            "http://127.0.0.1:51234/",
            "http://127.0.0.1:51234/api/desktop/launch?token=00ff",
            "http://127.0.0.1:51234/versions/3?tab=ddl#top",
            "about:blank",
            "about:srcdoc",
            "blob:http://127.0.0.1:51234/0b6c2a52-6a0b-4b8e-9f1e-0d8f1c2b3a4d",
        ] {
            assert!(is_local_url(&url(text), PORT), "{text}");
        }
        for text in [
            "http://127.0.0.1:51235/",
            "https://127.0.0.1:51234/",
            "ws://127.0.0.1:51234/",
            // 창은 127.0.0.1 로만 연다
            "http://localhost:51234/",
            "http://127.0.0.2:51234/",
            "http://192.168.0.10:51234/",
            "http://127.0.0.1.example.com:51234/",
            // userinfo 로 속인 주소다. 호스트는 evil.example 이다
            "http://127.0.0.1:51234@evil.example/",
            // 포트를 적지 않으면 80 이다
            "http://127.0.0.1/",
            "https://github.com/TeiNam",
            "mailto:dba@example.com",
            "file:///etc/hosts",
            "data:text/html,hi",
        ] {
            assert!(!is_local_url(&url(text), PORT), "{text}");
        }
    }

    #[test]
    fn the_first_window_is_1600_by_1000_unless_the_screen_is_smaller() {
        assert_eq!(initial_size(None), (1600.0, 1000.0));
        assert_eq!(initial_size(Some((2560.0, 1440.0))), (1600.0, 1000.0));
        // 작업 영역의 95%
        assert_eq!(initial_size(Some((1440.0, 875.0))), (1368.0, 831.25));
    }

    #[test]
    fn the_window_cannot_shrink_below_the_topbar_width_or_grow_past_the_first_window() {
        assert_eq!(min_size((1600.0, 1000.0)), (900.0, 560.0));
        // 아주 작은 화면이면 처음 창(작업 영역의 95%)이 최소 크기다
        assert_eq!(min_size((855.0, 520.0)), (855.0, 520.0));
    }

    #[test]
    fn a_local_listener_on_port_80_matches_urls_without_a_port() {
        assert!(is_local_url(&url("http://127.0.0.1/"), 80));
        assert!(is_local_url(&url("http://127.0.0.1:80/x"), 80));
    }

    /// 그 밖의 스킴은 OS 가 아무 앱이나 띄울 수 있다 (`open file:///…app` 은 앱을 실행한다)
    #[test]
    fn only_web_and_mail_links_go_to_the_os() {
        for text in [
            "https://github.com/TeiNam",
            "http://192.168.0.10:3000/",
            "mailto:dba@example.com",
        ] {
            assert!(is_outside_link(&url(text)), "{text}");
        }
        for text in [
            "file:///System/Applications/Calculator.app",
            "data:text/html,hi",
            "javascript:alert(1)",
            "vscode://file/etc/hosts",
            "ftp://example.com/",
            "blob:https://example.com/0b6c2a52",
        ] {
            assert!(!is_outside_link(&url(text)), "{text}");
        }
    }
}
