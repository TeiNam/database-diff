//! 버전 쌍의 수동 rename 매핑 (repos/renames.ts)
use rusqlite::{Connection, OptionalExtension};
use serde_json::Map;
use tdm_core::diff::{RenameKind, RenameMapping};

use crate::app::ApiError;
use crate::db::connection::with_tx;

/// `rename_mappings.kind` 의 값 (CHECK 로 이 셋만 들어간다)
pub fn kind_name(kind: RenameKind) -> &'static str {
    match kind {
        RenameKind::Table => "table",
        RenameKind::Column => "column",
        RenameKind::Index => "index",
    }
}

/// 행 하나. kind 는 `RenameKind` JSON 표기로 읽는다 (TS 는 문자열을 그대로 core 에 넘긴다)
type RenameRow = (String, Option<String>, String, String);

fn to_mapping((kind, table, from, to): RenameRow) -> Result<RenameMapping, ApiError> {
    Ok(RenameMapping {
        kind: serde_json::from_value(kind.into())?,
        table,
        from,
        to,
        allow_overlap: None,
        extra: Map::new(),
    })
}

/// `listRenames`: 저장한 차례대로
pub fn list_renames(
    conn: &Connection,
    base_id: i64,
    target_id: i64,
) -> Result<Vec<RenameMapping>, ApiError> {
    let mut stmt = conn.prepare(
        "SELECT kind, table_name, old_name, new_name FROM rename_mappings WHERE base_version_id = ? AND target_version_id = ? ORDER BY id",
    )?;
    let rows = stmt.query_map([base_id, target_id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })?;
    rows.map(|row| to_mapping(row?)).collect()
}

/// `hasSavedRenames`: 이 쌍에 매핑을 명시적으로 저장한 적이 있는지 (빈 목록 저장 포함)
pub fn has_saved_renames(
    conn: &Connection,
    base_id: i64,
    target_id: i64,
) -> Result<bool, ApiError> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 AS x FROM rename_mapping_sets WHERE base_version_id = ? AND target_version_id = ?",
            [base_id, target_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// `writeRenames`: (base, target) 쌍의 매핑 전체를 바꾸고, 이 쌍에 저장했음을 기록한다 (같은 버전끼리는 매핑이 없어 기록하지 않는다).
/// 트랜잭션은 호출자가 연다 (ALTER 적용은 새 버전과 같은 트랜잭션에서 쓴다)
pub fn write_renames(
    conn: &Connection,
    base_id: i64,
    target_id: i64,
    renames: &[RenameMapping],
    user_id: i64,
) -> Result<(), ApiError> {
    conn.execute(
        "DELETE FROM rename_mappings WHERE base_version_id = ? AND target_version_id = ?",
        [base_id, target_id],
    )?;
    if base_id != target_id {
        conn.execute(
            "INSERT OR IGNORE INTO rename_mapping_sets (base_version_id, target_version_id) VALUES (?, ?)",
            [base_id, target_id],
        )?;
    }
    for r in renames {
        conn.execute(
            "INSERT INTO rename_mappings (base_version_id, target_version_id, kind, table_name, old_name, new_name, created_by)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                base_id,
                target_id,
                kind_name(r.kind),
                r.table,
                r.from,
                r.to,
                user_id
            ],
        )?;
    }
    Ok(())
}

/// `replaceRenames`: [`write_renames`] 를 트랜잭션 하나로
pub fn replace_renames(
    conn: &Connection,
    base_id: i64,
    target_id: i64,
    renames: &[RenameMapping],
    user_id: i64,
) -> Result<(), ApiError> {
    with_tx(conn, || {
        write_renames(conn, base_id, target_id, renames, user_id)
    })
}
