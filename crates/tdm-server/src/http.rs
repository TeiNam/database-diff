//! 다운로드 응답 헤더 (http.ts, 정찰 §4.7)

/// `Content-Disposition`. ASCII 대체 이름과 RFC 5987 `filename*` 를 함께 준다
pub fn attachment(filename: &str) -> String {
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        ascii_fallback(filename),
        encode_rfc5987(filename)
    )
}

/// `encodeURIComponent` 에 그것이 남기는 `'()*` 까지 인코딩한다 (대문자 16진)
fn encode_rfc5987(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `/[^\x20-\x7e]|["\\%]/g` 를 `_` 로. JS 정규식은 UTF-16 단위로 보므로 BMP 밖 글자는 `__` 다
fn ascii_fallback(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '"' | '\\' | '%' => "_".to_owned(),
            ' '..='~' => c.to_string(),
            _ => "_".repeat(c.len_utf16()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{g6_kat, text};

    /// 골든 G6 `contentDisposition`: Node http.ts 의 결과와 바이트가 같다
    #[test]
    fn matches_golden_content_disposition() {
        let kat = g6_kat();
        let cases = kat["contentDisposition"].as_array().expect("배열");
        assert!(!cases.is_empty());
        for case in cases {
            assert_eq!(
                attachment(text(&case["filename"])),
                text(&case["header"]),
                "{case}"
            );
        }
    }
}
