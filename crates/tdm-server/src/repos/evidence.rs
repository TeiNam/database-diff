//! 버전의 완전성 판정과 stale 사유 (repos/evidence.ts, 정찰 §3.6·H29)
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use tdm_core::dialect::Dialect;
use tdm_core::js::quote_json_string;
use tdm_core::model::{EvidenceLevel, SchemaEvidence};

/// 판정 출처: ingest(업로드 때), backfill(기동 시 원문으로 다시 판정). `v6`(006 의 불완전 표시를 옮긴 것)은 마이그레이션 SQL 만 쓴다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JudgedBy {
    Ingest,
    Backfill,
}

impl JudgedBy {
    fn as_str(self) -> &'static str {
        match self {
            JudgedBy::Ingest => "ingest",
            JudgedBy::Backfill => "backfill",
        }
    }
}

/// 판정 규칙 판 (v8). 파서·완전성 판정이 바뀌어 저장된 판정·모델을 원문으로 다시 확인해야 할 때 올린다 — 낮은 판의 버전은 기동 시
/// 다시 판정한다. 1: 16회차 (MD 끝 표식 없는 마지막 섹션은 unknown, 저장 모델과 원문 재파싱 모델 비교)
/// 2: 17회차 (원문 없는 버전·저장 모델 JSON 손상 버전도 stale). 파서·완전성 판정 결과가 바뀌면 tests/judge_rev.rs 의 스냅샷
/// 검사가 실패한다 — Node 의 JUDGE_REV 와 함께 이 판을 올리고 스냅샷을 다시 만든다 (17회차 5)
pub const JUDGE_REV: i64 = 2;
/// PostgreSQL 버전의 판정 규칙 판. MySQL 판을 올리면 MySQL 버전 전체를 다시 판정하므로 따로 둔다 — PG 파서·완전성 판정 결과가 바뀌면
/// tests/judge_rev.rs 의 PG 스냅샷 검사가 실패한다. 이 판을 올리고 스냅샷을 다시 만든다. 올릴 때 `.tdm` 가져오기의 PG 모델 대조
/// (transfer/bundle.rs `verify_pg_models`)도 다시 정한다 — 옛 파일의 PG 버전은 지금 파서 모델과 달라 거부된다
pub const PG_JUDGE_REV: i64 = 1;

const UNREADABLE_REASON: &str = "저장된 완전성 판정을 읽지 못했습니다";
const SAVE_SQL: &str = "INSERT INTO schema_version_evidence (version_id, level, evidence_json, judged_by, judge_rev, stale_reason) VALUES (?, ?, ?, ?, ?, ?)
           ON CONFLICT (version_id) DO UPDATE SET level = excluded.level, evidence_json = excluded.evidence_json, judged_by = excluded.judged_by,
             judge_rev = excluded.judge_rev, stale_reason = excluded.stale_reason";

fn level_str(level: EvidenceLevel) -> &'static str {
    match level {
        EvidenceLevel::Complete => "complete",
        EvidenceLevel::Incomplete => "incomplete",
        EvidenceLevel::Unknown => "unknown",
    }
}

/// 저장 형식 `JSON.stringify({level, reason?, objects})` (키 순서 고정 — 같은 판정은 같은 문자열이라 duplicate 판정에 쓴다)
pub fn evidence_json(e: &SchemaEvidence) -> String {
    let reason = e
        .reason
        .as_deref()
        .map(|r| format!(",\"reason\":{}", quote_json_string(r)))
        .unwrap_or_default();
    let objects: Vec<String> = e.objects.iter().map(|o| quote_json_string(o)).collect();
    format!(
        "{{\"level\":\"{}\"{reason},\"objects\":[{}]}}",
        level_str(e.level),
        objects.join(",")
    )
}

fn unreadable() -> SchemaEvidence {
    SchemaEvidence {
        level: EvidenceLevel::Incomplete,
        reason: Some(UNREADABLE_REASON.to_owned()),
        objects: Vec::new(),
    }
}

/// 저장된 판정 JSON 을 읽는다. 형식이 어긋나면 불완전으로 본다 (안전 쪽)
fn read_evidence(text: &str) -> SchemaEvidence {
    let Ok(Value::Object(v)) = serde_json::from_str::<Value>(text) else {
        return unreadable();
    };
    let level = match v.get("level").and_then(Value::as_str) {
        Some("complete") => EvidenceLevel::Complete,
        Some("incomplete") => EvidenceLevel::Incomplete,
        Some("unknown") => EvidenceLevel::Unknown,
        _ => return unreadable(),
    };
    let objects = match v.get("objects") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    let reason = v.get("reason").and_then(Value::as_str).map(str::to_owned);
    SchemaEvidence {
        level,
        reason,
        objects,
    }
}

