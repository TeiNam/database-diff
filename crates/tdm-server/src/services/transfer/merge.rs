//! 받은 파일의 Database 를 대상의 같은 uid Database 에 이어 붙인다 (services/transfer/merge.ts, 설계 6.2·6.3). Schema 는 이름으로 짝짓고,
//! 대상 이력이 파일 이력의 앞부분일 때만 그 뒤의 버전을 같은 version_no 로 옮기고, 파일이 대상 이력의 앞부분이면(뒤처진 파일) 최신으로 본다.
//! 트랜잭션은 호출자(가져오기)가 연다 — 한 Schema 라도 거부되면 아무것도 쓰지 않는다
use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use tdm_core::dialect::Dialect;
use tdm_core::diff::routine_name_key;

use crate::app::ApiError;
use crate::repos::catalog::dialect_at;
use crate::services::ingest::routine_object_ids;

use super::format::Lossy;
use super::refs::UserIdFor;

/// 파일 쪽 Database id 와 대상 쪽 Database id
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeIds {
    pub bundle_db_id: i64,
    pub target_db_id: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaStatus {
    Created,
    Appended,
    UpToDate,
    Rejected,
}

impl SchemaStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SchemaStatus::Created => "created",
            SchemaStatus::Appended => "appended",
            SchemaStatus::UpToDate => "up-to-date",
            SchemaStatus::Rejected => "rejected",
        }
    }
}

/// Schema 하나의 판정
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaMergeReport {
    pub schema_name: String,
    pub status: SchemaStatus,
    pub added_versions: Vec<i64>,
    pub reason: Option<String>,
}

impl SchemaMergeReport {
    /// `{schemaName, status, addedVersions, reason?}`
    pub fn to_json(&self) -> Value {
        let mut report = json!({
            "schemaName": self.schema_name,
            "status": self.status.as_str(),
            "addedVersions": self.added_versions,
        });
        if let Some(reason) = &self.reason {
            report["reason"] = reason.as_str().into();
        }
        report
    }
}

struct SchemaRecord {
    id: i64,
    name: String,
    next_version_no: i64,
}

/// 이력 한 줄. 번호·원문 해시·모델 해시가 모두 같아야 같은 버전이다 (`sameVersion`)
#[derive(PartialEq)]
struct HistoryRecord {
    version_no: i64,
    source_sha256: String,
    model_hash: String,
}

struct TargetHistory {
    next: i64,
    history: Vec<HistoryRecord>,
}

struct SchemaPlan {
    report: SchemaMergeReport,
    source: SchemaRecord,
    target_id: Option<i64>,
}

/// 다음 번호는 파일에 든 가장 큰 번호보다 크게 읽는다 — 받은 파일의 카운터가 어긋나도 대상의 다음 업로드 번호가 겹치지 않게 한다
const BUNDLE_SCHEMAS: &str = "
  SELECT id, name, max(next_version_no, (SELECT coalesce(max(v.version_no), 0) + 1 FROM schema_versions v WHERE v.schema_id = schemas.id)) AS next_version_no
    FROM schemas WHERE database_id = ? ORDER BY name";
const BUNDLE_OBJECT: &str = "
  SELECT kind, name, max(next_revision_no, (SELECT coalesce(max(r.revision_no), 0) + 1 FROM object_revisions r WHERE r.object_id = objects.id)) AS next_revision_no
    FROM objects WHERE id = ?";
const TARGET_SCHEMA: &str =
    "SELECT id, name, next_version_no FROM schemas WHERE database_id = ? AND name = ?";
const HISTORY: &str = "SELECT version_no, source_sha256, model_hash FROM schema_versions WHERE schema_id = ? ORDER BY version_no";
const BUNDLE_VERSIONS: &str = "
  SELECT v.id, v.version_no, v.source_format, v.source_filename, v.source_sha256, v.model_hash, v.note, v.uploaded_at, u.username
    FROM schema_versions v JOIN users u ON u.id = v.uploaded_by
   WHERE v.schema_id = ? AND v.version_no IN (SELECT value FROM json_each(?)) ORDER BY v.version_no";
