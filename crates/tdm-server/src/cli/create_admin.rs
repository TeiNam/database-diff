//! 최초 관리자 생성 (cli/create-admin.ts, 정찰 §6): `tdm-server create-admin <username>`.
//! 비밀번호는 터미널 프롬프트로만 받는다 (환경 변수·명령 인자 금지). 프롬프트는 Node 의 raw 모드 입력 처리를 그대로 따른다
use std::io::{self, IsTerminal, Read, Write};

use rusqlite::Connection;

use crate::app::ApiError;
use crate::auth::password::hash_password;
use crate::config::{Config, db_path};
use crate::db::connection::{close_db, open_db};
use crate::json_body::Json;
use crate::repos::users::{User, create_user};
use crate::schemas::{password_schema, username_schema};
use crate::validate::safe_parse;

/// Node 는 `npm run create-admin -w @tdm/server -- <username>` 였다. 이 실행 파일의 명령으로 바꿔 적는다
const USAGE: &str = "사용법: tdm-server create-admin <username>";
const NOT_A_TERMINAL: &str = "비밀번호는 터미널에서 직접 입력해야 합니다";
const CANCELLED: &str = "취소되었습니다";
/// 한 번에 읽는 크기 (libuv 가 tty 를 한 번에 읽는 64 KiB). Node 처럼 한 번 읽은 덩어리('data')를 한 단위로 다룬다
const READ_CHUNK: usize = 64 * 1024;

/// `createAdmin`: 사용자명·비밀번호를 검증하고(첫 이슈 문구만 낸다) admin 을 만든다
pub fn create_admin(conn: &Connection, username: &str, password: &str) -> Result<User, String> {
    for (schema, value) in [(username_schema(), username), (password_schema(), password)] {
        if let Err(issues) = safe_parse(&schema, Some(&Json::String(value.to_owned()))) {
            return Err(issues
                .into_iter()
                .next()
                .map(|i| i.message)
                .unwrap_or_default());
        }
    }
    create_user(conn, username, &hash_password(password), "admin").map_err(message)
}

/// 사용자에게 보일 문구: AppError 는 그 문구, SQLite 오류는 그 원인
fn message(err: ApiError) -> String {
    match err {
        ApiError::App(e) => e.message,
        ApiError::Unhandled(e) => e.to_string(),
        other => format!("{other:?}"),
    }
}

/// create-admin.ts `main`: 비밀번호를 두 번 묻고 DB 를 열어(마이그레이션 포함) admin 을 만든다. 실패하면 오류 문구다
pub fn run(username: Option<&str>) -> Result<(), String> {
    let username = username.filter(|name| !name.is_empty()).ok_or(USAGE)?;
    let password = prompt_hidden("비밀번호: ")?;
    if password != prompt_hidden("비밀번호 확인: ")? {
        return Err("비밀번호가 일치하지 않습니다".into());
    }
    let config = Config::from_env(std::env::vars_os())?;
    let db = open_db(db_path(&config)).map_err(|e| e.to_string())?;
    // 짝 없는 서로게이트는 U+FFFD 가 된다 (Node 의 scrypt 도 UTF-8 로 바꿀 때 그렇다)
    let created = create_admin(&db.lock(), username, &String::from_utf16_lossy(&password));
    if let Ok(user) = &created {
        let _ = writeln!(
            io::stdout(),
            "관리자 '{}'을(를) 만들었습니다",
            user.username
        );
    }
    // try/finally 처럼 만들지 못했어도 닫고, 닫다가 실패하면 그 오류로 끝난다
    close_db(db).map_err(|e| e.to_string())?;
    created.map(drop)
}

/// `promptHidden`: 터미널이면 질문을 쓰고 raw 모드로 한 줄을 받는다(화면에 보이지 않는다).
/// 값은 JS 문자열처럼 UTF-16 단위다. 끝나면 raw 모드를 되돌리고 줄을 바꾼다
fn prompt_hidden(question: &str) -> Result<Vec<u16>, String> {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return Err(NOT_A_TERMINAL.into());
    }
    let mut stdout = io::stdout();
    let asked = stdout
        .write_all(question.as_bytes())
        .and_then(|()| stdout.flush());
    asked.map_err(|e| e.to_string())?;
    // raw 모드는 블록이 끝날 때 되돌린다 (unix 밖의 RawMode 는 Drop 이 없어 drop() 을 부르면 clippy::drop_non_drop)
    let entered = {
        let _mode = raw::RawMode::enable().map_err(|e| e.to_string())?;
        read_entry(&mut stdin.lock())
    };
    let _ = writeln!(stdout);
    entered
}

