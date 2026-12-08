//! multipart/form-data 읽기 (@fastify/multipart 10 의 `req.parts()` 와 그 아래 @fastify/busboy·Dicer, 정찰 §2.8).
//!
//! 본문은 셸이 읽지 않고 라우트가 [`Multipart::next_part`] 로 한 파트씩 당겨 읽는다. 파일 파트의 데이터는
//! [`Multipart::file_chunk`]·[`Multipart::file_to_vec`] 로 읽고, 읽지 않은 채 다음 파트로 가면 나머지를 버린다.
//!
//! Node 와 다른 점(문서화한 차이):
//! - 한도(parts·files·fields) 오류는 그 파트에서 바로 Err 다. Node 는 다음 틱에 반복자를 끝내며 같은 오류를 준다
//! - busboy 가 청크 경계에서 보이는 버릇(헤더 끝 `\r\n\r\n` 이 두 청크에 걸칠 때 등)은 따라 하지 않는다. 본문을 이어 붙여 찾는다
mod params;
#[cfg(test)]
mod tests;

use std::fmt;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, header};
use http_body_util::BodyExt;

use crate::json_body::{Parsed, secure_parse};
use crate::limits::MultipartLimits;
use params::{Param, PartHeader, basename, decode_text, find, latin1, parse_header, parse_params};

/// 헤더 끝
const HEADER_END: &[u8] = b"\r\n\r\n";
/// Object.prototype 의 이름. 필드·파일 이름으로 오면 그 파트를 버리고 400 을 남긴다 (`name in Object.prototype`)
const PROTOTYPE_NAMES: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

/// multipart 오류. 상태·코드는 @fastify/multipart·busboy 의 것이다. 500 은 처리되지 않은 오류로 로그에 남는다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultipartError {
    /// 406 FST_INVALID_MULTIPART_CONTENT_TYPE: multipart 요청이 아니다
    NotMultipart,
    /// 500: Content-Type 에 boundary 가 없다
    BoundaryNotFound,
    /// 413 FST_PARTS_LIMIT
    PartsLimit,
    /// 413 FST_FILES_LIMIT
    FilesLimit,
    /// 413 FST_FIELDS_LIMIT
    FieldsLimit,
    /// 413 FST_REQ_FILE_TOO_LARGE: 파일이 한도를 넘었다
    FileTooLarge,
    /// 400 FST_PROTO_VIOLATION: Object.prototype 이름의 필드·파일
    ProtoViolation,
    /// 406 FST_INVALID_JSON_FIELD_ERROR: Content-Type 이 JSON 인 필드가 JSON 이 아니다
    InvalidJsonField,
    /// 400 FST_MP_PREMATURE_CLOSE: 본문을 읽다 연결이 끊겼다
    PrematureClose,
    /// 500: 끝 boundary 전에 본문이 끝났다
    UnexpectedEnd,
    /// 500: 파일 파트를 읽는 중에 본문이 끝났다
    PartTerminatedEarly,
}

impl MultipartError {
    pub fn status(self) -> StatusCode {
        match self {
            Self::NotMultipart | Self::InvalidJsonField => StatusCode::NOT_ACCEPTABLE,
            Self::PartsLimit | Self::FilesLimit | Self::FieldsLimit | Self::FileTooLarge => {
                StatusCode::PAYLOAD_TOO_LARGE
            }
            Self::ProtoViolation | Self::PrematureClose => StatusCode::BAD_REQUEST,
            Self::BoundaryNotFound | Self::UnexpectedEnd | Self::PartTerminatedEarly => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }

    /// Fastify 오류 코드 (app.ts clientMessage 가 413 문구를 고른다)
    pub fn code(self) -> Option<&'static str> {
        Some(match self {
            Self::NotMultipart => "FST_INVALID_MULTIPART_CONTENT_TYPE",
            Self::PartsLimit => "FST_PARTS_LIMIT",
            Self::FilesLimit => "FST_FILES_LIMIT",
            Self::FieldsLimit => "FST_FIELDS_LIMIT",
            Self::FileTooLarge => "FST_REQ_FILE_TOO_LARGE",
            Self::ProtoViolation => "FST_PROTO_VIOLATION",
            Self::InvalidJsonField => "FST_INVALID_JSON_FIELD_ERROR",
            Self::PrematureClose => "FST_MP_PREMATURE_CLOSE",
            Self::BoundaryNotFound | Self::UnexpectedEnd | Self::PartTerminatedEarly => {
                return None;
            }
        })
    }
}

