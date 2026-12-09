//! 골든 G1·G2·G3·G8 대조 (`testdata/golden/README.md`, 정찰 §9.2). G4 는 golden_g4.rs, G7 은 golden_g7.rs, G6 KAT 는 단위 시험들이 본다.
//! G1 을 마이그레이션 없이 여는 것은 db.rs, G1 원문의 재파싱·재판정은 ingest.rs·evidence.rs 가 본다.
//!
//! - G1·G2·G8: G1 사본을 연 앱에 G2 를 다시 보낸다. 맨 앞 3건은 G1 계정 로그인(G8, scrypt 형식 호환)이라 200 이어야 한다.
//!   끝난 뒤 세션 표 말고는 G1 원본과 같다 (기동 재판정·읽기·거부되는 요청이 아무것도 바꾸지 않는다)
//! - G3: 빈 DB + admin(create-admin 과 같은 함수)에 G3 를 다시 보낸 뒤, 만든 DB 가 G1(Node 가 같은 요청으로 만든 DB)과 바이트까지 같다.
//!   ALTER 저장이 만든 버전 9(출력한 덤프 원문, 객체 리비전 JSON·해시, 근거, 파생 정보, rename)와 업로드·매핑·사용자 변경 모두다.
//!   실행마다 바뀌는 값(시각, databases.uid, 비밀번호 해시의 salt·hash)만 모양을 확인한 뒤 가린다
mod common;
#[path = "golden/replay.rs"]
mod replay;

use std::collections::BTreeSet;

use common::{test_app, test_config};
use replay::{
    Replay, dump_without_sessions, g1_app, g1_original, golden_json, make_web_dist, mask_pattern,
};
use rusqlite::Connection;
use serde_json::{Map, Value};
use tdm_server::cli::create_admin::create_admin;
use tdm_server::config::Config;

/// G2 의 맨 앞 기록 수 (G1 계정 로그인 admin·dba·viewer)
const G8_LOGINS: usize = 3;
/// G3 의 ALTER 기록 (정찰 §1.1 #17 POST /api/versions/:id/alter)
const ALTER_ROUTE: i64 = 17;
/// 비밀번호 해시 `scrypt$N$r$p$salt$hash` 에서 그대로 비교하는 앞부분
const SCRYPT_PARAMS: &str = "scrypt$32768$8$1$";

fn records(name: &str) -> Vec<Value> {
    golden_json(name).as_array().expect("레코드 배열").clone()
}

/// G1 사본(WEB_DIST 는 생성 스크립트의 정적 파일 여섯 개)에 G2 를 보낸다. G2 는 insecure 서버(COOKIE_SECURE=false)에서 떴다
#[tokio::test]
async fn g1_answers_golden_g2_reads_and_g8_logins() {
    let web = tempfile::tempdir().unwrap();
    make_web_dist(web.path());
    let config = Config {
        web_dist: Some(web.path().to_path_buf()),
        ..test_config()
    };
    let g1 = g1_app(config);
    let records = records("g2-read.json");
    assert_eq!(records.len(), 165);
    let (logins, reads) = records.split_at(G8_LOGINS);
    assert!(
        logins
            .iter()
            .all(|r| r["route"] == 1 && r["status"] == 200 && r["session"].is_string())
    );
    let mut replay = Replay::new(&g1.t);
    replay.run(logins).await;
    assert!(
        replay.failures.is_empty(),
        "G8: {}",
        replay.failures.join("\n")
    );
    replay.run(reads).await;
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
    assert_eq!(
        dump_without_sessions(&g1.t.ctx.db.lock()),
        dump_without_sessions(&g1_original())
    );
}

/// 빈 DB + admin(`golden-admin-1`)에 G3 를 보내면 응답이 같고, 남은 DB 가 G1 과 같다
#[tokio::test]
async fn g3_writes_match_golden_and_rebuild_g1_byte_for_byte() {
    let t = test_app();
    create_admin(&t.ctx.db.lock(), "admin", "golden-admin-1").unwrap();
    let records = records("g3-write.json");
    assert_eq!(records.len(), 93);
    let alters = records.iter().filter(|r| r["route"] == ALTER_ROUTE).count();
    assert_eq!(alters, 15);
    let mut replay = Replay::new(&t);
    replay.run(&records).await;
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
    let differences = differences(&stored(&t.ctx.db.lock()), &stored(&g1_original()));
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// 표 → 행 목록. 실행마다 바뀌는 값은 모양을 본 뒤 가린다
fn stored(conn: &Connection) -> Map<String, Value> {
    let Value::Object(tables) = dump_without_sessions(conn) else {
        panic!("표 목록이 아닙니다");
    };
    tables
        .into_iter()
        .map(|(table, rows)| {
            let rows = rows.as_array().expect("행 목록").iter().map(mask_row);
            (table, rows.collect())
        })
        .collect()
}

/// 시각은 `<ISO>`(S10 형식일 때만), databases.uid 는 32자 소문자 16진일 때만 `<UID>`, 비밀번호 해시는 scrypt 파라미터를 남기고 salt·hash 의 길이만
fn mask_row(row: &Value) -> Value {
    let row = row.as_object().expect("행");
    row.iter()
        .map(|(column, value)| {
            let masked = match (column.as_str(), value.as_str()) {
                ("uid", Some(uid)) if is_uid(uid) => "<UID>".into(),
                ("password_hash", Some(hash)) => mask_password_hash(hash).into(),
                (_, Some(s)) => mask_pattern(s, "0000-00-00T00:00:00.000Z", "<ISO>").into(),
                _ => value.clone(),
            };
            (column.clone(), masked)
        })
        .collect::<Map<_, _>>()
        .into()
}

fn is_uid(uid: &str) -> bool {
    uid.len() == 32
        && uid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `scrypt$32768$8$1$<salt>$<hash>` → `scrypt$32768$8$1$<salt 24자>$<hash 88자>`. 모양이 다르면 그대로 둔다(비교가 실패한다)
fn mask_password_hash(hash: &str) -> String {
    let Some((salt, key)) = hash
        .strip_prefix(SCRYPT_PARAMS)
        .and_then(|rest| rest.split_once('$'))
    else {
        return hash.to_owned();
    };
    format!(
        "{SCRYPT_PARAMS}<salt {}자>$<hash {}자>",
        salt.len(),
        key.len()
    )
}

/// 표마다 다르면 행 수와 처음 다른 행
fn differences(rust: &Map<String, Value>, node: &Map<String, Value>) -> Vec<String> {
    let empty = Vec::new();
    let rows = |tables: &'_ Map<String, Value>, name: &str| -> Vec<Value> {
        tables
            .get(name)
            .and_then(Value::as_array)
            .unwrap_or(&empty)
            .clone()
    };
    let names: BTreeSet<&String> = rust.keys().chain(node.keys()).collect();
    names
        .into_iter()
        .filter_map(|name| {
            let (r, n) = (rows(rust, name), rows(node, name));
            if r == n {
                return None;
            }
            let at = r
                .iter()
                .zip(&n)
                .position(|(a, b)| a != b)
                .unwrap_or(r.len().min(n.len()));
            Some(format!(
                "{name}: Rust {}행 / Node {}행, 처음 다른 행 {at}\n  Rust {}\n  Node {}",
                r.len(),
                n.len(),
                r.get(at).unwrap_or(&Value::Null),
                n.get(at).unwrap_or(&Value::Null)
            ))
        })
        .collect()
}
