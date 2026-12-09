//! 단위·통합 테스트 공용: 골든 G6 KAT(`testdata/golden/g6-kat.json`)를 읽는다. KAT 값은 테스트에 복사하지 않고 늘 이 파일에서 읽는다
//! (통합 테스트는 `tests/common/mod.rs` 가 `#[path]` 로 같은 파일을 `common::kat` 으로 쓴다)
// 테스트마다 쓰는 도우미가 달라 안 쓰는 항목 경고를 끈다
#![allow(dead_code)]

use serde_json::Value;

/// g6-kat.json 전체 (정찰 §4, testdata/golden/README.md 의 G6)
pub fn g6_kat() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/golden/g6-kat.json"
    );
    let json = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&json).expect("g6-kat.json 은 JSON 이다")
}

/// KAT 의 문자열 값
pub fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("문자열이 아닙니다: {value}"))
}

/// 16진 문자열의 바이트
pub fn unhex(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2), "16진 길이가 홀수입니다: {hex}");
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("16진 숫자"))
        .collect()
}
