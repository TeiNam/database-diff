//! 클라이언트 IP (`req.ip`, 정찰 §2.11, 판정 S1): @fastify/forwarded 3 으로 X-Forwarded-For 를 읽고
//! @fastify/proxy-addr 5 로 믿을 홉을 고른다. IP 는 표준 표기만 읽는다(ipaddr.js 가 받는 `127.1`·8진수·zone 은 IP 가 아니다)
use std::net::IpAddr;

use tdm_core::js::js_trim;

use crate::config::TrustProxy;

/// proxy-addr 의 이름 붙은 범위
const NAMED_RANGES: [(&str, &[&str]); 3] = [
    ("linklocal", &["169.254.0.0/16", "fe80::/10"]),
    ("loopback", &["127.0.0.1/8", "::1/128"]),
    (
        "uniquelocal",
        &["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7"],
    ),
];
const V4_BITS: u32 = 32;
const V6_BITS: u32 = 128;
/// `::ffff:0:0/96` 를 덮는 접두 길이
const MAPPED_PREFIX: u32 = 96;

/// 누구를 프록시로 믿나
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Trust {
    /// 소켓 주소가 클라이언트다 (`false`·홉 수·빈 목록)
    Nobody,
    /// 모든 홉을 믿는다: X-Forwarded-For 의 가장 왼쪽 (`true`)
    All,
    /// 목록 안의 주소에서 온 홉만 믿는다
    List(Vec<Subnet>),
}

/// proxy-addr 의 `[ip, range]`
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Subnet {
    ip: IpAddr,
    range: u32,
}

/// Fastify `getTrustProxyFn`. 목록에 IP 가 아닌 값이 있으면 proxy-addr 문구로 기동을 멈춘다
pub(crate) fn compile(trust: &TrustProxy) -> Result<Trust, String> {
    let list = match trust {
        TrustProxy::Off | TrustProxy::Hops(_) => return Ok(Trust::Nobody),
        TrustProxy::All => return Ok(Trust::All),
        // 빈 문자열은 Fastify 에서 거짓 값이다
        TrustProxy::List(list) if list.is_empty() => return Ok(Trust::Nobody),
        TrustProxy::List(list) => list,
    };
    let mut subnets = Vec::new();
    for value in list.split(',').map(js_trim) {
        match NAMED_RANGES.iter().find(|(name, _)| *name == value) {
            Some((_, ranges)) => {
                for note in *ranges {
                    subnets.push(parse_notation(note)?);
                }
            }
            None => subnets.push(parse_notation(value)?),
        }
    }
    Ok(Trust::List(subnets))
}

/// `parseipNotation`: `IP[/접두 길이|/넷마스크]`
fn parse_notation(note: &str) -> Result<Subnet, String> {
    let (text, range) = match note.rfind('/') {
        Some(at) => (&note[..at], Some(&note[at + 1..])),
        None => (note, None),
    };
    let Some(parsed) = parse_ip(text) else {
        return Err(format!("invalid IP address: {text}"));
    };
    // 접두 길이 없이 쓴 IPv4-mapped 주소는 IPv4 로 둔다
    let ip = if range.is_none() {
        canonical(parsed)
    } else {
        parsed
    };
    let max = if ip.is_ipv6() { V6_BITS } else { V4_BITS };
    let range = match range {
        None => Some(max),
        Some(r) if !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()) => {
            // 아주 긴 숫자는 범위 밖이다
            Some(r.parse::<u32>().unwrap_or(u32::MAX))
        }
        Some(r) if ip.is_ipv4() => parse_ip(r).and_then(netmask_prefix),
        Some(_) => None,
    };
    match range {
        Some(range) if range > 0 && range <= max => Ok(Subnet { ip, range }),
        _ => Err(format!("invalid range on address: {note}")),
    }
}

fn parse_ip(text: &str) -> Option<IpAddr> {
    text.parse().ok()
}

/// `prefixLengthFromSubnetMask`: 앞에서부터 이어진 1 비트 수. 이어지지 않으면 None
fn netmask_prefix(mask: IpAddr) -> Option<u32> {
    let IpAddr::V4(mask) = mask else {
        return None;
    };
    let bits = u32::from(mask);
    let ones = bits.leading_ones();
    (bits.checked_shl(ones).unwrap_or(0) == 0).then_some(ones)
}

