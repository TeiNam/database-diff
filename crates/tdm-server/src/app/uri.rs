//! URL 디코딩 (find-my-way 9 lib/url-sanitizer.js)과 쿼리 문자열 (fast-querystring), 정찰 §2.9.
//! hyper 는 ASCII 가 아닌 요청 대상을 받지 않으므로 원문 URL 은 ASCII 다
use std::collections::HashMap;

use crate::json_body::{Json, js_key_order};

/// decodeURI 가 남기는 예약 문자 (`;/?:@&=+$,#`)
const RESERVED: &str = ";/?:@&=+$,#";

/// 경로를 찾을 때 쓰는 디코딩 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decoded {
    /// decodeURI 한 경로. 예약 문자 이스케이프(`%2F` 등)는 남아 있다
    pub path: String,
    /// 첫 `?`·`#` 뒤의 원문
    pub query: String,
    /// 경로에 예약 문자 이스케이프가 있어 경로 매개변수를 한 번 더 풀어야 한다
    pub should_decode_param: bool,
}

/// `safeDecodeURI`: 디코딩할 수 없으면(잘못된 `%`·UTF-8) Err 이고 셸은 보안 헤더 없는 400 을 낸다
pub(crate) fn safe_decode_uri(url: &str) -> Result<Decoded, ()> {
    let bytes = url.as_bytes();
    let mut path = String::with_capacity(url.len());
    let mut query = String::new();
    let mut should_decode = false;
    let mut should_decode_param = false;
    let mut last = 0;
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => match component_char(bytes.get(i + 1), bytes.get(i + 2)) {
                None => should_decode = true,
                Some(c) => {
                    should_decode_param = true;
                    if c == '%' {
                        // `%25` 는 decodeURI 가 한 번 풀어도 `%25` 로 남게 한 번 더 인코딩한다
                        should_decode = true;
                        path.push_str(&url[last..i + 1]);
                        path.push_str("25");
                        last = i + 1;
                    }
                    i += 2;
                }
            },
            b'?' | b'#' => {
                query.push_str(&url[i + 1..]);
                break;
            }
            _ => {}
        }
        i += 1;
    }
    path.push_str(&url[last..i.min(url.len())]);
    let path = if should_decode {
        decode(&path, true).ok_or(())?
    } else {
        path
    };
    Ok(Decoded {
        path,
        query,
        should_decode_param,
    })
}

/// decodeURIComponent 와 decodeURI 가 다르게 푸는 이스케이프 (`%23 %24 %25 %26 %2B %2C %2F %3A %3B %3D %3F %40`, 16진 대소문자는 표에 있는 것만)
fn component_char(high: Option<&u8>, low: Option<&u8>) -> Option<char> {
    let (Some(&high), Some(&low)) = (high, low) else {
        return None;
    };
    Some(match (high, low) {
        (b'2', b'3') => '#',
        (b'2', b'4') => '$',
        (b'2', b'5') => '%',
        (b'2', b'6') => '&',
        (b'2', b'B' | b'b') => '+',
        (b'2', b'C' | b'c') => ',',
        (b'2', b'F' | b'f') => '/',
        (b'3', b'A' | b'a') => ':',
        (b'3', b'B' | b'b') => ';',
        (b'3', b'D' | b'd') => '=',
        (b'3', b'F' | b'f') => '?',
        (b'4', b'0') => '@',
        _ => return None,
    })
}

