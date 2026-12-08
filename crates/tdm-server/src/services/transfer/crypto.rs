//! `.tdm` 암호 계층 (services/transfer/crypto.ts, 정찰 §4.5).
//!
//! - 파일 배치: 머리(`TDME` + 형식 번호 1 + salt 16 + IV 12 = 33바이트) + AES-256-GCM 암호문(평문과 같은 길이) + 태그 16. AAD 는 머리 전체다.
//! - 키: scrypt(UTF-8 암호, salt, N=2^17, r=8, p=1, 32바이트). 프로세스 전체에서 동시 2개까지 만든다(판정 S9).
//! - 판정 S4: GCM 은 RustCrypto `aes`·`ctr`·`ghash` 로 스트리밍하고 태그는 `subtle` 로 비교한다.
//!
//! 모두 동기 함수라 `spawn_blocking` 으로 부른다
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use aes::Aes256;
use aes::cipher::{BlockCipherEncrypt, KeyInit, KeyIvInit, StreamCipher};
use axum::http::StatusCode;
use ctr::Ctr32BE;
use ghash::GHash;
use ghash::universal_hash::UniversalHash;
use scrypt::Params;
use subtle::ConstantTimeEq;

use crate::errors::AppError;

const MAGIC: &[u8; 4] = b"TDME";
const FORMAT_VERSION: u8 = 1;
const SALT_LEN: usize = 16;
const IV_LEN: usize = 12;
const TAG_LEN: usize = 16;
const FORMAT_OFFSET: usize = MAGIC.len();
const SALT_OFFSET: usize = FORMAT_OFFSET + 1;
const IV_OFFSET: usize = SALT_OFFSET + SALT_LEN;
const HEADER_LEN: usize = IV_OFFSET + IV_LEN; // 33
const KEY_LEN: usize = 32;
/// 암호화로 늘어나는 고정 바이트 수 (GCM 은 패딩이 없어 머리·태그뿐이다)
pub const ENCRYPTION_OVERHEAD_BYTES: u64 = (HEADER_LEN + TAG_LEN) as u64; // 49
/// `.tdm` 파일(암호문) 크기 상한. limits.ts `MAX_TRANSFER_BYTES` 와 같은 값이고 GCM 카운터 한도(2^32 블록)보다 훨씬 작다
pub const MAX_TRANSFER_BYTES: u64 = 512 * 1024 * 1024;

// 비용 값은 코드에 고정한다(파일에서 읽지 않는다). N = 2^17
const SCRYPT_LOG_N: u8 = 17;
const SCRYPT_R: u32 = 8;
const SCRYPT_P: u32 = 1;
// scrypt 한 번이 약 128MiB 이므로 프로세스 전체 동시 실행을 제한한다
const MAX_CONCURRENT_DERIVATIONS: usize = 2;
/// 스트리밍 단위. 16 의 배수라서 마지막 조각만 GHASH 패딩을 받는다
const CHUNK: usize = 64 * 1024;

const PASSPHRASE_MIN: usize = 8;
const PASSPHRASE_MAX: usize = 1024;

const MSG_NOT_TDM: &str = "암호화된 내보내기 파일(.tdm)이 아닙니다";
const MSG_UNKNOWN_FORMAT: &str =
    "이 앱이 모르는 파일 암호화 형식입니다 — 앱을 새 버전으로 올리세요";
const MSG_BUSY: &str = "다른 내보내기·가져오기를 처리하는 중입니다 — 잠시 뒤 다시 시도하세요";
const MSG_WRONG: &str = "암호가 틀렸거나 파일이 손상되었습니다";
/// 가져올 파일이 상한을 넘을 때. multipart 상한(routes/transfer.ts:24)과 같은 문구다
const MSG_TOO_LARGE: &str = "파일이 너무 큽니다";
/// 내보낼 파일이 상한을 넘을 때 (routes/transfer.ts:70)
const MSG_EXPORT_TOO_LARGE: &str =
    "내보낼 파일이 가져오기 한도보다 큽니다 — Database 를 나눠서 내보내세요";
const MSG_PASSPHRASE_MIN: &str = "암호는 8자 이상이어야 합니다";
const MSG_PASSPHRASE_MAX: &str = "암호는 1024자 이하여야 합니다";
const MSG_PASSPHRASE_CHARS: &str = "암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다";

