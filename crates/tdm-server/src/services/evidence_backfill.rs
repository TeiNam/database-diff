//! 기동 시 근거 다시 판정 (services/evidence-backfill.ts, 정찰 §5)
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::Value;
use tdm_core::dialect::Dialect;
use tdm_core::model::{EvidenceLevel, SchemaEvidence};
use tdm_core::suggest::SourceFormat;

use crate::db::connection::{DbError, with_tx};
use crate::repos::catalog::dialect_at;
use crate::repos::derivations::{Derivation, load_derivation};
use crate::repos::evidence::{
    JUDGE_REV, JudgedBy, PG_JUDGE_REV, load_evidence, load_stale_reason, save_evidence,
};
use crate::repos::versions::load_version;
use crate::services::ingest::{model_hash, parse_source};

/// 저장 모델이 원문을 지금 파서로 다시 파싱한 모델과 다른 버전 (16회차 2). 화면·DDL 에 같은 문구로 보인다
pub const STALE_MODEL_REASON: &str = "예전 파서로 저장된 모델입니다 — 원문을 지금 파서로 다시 읽은 모델과 달라 이 버전이 낀 비교의 문장을 실행하지 않습니다. 같은 원문을 다시 올려 새 버전으로 비교하세요";
const UNPARSABLE_REASON: &str = "원문을 지금 파서로 다시 읽지 못해 예전 파서로 저장된 모델을 확인할 수 없습니다 — 이 버전이 낀 비교의 문장을 실행하지 않습니다";
/// 원문이 없거나 읽을 수 없는 버전 (17회차 1): 저장 모델을 원문과 대조할 수 없으므로 stale 과 같이 모든 실행 문장을 보류한다
pub const NO_SOURCE_STALE_REASON: &str = "원문이 없어 모델을 검증할 수 없음 — 이 버전이 낀 비교의 문장을 실행하지 않습니다. 원문을 다시 올려 새 버전으로 비교하세요";
/// 저장 모델 JSON 이 손상된 버전 (17회차 6): 기동을 막지 않고 그 버전만 보류한다
const BROKEN_MODEL_REASON: &str = "저장된 모델을 읽지 못해 원문과 대조할 수 없습니다 — 이 버전이 낀 비교의 문장을 실행하지 않습니다";

/// 판은 버전 dialect 의 것과 견준다 (?1 MySQL JUDGE_REV, ?2 PG_JUDGE_REV)
const PENDING_SQL: &str = "
    SELECT v.id FROM schema_versions v
      JOIN schemas sc ON sc.id = v.schema_id JOIN databases d ON d.id = sc.database_id
      LEFT JOIN schema_version_evidence e ON e.version_id = v.id
     WHERE e.version_id IS NULL OR e.judged_by = 'v6'
        OR e.judge_rev < CASE d.dialect WHEN 'postgresql' THEN ?2 ELSE ?1 END ORDER BY v.id";
const SOURCE_SQL: &str = "
    SELECT v.source_format, s.source_text, d.dialect FROM schema_versions v
      JOIN schemas sc ON sc.id = v.schema_id JOIN databases d ON d.id = sc.database_id
      LEFT JOIN schema_version_sources s ON s.version_id = v.id WHERE v.id = ?";

/// 원문이 없는 버전: 증거가 없으므로 unknown (TARGET 이면 삭제 문장은 수동 확인)
fn no_source() -> SchemaEvidence {
    SchemaEvidence {
        level: EvidenceLevel::Unknown,
        reason: Some("원문이 없어 완전성을 판정할 수 없습니다".to_owned()),
        objects: Vec::new(),
    }
}

/// `backfillEvidence`: 마이그레이션 직후 단계 (15회차 1, 16회차 2). 판정이 없거나(006 이전 버전), 006 의 표시를 옮겼거나, 판정 규칙 판(MySQL
/// JUDGE_REV·PG PG_JUDGE_REV — 버전 dialect 의 것)이 낮은 버전을 그 dialect 의 파서로 원문을 다시 판정하고 그 수를 돌려준다. 버전 하나씩 원문 하나만 읽어 한 트랜잭션으로 저장한다 (대용량 DB 도 메모리를 원문 하나만큼만
/// 쓴다). 다시 열면 할 일이 없다 (멱등). `warn` 은 Node 의 console.warn 자리다 (저장 모델을 읽지 못한 버전)
pub fn backfill_evidence(conn: &Connection, warn: &mut dyn FnMut(&str)) -> Result<usize, DbError> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare(PENDING_SQL)?;
        let rows = stmt.query_map([JUDGE_REV, PG_JUDGE_REV], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for &id in &ids {
        with_tx(conn, || judge_version(conn, id, warn))?;
    }
    Ok(ids.len())
}

fn save(
    conn: &Connection,
    (id, dialect): (i64, Dialect),
    e: &SchemaEvidence,
    stale: Option<&str>,
) -> Result<(), DbError> {
    Ok(save_evidence(
        conn,
        id,
        e,
        JudgedBy::Backfill,
        dialect,
        stale,
    )?)
}

