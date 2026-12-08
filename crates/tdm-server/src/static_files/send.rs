//! 파일 한 개 보내기 (@fastify/send 4 `sendFileDirectly` 와 @fastify/static `pumpSendToReply` 의 분기).
//! 헤더 값·조건부 요청·Range 해석은 send 를 그대로 따른다. 실패(412·416)는 오류 처리기의 JSON 이 된다
use std::cmp::Ordering;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::Response;
use tdm_core::js::is_js_space;

use crate::app::ApiError;
use crate::app::headers::node_header;
use crate::time::{http_date, ms_from_http_date};

/// @fastify/static 이 send 에 정한 기본 타입 (`send.mime.default_type`)
const DEFAULT_TYPE: &str = "application/octet-stream";
const NANOS_PER_MS: i128 = 1_000_000;
/// shortcut: mime 3 표 가운데 웹 빌드에 나오는 확장자만 옮겼다(나머지는 application/octet-stream), 다른 종류를 서빙하게 되면 늘린다
const MIME_TYPES: [(&str, &str); 37] = [
    ("html", "text/html"),
    ("htm", "text/html"),
    ("js", "application/javascript"),
    ("mjs", "application/javascript"),
    ("cjs", "application/node"),
    ("css", "text/css"),
    ("json", "application/json"),
    ("map", "application/json"),
    ("svg", "image/svg+xml"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
    ("ico", "image/vnd.microsoft.icon"),
    ("woff", "font/woff"),
    ("woff2", "font/woff2"),
    ("ttf", "font/ttf"),
    ("otf", "font/otf"),
    ("eot", "application/vnd.ms-fontobject"),
    ("wasm", "application/wasm"),
    ("txt", "text/plain"),
    ("xml", "application/xml"),
    ("webmanifest", "application/manifest+json"),
    ("pdf", "application/pdf"),
    ("csv", "text/csv"),
    ("md", "text/markdown"),
    ("yaml", "text/yaml"),
    ("yml", "text/yaml"),
    ("mp4", "video/mp4"),
    ("webm", "video/webm"),
    ("mp3", "audio/mpeg"),
    ("wav", "audio/wav"),
    ("zip", "application/zip"),
    ("gz", "application/gzip"),
    ("sql", "application/x-sql"),
];

/// 보낸 결과
pub(crate) enum Sent {
    Response(Response),
    /// 파일이 없다 (`reply.callNotFound()`)
    NotFound,
}

/// 파일의 헤더 값
struct FileInfo {
    size: u64,
    etag: String,
    last_modified: String,
}

/// `default_type` 은 앞서 `reply.type()` 으로 정한 Content-Type 이다(SPA 폴백). send 가 Content-Type 을 지우는 304 에 남는다
pub(crate) async fn serve(
    file: &Path,
    method: &Method,
    request: &HeaderMap,
    default_type: Option<&'static str>,
) -> Result<Sent, ApiError> {
    let Some(info) = file_info(file).await? else {
        return Ok(Sent::NotFound);
    };
    let mut headers = vec![
        (header::ACCEPT_RANGES, "bytes".to_owned()),
        (header::CACHE_CONTROL, "public, max-age=0".to_owned()),
        (header::LAST_MODIFIED, info.last_modified.clone()),
        (header::ETAG, info.etag.clone()),
    ];
    if is_conditional(request) {
        if precondition_failed(request, &info) {
            return Err(ApiError::Status(StatusCode::PRECONDITION_FAILED, None));
        }
        if not_modified(request, &info) {
            headers.extend(default_type.map(|t| (header::CONTENT_TYPE, t.to_owned())));
            return response(StatusCode::NOT_MODIFIED, headers, Body::empty()).map(Sent::Response);
        }
    }
    headers.push((header::CONTENT_TYPE, content_type(file)));
    let range = byte_range(request, &info)?;
    let (status, start, len) = match range {
        Some((start, end)) => {
            let content_range = format!("bytes {start}-{end}/{}", info.size);
            headers.push((header::CONTENT_RANGE, content_range));
            (StatusCode::PARTIAL_CONTENT, start, end - start + 1)
        }
        None => (StatusCode::OK, 0, info.size),
    };
    if *method == Method::HEAD {
        headers.push((header::CONTENT_LENGTH, len.to_string()));
        return response(status, headers, Body::empty()).map(Sent::Response);
    }
    let body = read_slice(file, start, len).await?;
    response(status, headers, Body::from(body)).map(Sent::Response)
}

/// send 의 `fs.stat`: 크기·ETag(`W/"크기-mtime"` 16진)·Last-Modified. 파일이 없으면 None
async fn file_info(file: &Path) -> Result<Option<FileInfo>, ApiError> {
    let meta = match tokio::fs::metadata(file).await {
        Ok(meta) if meta.is_file() => meta,
        // shortcut: 파일이 폴더로 바뀌었으면 그 index.html 을 찾지 않고 없는 파일로 본다, 기동 뒤 바꾸는 배포가 생기면 따른다
        Ok(_) => return Ok(None),
        Err(e) if is_missing(&e) => return Ok(None),
        Err(e) => return Err(ApiError::Unhandled(Box::new(e))),
    };
    let modified = meta
        .modified()
        .map_err(|e| ApiError::Unhandled(Box::new(e)))?;
    let mtime = js_time(modified);
    Ok(Some(FileInfo {
        size: meta.len(),
        etag: format!("W/\"{:x}-{}\"", meta.len(), js_hex(mtime)),
        last_modified: http_date(mtime),
    }))
}

/// ENOENT·ENOTDIR·ENAMETOOLONG 은 send 가 404 로 낸다
fn is_missing(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::InvalidFilename
    )
}

