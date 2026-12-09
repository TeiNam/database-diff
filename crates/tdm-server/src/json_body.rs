//! JSON 본문: Fastify 5.12.5 의 기본 파서와 secure-json-parse (정찰 §2.1·§2.7·H8–H13)
//!
//! Task 6 은 onRequest 훅(CSRF·세션, 라우트의 권한 검사) 뒤에 이 순서로 잇는다 (정찰 §2.1 의 5·6단계):
//! 1. [`body_kind`]: 본문을 읽기 전에 미디어 타입을 고른다. 고를 수 없으면 415 다
//! 2. 라우트 한도(limits.ts)까지 본문을 읽는다. 넘으면 [`BodyError::TooLarge`] 로 413 이다 (content-length 가 한도를 넘으면 읽기 전에)
//! 3. [`parse_body`]: 깨진 본문은 400 이다
//! 4. [`crate::well_formed::assert_well_formed`]: 짝 없는 서로게이트는 400 이다 (preValidation)
//!
//! - 1–4 는 Fastify bodywith 메서드(DELETE·OPTIONS·PATCH·PUT·POST·QUERY, fastify.js)에 부른다. GET·HEAD·TRACE 는 읽지 않는다.
//!   QUERY 에는 handle-request.js 의 400 규칙(Content-Type 없음·빈 본문)이 더 있다
//! - 라우트가 없는(404) 요청도 1–4 를 거친다. [`BodyError::skips_on_404`] 인 오류만 내지 않고 본문 없이 404 처리기로 간다
//!   (content-type-parser.js run 의 is404). 형식이 깨진 Content-Type 은 404 에서도 415 다 (handle-request.js 의 isValid)
//! - 400·413 은 `connection: close` 를 붙인다([`BodyError::closes_connection`]). 문구는 app.ts clientMessage 를 따른다
//!
//! serde_json 은 `1e400`(Infinity)과 짝 없는 서로게이트 이스케이프를 읽지 못하고 JS 객체 키 순서도 모른다.
//! 그래서 JSON.parse 를 그대로 옮긴 [`Json`] 으로 읽는다
use std::collections::HashMap;
use std::fmt;

use axum::http::{HeaderMap, StatusCode, header};
use tdm_core::js::{js_trim_end, js_trim_start};

/// Debug 로 찍는 깊이. 더 깊은 값은 `…` 로 줄인다 (로그·테스트가 깊은 본문을 찍어도 스택을 넘지 않게)
const DEBUG_DEPTH: usize = 32;

/// JSON.parse 가 만드는 값. 수는 JS double 이다.
/// `Debug`·`PartialEq`·`Drop` 은 깊이에 상관없이 스택을 쓰지 않게 직접 구현했다(derive 는 재귀라 깊은 본문에서 abort 한다)
pub enum Json {
    Null,
    Bool(bool),
    Number(f64),
    /// 짝 없는 서로게이트 이스케이프는 U+FFFD 로 바꾸고 [`Parsed::has_lone_surrogate`] 에 표시한다
    String(String),
    Array(Vec<Json>),
    /// JS 키 순서다: 배열 인덱스 키가 수 순서로 먼저, 나머지는 처음 나온 순서. 겹친 키는 마지막 값이 처음 자리에 남는다
    Object(Vec<(String, Json)>),
}

impl Json {
    /// 객체의 자기 키 값 (`obj[key]`). 객체가 아니면 None 이다
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

/// derive 와 같은 모양이다. [`DEBUG_DEPTH`] 보다 깊은 값은 `…` 로 줄인다
impl fmt::Debug for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Shown {
            value: self,
            depth: 0,
        }
        .fmt(f)
    }
}

struct Shown<'a> {
    value: &'a Json,
    depth: usize,
}

