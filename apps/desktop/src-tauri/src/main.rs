//! Database Diff 데스크톱 앱 실행 파일
#![forbid(unsafe_code)]
// release 빌드는 Windows 에서 콘솔 창을 띄우지 않는다
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tdm_desktop_lib::run();
}