/// `safeDecodeURIComponent`: 경로 매개변수에 남은 표의 이스케이프만 푼다
pub(crate) fn safe_decode_uri_component(value: &str) -> String {
    if !value.contains('%') {
        return value.to_owned();
    }
    // JS 문자열 slice 처럼 글자 위치로 자른다 (start > end 면 빈 문자열)
    let chars: Vec<char> = value.chars().collect();
    let slice = |from: usize, to: usize| -> String {
        chars
            .get(from..to.min(chars.len()))
            .map_or_else(String::new, |s| s.iter().collect())
    };
    let mut out = String::with_capacity(value.len());
    let mut last = 0;
    for (i, &c) in chars.iter().enumerate() {
        if c != '%' {
            continue;
        }
        out.push_str(&slice(last, i));
        let byte = |k: usize| chars.get(i + k).and_then(|&c| u8::try_from(c).ok());
        // 디코딩한 경로에 남은 `%` 는 모두 표의 이스케이프다. 아니면 find-my-way 처럼 "null" 이 들어간다
        match component_char(byte(1).as_ref(), byte(2).as_ref()) {
            Some(decoded) => out.push(decoded),
            None => out.push_str("null"),
        }
        last = i + 3;
    }
    out.push_str(&slice(last, chars.len()));
    out
}

/// JS `decodeURI`(keep_reserved) / `decodeURIComponent`. 잘못된 이스케이프나 UTF-8(overlong·서로게이트 포함)이면 None (URIError)
pub(crate) fn decode(text: &str, keep_reserved: bool) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            i += 1;
            continue;
        }
        out.push_str(&text[last..i]);
        let lead = hex_byte(bytes, i)?;
        if lead < 0x80 {
            let c = char::from(lead);
            if keep_reserved && RESERVED.contains(c) {
                out.push_str(&text[i..i + 3]);
            } else {
                out.push(c);
            }
            i += 3;
        } else {
            let (c, len) = decode_sequence(bytes, i, lead)?;
            out.push(c);
            i += 3 * len;
        }
        last = i;
    }
    out.push_str(&text[last..]);
    Some(out)
}

/// `%XX` 하나를 바이트로
fn hex_byte(bytes: &[u8], at: usize) -> Option<u8> {
    let digit = |i: usize| bytes.get(i).and_then(|&b| char::from(b).to_digit(16));
    Some((digit(at + 1)? * 16 + digit(at + 2)?) as u8)
}

/// `%XX` 로 이어진 UTF-8 한 글자와 그 바이트 수
fn decode_sequence(bytes: &[u8], at: usize, lead: u8) -> Option<(char, usize)> {
    let len = match lead.leading_ones() {
        n @ 2..=4 => n as usize,
        _ => return None,
    };
    let mut octets = [lead, 0, 0, 0];
    for (k, octet) in octets.iter_mut().enumerate().take(len).skip(1) {
        let pos = at + 3 * k;
        if bytes.get(pos) != Some(&b'%') {
            return None;
        }
        *octet = hex_byte(bytes, pos)?;
    }
    let c = std::str::from_utf8(&octets[..len]).ok()?.chars().next()?;
    Some((c, len))
}

/// fast-querystring `parse`: `&` 로 나누고 첫 `=` 앞이 키다. 같은 키는 배열, `+` 는 공백, 풀 수 없으면 원문이다.
/// `=` 없는 키는 빈 값이고, 빈 키는 `=` 가 있을 때만 남긴다. 결과는 JS 객체 키 순서다
pub(crate) fn parse_query(input: &str) -> Json {
    let mut entries: Vec<(String, Json)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for pair in input.split('&') {
        let Some((key, value)) = query_pair(pair) else {
            continue;
        };
        match index.get(&key) {
            None => {
                index.insert(key.clone(), entries.len());
                entries.push((key, Json::String(value)));
            }
            Some(&at) => {
                let slot = &mut entries[at].1;
                match slot {
                    Json::Array(items) => items.push(Json::String(value)),
                    _ => {
                        let first = std::mem::replace(slot, Json::Null);
                        *slot = Json::Array(vec![first, Json::String(value)]);
                    }
                }
            }
        }
    }
    Json::Object(js_key_order(entries))
}