/// `stat.mtime.getTime()`: Node 는 mtimeMs 를 Math.round 한 Date 를 만든다
fn js_time(modified: SystemTime) -> i64 {
    let nanos = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(i128::MAX),
        Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(i128::MAX),
    };
    let ms = nanos
        .saturating_add(NANOS_PER_MS / 2)
        .div_euclid(NANOS_PER_MS);
    i64::try_from(ms).unwrap_or(0)
}

/// JS `n.toString(16)`: 음수는 `-` 를 붙인다
fn js_hex(n: i64) -> String {
    if n < 0 {
        format!("-{:x}", n.unsigned_abs())
    } else {
        format!("{n:x}")
    }
}

/// `mime.getType(path) || default_type`, 텍스트 계열은 `; charset=utf-8` (isUtf8MimeType)
fn content_type(file: &Path) -> String {
    let path = file.to_string_lossy();
    let base = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&path)
        .to_lowercase();
    // 점이 이름 맨 앞에만 있으면(`.env`) 확장자가 아니다
    let ext = base
        .rfind('.')
        .filter(|&at| at > 0)
        .and_then(|at| base.get(at + 1..));
    let mime = ext
        .and_then(|ext| MIME_TYPES.iter().find(|(e, _)| *e == ext))
        .map_or(DEFAULT_TYPE, |(_, mime)| mime);
    let is_utf8 = (mime.len() > 21 && mime.starts_with("application/javascript"))
        || (mime.len() > 14 && mime.starts_with("application/json"))
        || (mime.len() > 5 && mime.starts_with("text/"));
    if is_utf8 {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_owned()
    }
}

/// isConditionalGET: 네 헤더 가운데 하나가 비지 않았다
fn is_conditional(request: &HeaderMap) -> bool {
    [
        "if-match",
        "if-unmodified-since",
        "if-none-match",
        "if-modified-since",
    ]
    .iter()
    .any(|name| node_header(request, name).is_some_and(|v| !v.is_empty()))
}

