//! busboy 의 헤더 해석 (@fastify/busboy lib/utils/parseParams.js·decodeText.js, deps/dicer/lib/HeaderParser.js).
//! 헤더 바이트는 latin1 로 읽는다(Node 의 'binary')
use std::collections::HashMap;

/// parseParams 결과의 한 항목: 이름 없는 값(`form-data`) 또는 `이름=값`
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Param {
    Bare(String),
    Pair(String, String),
}

/// 파트 헤더: 소문자 이름 → 값 목록 (latin1)
pub(crate) type PartHeader = HashMap<String, Vec<String>>;

pub(crate) fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// latin1 문자열을 바이트로 (U+00FF 를 넘는 글자는 없다)
fn latin1_bytes(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(c).unwrap_or(b'?'))
        .collect()
}

/// `decodeUtf8Text`: 0x7F 를 넘는 글자가 있으면 latin1 바이트를 UTF-8 로 다시 읽는다(깨진 바이트는 U+FFFD)
pub(crate) fn decode_utf8_text(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    String::from_utf8_lossy(&latin1_bytes(text)).into_owned()
}

/// `decodeText(text, 'binary', charset)`. utf8·latin1 묶음만 안다.
/// shortcut: utf16le·base64 등 다른 문자셋은 utf8 로 읽는다, 그런 파트를 받아야 할 때 decoders 를 옮긴다
pub(crate) fn decode_text(text: &str, charset: &str) -> String {
    let is_latin1 = |name: &str| {
        matches!(
            name,
            "latin1"
                | "ascii"
                | "us-ascii"
                | "iso-8859-1"
                | "iso8859-1"
                | "iso88591"
                | "iso_8859-1"
                | "windows-1252"
                | "iso_8859-1:1987"
                | "cp1252"
                | "x-cp1252"
        )
    };
    if is_latin1(charset) || is_latin1(&charset.to_lowercase()) {
        text.to_owned()
    } else {
        decode_utf8_text(text)
    }
}

/// `parseParams`: `;` 로 나눈 매개변수. RFC 2231 `이름*=charset''값` 도 읽는다
pub(crate) fn parse_params(text: &str) -> Vec<Param> {
    if !text.contains(';') {
        return vec![Param::Bare(decode_utf8_text(text))];
    }
    if let Some(fast) = form_data_disposition(text) {
        return fast;
    }
    let mut slow = Slow::default();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if slow.skips(c) {
            // 닫는 따옴표 뒤는 다음 `;` 까지 버린다
            if slow.after_quote {
                slow.after_quote = false;
                while i < chars.len() && chars[i] != ';' {
                    i += 1;
                }
            }
            continue;
        }
        slow.tmp.push(c);
    }
    slow.finish()
}

/// `parseFormDataDisposition`: 흔한 `form-data; name="…"[; filename="…"]` 의 빠른 길. 아니면 None 이고 느린 길로 간다
fn form_data_disposition(text: &str) -> Option<Vec<Param>> {
    const PREFIX: &str = "form-data; name=\"";
    let rest = text.strip_prefix(PREFIX)?;
    let quoted = |s: &str| -> Option<usize> {
        let end = s.find('"')?;
        (!s.contains('\\')).then_some(end)
    };
    let end = quoted(rest)?;
    let mut res = vec![
        Param::Bare("form-data".into()),
        Param::Pair("name".into(), decode_utf8_text(&rest[..end])),
    ];
    let after = &rest[end + 1..];
    let Some(semicolon) = after.find(';') else {
        return Some(res);
    };
    let next = after[semicolon + 1..].trim_start_matches([' ', '\t']);
    let filename = next.strip_prefix("filename=\"")?;
    let end = quoted(filename)?;
    res.push(Param::Pair(
        "filename".into(),
        decode_utf8_text(&filename[..end]),
    ));
    Some(res)
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Key,
    Value,
    Charset,
    Lang,
}

/// parseParams 의 느린 길 상태
#[derive(Default)]
struct Slow {
    res: Vec<Param>,
    /// `res[p] = [tmp, undefined]` 로 시작한 이름
    pending: Option<String>,
    state: State,
    charset: String,
    inquote: bool,
    escaping: bool,
    after_quote: bool,
    tmp: String,
}