/// `k=v` 한 조각. `=` 가 둘 이상이면 값도 디코딩한다
fn query_pair(pair: &str) -> Option<(String, String)> {
    let (key, value) = match pair.split_once('=') {
        Some((key, value)) => (key, Some(value)),
        None if pair.is_empty() => return None,
        None => (pair, None),
    };
    let key = query_part(key, key.contains('%'));
    let value = value.map_or_else(String::new, |v| {
        query_part(v, v.contains('%') || v.contains('='))
    });
    Some((key, value))
}

fn query_part(raw: &str, should_decode: bool) -> String {
    let text = raw.replace('+', " ");
    if !should_decode {
        return text;
    }
    decode(&text, false).unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(url: &str) -> (String, String, bool) {
        let d = safe_decode_uri(url).expect("디코딩");
        (d.path, d.query, d.should_decode_param)
    }

    #[test]
    fn decode_uri_keeps_reserved_escapes_and_reencodes_percent() {
        assert_eq!(
            decoded("/api/auth/me"),
            ("/api/auth/me".into(), String::new(), false)
        );
        assert_eq!(
            decoded("/%61pi?x=%61"),
            ("/api".into(), "x=%61".into(), false)
        );
        assert_eq!(decoded("/a%2Fb#h"), ("/a%2Fb".into(), "h".into(), true));
        assert_eq!(
            decoded("/e/%61%3a%25"),
            ("/e/a%3a%25".into(), String::new(), true)
        );
        assert_eq!(
            decoded("/e/%2520"),
            ("/e/%2520".into(), String::new(), true)
        );
        assert_eq!(decoded("/%ED%95%9C"), ("/한".into(), String::new(), false));
        // 첫 글자는 보지 않는다
        assert_eq!(decoded("?x"), ("?x".into(), String::new(), false));
        for bad in [
            "/api/%zz",
            "/%E0%A4%A?x=1",
            "/nope/%",
            "/e/%C0%80",
            "/%ED%A0%80",
            "/%80",
            "/%F8%80%80%80%80",
        ] {
            assert_eq!(safe_decode_uri(bad), Err(()), "{bad}");
        }
    }

    #[test]
    fn param_component_decodes_table_escapes_only() {
        assert_eq!(safe_decode_uri_component("a%3a%25"), "a:%");
        assert_eq!(safe_decode_uri_component("%2520"), "%20");
        assert_eq!(safe_decode_uri_component("a%2Fb%40"), "a/b@");
        assert_eq!(safe_decode_uri_component("plain"), "plain");
    }

    #[test]
    fn decode_uri_component_is_strict_utf8() {
        assert_eq!(decode("%E2%82%AC%2F", false).as_deref(), Some("€/"));
        assert_eq!(decode("%E2%82%AC%2F", true).as_deref(), Some("€%2F"));
        assert_eq!(decode("%F0%9F%98%80", false).as_deref(), Some("😀"));
        for bad in [
            "%",
            "%4",
            "%zz",
            "%E2%82",
            "%E2%82x",
            "%C1%81",
            "%F4%90%80%80",
            "%ED%B0%80",
        ] {
            assert_eq!(decode(bad, false), None, "{bad}");
        }
    }

    #[test]
    fn query_follows_fast_querystring() {
        let query = parse_query("a=1&a=2&a=3&b=x+y&c=%zz&d&=e&f=%41=&&g%5B%5D=1&2=n&1=m&h=a%2Bb");
        let text = |s: &str| Json::String(s.into());
        let expected = Json::Object(vec![
            ("1".into(), text("m")),
            ("2".into(), text("n")),
            (
                "a".into(),
                Json::Array(vec![text("1"), text("2"), text("3")]),
            ),
            ("b".into(), text("x y")),
            ("c".into(), text("%zz")),
            ("d".into(), text("")),
            ("".into(), text("e")),
            ("f".into(), text("A=")),
            ("g[]".into(), text("1")),
            ("h".into(), text("a+b")),
        ]);
        assert_eq!(query, expected);
        assert_eq!(parse_query(""), Json::Object(vec![]));
    }
}
