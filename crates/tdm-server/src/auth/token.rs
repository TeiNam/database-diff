//! 세션 토큰 (auth/session.ts:6-8,21, 정찰 §4.2). 원문은 쿠키로만 내보내고 DB 에는 해시만 둔다
use base64ct::{Base64UrlUnpadded, Encoding};
use sha2::{Digest, Sha256};

const TOKEN_BYTES: usize = 32;

/// 새 세션 토큰 `(쿠키 값, DB 의 token_hash)`. 쿠키 값은 32바이트 난수의 패딩 없는 base64url(43자)이다
pub fn new_session_token() -> (String, String) {
    let mut bytes = [0; TOKEN_BYTES];
    // OS 난수원이 없으면 계속할 수 없다(입력과 무관한 실패라 panic 한다)
    getrandom::fill(&mut bytes).expect("OS 난수원을 읽을 수 없습니다");
    session_token(&bytes)
}

fn session_token(bytes: &[u8; TOKEN_BYTES]) -> (String, String) {
    let token = Base64UrlUnpadded::encode_string(bytes);
    let hash = token_hash(&token);
    (token, hash)
}

/// 토큰 문자열(원시 바이트가 아니다)의 sha256 소문자 hex. 쿠키로 받은 토큰으로 세션을 찾고 지울 때도 쓴다
pub fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{g6_kat, text, unhex};

    /// G6 sessionToken: 바이트 `00..1f` → base64url 토큰 → 토큰 문자열(원시 바이트가 아니다)의 sha256
    #[test]
    fn g6_session_token_vector() {
        let kat = g6_kat();
        let vectors = kat["sessionToken"].as_array().expect("sessionToken");
        assert!(!vectors.is_empty());
        for v in vectors {
            let bytes: [u8; TOKEN_BYTES] =
                unhex(text(&v["bytesHex"])).try_into().expect("32바이트");
            let expected = (
                text(&v["token"]).to_owned(),
                text(&v["tokenHash"]).to_owned(),
            );
            assert_eq!(session_token(&bytes), expected);
            assert_eq!(token_hash(text(&v["token"])), text(&v["tokenHash"]));
        }
    }

    /// 새 토큰은 패딩 없는 base64url 43자이고, 해시는 그 문자열의 sha256 hex 이며, 매번 다르다
    #[test]
    fn new_token_is_43_char_base64url_with_its_hash() {
        let (token, hash) = new_session_token();
        assert_eq!(token.len(), 43);
        let base64url = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        assert!(token.bytes().all(base64url), "{token}");
        assert_eq!(hash, token_hash(&token));
        assert_eq!(hash.len(), 64);
        assert!(
            hash.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_ne!(new_session_token().0, token);
    }
}