/// IPv4-mapped IPv6 는 IPv4 로 본다
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

/// `trustMulti`·`trustSingle`: 후보 주소가 목록 안에 있나
fn is_trusted(subnets: &[Subnet], addr: &str) -> bool {
    let Some(ip) = parse_ip(addr).map(canonical) else {
        return false;
    };
    subnets.iter().any(|subnet| matches_subnet(ip, *subnet))
}

fn matches_subnet(ip: IpAddr, subnet: Subnet) -> bool {
    let subnet_mapped = matches!(subnet.ip, IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some());
    match (ip, subnet.ip) {
        (IpAddr::V4(ip), IpAddr::V4(net)) => prefix_eq(
            u32::from(ip).into(),
            u32::from(net).into(),
            V4_BITS,
            subnet.range,
        ),
        // IPv4 후보는 IPv4-mapped 이고 ::ffff: 를 덮는 IPv6 범위에만 맞춰 본다
        (IpAddr::V4(ip), IpAddr::V6(net)) => {
            subnet_mapped
                && subnet.range >= MAPPED_PREFIX
                && prefix_eq(
                    u128::from(ip.to_ipv6_mapped()),
                    u128::from(net),
                    V6_BITS,
                    subnet.range,
                )
        }
        // 정규화한 IPv6 후보는 IPv4-mapped 가 아니므로 IPv4 범위·IPv4-mapped 범위와 맞지 않는다
        (IpAddr::V6(_), IpAddr::V4(_)) => false,
        (IpAddr::V6(ip), IpAddr::V6(net)) => {
            !subnet_mapped && prefix_eq(u128::from(ip), u128::from(net), V6_BITS, subnet.range)
        }
    }
}

/// 앞 `range` 비트가 같은가 (ipaddr.js `match`)
fn prefix_eq(a: u128, b: u128, bits: u32, range: u32) -> bool {
    let shift = bits - range.min(bits);
    (a >> shift) == (b >> shift)
}

/// `req.ip`: proxy-addr `alladdrs` 가 남긴 마지막 주소. 소켓부터 오른쪽 홉 순서로 믿는 동안 거슬러 간다
pub(crate) fn client_ip(trust: &Trust, socket: IpAddr, forwarded_for: Option<&str>) -> String {
    let socket = socket.to_string();
    if *trust == Trust::Nobody {
        return socket;
    }
    let addrs = forwarded(socket, forwarded_for);
    let last = addrs.len() - 1;
    let client = match trust {
        Trust::List(subnets) => (0..last)
            .find(|&i| !is_trusted(subnets, &addrs[i]))
            .unwrap_or(last),
        Trust::All | Trust::Nobody => last,
    };
    addrs.into_iter().nth(client).unwrap_or_default()
}

