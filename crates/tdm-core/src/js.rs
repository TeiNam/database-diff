//! JS 와 같은 결과를 내기 위한 도구: 숫자 표기·읽기, JSON 문자열 이스케이프, UTF-16 코드 단위 비교·길이·자르기, JS 공백, regex-lite 패턴 조각
use std::cmp::Ordering;

use regex_lite::Regex;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// ECMAScript `Number::toString(10)` (`1e21` → `1e+21`, `1e-7` → `1e-7`)
pub fn number_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into(); // -0 도 "0"
    }
    if x < 0.0 {
        return format!("-{}", number_to_string(-x));
    }
    if x.is_infinite() {
        return "Infinity".into();
    }
    // ryu-js 는 ECMAScript 규칙(반값은 짝수, 지수 범위)을 그대로 따른다. Rust `{:e}` 는 반값에서 큰 쪽을 골라 어긋난다
    ryu_js::Buffer::new().format_finite(x).to_owned()
}

/// `JSON.stringify(문자열)`: `"`·`\`·제어 문자만 이스케이프한다 (제어 문자는 소문자 16진, U+2028·U+2029·`/` 는 그대로)
pub fn quote_json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// JS 문자열 비교·기본 `sort()` 순서 (UTF-16 코드 단위). 비 BMP 문자는 서로게이트(0xD800..)로 비교된다
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// JS `length` (UTF-16 코드 단위 수)
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// JS `s.slice(start, end)`: 위치는 UTF-16 단위이고, 범위 밖은 끝으로 맞춘다.
/// 대리 쌍을 가르면 남은 반쪽은 U+FFFD 다 (판정 5: Rust 문자열은 외짝 서로게이트를 담지 못한다)
pub fn utf16_slice(s: &str, start: usize, end: usize) -> String {
    let units = s.encode_utf16().skip(start).take(end.saturating_sub(start));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// UTF-16 위치 → 바이트 위치. 글자 가운데(대리 쌍 사이)는 그 글자의 시작, 끝을 넘으면 `s.len()`.
/// 호출마다 O(n) 이다. 반복 경로에서 쓰지 말 것 (위치를 훑으면서 함께 센다, 판정 12)
pub fn utf16_to_byte(s: &str, pos: usize) -> usize {
    let mut units = 0;
    for (byte, c) in s.char_indices() {
        units += c.len_utf16();
        if units > pos {
            return byte;
        }
    }
    s.len()
}

/// 바이트 위치 → UTF-16 위치. 글자 가운데는 그 글자의 시작, 끝을 넘으면 전체 길이.
/// 호출마다 O(n) 이다. 반복 경로에서 쓰지 말 것 (위치를 훑으면서 함께 센다, 판정 12)
pub fn byte_to_utf16(s: &str, byte: usize) -> usize {
    s.get(..s.floor_char_boundary(byte)).map_or(0, utf16_len)
}

/// 원문 자리: UTF-16 위치(TS 와 같은 값)와 그 바이트 위치. 그 자리부터 다시 읽는 함수가 받는다
/// (UTF-16 위치만 받으면 바이트 위치를 처음부터 다시 세야 한다, 판정 12)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pos {
    pub utf16: usize,
    pub byte: usize,
}

/// JS 공백 (`\s`·`trim`·ToNumber 가 함께 쓰는 25자). Rust `char::is_whitespace` 와 달리 U+FEFF 를 넣고 U+0085 를 뺀다
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{B}' | '\u{C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// JS `trim()`
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JS `trimStart()`
pub fn js_trim_start(s: &str) -> &str {
    s.trim_start_matches(is_js_space)
}

/// JS `trimEnd()`
pub fn js_trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_space)
}

/// JS `\s` 25자의 regex-lite 클래스 안쪽 표기. 공백은 `\x20` 으로 쓴다 (`(?x)` 가 날 공백을 지운다)
macro_rules! space_chars {
    () => {
        r"\t\n\x0B\x0C\r\x20\u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}"
    };
}

/// regex-lite 패턴 조각: 대괄호 없는 JS `\s` 글자 목록. regex-lite 는 중첩 클래스를 받지 않으므로 `[\s,]` 는 `[{SPACE_CHARS},]` 로 만든다
pub const SPACE_CHARS: &str = space_chars!();

/// regex-lite 패턴 조각: JS `\s` (`is_js_space` 와 같은 25자). regex-lite 의 `\s` 는 ASCII 공백만 본다
pub const SPACE_CLASS: &str = concat!("[", space_chars!(), "]");

/// regex-lite 패턴 조각: JS `\S` (JS 공백 밖의 모든 글자). regex-lite 의 `\S` 는 ASCII 공백만 뺀다
pub const NOT_SPACE_CLASS: &str = concat!("[^", space_chars!(), "]");

