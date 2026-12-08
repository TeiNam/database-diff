//! `tdm-server` 실행 파일. 하위 명령은 `serve`(기본)·`create-admin <username>`·`backup <저장할 경로>`·`healthcheck` 다 (정찰 §6)
#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::io::Write;
use std::process::ExitCode;

const USAGE: &str =
    "사용법: tdm-server [serve | create-admin <username> | backup <저장할 경로> | healthcheck]";

fn main() -> ExitCode {
    let command = std::env::args_os().nth(1);
    match run(command.as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        // Node CLI 처럼 문구만 stderr 에 쓰고 1 로 끝낸다
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "{message}");
            ExitCode::FAILURE
        }
    }
}

/// 명령 이름만 나눈다. 본체는 그 명령을 옮길 때 채운다
fn run(command: Option<&OsStr>) -> Result<(), String> {
    match command.map_or(Some("serve"), OsStr::to_str) {
        Some(name @ ("serve" | "create-admin" | "backup" | "healthcheck")) => {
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
        for command in ["nope", "--help", "Serve"] {
            assert_eq!(run(Some(OsStr::new(command))), Err(USAGE.to_owned()));
        }
    }
}