/// isPreconditionFailure: If-Match 가 ETag 와 맞지 않거나, If-Unmodified-Since 뒤에 바뀌었다 (412)
fn precondition_failed(request: &HeaderMap, info: &FileInfo) -> bool {
    if let Some(if_match) = node_header(request, "if-match").filter(|v| !v.is_empty())
        && if_match != "*"
        && !tokens(&if_match).any(|m| m == info.etag || format!("W/{m}") == info.etag)
    {
        return true;
    }
    let Some(since) = node_header(request, "if-unmodified-since") else {
        return false;
    };
    let Some(since) = ms_from_http_date(&since) else {
        return false;
    };
    ms_from_http_date(&info.last_modified).is_none_or(|modified| modified > since)
}

/// isNotModifiedFailure: no-cache 면 늘 새로 보낸다. If-None-Match 가 있으면 If-Modified-Since 는 보지 않는다 (304)
fn not_modified(request: &HeaderMap, info: &FileInfo) -> bool {
    if node_header(request, "cache-control").is_some_and(|v| v.contains("no-cache")) {
        return false;
    }
    if let Some(none_match) = node_header(request, "if-none-match") {
        if none_match == "*" {
            return true;
        }
        let etag = info.etag.as_str();
        return tokens(&none_match).any(|m| {
            (etag.len() == m.len() && m == etag)
                || (etag.len() > m.len() && format!("W/{m}") == etag)
        });
    }
    let Some(since) = node_header(request, "if-modified-since") else {
        return false;
    };
    // `Date.parse(lastModified) <= Date.parse(since)`: 어느 쪽이 NaN 이면 거짓
    matches!(
        (ms_from_http_date(&info.last_modified), ms_from_http_date(&since)),
        (Some(modified), Some(since)) if modified <= since
    )
}

/// parseTokenList: `,` 로 나누고 앞 공백(0x20)을 뗀다. 토큰 끝 공백은 빠지고 사이 공백은 남는다
fn tokens(text: &str) -> impl Iterator<Item = &str> {
    let mut out = Vec::new();
    let (mut start, mut end) = (0, 0);
    // 0x20·0x2c 는 UTF-8 에서 다른 글자의 일부가 아니라 바이트로 봐도 글자 경계가 맞는다
    for (i, byte) in text.bytes().enumerate() {
        match byte {
            b' ' if start == end => {
                start = i + 1;
                end = i + 1;
            }
            b' ' => {}
            b',' => {
                out.extend(text.get(start..end).filter(|_| start != end));
                start = i + 1;
                end = i + 1;
            }
            _ => end = i + 1,
        }
    }
    out.extend(text.get(start..end).filter(|_| start != end));
    out.into_iter()
}

/// Range: `^ *bytes=` 이고 If-Range 가 맞을 때만 본다. 범위가 하나면 그 범위(바이트 위치 둘), 없으면 416, 여럿이면 전체(None)
fn byte_range(request: &HeaderMap, info: &FileInfo) -> Result<Option<(u64, u64)>, ApiError> {
    let Some(range) = node_header(request, "range") else {
        return Ok(None);
    };
    if !range.trim_start_matches(' ').starts_with("bytes=") || !range_fresh(request, info) {
        return Ok(None);
    }
    // 파일 크기는 2^53 보다 작다 (JS 수)
    let ranges = parse_ranges(info.size as f64, &range);
    match ranges.as_slice() {
        [] => Err(ApiError::Status(StatusCode::RANGE_NOT_SATISFIABLE, None)),
        [only] => Ok(Some((only.start as u64, only.end as u64))),
        _ => Ok(None),
    }
}

/// isRangeFresh: If-Range 가 ETag 를 담거나, 날짜면 그 뒤에 바뀌지 않았다
fn range_fresh(request: &HeaderMap, info: &FileInfo) -> bool {
    let Some(if_range) = node_header(request, "if-range") else {
        return true;
    };
    if if_range.contains('"') {
        return if_range.contains(info.etag.as_str());
    }
    let Some(stamp) = ms_from_http_date(&if_range) else {
        return false;
    };
    ms_from_http_date(&info.last_modified).is_none_or(|modified| modified <= stamp)
}

/// 범위 하나 (`{start, end, index}`). JS 수라 f64 다
#[derive(Debug, Clone, Copy, PartialEq)]
struct ByteRange {
    start: f64,
    end: f64,
    index: usize,
}

