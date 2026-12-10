//! 버전 목록·상세·원문·지문·삭제 (repos/versions.ts, 정찰 §3.6)
use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::{Map, Value, json};
use tdm_core::dialect::Dialect;
use tdm_core::model::SchemaModel;
use tdm_core::pg::model::PgSchemaModel;

use crate::app::ApiError;
use crate::db::connection::with_tx;
use crate::errors::AppError;
use crate::repos::catalog::{dialect_at, get_schema, put_dialect};
use crate::repos::evidence::{load_evidence, load_stale_reason};

const ROUTINE_KINDS: [&str; 2] = ["function", "procedure"];
/// PgSchemaModel 의 객체 목록 (모델 필드 순서)
pub const PG_OBJECT_LISTS: [&str; 6] = [
    "extensions",
    "types",
    "sequences",
    "routines",
    "tables",
    "views",
];

const META_SQL: &str = "
  SELECT v.id, v.schema_id, s.database_id, d.name AS database_name, s.name AS schema_name, v.version_no,
         v.source_format, v.source_filename, v.note, u.username AS uploaded_by, v.uploaded_at,
         dv.base_version_no, dv.statement_count, dv.default_charset, dv.default_collation, d.dialect
    FROM schema_versions v
    JOIN schemas s ON s.id = v.schema_id
    JOIN databases d ON d.id = s.database_id
    JOIN users u ON u.id = v.uploaded_by
    LEFT JOIN schema_version_derivations dv ON dv.version_id = v.id";

/// Schema 의 모든 버전이 연결한 객체 (변경 객체 수 계산용)
const LINKS_SQL: &str = "
    SELECT vo.version_id, r.object_id, r.content_hash, o.kind
      FROM version_objects vo JOIN object_revisions r ON r.id = vo.revision_id
      JOIN objects o ON o.id = r.object_id
      JOIN schema_versions v ON v.id = vo.version_id WHERE v.schema_id = ?";

/// MySQL 은 kind·이름 순이다. PG 는 객체 행을 처음 저장한 순서(`o.id`)라 그 버전 덤프의 순서와 다를 수 있다 —
/// 새 뷰·MV·타입의 의존 순서는 core 가 정의 글의 참조로 맞춘다
const OBJECTS_SQL: &str = "
    SELECT o.id AS object_id, o.kind, o.name, r.revision_no, r.model_json
      FROM version_objects vo
      JOIN object_revisions r ON r.id = vo.revision_id
      JOIN objects o ON o.id = r.object_id
     WHERE vo.version_id = ? ORDER BY ";

/// ALTER 적용으로 만든 버전 (009)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedFrom {
    pub base_version_no: i64,
    pub statement_count: i64,
    pub charset: String,
    pub collation: String,
}

/// `VersionMeta`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionMeta {
    pub id: i64,
    pub schema_id: i64,
    pub database_id: i64,
    pub database_name: String,
    pub schema_name: String,
    pub version_no: i64,
    /// `sql`·`md`
    pub source_format: String,
    pub source_filename: String,
    pub note: Option<String>,
    pub uploaded_by: String,
    pub uploaded_at: String,
    pub derived_from: Option<DerivedFrom>,
    /// 버전이 속한 Database 의 dialect
    pub dialect: Dialect,
}

impl VersionMeta {
    /// `{id, schemaId, databaseId, databaseName, schemaName, versionNo, sourceFormat, sourceFilename, note, uploadedBy, uploadedAt, derivedFrom?, dialect?}`
    pub fn to_json(&self) -> Value {
        let mut meta = json!({
            "id": self.id,
            "schemaId": self.schema_id,
            "databaseId": self.database_id,
            "databaseName": self.database_name,
            "schemaName": self.schema_name,
            "versionNo": self.version_no,
            "sourceFormat": self.source_format,
            "sourceFilename": self.source_filename,
            "note": self.note,
            "uploadedBy": self.uploaded_by,
            "uploadedAt": self.uploaded_at,
        });
        if let Some(d) = &self.derived_from {
            meta["derivedFrom"] = json!({
                "baseVersionNo": d.base_version_no,
                "statementCount": d.statement_count,
                "defaults": {"charset": d.charset, "collation": d.collation},
            });
        }
        put_dialect(&mut meta, self.dialect);
        meta
    }
}

