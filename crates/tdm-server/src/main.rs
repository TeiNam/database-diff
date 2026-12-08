//! `tdm-server` 실행 파일. 하위 명령은 `serve`(기본)·`create-admin <username>`·`backup <저장할 경로>`·`healthcheck` 다 (정찰 §6)
#![forbid(unsafe_code)]

use std::io::Write;
use std::process::ExitCode;

use tdm_server::cli::backup;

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

/// 명령 이름으로 나눈다. 아직 옮기지 않은 명령은 그 명령을 옮길 때 채운다
fn run(args: &[String]) -> Result<(), String> {
    match args.first().map_or("serve", String::as_str) {
        "backup" => {
            let done = backup::run(args.get(1).map(String::as_str))?;
            let _ = writeln!(std::io::stdout(), "{done}");
            Ok(())
        }
        name @ ("serve" | "create-admin" | "healthcheck") => {
            Err(format!("아직 구현되지 않은 명령입니다: {name}"))
        }
        _ => Err(USAGE.to_owned()),
    }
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
