//! transfer-crypto.test.ts 와 골든 G6 `tdm` KAT (정찰 §4.5). 판정 S4: 스트리밍 GCM, 실패하면 출력 파일을 지운다.
//! NIST GCM 벡터와 aes-gcm 대조는 crypto.rs 단위 테스트에 있다(스트리밍 GCM 이 비공개 함수라서)
mod common;

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Barrier, Mutex, MutexGuard, PoisonError};
use std::thread;

use axum::http::StatusCode;
use common::kat::{g6_kat, text, unhex};
use serde_json::{Value, json};
use tdm_server::services::transfer::crypto::{
    CryptoError, ENCRYPTION_OVERHEAD_BYTES, MAX_TRANSFER_BYTES, decrypt_bundle, encrypt_bundle,
    passphrase_issues,
};
use tempfile::TempDir;

const PASS: &str = "Ops-Migrate#2026";
const WRONG_PASS_MSG: &str = "암호가 틀렸거나 파일이 손상되었습니다";
const NOT_TDM_MSG: &str = "암호화된 내보내기 파일(.tdm)이 아닙니다";
const UNKNOWN_FORMAT_MSG: &str = "이 앱이 모르는 파일 암호화 형식입니다";
const BUSY_MSG: &str = "다른 내보내기·가져오기를 처리하는 중입니다 — 잠시 뒤 다시 시도하세요";

/// 키 생성은 프로세스 전체에서 동시 2개까지다. 이 파일의 테스트는 스레드로 함께 돌므로 키를 만드는 테스트끼리 줄을 세운다
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn tmp() -> TempDir {
    TempDir::new().expect("임시 폴더")
}

/// Node 테스트의 `randomBytes`
fn random_bytes(len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];
    getrandom::fill(&mut bytes).expect("OS 난수");
    bytes
}

/// 평문을 파일로 쓰고 암호화한 파일의 바이트
fn try_encrypt(plain: &[u8], pass: &str) -> Result<Vec<u8>, CryptoError> {
    let dir = tmp();
    let (src, dest) = (dir.path().join("plain.tdm"), dir.path().join("out.tdme"));
    fs::write(&src, plain).expect("평문 쓰기");
    encrypt_bundle(&src, &dest, pass)?;
    Ok(fs::read(&dest).expect("암호문 읽기"))
}

fn encrypt(plain: &[u8], pass: &str) -> Vec<u8> {
    try_encrypt(plain, pass).expect("암호화")
}

/// 파일로 쓰고 복호화를 시도한다. 출력은 `dir/out.tdm` 이다
fn decrypt_in(dir: &Path, data: &[u8], pass: &str) -> Result<PathBuf, CryptoError> {
    let (src, dest) = (dir.join("in.tdme"), dir.join("out.tdm"));
    fs::write(&src, data).expect("입력 쓰기");
    decrypt_bundle(&src, &dest, pass).map(|()| dest)
}

/// 사용자에게 보여 줄 오류(AppError)의 상태와 문구
fn app_error<T: std::fmt::Debug>(result: Result<T, CryptoError>) -> (StatusCode, String) {
    match result {
        Err(CryptoError::App(err)) => (err.status, err.message),
        other => panic!("AppError 가 아닙니다: {other:?}"),
    }
}

/// Node `rejects`: 400 이고 문구에 `msg` 가 들어 있다
fn assert_rejects<T: std::fmt::Debug>(result: Result<T, CryptoError>, msg: &str) {
    let (status, message) = app_error(result);
    assert_eq!(status, StatusCode::BAD_REQUEST, "{message}");
    assert!(message.contains(msg), "{message}");
}

// describe('transfer crypto')