/// parseBytesRange(size, str): `=` 뒤를 `,` 로 나눠 읽는다. 틀린 조각은 버리고, 둘 이상이면 겹치거나 붙은 범위를 합친다
fn parse_ranges(size: f64, header: &str) -> Vec<ByteRange> {
    let chars: Vec<char> = header.chars().collect();
    let from = chars.iter().position(|&c| c == '=').map_or(0, |at| at + 1);
    let values = chars.get(from..).unwrap_or_default();
    let len = values.len() as i64;
    let commas = positions(values, ',');
    let dashes = positions(values, '-');
    let mut ranges = Vec::new();
    let (mut prev, mut comma, mut dash) = (-1, next(&commas, 0), next(&dashes, 0));
    loop {
        if comma == -1 {
            comma = len;
        }
        let mut start = parse_int(js_slice(values, prev + 1, dash));
        let mut end = parse_int(js_slice(values, dash + 1, comma));
        if start.is_nan() {
            start = size - end;
            end = size - 1.0;
        } else if end.is_nan() || end > size - 1.0 {
            end = size - 1.0;
        }
        if !start.is_nan() && !end.is_nan() && start > -1.0 && start <= end {
            ranges.push(ByteRange {
                start,
                end,
                index: ranges.len(),
            });
        }
        if comma == len {
            break;
        }
        prev = comma;
        dash = next(&dashes, comma + 1);
        comma = next(&commas, comma + 1);
    }
    combine(ranges)
}

/// 글자 위치 목록 (indexOf 를 되풀이하지 않게)
fn positions(values: &[char], needle: char) -> Vec<i64> {
    let at = values.iter().enumerate().filter(|(_, c)| **c == needle);
    at.map(|(i, _)| i as i64).collect()
}

/// `indexOf(needle, from)`: 없으면 -1
fn next(positions: &[i64], from: i64) -> i64 {
    let at = positions.partition_point(|&p| p < from);
    positions.get(at).copied().unwrap_or(-1)
}

/// JS `String.prototype.slice(start, end)`: 음수는 뒤에서 센다
fn js_slice(values: &[char], start: i64, end: i64) -> &[char] {
    let len = values.len() as i64;
    let clamp = |i: i64| if i < 0 { (len + i).max(0) } else { i.min(len) };
    let (start, end) = (clamp(start), clamp(end));
    values
        .get(start as usize..end.max(start) as usize)
        .unwrap_or_default()
}

/// `parseInt(text, 10)`: 앞 공백을 떼고 부호와 이어지는 숫자만 읽는다. 숫자가 없으면 NaN
fn parse_int(text: &[char]) -> f64 {
    let mut rest = text.iter().skip_while(|c| is_js_space(**c)).peekable();
    let negative = rest
        .next_if(|c| **c == '-' || **c == '+')
        .is_some_and(|c| *c == '-');
    let value = rest
        .map_while(|c| c.to_digit(10))
        .fold(None, |acc: Option<f64>, digit| {
            Some(acc.unwrap_or(0.0) * 10.0 + f64::from(digit))
        });
    match value {
        Some(value) if negative => -value,
        Some(value) => value,
        None => f64::NAN,
    }
}

/// 시작 위치로 (안정) 정렬해 겹치거나 붙은 범위를 합친 뒤 처음 순서로 돌린다
fn combine(mut ranges: Vec<ByteRange>) -> Vec<ByteRange> {
    if ranges.len() < 2 {
        return ranges;
    }
    ranges.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(Ordering::Equal));
    let mut merged: Vec<ByteRange> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(current) if range.start <= current.end + 1.0 => {
                if range.end > current.end {
                    current.end = range.end;
                    current.index = current.index.min(range.index);
                }
            }
            _ => merged.push(range),
        }
    }
    merged.sort_by_key(|range| range.index);
    merged
}