/// 암복호화 실패
#[derive(Debug)]
pub enum CryptoError {
    /// 사용자에게 보여 줄 오류: 400(파일·암호), 413(크기 상한), 503(키 생성이 붐빔)
    App(AppError),
    /// 디스크·I/O 오류. 암호 오류로 감추지 않고 그대로 올린다(500)
    Io(io::Error),
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::App(err) => err.fmt(f),
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for CryptoError {}

impl From<io::Error> for CryptoError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<AppError> for CryptoError {
    fn from(err: AppError) -> Self {
        Self::App(err)
    }
}

fn rejected(status: StatusCode, message: &str) -> CryptoError {
    AppError::new(status, message).into()
}

/// `PassphraseSchema`(crypto.ts:41-46)를 어긴 zod 이슈 문구. 빈 목록이면 통과다.
/// zod 처럼 min·max·regex 를 모두 보고 이 순서로 낸다(길이와 문자를 함께 어기면 둘 다). 길이는 코드 포인트로 센다
pub fn passphrase_issues(passphrase: &str) -> Vec<&'static str> {
    let chars = passphrase.chars().count();
    // `/^[\x21-\x7E]+$/`: 공백을 뺀 출력 가능 ASCII 만 — 정규화 없이 UTF-8 바이트가 곧 같은 키가 된다
    let printable =
        !passphrase.is_empty() && passphrase.bytes().all(|b| (0x21..=0x7e).contains(&b));
    [
        (chars < PASSPHRASE_MIN, MSG_PASSPHRASE_MIN),
        (chars > PASSPHRASE_MAX, MSG_PASSPHRASE_MAX),
        (!printable, MSG_PASSPHRASE_CHARS),
    ]
    .into_iter()
    .filter_map(|(failed, message)| failed.then_some(message))
    .collect()
}

/// 동시에 잡을 수 있는 자리. 잡는 즉시 세고 [`Slot`] 이 drop 되면 푼다 (crypto.ts:55-71)
struct Slots {
    active: AtomicUsize,
    max: usize,
}

/// 잡은 자리 하나
struct Slot<'a>(&'a AtomicUsize);

impl Slots {
    const fn new(max: usize) -> Self {
        Self {
            active: AtomicUsize::new(0),
            max,
        }
    }

    /// 자리가 남아 있으면 하나 잡는다. 기다리지 않는다
    fn try_acquire(&self) -> Option<Slot<'_>> {
        self.active
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < self.max).then_some(n + 1)
            })
            .ok()
            .map(|_| Slot(&self.active))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 키 생성 자리. 내보내기와 가져오기가 함께 쓰는 프로세스 전역 값이다
static DERIVATIONS: Slots = Slots::new(MAX_CONCURRENT_DERIVATIONS);

/// scrypt 로 키를 만든다. 이미 2개가 돌고 있으면 기다리지 않고 503 이다
fn derive_key(passphrase: &str, salt: &[u8]) -> Result<[u8; KEY_LEN], AppError> {
    let _slot = DERIVATIONS
        .try_acquire()
        .ok_or_else(|| AppError::new(StatusCode::SERVICE_UNAVAILABLE, MSG_BUSY))?;
    let params = Params::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P).expect("고정 파라미터는 유효하다");
    let mut key = [0; KEY_LEN];
    scrypt::scrypt(passphrase.as_bytes(), salt, &params, &mut key)
        .expect("출력 32바이트는 유효하다");
    Ok(key)
}

/// 평문 파일 `src` 를 `.tdm` 으로 암호화해 `dest` 에 쓴다. salt·IV 는 매번 새로 뽑는다. 실패하면 `dest` 를 남기지 않는다
pub fn encrypt_bundle(src: &Path, dest: &Path, passphrase: &str) -> Result<(), CryptoError> {
    let mut salt = [0; SALT_LEN];
    let mut iv = [0; IV_LEN];
    getrandom::fill(&mut salt).map_err(io::Error::other)?;
    getrandom::fill(&mut iv).map_err(io::Error::other)?;
    encrypt_with(src, dest, passphrase, &salt, &iv)
}