impl fmt::Debug for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.depth >= DEBUG_DEPTH {
            return f.write_str("…");
        }
        let depth = self.depth + 1;
        match self.value {
            Json::Null => f.write_str("Null"),
            Json::Bool(b) => f.debug_tuple("Bool").field(b).finish(),
            Json::Number(n) => f.debug_tuple("Number").field(n).finish(),
            Json::String(s) => f.debug_tuple("String").field(s).finish(),
            Json::Array(items) => f.debug_tuple("Array").field(&Items(items, depth)).finish(),
            Json::Object(entries) => f
                .debug_tuple("Object")
                .field(&Entries(entries, depth))
                .finish(),
        }
    }
}

struct Items<'a>(&'a [Json], usize);

impl fmt::Debug for Items<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let depth = self.1;
        f.debug_list()
            .entries(self.0.iter().map(|value| Shown { value, depth }))
            .finish()
    }
}

struct Entries<'a>(&'a [(String, Json)], usize);

impl fmt::Debug for Entries<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let depth = self.1;
        f.debug_list()
            .entries(
                self.0
                    .iter()
                    .map(|(key, value)| (key, Shown { value, depth })),
            )
            .finish()
    }
}

/// derive 와 같은 비교(수는 f64 `==`)를 스택 없이 한다
impl PartialEq for Json {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some(pair) = pending.pop() {
            match pair {
                (Json::Null, Json::Null) => {}
                (Json::Bool(a), Json::Bool(b)) if a == b => {}
                (Json::Number(a), Json::Number(b)) if a == b => {}
                (Json::String(a), Json::String(b)) if a == b => {}
                (Json::Array(a), Json::Array(b)) if a.len() == b.len() => {
                    pending.extend(a.iter().zip(b))
                }
                (Json::Object(a), Json::Object(b)) if a.len() == b.len() => {
                    for ((ka, va), (kb, vb)) in a.iter().zip(b) {
                        if ka != kb {
                            return false;
                        }
                        pending.push((va, vb));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

/// 깊게 중첩된 값도 스택을 쓰지 않고 버린다
impl Drop for Json {
    fn drop(&mut self) {
        let mut pending = Vec::new();
        take_children(self, &mut pending);
        while let Some(mut value) = pending.pop() {
            take_children(&mut value, &mut pending);
        }
    }
}

fn take_children(value: &mut Json, into: &mut Vec<Json>) {
    match value {
        Json::Array(items) => into.append(items),
        Json::Object(entries) => into.extend(entries.drain(..).map(|(_, v)| v)),
        _ => {}
    }
}

/// JSON.parse 결과
#[derive(Debug)]
pub struct Parsed {
    pub value: Json,
    /// 짝 없는 서로게이트 이스케이프(`\ud800` 등)가 있었다. JS 는 그 값을 그대로 담지만 Rust 문자열은 담지 못한다
    pub has_lone_surrogate: bool,
}

/// JSON.parse 의 SyntaxError
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxError;

/// `JSON.parse(text)`. 깊이에 상관없이 스택을 쓰지 않는다. multipart 의 JSON 필드도 이것으로 읽는다
pub fn parse_json(text: &str) -> Result<Parsed, SyntaxError> {
    let mut reader = Reader {
        src: text,
        pos: 0,
        has_lone_surrogate: false,
    };
    let value = reader.document()?;
    Ok(Parsed {
        value,
        has_lone_surrogate: reader.has_lone_surrogate,
    })
}

struct Reader<'a> {
    src: &'a str,
    pos: usize,
    has_lone_surrogate: bool,
}

/// 아직 닫히지 않은 배열·객체
enum Open {
    Array(Vec<Json>),
    Object(Box<OpenObject>),
}

struct OpenObject {
    entries: Vec<(String, Json)>,
    /// 키 → entries 자리
    index: HashMap<String, usize>,
    /// 값을 기다리는 키
    key: String,
}

impl OpenObject {
    fn new(key: String) -> Box<Self> {
        Box::new(Self {
            entries: Vec::new(),
            index: HashMap::new(),
            key,
        })
    }

    /// JSON.parse 의 CreateDataProperty: 있는 키면 값만 바꾼다
    fn insert(&mut self, value: Json) {
        let key = std::mem::take(&mut self.key);
        match self.index.get(&key) {
            Some(&at) => {
                if let Some(slot) = self.entries.get_mut(at) {
                    slot.1 = value;
                }
            }
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }
}

impl Reader<'_> {
    fn bytes(&self) -> &[u8] {
        self.src.as_bytes()
    }

    fn document(&mut self) -> Result<Json, SyntaxError> {
        let mut open: Vec<Open> = Vec::new();
        loop {
            // 비지 않은 배열·객체를 열었으면 그 안의 첫 값으로 간다
            let Some(mut value) = self.value_start(&mut open)? else {
                continue;
            };
            // 값 하나가 끝났다: 열린 배열·객체에 넣고, 닫히는 만큼 닫는다
            loop {
                match open.last_mut() {
                    None => return self.end(value),
                    Some(Open::Array(items)) => items.push(value),
                    Some(Open::Object(object)) => object.insert(value),
                }
                if !self.separator(&mut open)? {
                    break;
                }
                value = match open.pop() {
                    Some(Open::Array(items)) => Json::Array(items),
                    Some(Open::Object(object)) => Json::Object(js_key_order(object.entries)),
                    None => return Err(SyntaxError),
                };
            }
        }
    }

    /// 값 하나의 시작. 비지 않은 배열·객체는 열어 두고 None 을 준다
    fn value_start(&mut self, open: &mut Vec<Open>) -> Result<Option<Json>, SyntaxError> {
        self.skip_space();
        let start = self.pos;
        let value = match self.next_byte()? {
            b'{' => {
                self.skip_space();
                if !self.eat(b'}') {
                    open.push(Open::Object(OpenObject::new(self.key()?)));
                    return Ok(None);
                }
                Json::Object(Vec::new())
            }
            b'[' => {
                self.skip_space();
                if !self.eat(b']') {
                    open.push(Open::Array(Vec::new()));
                    return Ok(None);
                }
                Json::Array(Vec::new())
            }
            b'"' => Json::String(self.string()?),
            b't' => self.literal(b"rue", Json::Bool(true))?,
            b'f' => self.literal(b"alse", Json::Bool(false))?,
            b'n' => self.literal(b"ull", Json::Null)?,
            b'-' | b'0'..=b'9' => Json::Number(self.number(start)?),
            _ => return Err(SyntaxError),
        };
        Ok(Some(value))
    }

    /// 값 뒤의 `,` 나 닫는 괄호. 닫혔으면 true 다. 객체의 `,` 뒤에서는 다음 키까지 읽는다
    fn separator(&mut self, open: &mut [Open]) -> Result<bool, SyntaxError> {
        self.skip_space();
        match (self.next_byte()?, open.last_mut()) {
            (b',', Some(Open::Array(_))) => Ok(false),
            (b',', Some(Open::Object(object))) => {
                self.skip_space();
                object.key = self.key()?;
                Ok(false)
            }
            (b']', Some(Open::Array(_))) | (b'}', Some(Open::Object(_))) => Ok(true),
            _ => Err(SyntaxError),
        }
    }

    /// 최상위 값 뒤에는 공백만 올 수 있다
    fn end(&mut self, value: Json) -> Result<Json, SyntaxError> {
        self.skip_space();
        if self.pos == self.bytes().len() {
            Ok(value)
        } else {
            Err(SyntaxError)
        }
    }

    fn next_byte(&mut self) -> Result<u8, SyntaxError> {
        let byte = *self.bytes().get(self.pos).ok_or(SyntaxError)?;
        self.pos += 1;
        Ok(byte)
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.bytes().get(self.pos) == Some(&byte);
        if found {
            self.pos += 1;
        }
        found
    }

    /// JSON 공백은 네 글자뿐이다 (JS 공백과 다르다)
    fn skip_space(&mut self) {
        while matches!(
            self.bytes().get(self.pos),
            Some(b' ' | b'\t' | b'\n' | b'\r')
        ) {
            self.pos += 1;
        }
    }

    fn literal(&mut self, rest: &[u8], value: Json) -> Result<Json, SyntaxError> {
        if !self
            .bytes()
            .get(self.pos..)
            .is_some_and(|b| b.starts_with(rest))
        {
            return Err(SyntaxError);
        }
        self.pos += rest.len();
        Ok(value)
    }

    /// 객체 키와 뒤의 `:`
    fn key(&mut self) -> Result<String, SyntaxError> {
        if !self.eat(b'"') {
            return Err(SyntaxError);
        }
        let key = self.string()?;
        self.skip_space();
        if !self.eat(b':') {
            return Err(SyntaxError);
        }
        Ok(key)
    }

    /// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?` 를 가장 가까운 double 로 (넘치면 ±Infinity, H11)
    fn number(&mut self, start: usize) -> Result<f64, SyntaxError> {
        let first = if self.bytes().get(start) == Some(&b'-') {
            self.next_byte()?
        } else {
            *self.bytes().get(start).ok_or(SyntaxError)?
        };
        match first {
            b'0' => {}
            b'1'..=b'9' => {
                self.digits();
            }
            _ => return Err(SyntaxError),
        }
        if self.eat(b'.') && self.digits() == 0 {
            return Err(SyntaxError);
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if self.digits() == 0 {
                return Err(SyntaxError);
            }
        }
        let text = self.src.get(start..self.pos).ok_or(SyntaxError)?;
        text.parse().map_err(|_| SyntaxError)
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while self.bytes().get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        self.pos - start
    }

    /// 여는 `"` 뒤부터 닫는 `"` 까지. 날 글자는 U+0020 이상만 받는다
    fn string(&mut self) -> Result<String, SyntaxError> {
        let mut out = String::new();
        loop {
            let run = self.pos;
            while self
                .bytes()
                .get(self.pos)
                .is_some_and(|&b| b != b'"' && b != b'\\' && b >= 0x20)
            {
                self.pos += 1;
            }
            // 멈춘 곳은 ASCII 바이트라 글자 경계다
            out.push_str(self.src.get(run..self.pos).ok_or(SyntaxError)?);
            match self.next_byte()? {
                b'"' => return Ok(out),
                b'\\' => self.escape(&mut out)?,
                _ => return Err(SyntaxError),
            }
        }
    }

    fn escape(&mut self, out: &mut String) -> Result<(), SyntaxError> {
        let c = match self.next_byte()? {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => self.unicode_escape()?,
            _ => return Err(SyntaxError),
        };
        out.push(c);
        Ok(())
    }

    /// `\uXXXX`. 높은 서로게이트 바로 뒤에 낮은 서로게이트 이스케이프가 오면 한 글자다. 짝이 없으면 U+FFFD 로 두고 표시한다
    fn unicode_escape(&mut self) -> Result<char, SyntaxError> {
        let unit = u32::from(self.hex4()?);
        let c = match unit {
            0xD800..=0xDBFF => self
                .low_surrogate()
                .and_then(|low| char::from_u32(0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00))),
            0xDC00..=0xDFFF => None,
            _ => char::from_u32(unit),
        };
        Ok(c.unwrap_or_else(|| {
            self.has_lone_surrogate = true;
            '\u{FFFD}'
        }))
    }

    /// 바로 뒤가 `\uDC00`–`\uDFFF` 이면 읽는다
    fn low_surrogate(&mut self) -> Option<u32> {
        let rest = self.bytes().get(self.pos..)?;
        if !rest.starts_with(b"\\u") {
            return None;
        }
        let unit = u32::from(parse_hex4(rest.get(2..6)?)?);
        if !(0xDC00..=0xDFFF).contains(&unit) {
            return None;
        }
        self.pos += 6;
        Some(unit)
    }

    fn hex4(&mut self) -> Result<u16, SyntaxError> {
        let end = self.pos + 4;
        let unit = self
            .bytes()
            .get(self.pos..end)
            .and_then(parse_hex4)
            .ok_or(SyntaxError)?;
        self.pos = end;
        Ok(unit)
    }
}

/// 16진 네 자리
fn parse_hex4(digits: &[u8]) -> Option<u16> {
    digits.iter().try_fold(0u16, |acc, &d| {
        let digit = char::from(d).to_digit(16)?;
        Some(acc << 4 | digit as u16)
    })
}

/// JS 객체 키 순서: 배열 인덱스 키(0..=2^32-2 의 정규 10진 표기)가 수 순서로 먼저, 나머지는 만든 순서다
pub(crate) fn js_key_order(mut entries: Vec<(String, Json)>) -> Vec<(String, Json)> {
    if entries.iter().any(|(key, _)| array_index(key).is_some()) {
        entries.sort_by_key(|(key, _)| array_index(key).map_or((1, 0), |i| (0, i)));
    }
    entries
}

fn array_index(key: &str) -> Option<u32> {
    let is_canonical = key == "0"
        || (!key.is_empty() && !key.starts_with('0') && key.bytes().all(|b| b.is_ascii_digit()));
    if !is_canonical {
        return None;
    }
    key.parse().ok().filter(|&i| i != u32::MAX)
}

/// 본문을 읽는 방법 (Content-Type 의 미디어 타입)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    /// Content-Type 도 본문도 없다: 본문은 undefined 다
    Empty,
    /// `application/json`
    Json,
    /// `text/plain`: 문자열로 받는다
    Text,
    /// `multipart/form-data`: 본문은 undefined 이고 라우트가 따로 읽는다 (`req.isMultipart()`)
    Multipart,
}

/// 본문 단계의 거부
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyError {
    /// 400: 빈 JSON, 깨진 JSON, `__proto__`·`constructor.prototype` 키, content-length 와 다른 길이
    Invalid,
    /// 413: 라우트 한도를 넘었다 (본문을 읽는 쪽이 낸다)
    TooLarge,
    /// 415: Content-Type 의 형식이 깨졌다 (`foo`, 빈 값, `application /json` 등). 404 경로에서도 낸다
    InvalidMediaType,
    /// 415: 형식은 맞는데 읽는 파서가 없거나, Content-Type 없이 본문이 있다. 404 경로에서는 내지 않는다
    UnsupportedMediaType,
}

impl BodyError {
    pub fn status(self) -> StatusCode {
        match self {
            BodyError::Invalid => StatusCode::BAD_REQUEST,
            BodyError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            BodyError::InvalidMediaType | BodyError::UnsupportedMediaType => {
                StatusCode::UNSUPPORTED_MEDIA_TYPE
            }
        }
    }