impl fmt::Display for MultipartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotMultipart => "the request is not multipart",
            Self::BoundaryNotFound => "Multipart: Boundary not found",
            Self::PartsLimit => "reach parts limit",
            Self::FilesLimit => "reach files limit",
            Self::FieldsLimit => "reach fields limit",
            Self::FileTooLarge => "request file too large",
            Self::ProtoViolation => "prototype property is not allowed as field name",
            Self::InvalidJsonField => {
                "a request field is not a valid JSON as declared by its Content-Type"
            }
            Self::PrematureClose => {
                "the request was closed before the multipart data was fully parsed"
            }
            Self::UnexpectedEnd => "Unexpected end of multipart data",
            Self::PartTerminatedEarly => {
                "Part terminated early due to unexpected end of multipart data"
            }
        })
    }
}

impl std::error::Error for MultipartError {}

/// 한 파트
#[derive(Debug)]
pub enum Part {
    Field(Field),
    /// 데이터는 [`Multipart::file_chunk`]·[`Multipart::file_to_vec`] 로 읽는다
    File(FilePart),
}

/// 필드 파트 (`part.type === 'field'`)
#[derive(Debug)]
pub struct Field {
    /// `name` 매개변수 (없으면 None, Node 의 undefined)
    pub name: Option<String>,
    pub value: FieldValue,
    /// JSON 으로 읽었으면 `application/json`
    pub mimetype: String,
    pub encoding: String,
    /// 값이 fieldSize 를 넘어 잘렸다
    pub truncated: bool,
}

/// 필드 값: 문자열, 또는 Content-Type 이 `application/json` 이면 secure-json-parse 결과(서로게이트 검사는 라우트가 한다)
#[derive(Debug)]
pub enum FieldValue {
    Text(String),
    Json(Parsed),
}

/// 파일 파트 (`part.type === 'file'`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePart {
    pub name: Option<String>,
    pub filename: Option<String>,
    pub mimetype: String,
    pub encoding: String,
}

/// 어디까지 읽었나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// 첫 boundary 앞(버린다)
    Preamble,
    /// boundary 바로 뒤: `--` 면 끝, 아니면 새 파트
    Boundary,
    /// 이 파트의 나머지를 버린다
    Skip,
    /// 파일 데이터: 지금까지 센 바이트
    File {
        size: u64,
    },
    Finished,
}

/// 본문에서 다음으로 꺼낸 것
enum Chunk {
    Data(Vec<u8>),
    /// boundary 를 만났다 (그 boundary 까지 소비했다)
    End,
    Eof,
}

/// `req.parts()` 반복자
pub struct Multipart {
    source: Body,
    buf: Vec<u8>,
    /// `\r\n--` + boundary
    needle: Vec<u8>,
    limits: MultipartLimits,
    phase: Phase,
    eof: bool,
    /// 본문 바이트를 하나라도 받았다. 빈 본문은 빈 폼이다
    saw_data: bool,
    parts: usize,
    files: usize,
    fields: usize,
    /// 지금 파일이 한도를 넘었다 (`part.file.truncated`)
    truncated: bool,
    /// 끝에 돌려줄 오류. 나중 것이 이긴다 (lastError)
    deferred: Option<MultipartError>,
}

impl Multipart {
    /// busboy 생성: Content-Type 의 `boundary` 매개변수가 없으면 500 이다
    pub fn new(
        headers: &HeaderMap,
        source: Body,
        limits: MultipartLimits,
    ) -> Result<Self, MultipartError> {
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .map(|v| latin1(v.as_bytes()))
            .unwrap_or_default();
        let boundary = parse_params(&content_type)
            .into_iter()
            .find_map(|param| match param {
                Param::Pair(key, value) if key.eq_ignore_ascii_case("boundary") => Some(value),
                _ => None,
            })
            .ok_or(MultipartError::BoundaryNotFound)?;
        Ok(Self {
            source,
            buf: Vec::new(),
            needle: [b"\r\n--", boundary.as_bytes()].concat(),
            limits,
            phase: Phase::Preamble,
            eof: false,
            saw_data: false,
            parts: 0,
            files: 0,
            fields: 0,
            truncated: false,
            deferred: None,
        })
    }