/// @fastify/forwarded: `[소켓, 오른쪽 홉 … 왼쪽 홉]`
fn forwarded(socket: String, header: Option<&str>) -> Vec<String> {
    let mut addrs = vec![socket];
    let Some(header) = header.filter(|h| !h.is_empty()) else {
        return addrs;
    };
    if !header.contains(',') {
        let remote = js_trim(header);
        if !remote.is_empty() {
            addrs.push(remote.to_owned());
        }
        return addrs;
    }
    // 뒤에서부터 `,` 로 나누고 공백·탭은 건너뛴다
    let chars: Vec<char> = header.chars().collect();
    let (mut start, mut end) = (chars.len(), chars.len());
    for i in (0..chars.len()).rev() {
        match chars[i] {
            ' ' | '\t' if start == end => {
                start = i;
                end = i;
            }
            ' ' | '\t' => {}
            ',' => {
                if start != end {
                    addrs.push(chars[start..end].iter().collect());
                }
                start = i;
                end = i;
            }
            _ => start = i,
        }
    }
    if start != end {
        addrs.push(chars[start..end].iter().collect());
    }
    addrs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(raw: &str) -> Trust {
        compile(&TrustProxy::List(raw.into())).expect("목록")
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// X-Forwarded-For 는 뒤에서부터 읽고 빈 조각은 버린다
    #[test]
    fn forwarded_reads_hops_right_to_left() {
        let hops = |header| forwarded("s".into(), Some(header));
        assert_eq!(hops(" 1.1.1.1 "), ["s", "1.1.1.1"]);
        assert_eq!(
            hops("1.1.1.1, 2.2.2.2,,3.3.3.3 "),
            ["s", "3.3.3.3", "2.2.2.2", "1.1.1.1"]
        );
        assert_eq!(hops(" "), ["s"]);
        assert_eq!(forwarded("s".into(), None), ["s"]);
    }

    /// 목록은 소켓부터 믿는 동안 거슬러 가고, 믿지 못하는 첫 주소가 클라이언트다
    #[test]
    fn list_walks_back_while_trusted() {
        let trust = list("loopback,10.0.0.0/8");
        let client = |socket, header| client_ip(&trust, ip(socket), Some(header));
        assert_eq!(client("127.0.0.1", "9.9.9.9, 10.1.1.1"), "9.9.9.9");
        assert_eq!(client("127.0.0.1", "9.9.9.9, 8.8.8.8"), "8.8.8.8");
        assert_eq!(client("8.8.4.4", "9.9.9.9"), "8.8.4.4");
        assert_eq!(client("::ffff:127.0.0.1", "garbage"), "garbage");
        assert_eq!(
            client_ip(&Trust::All, ip("8.8.4.4"), Some("1.1.1.1, 2.2.2.2")),
            "1.1.1.1"
        );
        assert_eq!(
            client_ip(&Trust::Nobody, ip("8.8.4.4"), Some("1.1.1.1")),
            "8.8.4.4"
        );
    }

    /// IPv4-mapped: 후보는 IPv4 로 보고, IPv6 범위는 ::ffff: 를 덮는 IPv4-mapped 범위만 IPv4 를 받는다
    #[test]
    fn mapped_addresses_follow_proxy_addr_5() {
        let trusts = |raw: &str, addr: &str| match list(raw) {
            Trust::List(subnets) => is_trusted(&subnets, addr),
            _ => unreachable!(),
        };
        assert!(trusts("10.0.0.0/8", "::ffff:10.1.2.3"));
        assert!(trusts("::ffff:10.0.0.1", "10.0.0.1"));
        assert!(trusts("::ffff:10.0.0.0/104", "10.1.2.3"));
        assert!(!trusts("::ffff:0:0/80", "10.1.2.3"));
        assert!(trusts("::1", "::1"));
        assert!(!trusts("::ffff:10.0.0.0/104", "::1"));
        assert!(trusts("fe80::/10", "fe80::1"));
        assert!(!trusts("10.0.0.0/8", "fe80::1"));
        assert!(trusts("10.0.0.0/255.0.0.0", "10.9.9.9"));
    }

    /// 잘못된 목록은 proxy-addr 문구로 거부한다
    #[test]
    fn invalid_notation_messages() {
        let err = |raw: &str| compile(&TrustProxy::List(raw.into())).err();
        assert_eq!(err("nope/8").as_deref(), Some("invalid IP address: nope"));
        assert_eq!(
            err("::1/129").as_deref(),
            Some("invalid range on address: ::1/129")
        );
        assert_eq!(
            err("::1/ffff::").as_deref(),
            Some("invalid range on address: ::1/ffff::")
        );
        assert_eq!(
            err("10.0.0.0/0.0.0.0").as_deref(),
            Some("invalid range on address: 10.0.0.0/0.0.0.0")
        );
        assert_eq!(
            err("10.0.0.0/99999999999").as_deref(),
            Some("invalid range on address: 10.0.0.0/99999999999")
        );
        assert_eq!(compile(&TrustProxy::List(String::new())), Ok(Trust::Nobody));
        assert_eq!(compile(&TrustProxy::Hops(1.0)), Ok(Trust::Nobody));
    }

    #[test]
    fn netmask_must_be_contiguous() {
        assert_eq!(netmask_prefix(ip("255.255.255.0")), Some(24));
        assert_eq!(netmask_prefix(ip("255.255.255.255")), Some(32));
        assert_eq!(netmask_prefix(ip("255.0.255.0")), None);
        assert_eq!(netmask_prefix(ip("::")), None);
    }
}