/// `VersionSummary`: 직전 버전 대비 추가·삭제·변경된 객체 수를 붙인 메타
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSummary {
    pub meta: VersionMeta,
    pub changed_objects: i64,
}

impl VersionSummary {
    pub fn to_json(&self) -> Value {
        let mut summary = self.meta.to_json();
        summary["changedObjects"] = self.changed_objects.into();
        summary
    }
}

/// `VersionObject`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionObject {
    pub object_id: i64,
    /// `table`·`view`·`function`·`procedure`
    pub kind: String,
    pub name: String,
    pub revision_no: i64,
}

/// `VersionDetail`. model 은 저장된 객체 JSON 을 그대로 모은 SchemaModel 모양의 JSON 이다
#[derive(Debug, Clone, PartialEq)]
pub struct VersionDetail {
    pub version: VersionMeta,
    pub model: Value,
    pub objects: Vec<VersionObject>,
    /// 예전 파서로 저장된 모델 (원문 재파싱 모델과 다름, 16회차 2) — 이 버전이 낀 diff 의 실행 문장은 모두 수동 확인. 빈 사유는 없는 것으로 본다
    pub stale_reason: Option<String>,
}

impl VersionDetail {
    /// core 가 읽는 모델. TS 는 core 를 부를 때 이 JSON 을 넘긴다 (읽지 못하면 core 호출이 실패하는 것과 같은 500)
    pub fn schema_model(&self) -> Result<SchemaModel, ApiError> {
        Ok(serde_json::from_value(self.model.clone())?)
    }

    /// PG 버전의 core 모델 (읽지 못하면 500)
    pub fn pg_schema_model(&self) -> Result<PgSchemaModel, ApiError> {
        Ok(serde_json::from_value(self.model.clone())?)
    }

    /// `{version, model, objects, staleReason?}`
    pub fn to_json(&self) -> Value {
        let objects: Vec<Value> = self
            .objects
            .iter()
            .map(|o| {
                json!({"objectId": o.object_id, "kind": o.kind, "name": o.name, "revisionNo": o.revision_no})
            })
            .collect();
        let mut detail =
            json!({"version": self.version.to_json(), "model": self.model, "objects": objects});
        if let Some(reason) = &self.stale_reason {
            detail["staleReason"] = reason.as_str().into();
        }
        detail
    }
}

/// `VersionFingerprint`: ALTER 미리보기가 돌려주고 저장이 되돌려 보내는 기준 버전의 정체. 행 ID 는 재사용될 수 있어 함께 본다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionFingerprint {
    pub schema_id: i64,
    pub version_no: i64,
    pub model_hash: String,
    /// 버전을 만든 시각 (ISO 8601, 밀리초까지)
    pub uploaded_at: String,
    pub database_name: String,
    pub schema_name: String,
}

const FINGERPRINT_SQL: &str = "
  SELECT v.schema_id, v.version_no, v.model_hash, v.uploaded_at, d.name AS database_name, s.name AS schema_name
    FROM schema_versions v JOIN schemas s ON s.id = v.schema_id JOIN databases d ON d.id = s.database_id
   WHERE v.id = ?";

/// `getVersionFingerprint`: 없으면 404. `isSameFingerprint` 는 `==` 다 (여섯 필드)
pub fn get_version_fingerprint(conn: &Connection, id: i64) -> Result<VersionFingerprint, ApiError> {
    let found = conn
        .query_row(FINGERPRINT_SQL, [id], |row| {
            Ok(VersionFingerprint {
                schema_id: row.get(0)?,
                version_no: row.get(1)?,
                model_hash: row.get(2)?,
                uploaded_at: row.get(3)?,
                database_name: row.get(4)?,
                schema_name: row.get(5)?,
            })
        })
        .optional()?;
    found.ok_or_else(not_found)
}

/// `VersionRef`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionRef {
    pub id: i64,
    pub version_no: i64,
}