    /// 다음 파트. 끝이면 None (남긴 오류가 있으면 그 오류)
    pub async fn next_part(&mut self) -> Result<Option<Part>, MultipartError> {
        loop {
            match self.phase {
                Phase::Finished => return self.deferred.take().map_or(Ok(None), Err),
                Phase::Preamble | Phase::Skip | Phase::File { .. } => {
                    if !self.skip_segment().await? {
                        return self.end_of_data(false);
                    }
                    self.phase = Phase::Boundary;
                }
                Phase::Boundary => {
                    if let Some(part) = self.after_boundary().await? {
                        return Ok(Some(part));
                    }
                }
            }
        }
    }

    /// 지금 파일 파트의 다음 데이터 조각. 파트가 끝나면 None. fileSize 를 넘은 부분은 버리고 [`Self::file_truncated`] 로 표시한다
    pub async fn file_chunk(&mut self) -> Result<Option<Vec<u8>>, MultipartError> {
        let Phase::File { size } = self.phase else {
            return Ok(None);
        };
        if self.truncated {
            // 한도를 넘은 뒤의 데이터는 버린다 (busboy 는 data 리스너를 뗀다)
            if !self.skip_segment().await? {
                return self.end_of_data(true).map(|_| None);
            }
            self.phase = Phase::Boundary;
            return Ok(None);
        }
        match self.next_chunk().await? {
            Chunk::Data(data) => {
                let total = size + data.len() as u64;
                self.phase = Phase::File { size: total };
                if total <= self.limits.file_size {
                    return Ok(Some(data));
                }
                self.mark_truncated();
                let room = self.limits.file_size.saturating_sub(size);
                let kept = usize::try_from(room).unwrap_or(usize::MAX).min(data.len());
                Ok(Some(data[..kept].to_vec()))
            }
            Chunk::End => {
                self.phase = Phase::Boundary;
                Ok(None)
            }
            Chunk::Eof => self.end_of_data(true).map(|_| None),
        }
    }

    /// `part.toBuffer()`: 파일 파트를 끝까지 읽는다. 한도를 넘었으면 413 이다
    pub async fn file_to_vec(&mut self) -> Result<Vec<u8>, MultipartError> {
        let mut out = Vec::new();
        while let Some(data) = self.file_chunk().await? {
            out.extend_from_slice(&data);
        }
        if self.truncated {
            return Err(MultipartError::FileTooLarge);
        }
        Ok(out)
    }

    /// `part.file.truncated`: 지금(또는 마지막) 파일이 fileSize 를 넘었다
    pub fn file_truncated(&self) -> bool {
        self.truncated
    }

    fn mark_truncated(&mut self) {
        self.truncated = true;
        self.deferred = Some(MultipartError::FileTooLarge);
    }

    /// boundary 뒤: 끝 표시(`--`)인지 보고, 아니면 파트 헤더를 읽어 파트를 만든다. 버리는 파트면 None
    async fn after_boundary(&mut self) -> Result<Option<Part>, MultipartError> {
        while self.buf.len() < 2 && !self.eof {
            self.fill().await?;
        }
        if self.buf.starts_with(b"--") {
            // 끝 boundary 뒤(trailer)는 보지 않는다
            self.phase = Phase::Finished;
            return Ok(None);
        }
        self.parts += 1;
        if self.parts > self.limits.parts {
            return Err(self.stop(MultipartError::PartsLimit));
        }
        self.phase = Phase::Skip;
        let Some(header) = self.read_header().await? else {
            return Ok(None);
        };
        self.start_part(&header).await
    }

    /// 한도 오류: 반복자를 끝낸다
    fn stop(&mut self, err: MultipartError) -> MultipartError {
        self.phase = Phase::Finished;
        self.deferred = None;
        err
    }

    /// 파트 헤더(`\r\n\r\n` 앞, headerSize 바이트까지). 헤더가 끝나기 전에 boundary·본문 끝이 오면 None 이고 그 파트는 없다
    async fn read_header(&mut self) -> Result<Option<PartHeader>, MultipartError> {
        let mut stored = Vec::new();
        loop {
            let needle = find(&self.buf, &self.needle);
            let limit = match needle {
                Some(at) => at,
                None if self.eof => self.buf.len(),
                None => self.buf.len().saturating_sub(self.needle.len() - 1),
            };
            if let Some(end) = find(&self.buf[..limit], HEADER_END) {
                self.store_header(&mut stored, end);
                self.consume(end + HEADER_END.len());
                return Ok(Some(parse_header(&stored, self.limits.header_pairs)));
            }
            if needle.is_some() || self.eof {
                // 헤더 없이 끝난 파트는 아무것도 내지 않는다 (나머지는 Skip 이 버린다)
                return Ok(None);
            }
            // `\r\n\r\n` 이 걸칠 수 있는 끝 3바이트는 남긴다
            let keep_from = limit.saturating_sub(HEADER_END.len() - 1);
            self.store_header(&mut stored, keep_from);
            self.consume(keep_from);
            self.fill().await?;
        }
    }