/// `loadEvidence`: 저장된 판정. 행이 없으면 None — diff 는 unknown 으로 본다
pub fn load_evidence(
    conn: &Connection,
    version_id: i64,
) -> rusqlite::Result<Option<SchemaEvidence>> {
    Ok(stored_evidence_json(conn, version_id)?.map(|text| read_evidence(&text)))
}

/// `storedEvidenceJson`: 저장된 판정 문자열 그대로
pub fn stored_evidence_json(
    conn: &Connection,
    version_id: i64,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT evidence_json FROM schema_version_evidence WHERE version_id = ?",
        [version_id],
        |row| row.get(0),
    )
    .optional()
}

/// 버전 dialect 의 판정 규칙 판
pub fn judge_rev_of(dialect: Dialect) -> i64 {
    match dialect {
        Dialect::Mysql => JUDGE_REV,
        Dialect::Postgresql => PG_JUDGE_REV,
    }
}

/// `saveEvidence`. 판은 버전 dialect 의 것이다. stale_reason: 저장 모델이 원문을 지금 파서로 다시 파싱한 모델과 다를 때의 사유 (업로드 때는 항상 같아 None)
pub fn save_evidence(
    conn: &Connection,
    version_id: i64,
    e: &SchemaEvidence,
    judged_by: JudgedBy,
    dialect: Dialect,
    stale_reason: Option<&str>,
) -> rusqlite::Result<()> {
    let params = (
        version_id,
        level_str(e.level),
        evidence_json(e),
        judged_by.as_str(),
        judge_rev_of(dialect),
        stale_reason,
    );
    conn.execute(SAVE_SQL, params)?;
    Ok(())
}

/// `loadStaleReason`: 예전 파서로 저장된 모델이면 그 사유 (16회차 2). 행이 없거나 NULL 이면 None 이다 (빈 문자열은 Some)
pub fn load_stale_reason(conn: &Connection, version_id: i64) -> rusqlite::Result<Option<String>> {
    let reason: Option<Option<String>> = conn
        .query_row(
            "SELECT stale_reason FROM schema_version_evidence WHERE version_id = ?",
            [version_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(reason.flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence(level: EvidenceLevel, reason: Option<&str>, objects: &[&str]) -> SchemaEvidence {
        SchemaEvidence {
            level,
            reason: reason.map(str::to_owned),
            objects: objects.iter().map(|o| (*o).to_owned()).collect(),
        }
    }

    /// Node `evidenceJson` 이 낸 문자열과 바이트가 같다 (키 순서, reason 생략, JSON.stringify 이스케이프)
    #[test]
    fn evidence_json_matches_node_bytes() {
        assert_eq!(
            evidence_json(&evidence(EvidenceLevel::Complete, None, &[])),
            r#"{"level":"complete","objects":[]}"#
        );
        assert_eq!(
            evidence_json(&evidence(
                EvidenceLevel::Incomplete,
                Some("끊김 \"a\"\n"),
                &["chat_history", "b\\c"]
            )),
            r#"{"level":"incomplete","reason":"끊김 \"a\"\n","objects":["chat_history","b\\c"]}"#
        );
    }

    /// 형식이 어긋난 판정은 불완전, 문자열이 아닌 objects 항목은 버리고 문자열이 아닌 reason 은 없는 것으로 본다
    #[test]
    fn malformed_stored_evidence_reads_as_incomplete() {
        for text in [
            "{broken",
            "null",
            "[]",
            "\"x\"",
            r#"{"level":"maybe"}"#,
            r#"{"objects":[]}"#,
        ] {
            assert_eq!(read_evidence(text), unreadable(), "{text}");
        }
        assert_eq!(
            read_evidence(r#"{"level":"unknown","reason":5,"objects":["a",1,null,"b"]}"#),
            evidence(EvidenceLevel::Unknown, None, &["a", "b"])
        );
        assert_eq!(
            read_evidence(r#"{"level":"complete","objects":"x"}"#),
            evidence(EvidenceLevel::Complete, None, &[])
        );
    }
}
