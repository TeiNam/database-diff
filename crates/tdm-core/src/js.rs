//! JS 와 같은 결과를 내기 위한 도구: 숫자 표기, JSON 문자열 이스케이프, UTF-16 코드 단위 비교·길이
use std::cmp::Ordering;

/// ECMAScript `Number::toString(10)`: 가장 짧은 왕복 자릿수에 지수 범위 규칙을 적용한다 (`1e21` → `1e+21`, `1e-7` → `1e-7`)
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
    // {:e} 는 가장 짧은 왕복 자릿수를 d[.ddd]e<지수> 꼴로 준다
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let (first, rest) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{first}{rest}");
    let k = 1 + rest.len() as i32; // 자릿수
    let n = exp.parse::<i32>().unwrap_or(0) + 1; // x = 0.<digits> × 10^n
    if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat(n.abs_diff(k) as usize))
    } else if 0 < n
        && n <= 21
        && let Some((int, frac)) = digits.split_at_checked(n.unsigned_abs() as usize)
    {
        format!("{int}.{frac}")
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat(n.unsigned_abs() as usize))
    } else {
        let sign = if n > 0 { '+' } else { '-' };
        let point = if rest.is_empty() { "" } else { "." };
        format!("{first}{point}{rest}e{sign}{}", (n - 1).unsigned_abs())
    }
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
}