const VERSION_KEY: &str = "SELECT s.name, v.version_no FROM schema_versions v JOIN schemas s ON s.id = v.schema_id WHERE v.id = ? AND s.database_id = ?";
const FIND_VERSION: &str = "SELECT v.id FROM schema_versions v JOIN schemas s ON s.id = v.schema_id WHERE s.database_id = ? AND s.name = ? AND v.version_no = ?";
const FIND_OBJECT: &str = "SELECT id FROM objects WHERE schema_id = ? AND kind = ? AND name = ?";
const LAST_REVISION: &str = "SELECT id, content_hash FROM object_revisions WHERE object_id = ? ORDER BY revision_no DESC LIMIT 1";
const TAKE_REVISION_NO: &str = "UPDATE objects SET next_revision_no = next_revision_no + 1 WHERE id = ? RETURNING next_revision_no - 1 AS n";

fn diverged(schema: &str, n: i64) -> String {
    format!("`{schema}` 의 v{n} 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요")
}

fn resurrected(schema: &str, n: i64) -> String {
    format!("`{schema}` 에서 지운 버전 v{n} 을 되살리지 않습니다 — 덮어쓰기로 가져오세요")
}

/// `isPrefix`: head 가 of 의 앞부분인지 (같은 자리끼리 비교). DMS 리비전 판정(refs.rs)도 같은 규칙을 쓴다
pub fn is_prefix<T: PartialEq>(head: &[T], of: &[T]) -> bool {
    head.len() <= of.len() && head.iter().zip(of).all(|(a, b)| a == b)
}

fn numbers(history: &[HistoryRecord]) -> Vec<i64> {
    history.iter().map(|v| v.version_no).collect()
}

fn is_routine_kind(kind: &str) -> bool {
    kind == "function" || kind == "procedure"
}

fn report(schema_name: &str, status: SchemaStatus, added_versions: Vec<i64>) -> SchemaMergeReport {
    SchemaMergeReport {
        schema_name: schema_name.to_owned(),
        status,
        added_versions,
        reason: None,
    }
}

/// 대상 이력(T)과 파일 이력(B)을 맞댄다. 대상에 Schema 가 없으면 통째로 만든다
fn judge(
    schema_name: &str,
    b: &[HistoryRecord],
    target: Option<&TargetHistory>,
) -> SchemaMergeReport {
    let rejected = |reason: String| SchemaMergeReport {
        reason: Some(reason),
        ..report(schema_name, SchemaStatus::Rejected, Vec::new())
    };
    let Some(target) = target else {
        return report(schema_name, SchemaStatus::Created, numbers(b));
    };
    let t = &target.history;
    // 파일이 대상 이력의 앞부분이면(같은 파일, 대상에만 새 버전이 있는 오래된 파일, 빈 Schema) 붙일 것도 잃을 것도 없다
    if is_prefix(b, t) {
        return report(schema_name, SchemaStatus::UpToDate, Vec::new());
    }
    // 어느 쪽도 상대의 앞부분이 아니면 두 목록에 모두 있는 자리에서 처음 어긋난다. 번호가 작은 쪽이 처음 갈라진 버전이다
    if let Some((x, y)) = t.iter().zip(b).find(|(x, y)| x != y) {
        return rejected(diverged(schema_name, x.version_no.min(y.version_no)));
    }
    // 여기서는 t 가 b 의 앞부분이고 b 가 더 길다 (같은 이력은 위에서 up-to-date)
    let added = b.get(t.len()..).unwrap_or_default();
    match added.first() {
        // 대상에서 맨 뒤 버전을 지웠다 — 지운 번호를 파일에서 되살리지 않는다
        Some(first) if first.version_no < target.next => {
            rejected(resurrected(schema_name, first.version_no))
        }
        _ => report(schema_name, SchemaStatus::Appended, numbers(added)),
    }
}