/// 암호화한 파일은 같은 암호로 원래 바이트가 된다
#[test]
fn encrypted_file_decrypts_to_original_bytes() {
    let _serial = serial();
    let plain = [b"SQLite format 3\0".as_slice(), &random_bytes(10 * 1024)].concat();
    let enc = encrypt(&plain, PASS);
    assert_eq!(&enc[..4], b"TDME");
    assert_eq!(enc[4], 1);
    assert!(!enc.windows(15).any(|w| w == b"SQLite format 3"));
    let dir = tmp();
    let dest = decrypt_in(dir.path(), &enc, PASS).expect("복호화");
    assert_eq!(fs::read(dest).expect("평문"), plain);
}

/// v1 KAT: 고정된 파일을 정해진 암호로 풀면 정해진 평문이 된다
#[test]
fn v1_kat_decrypts_to_fixed_plaintext() {
    let _serial = serial();
    let kat = g6_kat();
    let v1 = &kat["tdm"]["vectors"][0];
    assert_eq!(text(&v1["name"]), "기존 KAT(transfer-crypto.test.ts)");
    let dir = tmp();
    let dest = decrypt_in(
        dir.path(),
        &unhex(text(&v1["fileHex"])),
        text(&v1["passphrase"]),
    )
    .expect("KAT");
    assert_eq!(fs::read_to_string(dest).expect("평문"), "TDM KAT v1\n");
}

/// 암호문은 평문보다 ENCRYPTION_OVERHEAD_BYTES(머리·태그)만큼 길다
#[test]
fn ciphertext_is_longer_by_overhead_bytes() {
    let _serial = serial();
    let plain = random_bytes(1001);
    let enc = encrypt(&plain, PASS);
    assert_eq!((enc.len() - plain.len()) as u64, ENCRYPTION_OVERHEAD_BYTES);
}

/// 빈 평문도 왕복한다
#[test]
fn empty_plaintext_round_trips() {
    let _serial = serial();
    let enc = encrypt(&[], PASS);
    assert_eq!(enc.len(), 49);
    let dir = tmp();
    let dest = decrypt_in(dir.path(), &enc, PASS).expect("복호화");
    assert_eq!(fs::read(dest).expect("평문").len(), 0);
}

/// TDME+1 로 시작하는 조작된 49바이트 파일은 400 '암호가 틀렸거나 파일이 손상되었습니다' 이고 출력 파일이 남지 않는다
#[test]
fn forged_49_byte_file_is_rejected_without_output() {
    let _serial = serial();
    let forged = [b"TDME".as_slice(), &[1], &random_bytes(44)].concat();
    assert_eq!(forged.len(), 49);
    let dir = tmp();
    assert_rejects(decrypt_in(dir.path(), &forged, PASS), WRONG_PASS_MSG);
    assert!(!dir.path().join("out.tdm").exists());
}

/// 같은 입력도 매번 다른 암호문이 된다
#[test]
fn same_input_encrypts_differently_each_time() {
    let _serial = serial();
    let (a, b) = (encrypt(b"same", PASS), encrypt(b"same", PASS));
    assert_ne!(a, b);
}

/// 틀린 암호는 400 이고 출력 파일이 남지 않는다
#[test]
fn wrong_passphrase_is_400_without_output() {
    let _serial = serial();
    let enc = encrypt(&random_bytes(1000), PASS);
    let dir = tmp();
    assert_rejects(
        decrypt_in(dir.path(), &enc, "Wrong-Pass#2026"),
        WRONG_PASS_MSG,
    );
    assert!(!dir.path().join("out.tdm").exists());
}

/// 머리·본문·태그의 바이트 하나만 바뀌어도 거부한다
#[test]
fn one_changed_byte_in_header_body_or_tag_is_rejected() {
    let _serial = serial();
    let enc = encrypt(&random_bytes(1000), PASS);
    for idx in [5, 33, enc.len() - 1] {
        let mut bad = enc.clone();
        bad[idx] ^= 0xff;
        let dir = tmp();
        assert_rejects(decrypt_in(dir.path(), &bad, PASS), WRONG_PASS_MSG);
        assert!(!dir.path().join("out.tdm").exists());
    }
    let mut v2 = enc.clone();
    v2[4] = 2;
    assert_rejects(decrypt_in(tmp().path(), &v2, PASS), UNKNOWN_FORMAT_MSG);
}

