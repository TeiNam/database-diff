//! auth-primitives.test.ts 의 `password` 와 골든 G6 `password` KAT (정찰 §4.1, 판정 S3).
//! 같은 파일의 users·session·createAdmin 경우는 DB 를 옮기는 Task 가 옮긴다
mod common;

use common::kat::{g6_kat, text};
use tdm_server::auth::password::{dummy_hash, hash_password, verify_password};

// describe('password')

/// scrypt 해시를 만들고 검증한다
#[test]
fn creates_and_verifies_scrypt_hash() {
    let stored = hash_password("correct horse");
    assert!(stored.starts_with("scrypt$32768$8$1$"));
    assert!(verify_password("correct horse", &stored));
    assert!(!verify_password("wrong", &stored));
    assert!(!verify_password("x", "garbage"));
}

/// 손상된 저장 해시는 예외 없이 false (fail-open 방지)
#[test]
fn corrupted_stored_hash_is_false_without_error() {
    let salt = "AAAAAAAAAAAAAAAAAAAAAA==";
    let valid = hash_password("correct horse");
    let good_hash = valid.split('$').nth(5).expect("조각 6개");
    let malformed = [
        "scrypt$32768$8$1$AAAA$!!!!".to_owned(),
        format!("scrypt$32768$8$1${salt}$"),
        format!("scrypt$32768$8$1${salt}$AAAA"),
        format!("scrypt$abc$8$1${salt}${good_hash}"),
        format!("scrypt${}$8$1${salt}${good_hash}", 1u32 << 20),
        format!("{valid}$extra"),
    ];
    for stored in &malformed {
        assert!(!verify_password("anything", stored), "{stored}");
        assert!(!verify_password("", stored), "{stored}");
    }
}

// 골든 G6 `password`

/// Node 의 관대한 base64 디코더와 `Number()` 가 받아 준 변형 넷. 판정 S3 대로 Rust 는 엄격하게 읽으므로 false 다
const NODE_ONLY_LENIENT: [&str; 4] = [
    "N 을 0x8000 으로(Number())",
    "hash 패딩 없음",
    "hash 를 base64url 로",
    "salt 패딩 없음",
];

/// G6 verify 11건: 관대한 변형 넷은 Node true → Rust false 이고, 나머지 일곱은 Node 와 같다
#[test]
fn g6_verify_matches_node_except_lenient_variants() {
    let kat = g6_kat();
    let cases = kat["password"]["verify"].as_array().expect("verify 배열");
    assert_eq!(cases.len(), 11);
    let mut lenient = 0;
    for case in cases {
        let note = text(&case["note"]);
        let node = case["node"].as_bool().expect("node 결과");
        let expected = if NODE_ONLY_LENIENT.contains(&note) {
            assert!(node, "{note}: Node 가 받아 준 변형이어야 한다");
            lenient += 1;
            false
        } else {
            node
        };
        let actual = verify_password(text(&case["password"]), text(&case["stored"]));
        assert_eq!(actual, expected, "{note}");
    }
    assert_eq!(lenient, NODE_ONLY_LENIENT.len());
}

/// 없는 사용자용 dummy 해시는 실제 해시와 파라미터·길이가 같아서, 검증이 같은 scrypt 를 끝까지 돈다 (로그인 응답 시간, 정찰 §2.4)
#[test]
fn dummy_hash_runs_the_same_scrypt_as_real_hashes() {
    let dummy = dummy_hash();
    assert!(dummy.starts_with("scrypt$32768$8$1$"));
    assert_eq!(dummy.len(), hash_password("correct horse").len());
    // true 가 나오려면 저장 값을 끝까지 읽고 scrypt 를 다 돌아야 한다
    assert!(verify_password("dummy-password-for-timing", dummy));
    assert!(!verify_password("password-1234", dummy));
    // 한 번만 계산한다
    assert!(std::ptr::eq(dummy, dummy_hash()));
}
