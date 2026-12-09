//! Node 가 보는 요청 헤더 (`req.headers[name]`)와 쿠키 (@fastify/cookie → cookie 2.0.1 `parseCookie`)
use axum::http::HeaderMap;

use super::uri::decode;

/// 같은 이름이 여러 줄이어도 첫 값만 쓰는 헤더 (Node `IncomingMessage` 의 matchKnownFields)
const FIRST_WINS: [&str; 18] = [
    "content-type",
    "content-length",
    "user-agent",
    "referer",
    "host",
    "authorization",
    "proxy-authorization",
    "if-modified-since",
    "if-unmodified-since",
    "from",
    "location",
    "max-forwards",
    "retry-after",
    "etag",
    "last-modified",
    "server",
    "age",
    "expires",
];

/// `req.headers[name]`: 값은 latin1 로 읽는다. 여러 줄이면 첫 값만 쓰거나(FIRST_WINS), cookie 는 `; `, 나머지는 `, ` 로 잇는다
pub(crate) fn node_header(headers: &HeaderMap, name: &str) -> Option<String> {
    let mut values = headers.get_all(name).iter();
    let first = latin1(values.next()?.as_bytes());
    if FIRST_WINS.contains(&name) {
        return Some(first);
    }
    let separator = if name == "cookie" { "; " } else { ", " };
    Some(values.fold(first, |mut joined, value| {
        joined.push_str(separator);
        joined.push_str(&latin1(value.as_bytes()));
        joined
    }))
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// `parseCookie(header)`: 같은 이름은 처음 것을 쓴다. 값은 `%` 가 있을 때만 decodeURIComponent 하고(실패하면 원문) 따옴표는 벗기지 않는다
pub(crate) fn parse_cookies(text: &str) -> Vec<(String, String)> {
    let mut cookies: Vec<(String, String)> = Vec::new();
    let len = text.len();
    if len < 2 {
        return cookies;
    }
    let bytes = text.as_bytes();
    let find_from = |needle: u8, from: usize| {
        bytes[from.min(len)..]
            .iter()
            .position(|&b| b == needle)
            .map_or(len, |i| from + i)
    };
    let mut index = 0;
    loop {
        let eq = find_from(b'=', index);
        if eq == len {
            break;
        }
        let end = find_from(b';', index);
        if eq > end {
            // 이름 없는 조각: 앞의 `;` 뒤로 돌아간다
            index = bytes[..eq]
                .iter()
                .rposition(|&b| b == b';')
                .map_or(0, |i| i + 1);
        } else {
            let key = trim(text, index, eq);
            if !cookies.iter().any(|(k, _)| *k == key) {
                let value = trim(text, eq + 1, end);
                let value = if value.contains('%') {
                    decode(&value, false).unwrap_or(value)
                } else {
                    value
                };
                cookies.push((key, value));
            }
            index = end + 1;
        }
        if index >= len {
            break;
        }
    }
    cookies
}

/// `valueSlice`: 앞뒤 공백·탭을 뗀 조각
fn trim(text: &str, from: usize, to: usize) -> String {
    text.get(from..to)
        .unwrap_or_default()
        .trim_matches([' ', '\t'])
        .to_owned()
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn pairs(text: &str) -> Vec<(String, String)> {
        parse_cookies(text)
    }

    fn pair(k: &str, v: &str) -> (String, String) {
        (k.to_owned(), v.to_owned())
    }

    #[test]
    fn cookie_parse_follows_cookie_2() {
        assert_eq!(pairs("a=1; b=2"), [pair("a", "1"), pair("b", "2")]);
        assert_eq!(pairs("a=1; a=2"), [pair("a", "1")]);
        assert_eq!(
            pairs(" a = \"x y\" ;b=%41%zz"),
            [pair("a", "\"x y\""), pair("b", "%41%zz")]
        );
        assert_eq!(pairs("b=%41%42"), [pair("b", "AB")]);
        assert_eq!(pairs("x; a=1"), [pair("a", "1")]);
        assert_eq!(pairs("a=b=c"), [pair("a", "b=c")]);
        assert_eq!(pairs("=1; a"), [pair("", "1")]);
        assert_eq!(pairs("a"), []);
        assert_eq!(pairs("a=1;"), [pair("a", "1")]);
    }

    #[test]
    fn node_header_joins_duplicates_like_node() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("content-type", "a"),
            ("content-type", "b"),
            ("cookie", "a=1"),
            ("cookie", "b=2"),
            ("x-forwarded-for", "1.1.1.1"),
            ("x-forwarded-for", "2.2.2.2"),
        ] {
            headers.append(name, HeaderValue::from_static(value));
        }
        headers.append("x-latin1", HeaderValue::from_bytes(b"\xe9").unwrap());
        assert_eq!(node_header(&headers, "content-type").as_deref(), Some("a"));
        assert_eq!(node_header(&headers, "cookie").as_deref(), Some("a=1; b=2"));
        assert_eq!(
            node_header(&headers, "x-forwarded-for").as_deref(),
            Some("1.1.1.1, 2.2.2.2")
        );
        assert_eq!(node_header(&headers, "x-latin1").as_deref(), Some("é"));
        assert_eq!(node_header(&headers, "range"), None);
    }
}