    /// 파서가 낸 오류(400·413)에는 `connection: close` 를 붙인다. 415 는 파서를 고르기 전이라 붙이지 않는다
    pub fn closes_connection(self) -> bool {
        matches!(self, BodyError::Invalid | BodyError::TooLarge)
    }

    /// 라우트가 없는(404) 요청이면 이 오류를 내지 않고, 본문을 읽지 않은 채 404 처리기로 간다 (content-type-parser.js run 의 is404)
    pub fn skips_on_404(self) -> bool {
        self == BodyError::UnsupportedMediaType
    }
}

/// Content-Type 으로 파서를 고른다. 없으면 본문이 있을 때만 415 다 (handle-request.js)
pub fn body_kind(headers: &HeaderMap) -> Result<BodyKind, BodyError> {
    let Some(content_type) = headers.get(header::CONTENT_TYPE) else {
        return if is_empty_body(headers) {
            Ok(BodyKind::Empty)
        } else {
            Err(BodyError::UnsupportedMediaType)
        };
    };
    // Node 는 헤더 바이트를 latin1 로 읽는다
    let latin1: String = content_type
        .as_bytes()
        .iter()
        .map(|&b| char::from(b))
        .collect();
    match media_type(&latin1).as_deref() {
        Some("application/json") => Ok(BodyKind::Json),
        Some("text/plain") => Ok(BodyKind::Text),
        Some("multipart/form-data") => Ok(BodyKind::Multipart),
        Some(_) => Err(BodyError::UnsupportedMediaType),
        None => Err(BodyError::InvalidMediaType),
    }
}

/// `isEmptyBody`: transfer-encoding 이 없고 content-length 가 없거나 정확히 `0` 이다 (handle-request.js)
pub(crate) fn is_empty_body(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_LENGTH)
        .is_none_or(|v| v.as_bytes() == b"0")
        && headers.get(header::TRANSFER_ENCODING).is_none()
}

/// Fastify ContentType (lib/content-type.js): `;` 앞을 첫 `/` 로 나눠 type 은 앞의, subtype 은 뒤의 JS 공백을 떼고
/// 소문자로 바꾼다. 둘 다 토큰이어야 하고, 아니면 None(isValid false) 이다. 매개변수(charset 등)는 고르는 데 쓰지 않는다
fn media_type(value: &str) -> Option<String> {
    let media = value.split(';').next().unwrap_or(value);
    let (main, sub) = media.split_once('/')?;
    let main = js_trim_start(main).to_ascii_lowercase();
    let sub = js_trim_end(sub).to_ascii_lowercase();
    (is_token(&main) && is_token(&sub)).then(|| format!("{main}/{sub}"))
}

fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_!#$%&'*+.^`|~-".contains(&b))
}