/// regex-lite 패턴 조각: JS `.` (줄 끝 4자 밖의 모든 글자). regex-lite 의 `.` 은 `\n` 만 뺀다
pub const DOT_CLASS: &str = r"[^\n\r\u{2028}\u{2029}]";

/// 코드에 적은 상수 정규식을 컴파일한다 (`LazyLock` 안에서 한 번). 패턴은 입력에 따라 달라지지 않으므로 실패는 코드 오류다
pub(crate) fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("상수 정규식")
}

/// ECMAScript `Number(문자열)` (StringToNumber). JS 공백을 뗀 뒤 빈 문자열은 0, `0x`·`0o`·`0b` 정수(부호 없음),
/// `Infinity`(부호 가능), 10진 리터럴(숫자 구분자 `_` 없음)을 읽고, 그 밖은 NaN 이다
pub fn to_number(s: &str) -> f64 {
    let s = js_trim(s);
    if s.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = s.strip_prefix(prefix) {
            return radix_integer(digits, radix);
        }
    }
    if s.strip_prefix(['+', '-']).unwrap_or(s) == "Infinity" {
        return if s.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    // 이 글자들로만 이루어진 문자열에서 JS 10진 문법(부호·소수점·지수)과 Rust f64 문법은 같다. 둘 다 가장 가까운 값으로 반올림한다
    let is_decimal = s
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    if is_decimal {
        s.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

/// `0x`·`0o`·`0b` 뒤의 자리: 정확한 값을 가장 가까운 f64 로 반올림한다 (JS 와 같다).
/// 128 비트를 넘는 자리는 버리고, 버린 자리가 0 이 아닌지만 가장 낮은 비트로 남긴다 (가수가 125 비트 이상이라 f64 반올림 자리보다 한참 아래다)
fn radix_integer(digits: &str, radix: u32) -> f64 {
    if digits.is_empty() {
        return f64::NAN;
    }
    let bits = radix.trailing_zeros();
    let (mut mantissa, mut dropped, mut sticky) = (0u128, 0i32, false);
    for c in digits.chars() {
        let Some(digit) = c.to_digit(radix) else {
            return f64::NAN;
        };
        if mantissa >> (128 - bits) == 0 {
            mantissa = (mantissa << bits) | u128::from(digit);
        } else {
            dropped = dropped.saturating_add(bits as i32);
            sticky |= digit != 0;
        }
    }
    (mantissa | u128::from(sticky)) as f64 * 2f64.powi(dropped)
}

/// 판정 4: 저장하면 NaN 이 null 이 되는 TS `number` 필드 (`Column.srid`·`Index.keyBlockSize`·`Partitioning.count`).
/// 없음·`null`·수(NaN 포함) 셋을 가른다. 수는 `JSON.stringify` 처럼 NaN·±Infinity 를 null 로 쓴다.
/// 필드에는 `#[serde(default, skip_serializing_if = "StoredNum::is_absent")]` 를 붙인다 (없으면 키도 없다)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum StoredNum {
    #[default]
    Absent,
    Null,
    Num(f64),
}

impl StoredNum {
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }
}

impl Serialize for StoredNum {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Num(x) => serializer.serialize_f64(*x),
            Self::Absent | Self::Null => serializer.serialize_unit(),
        }
    }
}