fn history(conn: &Connection, schema_id: i64) -> rusqlite::Result<Vec<HistoryRecord>> {
    let mut stmt = conn.prepare(HISTORY)?;
    let rows = stmt.query_map([schema_id], |row| {
        Ok(HistoryRecord {
            version_no: row.get(0)?,
            source_sha256: row.get::<_, Lossy>(1)?.0,
            model_hash: row.get::<_, Lossy>(2)?.0,
        })
    })?;
    rows.collect()
}

fn schema_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<SchemaRecord> {
    Ok(SchemaRecord {
        id: row.get(0)?,
        name: row.get::<_, Lossy>(1)?.0,
        next_version_no: row.get(2)?,
    })
}

fn plan_database(
    target: &Connection,
    bundle: &Connection,
    ids: MergeIds,
) -> rusqlite::Result<Vec<SchemaPlan>> {
    let sources: Vec<SchemaRecord> = {
        let mut stmt = bundle.prepare(BUNDLE_SCHEMAS)?;
        let rows = stmt.query_map([ids.bundle_db_id], schema_record)?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    sources
        .into_iter()
        .map(|source| {
            let found = target
                .query_row(
                    TARGET_SCHEMA,
                    (ids.target_db_id, &source.name),
                    schema_record,
                )
                .optional()?;
            let target_history = match &found {
                Some(f) => Some(TargetHistory {
                    next: f.next_version_no,
                    history: history(target, f.id)?,
                }),
                None => None,
            };
            let b = history(bundle, source.id)?;
            Ok(SchemaPlan {
                report: judge(&source.name, &b, target_history.as_ref()),
                target_id: found.map(|f| f.id),
                source,
            })
        })
        .collect()
}

/// `checkDatabase`: 쓰지 않고 판정만 한다 (미리보기)
pub fn check_database(
    target: &Connection,
    bundle: &Connection,
    ids: MergeIds,
) -> Result<Vec<SchemaMergeReport>, ApiError> {
    Ok(plan_database(target, bundle, ids)?
        .into_iter()
        .map(|p| p.report)
        .collect())
}

/// `mergeDatabase`: user_id_for 는 파일 속 업로더 이름 → 대상 계정 id. 한 Schema 라도 rejected 면 아무것도 쓰지 않고 판정을 돌려준다
pub fn merge_database(
    target: &Connection,
    bundle: &Connection,
    ids: MergeIds,
    user_id_for: &mut UserIdFor<'_>,
) -> Result<Vec<SchemaMergeReport>, ApiError> {
    let plans = plan_database(target, bundle, ids)?;
    if !plans
        .iter()
        .any(|p| p.report.status == SchemaStatus::Rejected)
    {
        for plan in &plans {
            merge_schema(target, bundle, ids, plan, user_id_for)?;
        }
    }
    Ok(plans.into_iter().map(|p| p.report).collect())
}

/// 옮길 버전의 메타
struct VersionRecord {
    id: i64,
    version_no: i64,
    source_format: String,
    source_filename: String,
    source_sha256: String,
    model_hash: String,
    note: Option<String>,
    uploaded_at: String,
    username: String,
}

fn bundle_versions(
    bundle: &Connection,
    schema_id: i64,
    version_nos: &[i64],
) -> rusqlite::Result<Vec<VersionRecord>> {
    let mut stmt = bundle.prepare(BUNDLE_VERSIONS)?;
    let numbers = Value::from(version_nos).to_string();
    let rows = stmt.query_map((schema_id, numbers), |row| {
        Ok(VersionRecord {
            id: row.get(0)?,
            version_no: row.get(1)?,
            source_format: row.get::<_, Lossy>(2)?.0,
            source_filename: row.get::<_, Lossy>(3)?.0,
            source_sha256: row.get::<_, Lossy>(4)?.0,
            model_hash: row.get::<_, Lossy>(5)?.0,
            note: row.get::<_, Option<Lossy>>(6)?.map(|n| n.0),
            uploaded_at: row.get::<_, Lossy>(7)?.0,
            username: row.get::<_, Lossy>(8)?.0,
        })
    })?;
    rows.collect()
}

fn merge_schema(
    target: &Connection,
    bundle: &Connection,
    ids: MergeIds,
    plan: &SchemaPlan,
    user_id_for: &mut UserIdFor<'_>,
) -> Result<(), ApiError> {
    let source = &plan.source;
    let schema_id = match plan.target_id {
        Some(id) => id,
        None => {
            target.execute(
                "INSERT INTO schemas (database_id, name, next_version_no) VALUES (?, ?, ?)",
                (ids.target_db_id, &source.name, source.next_version_no),
            )?;
            target.last_insert_rowid()
        }
    };
    let dialect = target.query_row(
        "SELECT dialect FROM databases WHERE id = ?",
        [ids.target_db_id],
        |row| dialect_at(row, 0),
    )?;
    let mut linker = ObjectLinker::new(target, bundle, schema_id, dialect)?;
    // 번호 순서로 옮겨야 객체마다 '마지막 리비전' 비교가 원본 업로드 순서와 같아진다
    for v in bundle_versions(bundle, source.id, &plan.report.added_versions)? {
        let uploaded_by = user_id_for(&v.username)?;
        copy_version(target, bundle, ids, schema_id, &v, uploaded_by, &mut linker)?;
    }
    // 다음 번호는 양쪽 중 큰 값 — 어느 쪽에서 지운 번호도 다시 쓰지 않는다
    target.execute(
        "UPDATE schemas SET next_version_no = max(next_version_no, ?) WHERE id = ?",
        [source.next_version_no, schema_id],
    )?;
    Ok(())
}

/// 버전과 딸린 원문·증거·파생(모든 컬럼)을 옮기고 스냅샷을 대상 객체·리비전 id 로 다시 잇는다. 증거는 다시 판정하지 않는다 (가져오기가 끝난 뒤 backfill)
fn copy_version(
    target: &Connection,
    bundle: &Connection,
    ids: MergeIds,
    schema_id: i64,
    v: &VersionRecord,
    uploaded_by: i64,
    linker: &mut ObjectLinker<'_>,
) -> rusqlite::Result<()> {
    target.execute(
        "INSERT INTO schema_versions (schema_id, version_no, source_format, source_filename, source_sha256, model_hash, note, uploaded_by, uploaded_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (
            schema_id,
            v.version_no,
            &v.source_format,
            &v.source_filename,
            &v.source_sha256,
            &v.model_hash,
            &v.note,
            uploaded_by,
            &v.uploaded_at,
        ),
    )?;
    let version_id = target.last_insert_rowid();
    let source: Option<Lossy> = bundle
        .query_row(
            "SELECT source_text FROM schema_version_sources WHERE version_id = ?",
            [v.id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(Lossy(text)) = source {
        target.execute(
            "INSERT INTO schema_version_sources (version_id, source_text) VALUES (?, ?)",
            (version_id, text),
        )?;
    }
    copy_evidence(target, bundle, v.id, version_id)?;
    copy_derivation(target, bundle, ids, v.id, version_id)?;
    let links: Vec<(i64, i64)> = {
        let mut stmt = bundle.prepare(
            "SELECT object_id, revision_id FROM version_objects WHERE version_id = ? ORDER BY object_id",
        )?;
        let rows = stmt.query_map([v.id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (bundle_object_id, bundle_revision_id) in links {
        let (object_id, revision_id) = linker.link(bundle_object_id, bundle_revision_id)?;
        target.execute(
            "INSERT INTO version_objects (version_id, schema_id, object_id, revision_id) VALUES (?, ?, ?, ?)",
            [version_id, schema_id, object_id, revision_id],
        )?;
    }
    Ok(())
}

fn copy_evidence(
    target: &Connection,
    bundle: &Connection,
    bundle_version_id: i64,
    version_id: i64,
) -> rusqlite::Result<()> {
    let evidence = bundle
        .query_row(
            "SELECT level, evidence_json, judged_by, judge_rev, stale_reason FROM schema_version_evidence WHERE version_id = ?",
            [bundle_version_id],
            |row| {
                Ok((
                    row.get::<_, Lossy>(0)?.0,
                    row.get::<_, Lossy>(1)?.0,
                    row.get::<_, Lossy>(2)?.0,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<Lossy>>(4)?.map(|r| r.0),
                ))
            },
        )
        .optional()?;
    if let Some((level, evidence_json, judged_by, judge_rev, stale_reason)) = evidence {
        target.execute(
            "INSERT INTO schema_version_evidence (version_id, level, evidence_json, judged_by, judge_rev, stale_reason) VALUES (?, ?, ?, ?, ?, ?)",
            (version_id, level, evidence_json, judged_by, judge_rev, stale_reason),
        )?;
    }
    Ok(())
}

fn copy_derivation(
    target: &Connection,
    bundle: &Connection,
    ids: MergeIds,
    bundle_version_id: i64,
    version_id: i64,
) -> rusqlite::Result<()> {
    let derivation = bundle
        .query_row(
            "SELECT base_version_id, base_version_no, script, statement_count, default_charset, default_collation FROM schema_version_derivations WHERE version_id = ?",
            [bundle_version_id],
            |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Lossy>(2)?.0,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Lossy>(4)?.0,
                    row.get::<_, Lossy>(5)?.0,
                ))
            },
        )
        .optional()?;
    let Some((base_id, base_version_no, script, statement_count, charset, collation)) = derivation
    else {
        return Ok(());
    };
    target.execute(
        "INSERT INTO schema_version_derivations (version_id, base_version_id, base_version_no, script, statement_count, default_charset, default_collation)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        (
            version_id,
            target_base_id(target, bundle, ids, base_id)?,
            base_version_no,
            script,
            statement_count,
            charset,
            collation,
        ),
    )?;
    Ok(())
}

/// 파생의 기준 버전: 파일 기준 버전의 (Schema 이름, version_no) 로 대상 같은 Database 에서 찾는다. 없으면 NULL (기준 버전을 지운 것과 같다)
fn target_base_id(
    target: &Connection,
    bundle: &Connection,
    ids: MergeIds,
    bundle_base_id: Option<i64>,
) -> rusqlite::Result<Option<i64>> {
    let Some(base_id) = bundle_base_id else {
        return Ok(None);
    };
    let key: Option<(Lossy, i64)> = bundle
        .query_row(VERSION_KEY, [base_id, ids.bundle_db_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let Some((Lossy(name), version_no)) = key else {
        return Ok(None);
    };
    target
        .query_row(FIND_VERSION, (ids.target_db_id, name, version_no), |row| {
            row.get(0)
        })
        .optional()
}

/// 대상 객체. created: 이 파일 객체로 대상에 새로 만든 객체
#[derive(Clone, Copy)]
struct TargetObject {
    id: i64,
    created: bool,
}

/// 파일 객체·리비전 id → 대상 id (Schema 하나 안에서 메모한다). 객체는 (kind, name), 루틴은 routine_name_key 로 짝짓는다 (ingest 와 같은 규칙).
/// 새로 만든 객체는 파일의 리비전 번호·다음 번호를 그대로 쓰고, 기존 객체는 ingest 처럼 대상의 마지막 리비전과 내용이 같을 때만 재사용한다 —
/// 예전 리비전과 같다고 되돌려 쓰지 않아야 A→B→A 이력이 원본처럼 리비전 3개로 남는다
struct ObjectLinker<'a> {
    target: &'a Connection,
    bundle: &'a Connection,
    schema_id: i64,
    /// MySQL 루틴만 이름 대소문자를 접어 짝짓는다 (ingest 와 같은 키). PG 객체는 (kind, name) 그대로다
    dialect: Dialect,
    routine_ids: HashMap<String, i64>,
    objects: HashMap<i64, TargetObject>,
    revisions: HashMap<i64, i64>,
}

impl<'a> ObjectLinker<'a> {
    fn new(
        target: &'a Connection,
        bundle: &'a Connection,
        schema_id: i64,
        dialect: Dialect,
    ) -> rusqlite::Result<Self> {
        Ok(Self {
            target,
            bundle,
            schema_id,
            dialect,
            routine_ids: routine_object_ids(target, schema_id)?,
            objects: HashMap::new(),
            revisions: HashMap::new(),
        })
    }

    /// (대상 객체 id, 대상 리비전 id)
    fn link(
        &mut self,
        bundle_object_id: i64,
        bundle_revision_id: i64,
    ) -> rusqlite::Result<(i64, i64)> {
        let object = self.object_of(bundle_object_id)?;
        Ok((object.id, self.revision_of(object, bundle_revision_id)?))
    }

    fn object_of(&mut self, bundle_object_id: i64) -> rusqlite::Result<TargetObject> {
        if let Some(known) = self.objects.get(&bundle_object_id) {
            return Ok(*known);
        }
        // 파일은 foreign_key_check 를 통과했다 (없으면 오류)
        let (Lossy(kind), Lossy(name), next_revision_no): (Lossy, Lossy, i64) = self
            .bundle
            .query_row(BUNDLE_OBJECT, [bundle_object_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        let key = format!("{kind}:{}", routine_name_key(&name)); // routine_object_ids 의 키
        let folded = self.dialect == Dialect::Mysql && is_routine_kind(&kind);
        let found = if folded {
            self.routine_ids.get(&key).copied()
        } else {
            self.target
                .query_row(FIND_OBJECT, (self.schema_id, &kind, &name), |row| {
                    row.get(0)
                })
                .optional()?
        };
        let resolved = match found {
            Some(id) => TargetObject { id, created: false },
            None => {
                self.target.execute(
                    "INSERT INTO objects (schema_id, kind, name, next_revision_no) VALUES (?, ?, ?, ?)",
                    (self.schema_id, &kind, &name, next_revision_no),
                )?;
                TargetObject {
                    id: self.target.last_insert_rowid(),
                    created: true,
                }
            }
        };
        if resolved.created && folded {
            self.routine_ids.insert(key, resolved.id);
        }
        self.objects.insert(bundle_object_id, resolved);
        Ok(resolved)
    }

    fn revision_of(
        &mut self,
        object: TargetObject,
        bundle_revision_id: i64,
    ) -> rusqlite::Result<i64> {
        if let Some(&known) = self.revisions.get(&bundle_revision_id) {
            return Ok(known);
        }
        let (revision_no, Lossy(content_hash), Lossy(fidelity), parse_error, Lossy(model_json)): (
            i64,
            Lossy,
            Lossy,
            Option<Lossy>,
            Lossy,
        ) = self.bundle.query_row(
            "SELECT revision_no, content_hash, fidelity, parse_error, model_json FROM object_revisions WHERE id = ?",
            [bundle_revision_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )?;
        let last: Option<(i64, String)> = if object.created {
            None
        } else {
            self.target
                .query_row(LAST_REVISION, [object.id], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?
        };
        let id = match last {
            Some((id, hash)) if hash == content_hash => id,
            _ => {
                let number = if object.created {
                    revision_no
                } else {
                    self.target
                        .query_row(TAKE_REVISION_NO, [object.id], |row| row.get(0))?
                };
                self.target.execute(
                    "INSERT INTO object_revisions (object_id, revision_no, content_hash, fidelity, parse_error, model_json) VALUES (?, ?, ?, ?, ?, ?)",
                    (
                        object.id,
                        number,
                        content_hash,
                        fidelity,
                        parse_error.map(|e| e.0),
                        model_json,
                    ),
                )?;
                self.target.last_insert_rowid()
            }
        };
        self.revisions.insert(bundle_revision_id, id);
        Ok(id)
    }
}
