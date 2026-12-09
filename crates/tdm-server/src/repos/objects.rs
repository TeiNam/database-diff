//! 객체 이력 (repos/objects.ts)
use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};

use crate::app::ApiError;
use crate::errors::AppError;

/// 리비전마다 그 리비전이 처음 든 버전(번호가 가장 작은 것)
const HISTORY_SQL: &str = "
    SELECT r.revision_no, r.fidelity, r.parse_error, v.id AS version_id, v.version_no, v.uploaded_at
      FROM object_revisions r
      JOIN schema_versions v ON v.id = (
        SELECT v2.id FROM version_objects vo JOIN schema_versions v2 ON v2.id = vo.version_id
         WHERE vo.revision_id = r.id ORDER BY v2.version_no LIMIT 1)
     WHERE r.object_id = ? ORDER BY r.revision_no";

/// `objectHistory`: `{object: {id, kind, name, schemaId}, revisions: [{revisionNo, fidelity, parseError, firstVersion}]}`. 없는 객체는 404
pub fn object_history(conn: &Connection, object_id: i64) -> Result<Value, ApiError> {
    let object = conn
        .query_row(
            "SELECT id, kind, name, schema_id FROM objects WHERE id = ?",
            [object_id],
            |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "kind": row.get::<_, String>(1)?,
                    "name": row.get::<_, String>(2)?,
                    "schemaId": row.get::<_, i64>(3)?,
                }))
            },
        )
        .optional()?
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "객체를 찾을 수 없습니다"))?;
    let mut stmt = conn.prepare(HISTORY_SQL)?;
    let revisions = stmt.query_map([object_id], |row| {
        Ok(json!({
            "revisionNo": row.get::<_, i64>(0)?,
            "fidelity": row.get::<_, String>(1)?,
            "parseError": row.get::<_, Option<String>>(2)?,
            "firstVersion": {
                "id": row.get::<_, i64>(3)?,
                "versionNo": row.get::<_, i64>(4)?,
                "uploadedAt": row.get::<_, String>(5)?,
            },
        }))
    })?;
    let revisions = revisions.collect::<rusqlite::Result<Vec<Value>>>()?;
    Ok(json!({"object": object, "revisions": revisions}))
}