fn encrypt_with(
    src: &Path,
    dest: &Path,
    passphrase: &str,
    salt: &[u8; SALT_LEN],
    iv: &[u8; IV_LEN],
) -> Result<(), CryptoError> {
    let mut input = File::open(src)?;
    let len = input.metadata()?.len();
    // 키를 만들기 전에 본다(transfer.ts:70). 암호문이 가져오기 상한을 넘으면 받을 수 없다
    if len > MAX_TRANSFER_BYTES - ENCRYPTION_OVERHEAD_BYTES {
        return Err(rejected(
            StatusCode::PAYLOAD_TOO_LARGE,
            MSG_EXPORT_TOO_LARGE,
        ));
    }
    let mut header = [0; HEADER_LEN];
    header[..FORMAT_OFFSET].copy_from_slice(MAGIC);
    header[FORMAT_OFFSET] = FORMAT_VERSION;
    header[SALT_OFFSET..IV_OFFSET].copy_from_slice(salt);
    header[IV_OFFSET..].copy_from_slice(iv);
    let key = derive_key(passphrase, salt)?;
    write_new(dest, |out| {
        out.write_all(&header)?;
        let tag = gcm(&key, iv, &header, &mut input, len, out, Direction::Encrypt)?;
        out.write_all(&tag)?;
        Ok(())
    })
}

/// `.tdm` 파일 `src` 를 풀어 평문을 `dest` 에 쓴다 (crypto.ts:84-114). 머리·태그를 먼저 읽고 본문은 조각으로 복호화해 바로 쓴다.
/// 태그가 맞지 않으면 `dest` 를 지우고 400 이다. 디스크 오류는 암호 오류로 감추지 않고 그대로 올린다
pub fn decrypt_bundle(src: &Path, dest: &Path, passphrase: &str) -> Result<(), CryptoError> {
    let mut input = File::open(src)?;
    let size = input.metadata()?.len();
    // 가져오기 multipart 상한(transfer.ts:31)과 같은 값·문구. 스트리밍이라 메모리 사용은 크기와 무관하다
    if size > MAX_TRANSFER_BYTES {
        return Err(rejected(StatusCode::PAYLOAD_TOO_LARGE, MSG_TOO_LARGE));
    }
    if size < ENCRYPTION_OVERHEAD_BYTES {
        return Err(rejected(StatusCode::BAD_REQUEST, MSG_NOT_TDM));
    }
    let mut header = [0; HEADER_LEN];
    input.read_exact(&mut header)?;
    let mut tag = [0; TAG_LEN];
    input.seek(SeekFrom::Start(size - TAG_LEN as u64))?;
    input.read_exact(&mut tag)?;
    if !header.starts_with(MAGIC) {
        return Err(rejected(StatusCode::BAD_REQUEST, MSG_NOT_TDM));
    }
    if header[FORMAT_OFFSET] != FORMAT_VERSION {
        return Err(rejected(StatusCode::BAD_REQUEST, MSG_UNKNOWN_FORMAT));
    }
    let key = derive_key(passphrase, &header[SALT_OFFSET..IV_OFFSET])?;
    let mut iv = [0; IV_LEN];
    iv.copy_from_slice(&header[IV_OFFSET..]);
    input.seek(SeekFrom::Start(HEADER_LEN as u64))?;
    let body_len = size - ENCRYPTION_OVERHEAD_BYTES;
    write_new(dest, |out| {
        let actual = gcm(
            &key,
            &iv,
            &header,
            &mut input,
            body_len,
            out,
            Direction::Decrypt,
        )?;
        if bool::from(actual.ct_eq(&tag)) {
            Ok(())
        } else {
            Err(rejected(StatusCode::BAD_REQUEST, MSG_WRONG))
        }
    })
}

/// `dest` 를 새로 만들어 `write` 로 채운다. 실패하면 `dest` 를 지운다.
/// Node `rm(dest, {force: true})` 처럼 없으면 넘어가고, 지우지 못하면 그 오류를 올린다
fn write_new(
    dest: &Path,
    write: impl FnOnce(&mut File) -> Result<(), CryptoError>,
) -> Result<(), CryptoError> {
    let result = File::create(dest)
        .map_err(CryptoError::from)
        .and_then(|mut out| write(&mut out));
    if result.is_err()
        && let Err(err) = fs::remove_file(dest)
        && err.kind() != io::ErrorKind::NotFound
    {
        return Err(err.into());
    }
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Encrypt,
    Decrypt,
}