/// TDME 로 시작하지 않거나 너무 짧은 파일은 거부한다
#[test]
fn non_tdme_or_too_short_file_is_rejected() {
    let dir = tmp();
    let sqlite = [b"SQLite format 3\0".as_slice(), &random_bytes(100)].concat();
    assert_rejects(decrypt_in(dir.path(), &sqlite, PASS), NOT_TDM_MSG);
    let short = [b"TDME".as_slice(), &[1], &random_bytes(43)].concat();
    assert_eq!(short.len(), 48);
    assert_rejects(decrypt_in(dir.path(), &short, PASS), NOT_TDM_MSG);
}

/// PassphraseSchema 는 8자 미만·1024자 초과·한글·공백을 거부한다
#[test]
fn passphrase_schema_rejects_short_long_korean_and_space() {
    let ok = |v: &str| passphrase_issues(v).is_empty();
    assert!(!ok(&"a".repeat(7)));
    assert!(!ok(&"a".repeat(1025)));
    assert!(ok(&"a".repeat(8)));
    assert!(ok(&"a".repeat(1024)));
    assert!(!ok("한글암호12345678"));
    assert!(!ok("with space1"));
    assert!(ok("Aa1!@#$%^&*()-_=+[]{};:'\",.<>/?|`~"));
}

