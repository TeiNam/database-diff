//! 컨테이너 헬스체크 (Docker HEALTHCHECK): `tdm-server healthcheck`.
//! Node 이미지의 `fetch('http://127.0.0.1:'+PORT+'/')` 처럼 127.0.0.1:PORT 의 GET / 가 2xx(`r.ok`)면 성공이다.
//! 웹 dist 가 없으면 404 라서 실패다 (정찰 §6)
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use crate::config::Config;

/// 연결·쓰기·읽기 한도. Docker HEALTHCHECK 의 `--timeout=5s` 와 같다
const TIMEOUT: Duration = Duration::from_secs(5);
/// 상태 줄(`HTTP/1.1 200 OK`)만 읽는다. 이보다 길면 HTTP 응답으로 보지 않는다
const STATUS_LINE_LIMIT: u64 = 1024;

/// healthcheck 명령: 서버와 같은 규칙으로 PORT 를 읽어 확인한다
pub fn run() -> Result<(), String> {
    check(Config::from_env(std::env::vars_os())?.port)
}

/// 127.0.0.1:port 의 GET / 가 2xx 이면 Ok 다. 아니면 이유 문구다.
/// 리다이렉트는 따라가지 않는다 (서버의 GET / 는 리다이렉트하지 않는다)
fn check(port: u16) -> Result<(), String> {
    match root_status(port) {
        Ok(status) if (200..300).contains(&status) => Ok(()),
        Ok(status) => Err(format!("헬스체크 실패: 응답 상태 {status}")),
        Err(e) => Err(format!("헬스체크 실패: {e}")),
    }
}

/// GET / 를 보내고 응답의 상태 코드를 읽는다
fn root_status(port: u16) -> io::Result<u16> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(
        format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes(),
    )?;
    let mut line = String::new();
    BufReader::new(stream.take(STATUS_LINE_LIMIT)).read_line(&mut line)?;
    line.strip_prefix("HTTP/")
        .and_then(|rest| rest.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "HTTP 응답이 아닙니다"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    /// 요청 머리 하나를 받고 `response` 를 그대로 보낸 뒤 닫는 서버. 포트와, 받은 요청을 돌려줄 스레드다
    fn serve_once(response: String) -> (u16, JoinHandle<String>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 256];
            while !request.ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (port, server)
    }

    #[test]
    fn success_status_passes_and_asks_get_root() {
        // r.ok 는 2xx 다
        for status in ["200 OK", "204 No Content"] {
            let (port, server) = serve_once(format!("HTTP/1.1 {status}\r\n\r\n"));
            assert_eq!(check(port), Ok(()), "{status}");
            let request = server.join().unwrap();
            assert!(request.starts_with("GET / HTTP/1.1\r\n"), "{request:?}");
        }
    }

    #[test]
    fn other_status_fails() {
        // 웹 dist 가 없으면 404. 리다이렉트는 따라가지 않는다 (서버의 GET / 는 리다이렉트하지 않는다)
        for status in [
            "404 Not Found",
            "500 Internal Server Error",
            "301 Moved",
            "304 Not Modified",
            "199 X",
        ] {
            let (port, server) = serve_once(format!("HTTP/1.1 {status}\r\n\r\n"));
            assert!(check(port).is_err(), "{status}");
            server.join().unwrap();
        }
    }

    #[test]
    fn broken_response_fails() {
        for response in [
            "",
            "garbage\r\n\r\n",
            "HTTP/1.1\r\n\r\n",
            "HTTP/1.1 2000 OK\r\n\r\n",
        ] {
            let (port, server) = serve_once(response.to_owned());
            assert!(check(port).is_err(), "{response:?}");
            server.join().unwrap();
        }
    }

    #[test]
    fn nothing_listening_fails() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(check(port).is_err());
    }
}
