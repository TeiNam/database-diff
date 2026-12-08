//! `tdm-server` 실행 파일. 하위 명령은 `serve`(기본)·`create-admin <username>`·`backup <저장할 경로>`·`healthcheck` 다 (정찰 §6)
#![forbid(unsafe_code)]

use std::io::Write;
use std::process::ExitCode;

use tdm_server::cli::backup;
use tdm_server::cli::create_admin;
use tdm_server::cli::healthcheck;
use tdm_server::config::Config;
use tdm_server::server;

const USAGE: &str =
    "사용법: tdm-server [serve | create-admin <username> | backup <저장할 경로> | healthcheck]";

fn main() -> ExitCode {
    // Node 의 process.argv 처럼 UTF-8 로 읽는다 (깨진 바이트는 U+FFFD)
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        // Node CLI 처럼 문구만 stderr 에 쓰고 1 로 끝낸다
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "{message}");
            ExitCode::FAILURE
        }
    }
}

/// 명령 이름으로 나눈다
fn run(args: &[String]) -> Result<(), String> {
    match args.first().map_or("serve", String::as_str) {
        "backup" => {
            let done = backup::run(args.get(1).map(String::as_str))?;
            let _ = writeln!(std::io::stdout(), "{done}");
            Ok(())
        }
        "create-admin" => create_admin::run(args.get(1).map(String::as_str)),
        "healthcheck" => healthcheck::run(),
        "serve" => serve(),
        _ => Err(USAGE.to_owned()),
    }
}

/// server.ts: 환경 변수로 설정을 읽고 서버를 띄운다. 신호로 멈추면 0 으로 끝난다
fn serve() -> Result<(), String> {
    let config = Config::from_env(std::env::vars_os())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("런타임을 만들지 못했습니다: {e}"))?;
    runtime
        .block_on(server::serve(config))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_command_is_usage_error() {
        for command in ["nope", "--help", "Serve", "\u{FFFD}"] {
            assert_eq!(run(&[command.to_owned()]), Err(USAGE.to_owned()));
        }
    }
}