/// `latestSqlVersion`: 스키마의 최신 SQL 버전 (ALTER 적용의 기준이 될 수 있는 버전 중 번호가 가장 큰 것). SQL 버전이 없으면 None
pub fn latest_sql_version(
    conn: &Connection,
    schema_id: i64,
) -> rusqlite::Result<Option<VersionRef>> {
    conn.query_row(
        "SELECT id, version_no FROM schema_versions WHERE schema_id = ? AND source_format = 'sql' ORDER BY version_no DESC LIMIT 1",
        [schema_id],
        |row| {
            Ok(VersionRef {
                id: row.get(0)?,
                version_no: row.get(1)?,
            })
        },
    )
    .optional()
}

/// `getSource` 의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSource {
    pub filename: String,
    pub text: String,
}

fn not_found() -> ApiError {
    AppError::new(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다").into()
}

/// `toMeta`: META_SQL 의 열
fn meta_from_row(row: &Row<'_>) -> rusqlite::Result<VersionMeta> {
    let derived_from = match row.get::<_, Option<i64>>(11)? {
        None => None,
        Some(base_version_no) => Some(DerivedFrom {
            base_version_no,
            statement_count: row.get(12)?,
            charset: row.get(13)?,
            collation: row.get(14)?,
        }),
    };
    Ok(VersionMeta {
        id: row.get(0)?,
        schema_id: row.get(1)?,
        database_id: row.get(2)?,
        database_name: row.get(3)?,
        schema_name: row.get(4)?,
        version_no: row.get(5)?,
        source_format: row.get(6)?,
        source_filename: row.get(7)?,
        note: row.get(8)?,
        uploaded_by: row.get(9)?,
        uploaded_at: row.get(10)?,
        derived_from,
        dialect: dialect_at(row, 15)?,
    })
}

/// `getVersionMeta`: 없으면 404
pub fn get_version_meta(conn: &Connection, id: i64) -> Result<VersionMeta, ApiError> {
    let found = conn
        .query_row(&format!("{META_SQL} WHERE v.id = ?"), [id], meta_from_row)
        .optional()?;
    found.ok_or_else(not_found)
}

/// 버전 하나가 연결한 객체: object_id → content_hash
type Snapshot = HashMap<i64, String>;

/// 버전마다 직전 버전 대비 바뀐 객체 수 (버전 번호 오름차순). 내용(content_hash)으로 비교해 중간 버전을 지워도 과대 계산하지 않는다.
/// MD 에는 루틴이 없으므로 MD 가 낀 쌍에서는 루틴을 변경으로 세지 않는다 (diff 의 routinesUnknown 과 같은 기준)
fn changed_counts(
    metas: &[VersionMeta],
    by_version: &HashMap<i64, Snapshot>,
    routine_ids: &HashSet<i64>,
) -> Vec<i64> {
    let empty = Snapshot::new();
    let mut previous = &empty;
    let mut previous_md = false;
    metas
        .iter()
        .map(|meta| {
            let current = by_version.get(&meta.id).unwrap_or(&empty);
            let is_md = meta.source_format == "md";
            let skip_routines = is_md || previous_md;
            let object_ids: HashSet<&i64> = previous.keys().chain(current.keys()).collect();
            let changed = object_ids
                .into_iter()
                .filter(|id| !(skip_routines && routine_ids.contains(id)))
                .filter(|id| previous.get(id) != current.get(id))
                .count();
            previous = current;
            previous_md = is_md;
            i64::try_from(changed).unwrap_or(i64::MAX)
        })
        .collect()
}

/// `listVersions`: 버전 번호 내림차순. 없는 Schema 는 404
pub fn list_versions(conn: &Connection, schema_id: i64) -> Result<Vec<VersionSummary>, ApiError> {
    get_schema(conn, schema_id)?;
    let mut stmt = conn.prepare(&format!(
        "{META_SQL} WHERE v.schema_id = ? ORDER BY v.version_no"
    ))?;
    let metas = stmt
        .query_map([schema_id], meta_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut by_version: HashMap<i64, Snapshot> = HashMap::new();
    let mut routine_ids = HashSet::new();
    let mut stmt = conn.prepare(LINKS_SQL)?;
    let mut rows = stmt.query([schema_id])?;
    while let Some(row) = rows.next()? {
        let (version_id, object_id): (i64, i64) = (row.get(0)?, row.get(1)?);
        let kind: String = row.get(3)?;
        by_version
            .entry(version_id)
            .or_default()
            .insert(object_id, row.get(2)?);
        if ROUTINE_KINDS.contains(&kind.as_str()) {
            routine_ids.insert(object_id);
        }
    }
    let counts = changed_counts(&metas, &by_version, &routine_ids);
    let summaries = metas
        .into_iter()
        .zip(counts)
        .map(|(meta, changed_objects)| VersionSummary {
            meta,
            changed_objects,
        });
    Ok(summaries.rev().collect())
}

/// 버전이 연결한 객체와 그 JSON (dialect 의 순서)
fn version_objects(
    conn: &Connection,
    id: i64,
    dialect: Dialect,
) -> Result<Vec<(VersionObject, Value)>, ApiError> {
    let order = match dialect {
        Dialect::Mysql => "o.kind, o.name",
        // shortcut: 처음 저장한 순서라 새 루틴끼리의 의존(BEGIN ATOMIC 본문)은 어길 수 있다, core 가 루틴도 의존 정렬하면 없앤다
        Dialect::Postgresql => "o.id",
    };
    let mut stmt = conn.prepare(&format!("{OBJECTS_SQL}{order}"))?;
    let mut rows = stmt.query([id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let model_json: String = row.get(4)?;
        let obj: Value =
            serde_json::from_str(&model_json).map_err(|e| ApiError::Unhandled(Box::new(e)))?;
        let object = VersionObject {
            object_id: row.get(0)?,
            kind: row.get(1)?,
            name: row.get(2)?,
            revision_no: row.get(3)?,
        };
        out.push((object, obj));
    }
    Ok(out)
}

/// MySQL 모델 `{name, tables, views, routines, routinesUnknown?}`: 객체 JSON 의 kind 로 나눈다
fn mysql_model(version: &VersionMeta, jsons: Vec<Value>) -> Result<Map<String, Value>, ApiError> {
    let (mut tables, mut views, mut routines) = (Vec::new(), Vec::new(), Vec::new());
    for obj in jsons {
        // JS `obj.kind` 는 null 에서만 TypeError 다 (다른 값은 undefined 라 routines 로 간다)
        if obj.is_null() {
            return Err(ApiError::Unhandled(
                "Cannot read properties of null (reading 'kind')".into(),
            ));
        }
        match obj.get("kind").and_then(Value::as_str) {
            Some("table") => tables.push(obj),
            Some("view") => views.push(obj),
            _ => routines.push(obj),
        }
    }
    let mut model = Map::new();
    model.insert("name".into(), version.schema_name.as_str().into());
    model.insert("tables".into(), tables.into());
    model.insert("views".into(), views.into());
    model.insert("routines".into(), routines.into());
    if version.source_format == "md" {
        model.insert("routinesUnknown".into(), true.into());
    }
    Ok(model)
}

/// PG 객체 kind 가 들어가는 PgSchemaModel 목록
fn pg_list_of(kind: &str) -> Option<&'static str> {
    match kind {
        "extension" => Some("extensions"),
        "type" => Some("types"),
        "sequence" => Some("sequences"),
        "function" | "procedure" => Some("routines"),
        "table" => Some("tables"),
        "view" | "materialized_view" => Some("views"),
        _ => None,
    }
}

/// PG 모델 `{dialect, name, extensions, types, sequences, routines, tables, views}`: 객체 행의 kind 로 나눈다 (PgSchemaModel 필드 순서)
fn pg_model(
    version: &VersionMeta,
    rows: Vec<(VersionObject, Value)>,
) -> Result<(Vec<VersionObject>, Map<String, Value>), ApiError> {
    let mut model = Map::new();
    model.insert("dialect".into(), Dialect::Postgresql.as_str().into());
    model.insert("name".into(), version.schema_name.as_str().into());
    for list in PG_OBJECT_LISTS {
        model.insert(list.into(), Value::Array(Vec::new()));
    }
    let mut objects = Vec::new();
    for (object, obj) in rows {
        let list = pg_list_of(&object.kind).ok_or_else(|| {
            ApiError::Unhandled(format!("PostgreSQL 객체 종류가 아닙니다: {}", object.kind).into())
        })?;
        if let Some(Value::Array(items)) = model.get_mut(list) {
            items.push(obj);
        }
        objects.push(object);
    }
    Ok((objects, model))
}

/// `loadVersion`: 버전이 연결한 객체 JSON 으로 모델을 다시 만든다 (Database 의 dialect 모양). MD 출처는 루틴을 알 수 없다고 표시한다 (diff 가 루틴을 비교하지 않도록)
pub fn load_version(conn: &Connection, id: i64) -> Result<VersionDetail, ApiError> {
    let version = get_version_meta(conn, id)?;
    let evidence = load_evidence(conn, id)?;
    let rows = version_objects(conn, id, version.dialect)?;
    let (objects, mut model) = match version.dialect {
        Dialect::Mysql => {
            let (objects, jsons): (Vec<VersionObject>, Vec<Value>) = rows.into_iter().unzip();
            (objects, mysql_model(&version, jsons)?)
        }
        Dialect::Postgresql => pg_model(&version, rows)?,
    };
    if let Some(evidence) = evidence {
        let evidence =
            serde_json::to_value(evidence).map_err(|e| ApiError::Unhandled(Box::new(e)))?;
        model.insert("evidence".into(), evidence);
    }
    let stale_reason = load_stale_reason(conn, id)?.filter(|reason| !reason.is_empty());
    Ok(VersionDetail {
        version,
        model: Value::Object(model),
        objects,
        stale_reason,
    })
}

/// `getSource`: 업로드한 파일 이름과 원문. 없으면 404
pub fn get_source(conn: &Connection, id: i64) -> Result<VersionSource, ApiError> {
    let found = conn
        .query_row(
            "SELECT v.source_filename, src.source_text FROM schema_versions v JOIN schema_version_sources src ON src.version_id = v.id WHERE v.id = ?",
            [id],
            |row| {
                Ok(VersionSource {
                    filename: row.get(0)?,
                    text: row.get(1)?,
                })
            },
        )
        .optional()?;
    found.ok_or_else(not_found)
}

/// `deleteVersion`: 스냅샷이 서로 독립이라 다른 버전에는 영향이 없다. 지운 버전이 쓰던 리비전·객체 중 더 이상 참조되지 않는 것만 정리한다.
/// 순서: 버전(→ version_objects·원문 연쇄 삭제) → 고아 리비전 → 리비전이 남지 않은 객체 (FK 가 남은 참조를 막는다)
pub fn delete_version(conn: &Connection, id: i64) -> Result<(), ApiError> {
    let schema_id = get_version_meta(conn, id)?.schema_id;
    with_tx(conn, || -> Result<(), ApiError> {
        let mut stmt = conn
            .prepare("SELECT object_id, revision_id FROM version_objects WHERE version_id = ?")?;
        let links = stmt
            .query_map([id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // JSON.stringify(숫자 배열)
        let revision_ids = Value::from(links.iter().map(|l| l.1).collect::<Vec<_>>()).to_string();
        let object_ids = Value::from(links.iter().map(|l| l.0).collect::<Vec<_>>()).to_string();
        conn.execute("DELETE FROM schema_versions WHERE id = ?", [id])?;
        conn.execute(
            "DELETE FROM object_revisions WHERE id IN (SELECT value FROM json_each(?))
               AND NOT EXISTS (SELECT 1 FROM version_objects vo WHERE vo.revision_id = object_revisions.id)",
            [revision_ids],
        )?;
        conn.execute(
            "DELETE FROM objects WHERE schema_id = ? AND id IN (SELECT value FROM json_each(?))
               AND NOT EXISTS (SELECT 1 FROM object_revisions r WHERE r.object_id = objects.id)",
            (schema_id, object_ids),
        )?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: i64, source_format: &str) -> VersionMeta {
        VersionMeta {
            id,
            schema_id: 1,
            database_id: 1,
            database_name: "db".into(),
            schema_name: "s".into(),
            version_no: id,
            source_format: source_format.into(),
            source_filename: "a.sql".into(),
            note: None,
            uploaded_by: "admin".into(),
            uploaded_at: "2026-01-01T00:00:00.000Z".into(),
            derived_from: None,
            dialect: Dialect::Mysql,
        }
    }

    fn snapshot(pairs: &[(i64, &str)]) -> Snapshot {
        pairs
            .iter()
            .map(|(id, hash)| (*id, (*hash).to_owned()))
            .collect()
    }

    /// 첫 버전은 모든 객체, 그 뒤는 추가·삭제·변경만 센다. MD 가 낀 쌍은 루틴(객체 9)을 세지 않는다
    #[test]
    fn changed_counts_follow_content_and_skip_routines_next_to_md() {
        let metas = [
            meta(1, "sql"),
            meta(2, "sql"),
            meta(3, "md"),
            meta(4, "sql"),
        ];
        let by_version = HashMap::from([
            (1, snapshot(&[(1, "a"), (2, "b"), (9, "r")])),
            (2, snapshot(&[(1, "a"), (3, "c"), (9, "r2")])),
            (3, snapshot(&[(1, "a2"), (3, "c")])),
            (4, snapshot(&[(1, "a2"), (3, "c"), (9, "r2")])),
        ]);
        let routines = HashSet::from([9]);
        assert_eq!(changed_counts(&metas, &by_version, &routines), [3, 3, 1, 0]);
    }

    /// 손상 DB 의 model_json 이 null 이면 Node 는 `obj.kind` 의 TypeError 로 500 이다(backfill 은 BROKEN 사유와 경고).
    /// 속성을 읽어도 예외가 없는 다른 값(수·문자열·불·배열)은 Node 처럼 routines 에 들어간다 (Task 14 실측: Node GET 200, backfill stale)
    #[test]
    fn null_model_json_is_unhandled_like_the_node_type_error() {
        use crate::db::connection::open_db;
        use crate::repos::users::create_user;
        use crate::services::evidence_backfill::backfill_evidence;
        use crate::services::ingest::{IngestInput, ingest};

        let db = open_db(":memory:").unwrap();
        let conn = db.lock();
        let user_id = create_user(&conn, "admin", "h", "admin").unwrap().id;
        let shop = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/core/test/fixtures/td-export-0152/shop.sql"
        );
        let text = std::fs::read_to_string(shop).unwrap();
        let input = IngestInput {
            database_name: "db",
            schema_name: "shop",
            filename: "shop.sql",
            text: &text,
            user_id,
            ..IngestInput::default()
        };
        let id = ingest(&conn, &input).unwrap().version_id;
        let corrupt = |raw: &str| {
            conn.execute(
                "UPDATE object_revisions SET model_json = ? WHERE id = (SELECT min(revision_id) FROM version_objects WHERE version_id = ?)",
                (raw, id),
            )
            .unwrap()
        };
        corrupt("null");
        let err = load_version(&conn, id).unwrap_err();
        assert!(matches!(err, ApiError::Unhandled(_)), "{err:?}");
        assert_eq!(
            err.to_string(),
            "Cannot read properties of null (reading 'kind')"
        );
        conn.execute(
            "UPDATE schema_version_evidence SET judge_rev = ?",
            [crate::repos::evidence::JUDGE_REV - 1],
        )
        .unwrap();
        let mut warnings: Vec<String> = Vec::new();
        backfill_evidence(&conn, &mut |line| warnings.push(line.to_owned())).unwrap();
        assert_eq!(
            warnings,
            [
                "버전 1 의 저장 모델을 읽지 못해 stale 로 표시합니다: Cannot read properties of null (reading 'kind')"
            ]
        );
        let reason = load_stale_reason(&conn, id).unwrap().unwrap_or_default();
        assert!(reason.starts_with("저장된 모델을 읽지 못해"), "{reason}");
        corrupt("5");
        let model = load_version(&conn, id).unwrap().model;
        assert!(
            model["routines"]
                .as_array()
                .unwrap()
                .contains(&Value::from(5)),
            "{model}"
        );
    }
}