/// 덩어리를 차례로 읽어 Enter·Ctrl-C 가 나올 때까지. 입력이 끝나면(EOF) 취소로 본다(Node 는 멈춘 채 끝났다)
fn read_entry(input: &mut impl Read) -> Result<Vec<u16>, String> {
    let mut entry = Entry::default();
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        let read = match input.read(&mut chunk) {
            Ok(0) => return Err(CANCELLED.into()),
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        match entry.feed(&chunk[..read]) {
            Fed::More => {}
            Fed::Done => return Ok(entry.value),
            Fed::Cancelled => return Err(CANCELLED.into()),
        }
    }
}

/// 입력 중인 비밀번호(promptHidden 의 value)와, 덩어리 끝에서 잘려 다음 덩어리로 넘길 UTF-8 바이트
#[derive(Default)]
struct Entry {
    value: Vec<u16>,
    pending: Vec<u8>,
}

/// 덩어리 하나를 읽은 뒤
#[derive(Debug, PartialEq)]
enum Fed {
    More,
    Done,
    Cancelled,
}

impl Entry {
    /// 'data' 한 번: Enter(`\r`·`\n`)에서 끝나고 그 뒤의 나머지는 버린다. Ctrl-C 는 취소, DEL·BS 는 UTF-16 한 단위를 지운다
    fn feed(&mut self, bytes: &[u8]) -> Fed {
        for ch in self.decode(bytes).chars() {
            match ch {
                '\r' | '\n' => return Fed::Done,
                '\u{3}' => return Fed::Cancelled,
                '\u{7f}' | '\u{8}' => {
                    self.value.pop();
                }
                _ => self.value.extend_from_slice(ch.encode_utf16(&mut [0; 2])),
            }
        }
        Fed::More
    }

    /// `setEncoding('utf8')`: 앞 덩어리에서 잘린 바이트를 이어 읽고, 끝에서 잘린 바이트는 다음 덩어리로 넘긴다. 깨진 바이트는 U+FFFD
    fn decode(&mut self, bytes: &[u8]) -> String {
        let mut buffered = std::mem::take(&mut self.pending);
        buffered.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest = buffered.as_slice();
        while let Err(e) = std::str::from_utf8(rest) {
            let (valid, after) = rest.split_at(e.valid_up_to());
            text.push_str(&String::from_utf8_lossy(valid));
            let Some(broken) = e.error_len() else {
                self.pending = after.to_vec();
                return text;
            };
            text.push('\u{FFFD}');
            rest = &after[broken..];
        }
        text.push_str(&String::from_utf8_lossy(rest));
        text
    }
}

/// Node `stdin.setRawMode`: libuv `UV_TTY_MODE_RAW` 의 플래그를 그대로 건다(출력 처리는 남긴다). drop 하면 처음 설정으로 되돌린다
// shortcut: 프롬프트 중 밖에서 온 SIGINT·SIGTERM 으로 끝나면 drop 이 돌지 않아 터미널이 raw 로 남는다(Node 는 ResetStdio 로 되돌린다, 키보드 Ctrl-C 는 입력으로 읽어 되돌린다), 신호 처리기가 필요해지면 다시 본다
#[cfg(unix)]
mod raw {
    use std::io;

    use rustix::termios::{
        ControlModes, InputModes, LocalModes, OptionalActions, OutputModes, SpecialCodeIndex,
        Termios, tcgetattr, tcsetattr,
    };

    pub struct RawMode(Termios);

    impl RawMode {
        pub fn enable() -> io::Result<Self> {
            let original = tcgetattr(io::stdin())?;
            let mut raw = original.clone();
            raw.input_modes.remove(
                InputModes::BRKINT
                    | InputModes::ICRNL
                    | InputModes::INPCK
                    | InputModes::ISTRIP
                    | InputModes::IXON,
            );
            raw.output_modes.insert(OutputModes::ONLCR);
            raw.control_modes.insert(ControlModes::CS8);
            raw.local_modes.remove(
                LocalModes::ECHO | LocalModes::ICANON | LocalModes::IEXTEN | LocalModes::ISIG,
            );
            raw.special_codes[SpecialCodeIndex::VMIN] = 1;
            raw.special_codes[SpecialCodeIndex::VTIME] = 0;
            tcsetattr(io::stdin(), OptionalActions::Drain, &raw)?;
            Ok(Self(original))
        }
    }