/// 스트리밍 AES-256-GCM (NIST SP 800-38D, 96비트 IV). `input` 에서 `len` 바이트를 조각으로 읽어 CTR 로 바꿔 `output` 에 쓰고 태그를 돌려준다.
/// GHASH 는 AAD 와 암호문에 돈다: 암호화는 바꾼 뒤, 복호화는 바꾸기 전 바이트다
fn gcm(
    key: &[u8; KEY_LEN],
    iv: &[u8; IV_LEN],
    aad: &[u8],
    input: &mut impl Read,
    len: u64,
    output: &mut impl Write,
    direction: Direction,
) -> io::Result<[u8; TAG_LEN]> {
    // H = E_K(0^128)
    let mut h = ghash::Key::default();
    Aes256::new(key.into()).encrypt_block(&mut h);
    let mut ghash = GHash::new(&h);
    ghash.update_padded(aad);
    // J0 = IV ‖ 0^31 ‖ 1. 첫 키스트림 블록 E_K(J0) 는 태그 가리개이고 본문은 J0+1 부터다
    let mut j0 = [0; 16];
    j0[..IV_LEN].copy_from_slice(iv);
    j0[15] = 1;
    let mut ctr = Ctr32BE::<Aes256>::new(key.into(), &j0.into());
    let mut mask = [0; TAG_LEN];
    keystream(&mut ctr, &mut mask)?;
    let mut buf = vec![0; CHUNK];
    let mut remaining = len;
    while remaining > 0 {
        let chunk = &mut buf[..remaining.min(CHUNK as u64) as usize];
        input.read_exact(chunk)?;
        if direction == Direction::Decrypt {
            ghash.update_padded(chunk);
        }
        keystream(&mut ctr, chunk)?;
        if direction == Direction::Encrypt {
            ghash.update_padded(chunk);
        }
        output.write_all(chunk)?;
        remaining -= chunk.len() as u64;
    }
    // 길이 블록: AAD·암호문의 비트 수(각 64비트 big-endian)
    let mut lengths = ghash::Block::default();
    lengths[..8].copy_from_slice(&(aad.len() as u64 * 8).to_be_bytes());
    lengths[8..].copy_from_slice(&(len * 8).to_be_bytes());
    ghash.update(&[lengths]);
    let mut tag: [u8; TAG_LEN] = ghash.finalize().into();
    tag.iter_mut().zip(mask).for_each(|(t, m)| *t ^= m);
    Ok(tag)
}

