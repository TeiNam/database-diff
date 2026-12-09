//! 골든 G4(`testdata/golden/g4-transfer.json`·`g4-single.tdm`·`g4-multi.tdm`)를 Rust 앱에 다시 보낸다 (Node 가 만든 `.tdm` 을 Rust 가 읽는다).
//!
//! - `exports`: G1 사본에서 내보낸다. 200 이면 받은 파일을 풀어 Node 파일을 푼 것과 논리 내용(표 구조와 모든 행, `transfer_meta.exportedAt` 만 뺀다)이
//!   같은지 본다. 파일 바이트는 salt·IV·페이지 배치가 달라 비교하지 않는다(README: `bytes` 는 Node 파일의 크기)
//! - `importOnG1`: G1 사본에 Node 파일을 넣는다. 적용되는 요청이 없으므로 끝난 뒤 G1 의 행이 그대로인지도 본다(로그인이 더한 세션 빼고)
//! - `importOnEmpty`: 빈 DB + admin 에 가져오고, 가져온 내용을 읽기 API 로 본다
//!
//! 헤더는 생성 스크립트의 관련 헤더(RELEVANT_HEADERS)를 이름마다 비교한다. connection 은 oneshot 응답에 없어 뺀다.
//! 가린 값(`<UID:이름>`·`<ISO>`·`-<YYYYMMDD-HHmm>.tdm`·`tdm_session=<TOKEN>`·`<RESET>`)은 실제 값을 같은 규칙으로 가려 비교한다
//! 수는 값으로 비교한다: core 의 f64 필드(전환 표 totals 등)는 `3.0` 으로 나간다 (Task 10/11 보고서 §6-1 의 의도한 차이)
mod common;
#[path = "golden/replay.rs"]
mod replay;

use common::{insert_user, test_app, test_config};
use replay::{Replay, dump_without_sessions, g1_app, golden_json};
use serde_json::Value;
use tdm_server::auth::password::hash_password;
use tokio::sync::{Mutex, MutexGuard};

/// 레코드에 없는 로그인 (README: `exports`·`importOnG1` 은 서버 A 의 세션을 썼다)
const G1_ACCOUNTS: [(&str, &str); 2] = [("dba", "golden-dba-1"), ("viewer", "golden-viewer-1")];

/// 시험을 하나씩 돌린다: 키 생성은 프로세스 전체에서 동시 2개까지다(넘으면 503)
static SERIAL: Mutex<()> = Mutex::const_new(());

async fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().await
}

fn golden_records(key: &str) -> Vec<Value> {
    golden_json("g4-transfer.json")[key]
        .as_array()
        .expect("레코드 배열")
        .clone()
}

/// G1 사본에서 내보낸다 (dba·viewer 로 먼저 로그인한다)
#[tokio::test]
async fn exports_match_golden_g4() {
    let _serial = serial().await;
    let g1 = g1_app(test_config());
    let mut replay = Replay::new(&g1.t);
    for (role, password) in G1_ACCOUNTS {
        replay.login(role, password).await;
    }
    let records = golden_records("exports");
    assert_eq!(records.len(), 5);
    replay.run(&records).await;
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
}

/// G1 사본에 Node 가 만든 `.tdm` 을 넣는다 (미리보기·거부만, 적용되는 요청은 없다)
#[tokio::test]
async fn import_on_g1_matches_golden_g4_and_changes_nothing() {
    let _serial = serial().await;
    let g1 = g1_app(test_config());
    let mut replay = Replay::new(&g1.t);
    for (role, password) in G1_ACCOUNTS {
        replay.login(role, password).await;
    }
    let before = dump_without_sessions(&g1.t.ctx.db.lock());
    let records = golden_records("importOnG1");
    assert_eq!(records.len(), 16);
    replay.run(&records).await;
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
    assert_eq!(dump_without_sessions(&g1.t.ctx.db.lock()), before);
}

/// 빈 DB + admin(`golden-admin-1`)에 가져오고 가져온 내용을 읽는다
#[tokio::test]
async fn import_on_empty_matches_golden_g4() {
    let _serial = serial().await;
    let t = test_app();
    insert_user(
        &t.ctx.db.lock(),
        "admin",
        &hash_password("golden-admin-1"),
        "admin",
    );
    let mut replay = Replay::new(&t);
    let records = golden_records("importOnEmpty");
    assert_eq!(records.len(), 16);
    replay.run(&records).await;
    assert!(replay.failures.is_empty(), "{}", replay.failures.join("\n"));
}