impl<'de> Deserialize<'de> for StoredNum {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Option::<f64>::deserialize(deserializer)?.map_or(Self::Null, Self::Num))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_to_string_follows_ecmascript() {
        let cases = [
            (0.0, "0"),
            (-0.0, "0"),
            (1e21, "1e+21"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (123.456, "123.456"),
            (9007199254740992.0, "9007199254740992"),
            (100.0, "100"),
            (1e20, "100000000000000000000"),
            (-1.5, "-1.5"),
            (0.1, "0.1"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
        ];
        for (x, expected) in cases {
            assert_eq!(number_to_string(x), expected, "{x:e}");
        }
    }

    #[test]
    fn number_to_string_picks_even_digit_on_exact_halfway() {
        // 가장 짧은 후보 둘이 x 와 같은 거리면 ECMAScript 는 짝수를 고른다 (Rust `{:e}` 는 큰 쪽). 기대값은 node `String(x)`
        let cases = [
            (f64::from_bits(0x430c6bf526340002), "1000000000000000.2"),
            (f64::from_bits(0x431fad664aadfbc9), "2229094782303986.2"),
            (f64::from_bits(0x431d8b41278a4911), "2078971569279556.2"),
            (f64::from_bits(0x43101d8545293ae1), "1134014463889080.2"),
            (f64::from_bits(0x431bf22683697779), "1966517899648478.2"),
            (f64::from_bits(0x431333bf857f3135), "1351230557244493.2"),
            (-f64::from_bits(0x430c6bf526340002), "-1000000000000000.2"),
            (0.3, "0.3"),
            (1152921504606846976.0, "1152921504606847000"),
            (1.2345e-6, "0.0000012345"),
        ];
        for (x, expected) in cases {
            assert_eq!(number_to_string(x), expected, "{x:e}");
        }
    }

    #[test]
    fn quote_json_string_escapes_like_json_stringify() {
        // 제어 문자는 소문자 16진, U+2028·/·é·😀 은 그대로
        assert_eq!(
            quote_json_string("\u{0}\u{1f}\"\\\n\t\u{2028}/é😀"),
            "\"\\u0000\\u001f\\\"\\\\\\n\\t\u{2028}/é😀\""
        );
        assert_eq!(
            quote_json_string("\u{8}\u{c}\r\u{7f}"),
            "\"\\b\\f\\r\u{7f}\""
        );
    }

    #[test]
    fn cmp_utf16_orders_by_code_units() {
        // 😀 은 서로게이트 0xD83D 로 시작해 0xFFFF 보다 앞선다 (UTF-8·코드 포인트 순과 다르다)
        assert_eq!(cmp_utf16("😀", "\u{ffff}"), Ordering::Less);
        assert_eq!(cmp_utf16("10", "9"), Ordering::Less);
        assert_eq!(cmp_utf16("a", "a"), Ordering::Equal);
        assert_eq!(cmp_utf16("ab", "a"), Ordering::Greater);
    }

    #[test]
    fn utf16_len_counts_code_units() {
        assert_eq!(utf16_len("aé😀"), 4);
    }

    #[test]
    fn to_number_follows_ecmascript() {
        let cases = [
            (" 12 ", 12.0),
            ("0x10", 16.0),
            ("0X10", 16.0),
            ("", 0.0),
            ("\u{FEFF}5", 5.0),
            ("Infinity", f64::INFINITY),
            (".5", 0.5),
            ("5.", 5.0),
            ("1e400", f64::INFINITY),
            ("0b11", 3.0),
            ("0o17", 15.0),
            // 부호·지수·앞자리 0, 부호 있는 Infinity
            ("-Infinity", f64::NEG_INFINITY),
            ("+.5e1", 5.0),
            ("00012", 12.0),
            ("1.e5", 100000.0),
            // 2^53 을 넘는 16진은 정확한 값을 가장 가까운 값(같으면 짝수)으로 반올림한다
            ("0x20000000000001", 9007199254740992.0),
            ("0x20000000000003", 9007199254740996.0),
        ];
        for (text, expected) in cases {
            assert_eq!(to_number(text), expected, "{text:?}");
        }
        // 33 자리(128 비트 초과): 버린 자리가 모두 0 이면 짝수 쪽, 0 이 아닌 자리가 있으면 올림 (Node 로 확인한 값)
        let wide = |tail: &str| to_number(&format!("0x20000000000001{tail}"));
        assert_eq!(wide(&"0".repeat(19)), 2f64.powi(129));
        assert_eq!(
            wide(&format!("{}1", "0".repeat(18))),
            9007199254740994.0 * 2f64.powi(76)
        );
        assert!(to_number("-0").is_sign_negative());
        for text in [
            "+0x10", "-0x10", "\u{85}5", "1_000", "inf", "1.2.3", "0x", "0x1g", "1e", ".", "+",
            "infinity", "NaN",
        ] {
            assert!(to_number(text).is_nan(), "{text:?}");
        }
    }

    #[test]
    fn js_space_is_white_space_with_feff_without_85() {
        assert!(is_js_space('\u{FEFF}'));
        assert!(!is_js_space('\u{85}'));
        // JS 공백 = Unicode White_Space − U+0085 + U+FEFF (25자)
        let chars = || (0..=0x10FFFF).filter_map(char::from_u32);
        assert_eq!(chars().filter(|&c| is_js_space(c)).count(), 25);
        for c in chars() {
            let expected = (c.is_whitespace() && c != '\u{85}') || c == '\u{FEFF}';
            assert_eq!(is_js_space(c), expected, "U+{:04X}", u32::from(c));
        }
    }

    #[test]
    fn js_trim_uses_js_space() {
        assert_eq!(js_trim("\u{FEFF} a b\u{3000}\n"), "a b");
        assert_eq!(js_trim("\u{85}a\u{85}"), "\u{85}a\u{85}");
        assert_eq!(js_trim_start("\u{FEFF} a "), "a ");
        assert_eq!(js_trim_end(" a \u{2028}"), " a");
    }

    #[test]
    fn utf16_slice_cuts_code_units() {
        assert_eq!(utf16_slice("a😀b", 0, 2), "a\u{FFFD}");
        assert_eq!(utf16_slice("a😀b", 2, 4), "\u{FFFD}b");
        assert_eq!(utf16_slice("a😀b", 1, 3), "😀");
        // 범위 밖은 끝으로 맞추고, 시작이 끝보다 뒤면 빈 문자열 (JS slice)
        assert_eq!(utf16_slice("aé", 0, 10), "aé");
        assert_eq!(utf16_slice("abc", 2, 1), "");
        assert_eq!(utf16_slice("abc", 5, 9), "");
    }

    #[test]
    fn utf16_and_byte_positions_convert() {
        // UTF-16: a 0, 😀 1–2, é 3, 끝 4 / UTF-8: a 0, 😀 1..5, é 5..7, 끝 7
        let s = "a😀é";
        // 대리 쌍 가운데·글자 가운데는 그 글자의 시작, 끝을 넘으면 끝
        assert_eq!(
            [0, 1, 2, 3, 4, 9].map(|p| utf16_to_byte(s, p)),
            [0, 1, 1, 5, 7, 7]
        );
        assert_eq!(
            [0, 1, 2, 5, 6, 7, 9].map(|b| byte_to_utf16(s, b)),
            [0, 1, 1, 3, 3, 4, 4]
        );
    }

    /// regex-lite 의 문자 클래스와 `(?i)` 는 ASCII 만 본다 (JS 와 같다). `\s`·`.` 은 다르므로 SPACE_CLASS·DOT_CLASS 를 쓴다
    #[test]
    fn regex_lite_semantics_match_js() {
        let is_match =
            |pattern: &str, text: &str| regex_lite::Regex::new(pattern).unwrap().is_match(text);
        assert!(is_match("^(?i)set$", "SeT"));
        assert!(!is_match("^(?i)set$", "ſet"));
        assert!(!is_match("^(?i)k$", "\u{212A}"));
        // JS 의 /i 는 é·É 를 접지만 regex-lite 는 접지 않는다: /i 패턴에 ASCII 밖 글자를 쓰지 않는다
        assert!(!is_match("^(?i)é$", "É"));
        assert!(is_match(r"^\w$", "_"));
        assert!(!is_match(r"^\w$", "é"));
        assert!(!is_match(r"^\d$", "٣"));
        assert!(is_match(r"a\b", "aé"));
        // regex-lite 의 \s 는 ASCII 공백뿐이고 . 은 \r 에도 맞는다
        assert!(!is_match(r"^\s$", "\u{A0}"));
        assert!(is_match("^.$", "\r"));
        let space = format!("^{SPACE_CLASS}$");
        assert!(is_match(&space, "\u{FEFF}"));
        assert!(!is_match(&space, "\u{85}"));
        let dot = format!("^{DOT_CLASS}$");
        for c in ["\n", "\r", "\u{2028}", "\u{2029}"] {
            assert!(!is_match(&dot, c), "{c:?}");
        }
        assert!(is_match(&dot, "😀"));
    }

    /// 판정 11: SPACE_CHARS 는 묶음 클래스(`[{SPACE_CHARS},]`) 안에서, NOT_SPACE_CLASS 는 그대로 JS `\s`·`\S` 와 같다.
    /// U+0000–U+FFFF 전부(서로게이트 자리는 Rust 글자가 아니다)와 대리 쌍으로 쓰는 글자 몇 개. `(?x)` 에서도 공백을 잃지 않는다
    #[test]
    fn space_chars_and_not_space_class_match_js_space() {
        let bundle = regex_lite::Regex::new(&format!("^[{SPACE_CHARS},]$")).unwrap();
        let extended = regex_lite::Regex::new(&format!("(?x)^[{SPACE_CHARS}]$")).unwrap();
        let not_space = regex_lite::Regex::new(&format!("^{NOT_SPACE_CLASS}$")).unwrap();
        let astral = ['\u{10000}', '\u{1F600}', '\u{E0020}', '\u{10FFFF}'];
        let mut buf = [0; 4];
        for c in (0..=0xFFFF).filter_map(char::from_u32).chain(astral) {
            let text = c.encode_utf8(&mut buf);
            let hex = format!("U+{:04X}", u32::from(c));
            assert_eq!(bundle.is_match(text), is_js_space(c) || c == ',', "{hex}");
            assert_eq!(extended.is_match(text), is_js_space(c), "{hex}");
            assert_eq!(not_space.is_match(text), !is_js_space(c), "{hex}");
        }
    }

    #[test]
    fn space_class_matches_is_js_space() {
        let space = regex_lite::Regex::new(&format!("^{SPACE_CLASS}$")).unwrap();
        let mut buf = [0; 4];
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            assert_eq!(
                space.is_match(c.encode_utf8(&mut buf)),
                is_js_space(c),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }
}