/// 키 생성은 동시에 2개까지이고 넘치면 503 으로 거절한다
#[test]
fn key_derivation_allows_two_at_once_and_rejects_more_with_503() {
    let _serial = serial();
    let start = Barrier::new(3);
    let results: Vec<_> = thread::scope(|s| {
        let runs: Vec<_> = (0..3)
            .map(|_| {
                s.spawn(|| {
                    start.wait();
                    try_encrypt(b"x", PASS)
                })
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("스레드"))
            .collect()
    });
    let rejected: Vec<_> = results.into_iter().filter_map(Result::err).collect();
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    let (status, message) = app_error::<()>(Err(rejected.into_iter().next().expect("거절 1건")));
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(message, BUSY_MSG);
    assert!(try_encrypt(b"x", PASS).is_ok());
}

/// 디스크 오류는 암호 오류로 바꾸지 않고 그대로 올리며 출력 파일을 남기지 않는다
#[test]
fn disk_error_is_raised_as_is_without_output() {
    let _serial = serial();
    let dir = tmp();
    let src = dir.path().join("in.tdme");
    let dest = dir.path().join("no-such-dir").join("out.tdm");
    fs::write(&src, encrypt(&random_bytes(100), PASS)).expect("입력 쓰기");
    match decrypt_bundle(&src, &dest, PASS) {
        Err(CryptoError::Io(err)) => assert_eq!(err.kind(), io::ErrorKind::NotFound),
        other => panic!("I/O 오류가 아닙니다: {other:?}"),
    }
    assert!(!dest.exists());
}

// 골든 G6 `tdm` (정찰 §4.5)

/// G6 벡터 셋: 파일은 머리(TDME·1·salt·IV)·암호문·태그 순이고, 정해진 암호로 풀면 평문이 된다
#[test]
fn g6_vectors_have_the_layout_and_decrypt_to_plaintext() {
    let _serial = serial();
    let kat = g6_kat();
    assert_eq!(kat["tdm"]["overheadBytes"], ENCRYPTION_OVERHEAD_BYTES);
    let vectors = kat["tdm"]["vectors"].as_array().expect("vectors");
    assert_eq!(vectors.len(), 3);
    for v in vectors {
        let name = text(&v["name"]);
        let file = unhex(text(&v["fileHex"]));
        let layout = [
            b"TDME".as_slice(),
            &[1],
            &unhex(text(&v["saltHex"])),
            &unhex(text(&v["ivHex"])),
            &unhex(text(&v["ciphertextHex"])),
            &unhex(text(&v["tagHex"])),
        ]
        .concat();
        assert_eq!(file, layout, "{name}");
        let dir = tmp();
        let dest = decrypt_in(dir.path(), &file, text(&v["passphrase"])).expect(name);
        let plain = unhex(text(&v["plaintextHex"]));
        assert_eq!(fs::read(dest).expect("평문"), plain, "{name}");
    }
}

/// G6 거부 6건: 상태와 문구가 Node 와 같고 출력 파일이 남지 않는다
#[test]
fn g6_decrypt_errors_match_node() {
    let _serial = serial();
    let kat = g6_kat();
    let cases = kat["tdm"]["decryptErrors"]
        .as_array()
        .expect("decryptErrors");
    assert_eq!(cases.len(), 6);
    for case in cases {
        let note = text(&case["note"]);
        let dir = tmp();
        let file = unhex(text(&case["fileHex"]));
        let (status, message) = app_error(decrypt_in(dir.path(), &file, text(&case["passphrase"])));
        assert_eq!(status.as_u16(), case["status"], "{note}");
        assert_eq!(message, text(&case["error"]), "{note}");
        assert!(!dir.path().join("out.tdm").exists(), "{note}");
    }
}

/// G6 암호 규칙 7건: zod 문구와 그 순서가 같다(길이와 문자를 함께 어기면 둘 다 낸다)
#[test]
fn g6_passphrase_rules_match_zod_messages() {
    let kat = g6_kat();
    let rules = kat["tdm"]["passphraseRules"]
        .as_array()
        .expect("passphraseRules");
    assert_eq!(rules.len(), 7);
    for rule in rules {
        let input = text(&rule["input"]);
        let issues = passphrase_issues(input);
        assert_eq!(issues.is_empty(), rule["ok"], "{input}");
        assert_eq!(json!(issues), rule["messages"], "{input}");
    }
}

/// 변조: G6 고정 salt·IV 벡터의 머리(MAGIC·형식 번호·salt·IV)·본문·태그 바이트를 하나씩 바꾸면 모두 거부하고 출력 파일이 남지 않는다
#[test]
fn g6_vector_with_one_changed_byte_in_any_region_is_rejected() {
    let _serial = serial();
    let kat = g6_kat();
    let v = &kat["tdm"]["vectors"][1];
    assert_eq!(text(&v["name"]), "고정 salt·IV");
    let file = unhex(text(&v["fileHex"]));
    let n = file.len();
    let cases = [
        ("MAGIC", 0, NOT_TDM_MSG),
        ("형식 번호", 4, UNKNOWN_FORMAT_MSG),
        ("salt 처음", 5, WRONG_PASS_MSG),
        ("salt 끝", 20, WRONG_PASS_MSG),
        ("IV 처음", 21, WRONG_PASS_MSG),
        ("IV 끝", 32, WRONG_PASS_MSG),
        ("본문 처음", 33, WRONG_PASS_MSG),
        ("본문 끝", n - 17, WRONG_PASS_MSG),
        ("태그 처음", n - 16, WRONG_PASS_MSG),
        ("태그 끝", n - 1, WRONG_PASS_MSG),
    ];
    for (region, idx, msg) in cases {
        let mut bad = file.clone();
        bad[idx] ^= 0x01;
        let dir = tmp();
        let (status, message) = app_error(decrypt_in(dir.path(), &bad, text(&v["passphrase"])));
        assert_eq!(status, StatusCode::BAD_REQUEST, "{region}");
        assert!(message.contains(msg), "{region}: {message}");
        assert!(!dir.path().join("out.tdm").exists(), "{region}");
    }
}

// 골든 G4: Node 서버가 실제로 내보낸 `.tdm` (64 KiB 조각 여럿)

/// Node 가 내보낸 파일을 그 내보내기 요청의 암호로 풀면 SQLite 파일이고 application_id 가 `TDM1` 이다 (정찰 §4.6)
#[test]
fn g4_node_exports_decrypt_to_tdm_sqlite_files() {
    let _serial = serial();
    let golden = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/golden"
    ));
    let record = fs::read(golden.join("g4-transfer.json")).expect("g4-transfer.json");
    let transfer: Value = serde_json::from_slice(&record).expect("JSON");
    let exports = transfer["exports"].as_array().expect("exports");
    let files: Vec<_> = exports
        .iter()
        .filter(|r| r["body"]["golden"].is_string())
        .collect();
    assert_eq!(files.len(), 2);
    for export in files {
        let name = text(&export["body"]["golden"]);
        let src = golden.join(name);
        let size = fs::metadata(&src).expect(name).len();
        assert_eq!(export["body"]["bytes"], size, "{name}");
        let dir = tmp();
        let dest = dir.path().join("out.tdm");
        let passphrase = text(&export["request"]["body"]["passphrase"]);
        decrypt_bundle(&src, &dest, passphrase).expect(name);
        let plain = fs::read(&dest).expect("평문");
        assert_eq!(
            plain.len() as u64 + ENCRYPTION_OVERHEAD_BYTES,
            size,
            "{name}"
        );
        assert!(plain.starts_with(b"SQLite format 3\0"), "{name}");
        // SQLite 머리 68..72 가 PRAGMA application_id(0x54444d31) 다
        assert_eq!(&plain[68..72], b"TDM1", "{name}");
    }
}