/// CTR 키스트림을 덮어쓴다. 카운터를 다 쓰면(2^32 블록, 약 64GiB) panic 대신 오류다. 512MiB 상한 아래에서는 일어나지 않는다
fn keystream(ctr: &mut Ctr32BE<Aes256>, buf: &mut [u8]) -> io::Result<()> {
    ctr.try_apply_keystream(buf).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use aes_gcm::Aes256Gcm;
    use aes_gcm::aead::{Aead, KeyInit, Payload};

    use super::*;
    use crate::test_support::{g6_kat, text, unhex};

    /// NIST CAVS `gcmEncryptExtIV256.rsp` 의 AES-256 벡터. aes-gcm 0.11.1 의 tests/aes256gcm.rs 에서 (평문, AAD) 길이 갈래마다 하나씩 골랐고,
    /// Node(OpenSSL) `aes-256-gcm` 으로도 같은 암호문·태그가 나오는 것을 확인했다
    /// (key, iv, 평문, AAD, 암호문, 태그)
    const NIST_CAVS: [[&str; 6]; 7] = [
        [
            "b52c505a37d78eda5dd34f20c22540ea1b58963cf8e5bf8ffa85f9f2492505b4",
            "516c33929df5a3284ff463d7",
            "",
            "",
            "",
            "bdc1ac884d332457a1d2664f168c76f0",
        ],
        [
            "03ccb7dbc7b8425465c2c3fc39ed0593929ffd02a45ff583bd89b79c6f646fe9",
            "fd119985533bd5520b301d12",
            "",
            "98e68c10bf4b5ae62d434928fc6405147c6301417303ef3a703dcfd2c0c339a4d0a89bd29fe61fecf1066ab06d7a5c31a48ffbfed22f749b17e9bd0dc1c6f8fbd6fd4587184db964d5456132106d782338c3f117ec05229b0899",
            "",
            "cf54e7141349b66f248154427810c87a",
        ],
        [
            "31bdadd96698c204aa9ce1448ea94ae1fb4a9a0b3c9d773b51bb1822666b8f22",
            "0d18e06c7c725ac9e362e1ce",
            "2db5168e932556f8089a0622981d017d",
            "",
            "fa4362189661d163fcd6a56d8bf0405a",
            "d636ac1bbedd5cc3ee727dc2ab4a9489",
        ],
        [
            "69b458f2644af9020463b40ee503cdf083d693815e2659051ae0d039e606a970",
            "8d1da8ab5f91ccd09205944b",
            "f3e0e09224256bf21a83a5de8d",
            "036ad5e5494ef817a8af2f5828784a4bfedd1653",
            "c0a62d77e6031bfdc6b13ae217",
            "a794a9aaee48cd92e47761bf1baff0af",
        ],
        [
            "dc776f0156c15d032623854b625c61868e5db84b7b6f9fbd3672f12f0025e0f6",
            "67130951c4a57f6ae7f13241",
            "9378a727a5119595ad631b12a5a6bc8a91756ef09c8d6eaa2b718fe86876da20",
            "fd0920faeb7b212932280a009bac969145e5c316cf3922622c3705c3457c4e9f124b2076994323fbcfb523f8ed16d241",
            "6d958c20870d401a3c1f7a0ac092c97774d451c09f7aae992a8841ff0ab9d60d",
            "b876831b4ecd7242963b040aa45c4114",
        ],
        [
            "1fded32d5999de4a76e0f8082108823aef60417e1896cf4218a2fa90f632ec8a",
            "1f3afa4711e9474f32e70462",
            "06b2c75853df9aeb17befd33cea81c630b0fc53667ff45199c629c8e15dce41e530aa792f796b8138eeab2e86c7b7bee1d40b0",
            "",
            "91fbd061ddc5a7fcc9513fcdfdc9c3a7c5d4d64cedf6a9c24ab8a77c36eefbf1c5dc00bc50121b96456c8cd8b6ff1f8b3e480f",
            "30096d340f3d5c42d82a6f475def23eb",
        ],
        [
            "148579a3cbca86d5520d66c0ec71ca5f7e41ba78e56dc6eebd566fed547fe691",
            "b08a5ea1927499c6ecbfd4e0",
            "9d0b15fdf1bd595f91f8b3abc0f7dec927dfd4799935a1795d9ce00c9b879434420fe42c275a7cd7b39d638fb81ca52b49dc41",
            "e4f963f015ffbb99ee3349bbaf7e8e8e6c2a71c230a48f9d59860a29091d2747e01a5ca572347e247d25f56ba7ae8e05cde2be3c97931292c02370208ecd097ef692687fecf2f419d3200162a6480a57dad408a0dfeb492e2c5d",
            "2097e372950a5e9383c675e89eea1c314f999159f5611344b298cda45e62843716f215f82ee663919c64002a5c198d7878fd3f",
            "adbecdb0d5c2224d804d2886ff9a5760",
        ],
    ];

    fn array<const N: usize>(bytes: Vec<u8>) -> [u8; N] {
        bytes.try_into().expect("길이")
    }

    fn random<const N: usize>() -> [u8; N] {
        let mut bytes = [0; N];
        getrandom::fill(&mut bytes).expect("OS 난수");
        bytes
    }

    /// 한 방향으로 돌린 (출력, 태그)
    fn run(
        key: &[u8; KEY_LEN],
        iv: &[u8; IV_LEN],
        aad: &[u8],
        input: &[u8],
        direction: Direction,
    ) -> (Vec<u8>, Vec<u8>) {
        let mut output = Vec::new();
        let len = input.len() as u64;
        let tag = gcm(key, iv, aad, &mut &input[..], len, &mut output, direction).expect("gcm");
        (output, tag.to_vec())
    }

    /// 판정 S4 의 NIST 벡터: 암호화하면 정해진 암호문·태그가 되고, 그 암호문을 복호화하면 평문과 같은 태그가 된다
    #[test]
    fn nist_cavs_vectors_in_both_directions() {
        for [key, iv, plain, aad, cipher, tag] in NIST_CAVS {
            let (key, iv, aad) = (array(unhex(key)), array(unhex(iv)), unhex(aad));
            let (plain, cipher, tag) = (unhex(plain), unhex(cipher), unhex(tag));
            assert_eq!(
                run(&key, &iv, &aad, &plain, Direction::Encrypt),
                (cipher.clone(), tag.clone())
            );
            assert_eq!(
                run(&key, &iv, &aad, &cipher, Direction::Decrypt),
                (plain, tag)
            );
        }
    }

    /// 조각(64 KiB) 경계 앞뒤 길이에서도 스트리밍 결과가 aes-gcm 크레이트의 한 번에 하는 암호화와 같다 (머리 33바이트가 AAD)
    #[test]
    fn streaming_matches_aes_gcm_crate_around_chunk_boundaries() {
        for len in [
            0,
            1,
            15,
            16,
            17,
            CHUNK - 1,
            CHUNK,
            CHUNK + 1,
            3 * CHUNK + 33,
        ] {
            let (key, iv, aad) = (
                random::<KEY_LEN>(),
                random::<IV_LEN>(),
                random::<HEADER_LEN>(),
            );
            let mut plain = vec![0; len];
            getrandom::fill(&mut plain).expect("OS 난수");
            let payload = Payload {
                msg: &plain,
                aad: &aad,
            };
            let reference = Aes256Gcm::new(&key.into())
                .encrypt(&iv.into(), payload)
                .expect("aes-gcm");
            let (cipher, tag) = run(&key, &iv, &aad, &plain, Direction::Encrypt);
            assert_eq!([cipher.as_slice(), &tag].concat(), reference, "{len}");
            assert_eq!(
                run(&key, &iv, &aad, &cipher, Direction::Decrypt),
                (plain, tag),
                "{len}"
            );
        }
    }

    /// G6 벡터의 암호화 방향: 같은 salt·IV 면 Node 와 바이트까지 같은 파일을 만든다. 키와 파라미터도 G6 과 같다
    #[test]
    fn g6_vectors_encrypt_to_the_same_file() {
        let kat = g6_kat();
        let tdm = &kat["tdm"];
        assert_eq!(tdm["scrypt"]["N"], 1u32 << SCRYPT_LOG_N);
        assert_eq!(tdm["scrypt"]["r"], SCRYPT_R);
        assert_eq!(tdm["scrypt"]["p"], SCRYPT_P);
        assert_eq!(tdm["scrypt"]["keyLen"], KEY_LEN);
        assert_eq!(tdm["aadBytes"], HEADER_LEN);
        assert_eq!(tdm["overheadBytes"], ENCRYPTION_OVERHEAD_BYTES);
        let dir = tempfile::TempDir::new().expect("임시 폴더");
        let (src, dest) = (dir.path().join("plain.tdm"), dir.path().join("out.tdme"));
        for v in tdm["vectors"].as_array().expect("vectors") {
            let name = text(&v["name"]);
            let passphrase = text(&v["passphrase"]);
            let salt = array(unhex(text(&v["saltHex"])));
            let iv = array(unhex(text(&v["ivHex"])));
            let key = derive_key(passphrase, &salt).expect("키");
            assert_eq!(key.to_vec(), unhex(text(&v["keyHex"])), "{name}");
            fs::write(&src, unhex(text(&v["plaintextHex"]))).expect("평문");
            encrypt_with(&src, &dest, passphrase, &salt, &iv).expect(name);
            assert_eq!(
                fs::read(&dest).expect("암호문"),
                unhex(text(&v["fileHex"])),
                "{name}"
            );
        }
    }

    /// 키 생성 자리는 2개까지 잡히고, 하나를 놓으면 다시 잡힌다 (crypto.ts:59-70)
    #[test]
    fn slots_allow_two_and_free_on_drop() {
        let slots = Slots::new(MAX_CONCURRENT_DERIVATIONS);
        let first = slots.try_acquire().expect("첫 자리");
        let _second = slots.try_acquire().expect("둘째 자리");
        assert!(slots.try_acquire().is_none());
        drop(first);
        assert!(slots.try_acquire().is_some());
    }
}