fn judge_version(
    conn: &Connection,
    version_id: i64,
    warn: &mut dyn FnMut(&str),
) -> Result<(), DbError> {
    let (format, text, dialect) = source_of(conn, version_id)?;
    let version = (version_id, dialect);
    // 원문이 없거나 문자열이 아니면(읽을 수 없는 원문) 006 의 불완전 표시는 그대로 두고 그 밖은 unknown 으로, 저장 모델은 stale 로 본다
    let Some(text) = text else {
        let kept =
            load_evidence(conn, version_id)?.filter(|e| e.level == EvidenceLevel::Incomplete);
        return save(
            conn,
            version,
            &kept.unwrap_or_else(no_source),
            Some(NO_SOURCE_STALE_REASON),
        );
    };
    // 파싱이 예외로 끝나는 원문(지금 규칙으로 읽을 수 없는 옛 원문)은 불완전이고 저장 모델도 확인할 수 없다 (안전 쪽)
    let parsed = match parse_source(dialect, format, &text) {
        Ok(parsed) => parsed,
        Err(e) => {
            let evidence = SchemaEvidence {
                level: EvidenceLevel::Incomplete,
                reason: Some(format!("원문을 다시 판정하지 못했습니다: {}", e.message)),
                objects: Vec::new(),
            };
            return save(conn, version, &evidence, Some(UNPARSABLE_REASON));
        }
    };
    let evidence = parsed.evidence().cloned().unwrap_or_else(no_source);
    let Some(stored) = stored_model(conn, version_id, warn) else {
        return save(conn, version, &evidence, Some(BROKEN_MODEL_REASON));
    };
    // 저장 모델과 다시 파싱한 모델을 객체 순서와 무관한 model_hash 로 비교한다 (같은 원문 재업로드의 duplicate 판정과 같은 기준)
    let reparsed = parsed.model_json()?;
    let stale = (model_hash(dialect, &reparsed) != model_hash(dialect, &stored))
        .then_some(STALE_MODEL_REASON);
    match load_derivation(conn, version_id)? {
        Some(derivation) => judge_derived(conn, version, &derivation, stale),
        None => save(conn, version, &evidence, stale),
    }
}

/// ALTER 적용 버전: 원문(출력한 덤프)에는 늘 헤더·트레일러가 있어 원문 판정은 항상 complete 다 — 기준 버전의 판정을 물려받는다.
/// 기준이 stale 이면 이 버전도 stale 이다 (기준 모델에 스크립트를 적용했으므로). 기준이 지워졌으면 저장된 판정과 이미 붙은 사유를 이어받는다 —
/// 풀릴 근거(기준의 재판정)가 사라졌으니 보수적으로 둔다. 기준은 id 가 더 작아 먼저 판정된다
fn judge_derived(
    conn: &Connection,
    (version_id, dialect): (i64, Dialect),
    derivation: &Derivation,
    stale: Option<&str>,
) -> Result<(), DbError> {
    let base_id = derivation.base_version_id;
    let inherited = load_evidence(conn, base_id.unwrap_or(version_id))?.unwrap_or_else(no_source);
    let (kept, base_stale) = match base_id {
        None => (load_stale_reason(conn, version_id)?, None),
        Some(id) => (None, load_stale_reason(conn, id)?),
    };
    // JS 의 `baseStale ? … : null`: 빈 사유는 stale 이 아니다
    let from_base = base_stale.filter(|reason| !reason.is_empty()).map(|_| {
        format!(
            "기준 버전 v{} 이 {STALE_MODEL_REASON}",
            derivation.base_version_no
        )
    });
    let reason = stale.map(str::to_owned).or(kept).or(from_base);
    save(conn, (version_id, dialect), &inherited, reason.as_deref())
}

/// 원문 형식·원문·버전 dialect. 원문 행이 없거나 TEXT 가 아니면 원문은 None 이다 (node:sqlite 처럼 TEXT 의 잘못된 UTF-8 은 U+FFFD 로 읽는다)
fn source_of(
    conn: &Connection,
    version_id: i64,
) -> rusqlite::Result<(SourceFormat, Option<String>, Dialect)> {
    conn.query_row(SOURCE_SQL, [version_id], |row| {
        // `format === 'sql' ? parseSqlDump : parseMdDump`
        let format = if row.get::<_, String>(0)? == "sql" {
            SourceFormat::Sql
        } else {
            SourceFormat::Md
        };
        let text = match row.get_ref(1)? {
            ValueRef::Text(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        };
        Ok((format, text, dialect_at(row, 2)?))
    })
}

/// 저장 모델. JSON 이 손상돼 읽을 수 없으면 경고를 남기고 None (기동 중단 방지, 17회차 6)
fn stored_model(conn: &Connection, version_id: i64, warn: &mut dyn FnMut(&str)) -> Option<Value> {
    match load_version(conn, version_id) {
        Ok(detail) => Some(detail.model),
        Err(e) => {
            warn(&format!(
                "버전 {version_id} 의 저장 모델을 읽지 못해 stale 로 표시합니다: {e}"
            ));
            None
        }
    }
}
