//! 비밀번호 해시 (auth/password.ts, 정찰 §4.1). 저장 형식은 `scrypt$32768$8$1$<salt base64>$<hash base64>`(130자)다.
//! 판정 S3: 저장 값은 엄격한 base64(표준 알파벳, 패딩 필수)로만 읽는다. Node 가 받아 주던 `0x8000`·패딩 없음·base64url 변형은 false 다.
//! scrypt 라서 느리므로 HTTP 경로는 [`verify_password_limited`] 로 blocking 스레드에서 부른다
use std::error::Error;
use std::sync::OnceLock;

use base64ct::{Base64, Encoding};
use scrypt::Params;
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

// N = 2^15. 비용 값은 저장 값에서 읽지 않고 코드에 고정한다
const LOG_N: u8 = 15;
const R: u32 = 8;
const P: u32 = 1;
const KEY_LENGTH: usize = 64;
const SALT_LENGTH: usize = 16;
/// 알고리즘·파라미터 조각. 저장 값이 이 글자로 시작할 때만 검증한다(`Number()` 처럼 `0x8000` 을 받지 않는다)
const PREFIX: &str = "scrypt$32768$8$1$";
/// dummy 해시의 원래 비밀번호 (routes/auth.ts:23)
const DUMMY_PASSWORD: &str = "dummy-password-for-timing";

/// 새 salt 로 해시해 저장 형식 문자열을 만든다
pub fn hash_password(password: &str) -> String {
    let mut salt = [0; SALT_LENGTH];
    // OS 난수원이 없으면 계속할 수 없다(입력과 무관한 실패라 panic 한다)
    getrandom::fill(&mut salt).expect("OS 난수원을 읽을 수 없습니다");
    hash_with_salt(password, &salt)
}

fn hash_with_salt(password: &str, salt: &[u8; SALT_LENGTH]) -> String {
    let hash = derive(password, salt);
    let (salt, hash) = (Base64::encode_string(salt), Base64::encode_string(&hash));
    format!("{PREFIX}{salt}${hash}")
}

/// 형식·길이·파라미터가 우리가 쓰는 것과 정확히 같을 때만 scrypt 로 비교한다(상수 시간). 그 밖은 모두 false 다
pub fn verify_password(password: &str, stored: &str) -> bool {
    let Some((salt, expected)) = parse(stored) else {
        return false;
    };
    derive(password, &salt).ct_eq(&expected).into()
}

/// 저장 값의 salt·hash. 조각이 6개보다 많으면 hash 에 `$` 가 남아 디코딩에서 걸린다
fn parse(stored: &str) -> Option<([u8; SALT_LENGTH], [u8; KEY_LENGTH])> {
    let (salt, hash) = stored.strip_prefix(PREFIX)?.split_once('$')?;
    Some((decode(salt)?, decode(hash)?))
}

/// 엄격한 base64 가 정확히 N 바이트일 때만 그 바이트
fn decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    let len = Base64::decode(text, &mut bytes).ok()?.len();
    (len == N).then_some(bytes)
}

fn derive(password: &str, salt: &[u8]) -> [u8; KEY_LENGTH] {
    let params = Params::new(LOG_N, R, P).expect("고정 파라미터는 유효하다");
    let mut hash = [0; KEY_LENGTH];
    scrypt::scrypt(password.as_bytes(), salt, &params, &mut hash)
        .expect("출력 64바이트는 유효하다");
    hash
}

/// 비밀번호 scrypt 를 동시에 돌리는 수. Node libuv 스레드 풀 기본 크기 4와 같은 효과이고, 넘으면 503 이 아니라 기다린다 (판정 S9)
const PASSWORD_WORKERS: usize = 4;
static PASSWORD_PERMITS: Semaphore = Semaphore::const_new(PASSWORD_WORKERS);

/// [`verify_password`] 를 blocking 스레드에서 돌린다. 인증 없는 로그인 폭주가 blocking 스레드를 다 잡지 않게 동시 4개로 묶는다
pub async fn verify_password_limited(
    password: String,
    stored: String,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    limited(move || verify_password(&password, &stored)).await
}

/// [`hash_password`] 를 같은 자리 4개로 묶어 blocking 스레드에서 돌린다 (사용자 생성·비밀번호 재설정)
pub async fn hash_password_limited(
    password: String,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    limited(move || hash_password(&password)).await
}

/// 비밀번호 작업 한 건: 자리가 날 때까지 기다린 뒤 blocking 스레드에서 돌린다
async fn limited<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Box<dyn Error + Send + Sync>> {
    let _permit = PASSWORD_PERMITS.acquire().await?;
    Ok(tokio::task::spawn_blocking(work).await?)
}

/// 없는 사용자의 로그인도 이 해시로 [`verify_password`] 를 돌려 응답 시간으로 계정 존재를 알 수 없게 한다 (routes/auth.ts:21-23).
/// 실제 해시와 파라미터·길이가 같아 같은 scrypt 를 돈다. 첫 호출 때 한 번 계산하므로 기동할 때 미리 불러 둔다.
/// 검증 결과는 버리고 사용자가 없으면 늘 실패로 처리한다(이 해시의 원래 비밀번호는 소스에 있다)
pub fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| hash_password(DUMMY_PASSWORD))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{g6_kat, text, unhex};

    /// G6 고정 salt 벡터: 같은 salt 면 Node 와 바이트까지 같은 저장 값을 만든다. 파라미터도 G6 과 같다
    #[test]
    fn g6_fixed_salt_vector_matches_node() {
        let kat = g6_kat();
        let params = &kat["password"]["params"];
        assert_eq!(params["N"], 1u32 << LOG_N);
        assert_eq!(params["r"], R);
        assert_eq!(params["p"], P);
        assert_eq!(params["keyLen"], KEY_LENGTH);
        assert_eq!(params["saltLen"], SALT_LENGTH);
        let vectors = kat["password"]["vectors"].as_array().expect("vectors");
        assert!(!vectors.is_empty());
        for v in vectors {
            let salt: [u8; SALT_LENGTH] = unhex(text(&v["saltHex"])).try_into().expect("salt 16");
            let stored = hash_with_salt(text(&v["password"]), &salt);
            assert_eq!(stored, text(&v["stored"]));
            assert_eq!(stored.len(), 130);
        }
    }
}