    fn store_header(&self, stored: &mut Vec<u8>, len: usize) {
        let room = self.limits.header_size.saturating_sub(stored.len());
        stored.extend_from_slice(&self.buf[..len.min(room)]);
    }

    /// busboy 의 'header' 처리와 @fastify/multipart 의 onField·onFile
    async fn start_part(&mut self, header: &PartHeader) -> Result<Option<Part>, MultipartError> {
        let first = |name: &str| header.get(name).and_then(|v| v.first());
        let (mimetype, charset) = content_type(first("content-type"));
        let Some((name, filename)) = first("content-disposition").and_then(|v| disposition(v))
        else {
            return Ok(None);
        };
        let encoding = first("content-transfer-encoding")
            .map_or_else(|| "7bit".to_owned(), |v| v.to_lowercase());
        let is_prototype = name
            .as_deref()
            .is_some_and(|n| PROTOTYPE_NAMES.contains(&n));
        if mimetype == "application/octet-stream" || filename.is_some() {
            let file = FilePart {
                name,
                filename,
                mimetype,
                encoding,
            };
            return self.start_file(file, is_prototype);
        }
        if self.fields == self.limits.fields {
            return Err(self.stop(MultipartError::FieldsLimit));
        }
        self.fields += 1;
        let (raw, truncated) = self.read_field().await?;
        if is_prototype {
            self.deferred = Some(MultipartError::ProtoViolation);
            return Ok(None);
        }
        let text = if raw.is_empty() {
            String::new()
        } else {
            decode_text(&latin1(&raw), &charset)
        };
        let field = Field {
            name,
            value: FieldValue::Text(text),
            mimetype,
            encoding,
            truncated,
        };
        Ok(self.json_field(field).map(Part::Field))
    }

    /// 파일 파트: files 한도를 세고, 금지된 이름(`__proto__` 등)이면 오류를 남기고 버린다
    fn start_file(
        &mut self,
        file: FilePart,
        is_prototype: bool,
    ) -> Result<Option<Part>, MultipartError> {
        if self.files == self.limits.files {
            return Err(self.stop(MultipartError::FilesLimit));
        }
        self.files += 1;
        if is_prototype {
            self.deferred = Some(MultipartError::ProtoViolation);
            return Ok(None);
        }
        self.phase = Phase::File { size: 0 };
        self.truncated = false;
        Ok(Some(Part::File(file)))
    }

    /// Content-Type 이 `application/json…` 인 필드는 JSON 으로 읽는다. 잘렸거나 깨졌으면 406 을 남기고 버린다
    fn json_field(&mut self, field: Field) -> Option<Field> {
        if !field.mimetype.starts_with("application/json") {
            return Some(field);
        }
        let FieldValue::Text(text) = &field.value else {
            return Some(field);
        };
        match secure_parse(text).ok().filter(|_| !field.truncated) {
            Some(parsed) => Some(Field {
                value: FieldValue::Json(parsed),
                mimetype: "application/json".into(),
                ..field
            }),
            None => {
                self.deferred = Some(MultipartError::InvalidJsonField);
                None
            }
        }
    }

    /// 필드 값 바이트(fieldSize 까지)와 잘렸는지. 파트 끝까지 읽는다
    async fn read_field(&mut self) -> Result<(Vec<u8>, bool), MultipartError> {
        let mut value = Vec::new();
        let mut truncated = false;
        loop {
            match self.next_chunk().await? {
                Chunk::Data(data) => {
                    let room = self.limits.field_size.saturating_sub(value.len());
                    truncated |= data.len() > room;
                    value.extend_from_slice(&data[..data.len().min(room)]);
                }
                Chunk::End => {
                    self.phase = Phase::Boundary;
                    return Ok((value, truncated));
                }
                Chunk::Eof => {
                    self.end_of_data(false)?;
                    return Ok((value, truncated));
                }
            }
        }
    }