impl Slow {
    /// 글자를 소비했으면 true(`continue`), tmp 에 더할 글자면 false
    fn skips(&mut self, c: char) -> bool {
        if c == '\\' && self.inquote {
            self.escaping = !self.escaping;
            return self.escaping;
        }
        if c == '"' {
            if self.escaping {
                self.escaping = false;
                return false;
            }
            if self.inquote {
                self.inquote = false;
                self.state = State::Key;
                self.after_quote = true;
            } else {
                self.inquote = true;
            }
            return true;
        }
        if self.escaping && self.inquote {
            self.tmp.push('\\');
        }
        self.escaping = false;
        self.special(c)
    }

    fn special(&mut self, c: char) -> bool {
        if matches!(self.state, State::Charset | State::Lang) && c == '\'' {
            if self.state == State::Charset {
                self.state = State::Lang;
                self.charset = self.tmp.chars().skip(1).collect();
            } else {
                self.state = State::Value;
            }
            self.tmp.clear();
            return true;
        }
        let has_entry = !self.res.is_empty() || self.pending.is_some();
        if self.state == State::Key && (c == '*' || c == '=') && has_entry {
            self.state = if c == '*' {
                State::Charset
            } else {
                State::Value
            };
            self.pending = Some(std::mem::take(&mut self.tmp));
            return true;
        }
        if !self.inquote && c == ';' {
            self.state = State::Key;
            let value = self.decoded();
            self.push(value);
            return true;
        }
        !self.inquote && (c == ' ' || c == '\t')
    }

    /// tmp 를 문자셋(있으면 `%XX` 를 바이트로 바꾼 뒤)이나 UTF-8 로 읽고 비운다
    fn decoded(&mut self) -> String {
        let tmp = std::mem::take(&mut self.tmp);
        let charset = std::mem::take(&mut self.charset);
        if tmp.is_empty() {
            return tmp;
        }
        if charset.is_empty() {
            decode_utf8_text(&tmp)
        } else {
            decode_text(&percent_to_latin1(&tmp), &charset)
        }
    }

    fn push(&mut self, value: String) {
        let entry = match self.pending.take() {
            Some(key) => Param::Pair(key, value),
            None => Param::Bare(value),
        };
        self.res.push(entry);
    }

    fn finish(mut self) -> Vec<Param> {
        let value = self.decoded();
        if self.pending.is_some() || !value.is_empty() {
            self.push(value);
        }
        self.res
    }
}

/// `/%[a-fA-F0-9][a-fA-F0-9]/g` 를 그 바이트의 latin1 글자로
fn percent_to_latin1(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let hex = |c: Option<&char>| c.and_then(|c| c.to_digit(16));
        if chars[i] == '%'
            && let (Some(high), Some(low)) = (hex(chars.get(i + 1)), hex(chars.get(i + 2)))
        {
            out.push(char::from((high * 16 + low) as u8));
            i += 3;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// HeaderParser `_parseHeader`. 빈 줄은 건너뛰고, 줄 안의 `\r`·`\n`·콜론 없는 줄을 만나면 거기서 멈춘다(읽은 것은 남긴다)
pub(crate) fn parse_header(text: &[u8], max_pairs: usize) -> PartHeader {
    let mut header = PartHeader::new();
    let mut last: Option<String> = None;
    let mut pairs = 0;
    let mut start = 0;
    while start < text.len() && pairs < max_pairs {
        let end = find(&text[start..], b"\r\n").map_or(text.len(), |i| start + i);
        let line = &text[start..end];
        let next = end + 2;
        if line.is_empty() {
            start = next;
            continue;
        }
        if line.contains(&b'\r') || line.contains(&b'\n') {
            break;
        }
        if let (Some(name), b' ' | b'\t') = (&last, line[0]) {
            if let Some(value) = header.get_mut(name).and_then(|v| v.last_mut()) {
                value.push_str(&latin1(line));
            }
            start = next;
            continue;
        }
        let Some(colon) = line.iter().position(|&b| b == b':').filter(|&c| c > 0) else {
            break;
        };
        let name = latin1(&line[..colon]).to_lowercase();
        let mut value = &line[colon + 1..];
        if let [b' ' | b'\t', rest @ ..] = value {
            value = rest;
        }
        header.entry(name.clone()).or_default().push(latin1(value));
        last = Some(name);
        pairs += 1;
        start = next;
    }
    header
}

/// needle 이 처음 나오는 자리
pub(crate) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// busboy `basename`: 마지막 `/`·`\` 뒤. `.`·`..` 은 빈 문자열이다
pub(crate) fn basename(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if name == "." || name == ".." {
        String::new()
    } else {
        name.to_owned()
    }
}