// 512 MiB 상한 (limits.ts MAX_TRANSFER_BYTES). 큰 파일은 set_len 으로 만든 빈(sparse) 파일이라 디스크를 쓰지 않는다

/// 512 MiB 를 넘는 `.tdm` 은 읽기 전에 413 '파일이 너무 큽니다'(multipart 상한과 같은 문구)이고, 꼭 512 MiB 이면 상한에 걸리지 않는다
#[test]
fn decrypt_rejects_files_over_512_mib() {
    assert_eq!(MAX_TRANSFER_BYTES, 512 * 1024 * 1024);
    let dir = tmp();
    let (src, dest) = (dir.path().join("big.tdme"), dir.path().join("out.tdm"));
    let file = File::create(&src).expect("큰 파일");
    file.set_len(MAX_TRANSFER_BYTES + 1).expect("크기");
    let (status, message) = app_error(decrypt_bundle(&src, &dest, PASS));
    assert_eq!(
        (status, message.as_str()),
        (StatusCode::PAYLOAD_TOO_LARGE, "파일이 너무 큽니다")
    );
    assert!(!dest.exists());
    // 상한 안이면 머리 검사로 넘어간다(내용이 0 이라 TDME 가 아니다)
    file.set_len(MAX_TRANSFER_BYTES).expect("크기");
    assert_rejects(decrypt_bundle(&src, &dest, PASS), NOT_TDM_MSG);
    assert!(!dest.exists());
}

/// 암호문이 512 MiB 를 넘을 평문은 키를 만들기 전에 413 이다 (transfer.ts:70 의 검사와 문구)
#[test]
fn encrypt_rejects_plaintext_whose_file_would_exceed_512_mib() {
    let dir = tmp();
    let (src, dest) = (dir.path().join("plain.tdm"), dir.path().join("out.tdme"));
    File::create(&src)
        .expect("큰 파일")
        .set_len(MAX_TRANSFER_BYTES - ENCRYPTION_OVERHEAD_BYTES + 1)
        .expect("크기");
    let (status, message) = app_error(encrypt_bundle(&src, &dest, PASS));
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        message,
        "내보낼 파일이 가져오기 한도보다 큽니다 — Database 를 나눠서 내보내세요"
    );
    assert!(!dest.exists());
}