/// shortcut: 파일을 메모리로 읽어 자른다(웹 빌드 파일은 작다), 큰 파일을 서빙하게 되면 스트림으로 바꾼다
async fn read_slice(file: &Path, start: u64, len: u64) -> Result<Vec<u8>, ApiError> {
    let mut bytes = tokio::fs::read(file)
        .await
        .map_err(|e| ApiError::Unhandled(Box::new(e)))?;
    // 읽는 사이 파일이 줄었으면 있는 만큼만 보낸다
    let from = usize::try_from(start)
        .unwrap_or(usize::MAX)
        .min(bytes.len());
    let to = usize::try_from(start.saturating_add(len)).unwrap_or(usize::MAX);
    bytes.truncate(to);
    bytes.drain(..from);
    Ok(bytes)
}

fn response(
    status: StatusCode,
    headers: Vec<(header::HeaderName, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    builder
        .body(body)
        .map_err(|e| ApiError::Unhandled(Box::new(e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(size: f64, header: &str) -> Vec<(f64, f64)> {
        parse_ranges(size, header)
            .iter()
            .map(|r| (r.start, r.end))
            .collect()
    }

    /// parseBytesRange: 접미사, 열린 끝, 끝 자르기, 틀린 조각 버리기, 합치기
    #[test]
    fn byte_ranges_follow_send() {
        assert_eq!(ranges(14.0, "bytes=0-3"), [(0.0, 3.0)]);
        assert_eq!(ranges(14.0, "bytes=-3"), [(11.0, 13.0)]);
        assert_eq!(ranges(14.0, "bytes=5-"), [(5.0, 13.0)]);
        assert_eq!(ranges(14.0, "bytes=5-100"), [(5.0, 13.0)]);
        assert_eq!(ranges(14.0, "bytes=100-200"), []);
        assert_eq!(ranges(14.0, "bytes=-0"), []);
        assert_eq!(ranges(14.0, "bytes=x-3"), [(11.0, 13.0)]);
        assert_eq!(ranges(14.0, "bytes=0-1,2-3"), [(0.0, 3.0)]);
        assert_eq!(ranges(14.0, "bytes=0-1,5-6"), [(0.0, 1.0), (5.0, 6.0)]);
        assert_eq!(ranges(14.0, "bytes=5-6,0-1,1-2"), [(5.0, 6.0), (0.0, 2.0)]);
        assert_eq!(ranges(14.0, "bytes= 1-2"), [(1.0, 2.0)]);
        assert_eq!(
            ranges(14.0, &format!("bytes={}", ",".repeat(10_000))).len(),
            0
        );
    }

    /// parseTokenList: 앞 공백은 떼고 사이 공백은 남긴다
    #[test]
    fn token_list_follows_send() {
        fn list(text: &str) -> Vec<&str> {
            tokens(text).collect()
        }
        assert_eq!(list(" a , b,,c d "), ["a", "b", "c d"]);
        assert_eq!(list(""), Vec::<&str>::new());
    }

    #[test]
    fn mime_and_charset() {
        let ty = |name: &str| content_type(Path::new(name));
        assert_eq!(ty("/w/app.JS"), "application/javascript; charset=utf-8");
        assert_eq!(ty("/w/a.json"), "application/json; charset=utf-8");
        assert_eq!(ty("/w/icon.svg"), "image/svg+xml");
        assert_eq!(ty("/w/index.html"), "text/html; charset=utf-8");
        assert_eq!(ty("/w/.env"), DEFAULT_TYPE);
        assert_eq!(ty("/w/x.tdm"), DEFAULT_TYPE);
        assert_eq!(ty("/w/noext"), DEFAULT_TYPE);
    }

    #[test]
    fn mtime_rounds_half_up_like_node() {
        let at = |nanos: u64| js_time(UNIX_EPOCH + std::time::Duration::from_nanos(nanos));
        assert_eq!(at(1_499_999), 1);
        assert_eq!(at(1_500_000), 2);
        assert_eq!(js_hex(-255), "-ff");
        assert_eq!(js_hex(0x19b76daa800), "19b76daa800");
    }
}
