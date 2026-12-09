//! migration-cache.test.ts: 전환 매핑 파싱·flow 캐시. TS 는 원문(최대 20MB)을 읽는 저장소 함수 getMigrationSource 를 vi.fn 으로 감싸
//! 호출 수를 센다. 여기서는 앱의 연결에 sqlite3_trace_v2 를 걸어 원문 표를 읽는 SELECT 실행 수를 센다
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{TestApp, dms_fixture, logged_in_app};
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use serde_json::json;

/// 원문 읽기 수. 원문 표(migration_mapping_sources)를 읽는 SELECT 가 시작될 때마다 센다
fn source_reads(t: &TestApp) -> Arc<AtomicUsize> {
    let reads = Arc::new(AtomicUsize::new(0));
    let sink = Arc::clone(&reads);
    let on_event = move |event: TraceEvent<'_>| {
        if let TraceEvent::Stmt(_, sql) = event {
            let is_source_read =
                sql.trim_start().starts_with("SELECT") && sql.contains("migration_mapping_sources");
            if is_source_read {
                sink.fetch_add(1, Ordering::SeqCst);
            }
        }
    };
    t.ctx
        .db
        .lock()
        .trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(on_event))
        .unwrap();
    reads
}

// describe('전환 매핑 파싱·flow 캐시')

/// diff·flow·PUT /diff/renames 를 여러 번 불러도 원문은 한 번만 읽고, 매핑 삭제 뒤엔 다시 읽는다
#[tokio::test]
async fn source_is_read_once_across_diff_flow_and_renames_and_again_after_delete() {
    let s = logged_in_app().await;
    let reads = source_reads(&s.t);
    let as_is = s.t.put("legacy", "as-is.sql", &dms_fixture("as-is.sql"));
    let to_be = s.t.put("newapp", "to-be.sql", &dms_fixture("to-be.sql"));
    let upload_mapping = |filename: &str| {
        let payload = json!({
            "fromSchemaId": as_is.schema_id,
            "toSchemaId": to_be.schema_id,
            "filename": filename,
            "source": dms_fixture("mapping.json"),
        });
        s.t.inject("POST", "/api/migrations")
            .logged_in(&s.admin)
            .json(payload)
            .send()
    };
    let id = upload_mapping("mapping.json").await.json()["migration"]["id"].clone();
    let get = |url: String| s.t.inject("GET", &url).logged_in(&s.viewer).send();
    let (a, b) = (as_is.version_id, to_be.version_id);
    let before = reads.load(Ordering::SeqCst);

    for _ in 0..3 {
        let res = get(format!("/api/diff?base={a}&target={b}")).await;
        assert_eq!(res.status, 200);
    }
    let reverse = get(format!("/api/diff?base={b}&target={a}")).await;
    assert_eq!(reverse.status, 200);
    for _ in 0..2 {
        let res = get(format!("/api/migration-flow?base={a}&target={b}")).await;
        assert_eq!(res.status, 200);
    }
    let saved =
        s.t.inject("PUT", "/api/diff/renames")
            .logged_in(&s.dba)
            .json(json!({"base": a, "target": b, "renames": []}))
            .send()
            .await;
    assert_eq!(saved.status, 200);
    assert_eq!(reads.load(Ordering::SeqCst) - before, 1);

    upload_mapping("v2.json").await;
    let deleted =
        s.t.inject("DELETE", &format!("/api/migrations/{id}"))
            .logged_in(&s.admin)
            .send()
            .await;
    assert_eq!(deleted.status, 200);
    let after_change = reads.load(Ordering::SeqCst);
    let diff = get(format!("/api/diff?base={a}&target={b}")).await.json();
    assert_eq!(diff["renames"].as_array().unwrap().len(), 11);
    assert_eq!(reads.load(Ordering::SeqCst) - after_change, 1);
}
