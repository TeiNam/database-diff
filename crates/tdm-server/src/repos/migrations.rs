//! DMS 전환 매핑 저장소 (repos/migrations.ts). 메타는 migration_mappings, 원문은 migration_mapping_sources 에 둔다
use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::{Value, json};

use crate::app::ApiError;
use crate::db::connection::with_tx;
use crate::errors::AppError;
use crate::time::{iso_from_ms, now_ms};

const META_SQL: &str = "SELECT m.id, m.from_schema_id, m.to_schema_id, m.revision, m.filename, m.rule_count, m.note,
  u.username AS uploaded_by, m.uploaded_at FROM migration_mappings m JOIN users u ON u.id = m.uploaded_by";

/// `MigrationMeta`
#[derive(Debug, Clone, PartialEq)]
pub struct MigrationMeta {
    pub id: i64,
    pub from_schema_id: i64,
    pub to_schema_id: i64,
    pub revision: i64,
    pub filename: String,
    pub rule_count: i64,
    pub note: Option<String>,
    pub uploaded_by: String,
    pub uploaded_at: String,
}

impl MigrationMeta {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "fromSchemaId": self.from_schema_id,
            "toSchemaId": self.to_schema_id,
            "revision": self.revision,
            "filename": self.filename,
            "ruleCount": self.rule_count,
            "note": self.note,
            "uploadedBy": self.uploaded_by,
            "uploadedAt": self.uploaded_at,
        })
    }
}

/// `MigrationInput`
#[derive(Debug, Clone, Default)]
pub struct MigrationInput<'a> {
    pub from_schema_id: i64,
    pub to_schema_id: i64,
    pub filename: &'a str,
    pub source: &'a str,
    pub rule_count: i64,
    pub note: Option<&'a str>,
    pub user_id: i64,
}

/// `getMigrationSource` 의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationSource {
    pub filename: String,
    pub text: String,
}

fn meta_from_row(row: &Row<'_>) -> rusqlite::Result<MigrationMeta> {
    Ok(MigrationMeta {
        id: row.get(0)?,
        from_schema_id: row.get(1)?,
        to_schema_id: row.get(2)?,
        revision: row.get(3)?,
        filename: row.get(4)?,
        rule_count: row.get(5)?,
        note: row.get(6)?,
        uploaded_by: row.get(7)?,
        uploaded_at: row.get(8)?,
    })
}

fn not_found() -> ApiError {
    AppError::new(StatusCode::NOT_FOUND, "전환 매핑을 찾을 수 없습니다").into()
}

/// `getMigration`: 없으면 404
pub fn get_migration(conn: &Connection, id: i64) -> Result<MigrationMeta, ApiError> {
    conn.query_row(&format!("{META_SQL} WHERE m.id = ?"), [id], meta_from_row)
        .optional()?
        .ok_or_else(not_found)
}

/// `addMigration`: 같은 쌍의 다음 리비전 번호로 저장한다. 번호는 migration_pairs 카운터에서 받아 지운 리비전 번호를 다시 쓰지 않는다
pub fn add_migration(
    conn: &Connection,
    input: &MigrationInput<'_>,
) -> Result<MigrationMeta, ApiError> {
    let id = with_tx(conn, || -> Result<i64, ApiError> {
        let revision: i64 = conn.query_row(
            "INSERT INTO migration_pairs (from_schema_id, to_schema_id, next_revision) VALUES (?, ?, 2)
      ON CONFLICT (from_schema_id, to_schema_id) DO UPDATE SET next_revision = next_revision + 1
      RETURNING next_revision - 1 AS revision",
            [input.from_schema_id, input.to_schema_id],
            |row| row.get(0),
        )?;
        conn.execute(
            "INSERT INTO migration_mappings (from_schema_id, to_schema_id, revision, filename, rule_count, note, uploaded_by, uploaded_at)
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                input.from_schema_id,
                input.to_schema_id,
                revision,
                input.filename,
                input.rule_count,
                input.note,
                input.user_id,
                iso_from_ms(now_ms()),
            ],
        )?;
        let migration_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO migration_mapping_sources (migration_id, source) VALUES (?, ?)",
            rusqlite::params![migration_id, input.source],
        )?;
        Ok(migration_id)
    })?;
    get_migration(conn, id)
}

/// `listMigrations`: 최신 리비전이 먼저 온다
pub fn list_migrations(
    conn: &Connection,
    from_schema_id: i64,
    to_schema_id: i64,
) -> Result<Vec<MigrationMeta>, ApiError> {
    let mut stmt = conn.prepare(&format!(
        "{META_SQL} WHERE m.from_schema_id = ? AND m.to_schema_id = ? ORDER BY m.revision DESC"
    ))?;
    let rows = stmt.query_map([from_schema_id, to_schema_id], meta_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// `latestMigrationId`: 쌍의 최신 리비전 id 만 본다 (원문은 캐시 miss 때만 [`get_migration_source`] 로 읽는다)
pub fn latest_migration_id(
    conn: &Connection,
    from_schema_id: i64,
    to_schema_id: i64,
) -> Result<Option<i64>, ApiError> {
    Ok(conn
        .query_row(
            "SELECT id FROM migration_mappings WHERE from_schema_id = ? AND to_schema_id = ? ORDER BY revision DESC LIMIT 1",
            [from_schema_id, to_schema_id],
            |row| row.get(0),
        )
        .optional()?)
}

/// `getMigrationSource`: 올린 파일 이름과 원문. 없으면 404
pub fn get_migration_source(conn: &Connection, id: i64) -> Result<MigrationSource, ApiError> {
    conn.query_row(
        "SELECT m.filename, src.source FROM migration_mappings m JOIN migration_mapping_sources src ON src.migration_id = m.id WHERE m.id = ?",
        [id],
        |row| {
            Ok(MigrationSource {
                filename: row.get(0)?,
                text: row.get(1)?,
            })
        },
    )
    .optional()?
    .ok_or_else(not_found)
}

/// `deleteMigration`: 없으면 404
pub fn delete_migration(conn: &Connection, id: i64) -> Result<(), ApiError> {
    if conn.execute("DELETE FROM migration_mappings WHERE id = ?", [id])? == 0 {
        return Err(not_found());
    }
    Ok(())
}
