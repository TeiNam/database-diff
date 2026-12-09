//! LAN 접속 주소 (판정 D15, 정찰 B8): IPv4 이고 loopback·link-local 이 아닌 인터페이스 주소.
//! VPN·가상 어댑터(Docker·Hyper-V)도 나오므로 인터페이스 이름을 함께 준다
use std::net::IpAddr;

use serde_json::{Value, json};

use crate::server::{Level, Logger};

/// `[{ name, url: "http://<ip>:<port>" }]`. 인터페이스를 읽지 못하면 빈 목록이고 경고를 남긴다
pub(crate) fn list(port: u16, logger: &Logger) -> Vec<Value> {
    match if_addrs::get_if_addrs() {
        Ok(interfaces) => entries(
            interfaces.into_iter().map(|interface| {
                let ip = interface.ip();
                (interface.name, ip)
            }),
            port,
        ),
        Err(e) => {
            let fields = json!({"err": e.to_string()});
            logger.log(Level::Warn, "네트워크 인터페이스를 읽지 못했습니다", fields);
            Vec::new()
        }
    }
}

fn entries(interfaces: impl IntoIterator<Item = (String, IpAddr)>, port: u16) -> Vec<Value> {
    interfaces
        .into_iter()
        .filter_map(|(name, ip)| match ip {
            IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() => {
                Some(json!({"name": name, "url": format!("http://{ip}:{port}")}))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ipv4_outside_loopback_and_link_local_are_listed() {
        let interfaces = [
            ("lo0", "127.0.0.1"),
            ("lo0", "::1"),
            ("en0", "fe80::1"),
            ("en0", "192.168.0.10"),
            ("en0", "2001:db8::10"),
            ("en1", "169.254.3.4"),
            ("utun3", "10.8.0.2"),
        ]
        .map(|(name, ip)| (name.to_owned(), ip.parse().unwrap()));
        assert_eq!(
            entries(interfaces, 3000),
            [
                json!({"name": "en0", "url": "http://192.168.0.10:3000"}),
                json!({"name": "utun3", "url": "http://10.8.0.2:3000"}),
            ]
        );
    }
}