    impl Drop for RawMode {
        fn drop(&mut self) {
            // 되돌리지 못해도 더 할 것이 없다 (Node 도 결과를 보지 않는다)
            let _ = tcsetattr(io::stdin(), OptionalActions::Drain, &self.0);
        }
    }
}

/// shortcut: unix 가 아니면 raw 모드를 켜지 못해 비밀번호를 받지 않는다(입력이 화면에 보이므로), 데스크톱판이 Windows 를 지원할 때 다시 본다
#[cfg(not(unix))]
mod raw {
    use std::io;

    pub struct RawMode;

    impl RawMode {
        pub fn enable() -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "이 운영체제에서는 비밀번호를 입력받을 수 없습니다",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 덩어리를 차례로 넣어 끝난 상태와 값
    fn typed(chunks: &[&[u8]]) -> (Fed, String) {
        let mut entry = Entry::default();
        let mut fed = Fed::More;
        for chunk in chunks {
            fed = entry.feed(chunk);
            if fed != Fed::More {
                break;
            }
        }
        (fed, String::from_utf16_lossy(&entry.value))
    }

    #[test]
    fn enter_ends_the_entry_and_drops_the_rest_of_its_chunk() {
        assert_eq!(typed(&[b"abc\rdef"]), (Fed::Done, "abc".into()));
        assert_eq!(typed(&[b"ab", b"c\nx"]), (Fed::Done, "abc".into()));
        assert_eq!(typed(&[b"\r"]), (Fed::Done, String::new()));
        assert_eq!(typed(&[b"abc"]), (Fed::More, "abc".into()));
    }

    #[test]
    fn ctrl_c_cancels() {
        assert_eq!(typed(&[b"ab\x03cd\r"]).0, Fed::Cancelled);
    }

    /// DEL·BS 는 JS `slice(0, -1)` 처럼 UTF-16 한 단위를 지운다: 이모지 뒤에서는 높은 서로게이트가 남는다
    #[test]
    fn del_and_bs_remove_one_utf16_unit() {
        assert_eq!(typed(&[b"abc\x7f\x08d\r"]), (Fed::Done, "ad".into()));
        assert_eq!(typed(&[b"\x7f\x7fx\r"]), (Fed::Done, "x".into()));
        let mut entry = Entry::default();
        assert_eq!(entry.feed("a😀\x7f\r".as_bytes()), Fed::Done);
        assert_eq!(entry.value, [0x61, 0xD83D]);
        assert_eq!(String::from_utf16_lossy(&entry.value), "a\u{FFFD}");
    }

    /// 덩어리 사이에서 잘린 UTF-8 은 이어 읽고, 깨진 바이트는 U+FFFD 다
    #[test]
    fn utf8_split_across_chunks_is_joined_and_broken_bytes_are_replaced() {
        let ga = "가".as_bytes();
        assert_eq!(
            typed(&[&ga[..1], &ga[1..2], &ga[2..], b"\r"]),
            (Fed::Done, "가".into())
        );
        assert_eq!(typed(&[b"a\xffb\r"]), (Fed::Done, "a\u{FFFD}b".into()));
        assert_eq!(typed(&[b"a\xea\xb0b\r"]), (Fed::Done, "a\u{FFFD}b".into()));
    }

    /// 입력이 끝나면 취소다. Enter 뒤의 나머지는 다음 프롬프트로 넘어가지 않는다
    #[test]
    fn read_entry_stops_at_enter_and_treats_eof_as_cancel() {
        let pw: Vec<u16> = "pw".encode_utf16().collect();
        let mut input = &b"pw\rnext\r"[..];
        assert_eq!(read_entry(&mut input), Ok(pw));
        // 같은 덩어리의 "next\r" 는 버렸다
        assert_eq!(read_entry(&mut input), Err(CANCELLED.into()));
        assert_eq!(read_entry(&mut &b"pw"[..]), Err(CANCELLED.into()));
        assert_eq!(read_entry(&mut &b"pw\x03"[..]), Err(CANCELLED.into()));
    }
}