/// 고른 파서로 본문을 읽는다. 본문이 없거나 multipart 면 None(undefined) 이다
pub fn parse_body(
    kind: BodyKind,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Option<Parsed>, BodyError> {
    match kind {
        BodyKind::Empty | BodyKind::Multipart => Ok(None),
        BodyKind::Text => Ok(Some(Parsed {
            value: Json::String(decode(headers, body)?),
            has_lone_surrogate: false,
        })),
        BodyKind::Json => {
            let text = decode(headers, body)?;
            if text.is_empty() {
                return Err(BodyError::Invalid);
            }
            secure_parse(&text)
                .map(Some)
                .map_err(|_| BodyError::Invalid)
        }
    }
}

/// secure-json-parse: 앞 BOM 하나를 떼고 JSON.parse 한 뒤, `__proto__`·`constructor.prototype` 키가 있으면 거부한다.
/// multipart 의 JSON 필드(Content-Type `application/json`)도 이것으로 읽는다
pub(crate) fn secure_parse(text: &str) -> Result<Parsed, SyntaxError> {
    let parsed = parse_json(text.strip_prefix('\u{FEFF}').unwrap_or(text))?;
    if has_prototype_key(&parsed.value) {
        return Err(SyntaxError);
    }
    Ok(parsed)
}

/// UTF-8 로 읽고 잘못된 바이트는 U+FFFD 로 바꾼다. 바꾼 뒤의 바이트 수가 content-length 와 다르면 400 이다 (content-type-parser.js rawBody)
fn decode(headers: &HeaderMap, body: &[u8]) -> Result<String, BodyError> {
    let text = String::from_utf8_lossy(body).into_owned();
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    match declared {
        Some(length) if length != text.len() => Err(BodyError::Invalid),
        _ => Ok(text),
    }
}

/// secure-json-parse filter: 어느 깊이든 `__proto__` 키나, 값이 `prototype` 키를 가진 객체인 `constructor` 키
fn has_prototype_key(root: &Json) -> bool {
    let mut pending = vec![root];
    while let Some(value) = pending.pop() {
        match value {
            Json::Array(items) => pending.extend(items),
            Json::Object(entries) => {
                for (key, child) in entries {
                    if key == "__proto__"
                        || (key == "constructor" && child.get("prototype").is_some())
                    {
                        return true;
                    }
                    pending.push(child);
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests;