    /// 다음 boundary 까지 버린다. 파일을 읽다 만 것이면 버리는 바이트도 fileSize 에 센다. 본문이 끝났으면 false
    async fn skip_segment(&mut self) -> Result<bool, MultipartError> {
        loop {
            match self.next_chunk().await? {
                Chunk::Data(data) => {
                    if let Phase::File { size } = self.phase {
                        let total = size + data.len() as u64;
                        self.phase = Phase::File { size: total };
                        if total > self.limits.file_size && !self.truncated {
                            self.mark_truncated();
                        }
                    }
                }
                Chunk::End => return Ok(true),
                Chunk::Eof => return Ok(false),
            }
        }
    }

    /// 끝 boundary 전에 본문이 끝났다. 빈 본문은 빈 폼이다
    fn end_of_data(&mut self, in_file: bool) -> Result<Option<Part>, MultipartError> {
        self.phase = Phase::Finished;
        if !self.saw_data {
            return self.deferred.take().map_or(Ok(None), Err);
        }
        self.deferred = None;
        Err(if in_file {
            MultipartError::PartTerminatedEarly
        } else {
            MultipartError::UnexpectedEnd
        })
    }

    /// 지금 조각의 다음 데이터. boundary 가 걸칠 수 있는 끝부분은 다음 읽기까지 남긴다
    async fn next_chunk(&mut self) -> Result<Chunk, MultipartError> {
        loop {
            match find(&self.buf, &self.needle) {
                Some(0) => {
                    self.consume(self.needle.len());
                    return Ok(Chunk::End);
                }
                Some(at) => return Ok(Chunk::Data(self.take(at))),
                None if self.eof && self.buf.is_empty() => return Ok(Chunk::Eof),
                None if self.eof => return Ok(Chunk::Data(self.take(self.buf.len()))),
                None => {
                    let safe = self.buf.len().saturating_sub(self.needle.len() - 1);
                    if safe > 0 {
                        return Ok(Chunk::Data(self.take(safe)));
                    }
                    self.fill().await?;
                }
            }
        }
    }

    fn take(&mut self, len: usize) -> Vec<u8> {
        self.buf.drain(..len).collect()
    }

    fn consume(&mut self, len: usize) {
        self.buf.drain(..len);
    }

    /// 본문 프레임 하나를 더 읽는다. Dicer 처럼 첫 데이터 앞에 `\r\n` 을 붙인다
    async fn fill(&mut self) -> Result<(), MultipartError> {
        match self.source.frame().await {
            None => self.eof = true,
            Some(Err(_)) => return Err(self.stop(MultipartError::PrematureClose)),
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref().filter(|d| !d.is_empty()) {
                    if !self.saw_data {
                        self.saw_data = true;
                        self.buf.extend_from_slice(b"\r\n");
                    }
                    self.buf.extend_from_slice(data);
                }
            }
        }
        Ok(())
    }
}

/// 파트 Content-Type 의 (소문자 미디어 타입, 문자셋). 없으면 `text/plain`·`utf8`
fn content_type(value: Option<&String>) -> (String, String) {
    let mut mimetype = None;
    let mut charset = None;
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        if !value.contains([';', ' ', '\t']) {
            mimetype = Some(value.to_lowercase());
        } else {
            let parsed = parse_params(value);
            if let Some(Param::Bare(first)) = parsed.first()
                && !first.is_empty()
            {
                mimetype = Some(first.to_lowercase());
                charset = parsed.iter().find_map(|p| match p {
                    Param::Pair(k, v) if k.eq_ignore_ascii_case("charset") => {
                        Some(v.to_lowercase())
                    }
                    _ => None,
                });
            }
        }
    }
    (
        mimetype.unwrap_or_else(|| "text/plain".into()),
        charset.unwrap_or_else(|| "utf8".into()),
    )
}

/// Content-Disposition 의 (name, filename). `form-data` 가 아니거나 이름에 줄바꿈이 있으면 None(그 파트를 버린다)
fn disposition(value: &str) -> Option<(Option<String>, Option<String>)> {
    let parsed = parse_params(value);
    match parsed.first() {
        Some(Param::Bare(kind)) if kind.eq_ignore_ascii_case("form-data") => {}
        _ => return None,
    }
    let has_line_break = |s: &str| s.contains(['\r', '\n']);
    let (mut name, mut filename) = (None, None);
    for param in &parsed {
        let Param::Pair(key, value) = param else {
            continue;
        };
        if key.eq_ignore_ascii_case("name") {
            if has_line_break(value) {
                return None;
            }
            name = Some(value.clone());
        } else if key.eq_ignore_ascii_case("filename") {
            if has_line_break(value) {
                return None;
            }
            filename = Some(basename(value));
        }
    }
    Some((name, filename))
}
