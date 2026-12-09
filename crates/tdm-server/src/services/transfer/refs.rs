//! 매핑(rename·DMS)을 id 가 아닌 논리 키 (Database uid·이름, Schema 이름, 버전 번호) ref 로 바꾸고(내보내기), 받은 ref 를 대상 id 로 다시 잇는다(가져오기)
//! (services/transfer/refs.ts)
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::Value;

use crate::app::ApiError;
use crate::repos::renames::has_saved_renames;
use crate::services::ingest::sha256;

use super::format::{
    MappingRef, MigrationPair, MigrationRevision, RenameRow, RenameSet, SchemaKey, VersionKey,
};
use super::merge::is_prefix;

/// 저장한 적이 있는 버전 쌍 (빈 목록 저장은 set 행만 있다) 중 한쪽이라도 고른 Database 에 속한 쌍
const RENAME_PAIRS: &str = "
  SELECT p.base_id, p.target_id,
         bd.uid, bd.name, bs.name, bv.version_no,
         td.uid, td.name, ts.name, tv.version_no
    FROM (SELECT base_version_id AS base_id, target_version_id AS target_id FROM rename_mapping_sets
          UNION SELECT base_version_id, target_version_id FROM rename_mappings) p
    JOIN schema_versions bv ON bv.id = p.base_id
    JOIN schemas bs ON bs.id = bv.schema_id
    JOIN databases bd ON bd.id = bs.database_id
    JOIN schema_versions tv ON tv.id = p.target_id
    JOIN schemas ts ON ts.id = tv.schema_id
    JOIN databases td ON td.id = ts.database_id
   WHERE bd.id IN (SELECT value FROM json_each(?1)) OR td.id IN (SELECT value FROM json_each(?1))
   ORDER BY p.base_id, p.target_id";

const RENAME_ROWS: &str = "
  SELECT r.kind, r.table_name, r.old_name, r.new_name, u.username AS created_by
    FROM rename_mappings r JOIN users u ON u.id = r.created_by
   WHERE r.base_version_id = ? AND r.target_version_id = ?
   ORDER BY r.id";

/// (As-Is, To-Be) Schema 쌍. 리비전을 모두 지운 쌍도 pair 행이 다음 번호를 기억하므로 담는다. pair 행이 없으면 max(revision)+1
const MIGRATION_PAIRS: &str = "
  SELECT p.from_id, p.to_id,
         fd.uid, fd.name, fs.name,
         td.uid, td.name, ts.name,
         coalesce(mp.next_revision, (SELECT max(m.revision) + 1 FROM migration_mappings m
                                      WHERE m.from_schema_id = p.from_id AND m.to_schema_id = p.to_id)) AS next_revision
    FROM (SELECT from_schema_id AS from_id, to_schema_id AS to_id FROM migration_pairs
          UNION SELECT from_schema_id, to_schema_id FROM migration_mappings) p
    JOIN schemas fs ON fs.id = p.from_id
    JOIN databases fd ON fd.id = fs.database_id
    JOIN schemas ts ON ts.id = p.to_id
    JOIN databases td ON td.id = ts.database_id
    LEFT JOIN migration_pairs mp ON mp.from_schema_id = p.from_id AND mp.to_schema_id = p.to_id
   WHERE fd.id IN (SELECT value FROM json_each(?1)) OR td.id IN (SELECT value FROM json_each(?1))
   ORDER BY p.from_id, p.to_id";

const MIGRATION_REVISIONS: &str = "
  SELECT m.revision, m.filename, m.rule_count, m.note, u.username AS uploaded_by, m.uploaded_at, src.source
    FROM migration_mappings m
    JOIN users u ON u.id = m.uploaded_by
    JOIN migration_mapping_sources src ON src.migration_id = m.id
   WHERE m.from_schema_id = ? AND m.to_schema_id = ?
   ORDER BY m.revision";

/// 대상에서 Database 는 uid 로, Schema 는 이름으로, 버전은 version_no 로 찾는다
const SCHEMA_ID: &str = "SELECT s.id FROM schemas s JOIN databases d ON d.id = s.database_id WHERE d.uid = ? AND s.name = ?";
const VERSION_ID: &str = "
  SELECT v.id FROM schema_versions v JOIN schemas s ON s.id = v.schema_id JOIN databases d ON d.id = s.database_id
   WHERE d.uid = ? AND s.name = ? AND v.version_no = ?";

/// 파일 속 사용자 이름 → 대상 계정 id
pub type UserIdFor<'a> = dyn FnMut(&str) -> rusqlite::Result<i64> + 'a;

/// 적용 결과. dropped: 대상에 상대가 없어 뺀 매핑, warnings: 이 서버의 것을 유지한 매핑, rejections: 거부한 매핑
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefReport {
    pub added: usize,
    pub dropped: Vec<String>,
    pub warnings: Vec<String>,
    pub rejections: Vec<String>,
}

/// ref 하나의 결과. Unchanged 는 대상에 이미 같은 내용이 있어 쓰지 않은 것이다
enum Outcome {
    Unchanged,
    Added,
    Dropped(String),
    Warning(String),
    Rejection(String),
}

fn schema_key(row: &Row<'_>, at: usize) -> rusqlite::Result<SchemaKey> {
    Ok(SchemaKey {
        db_uid: row.get(at)?,
        db_name: row.get(at + 1)?,
        schema_name: row.get(at + 2)?,
    })
}

fn rename_row(row: &Row<'_>) -> rusqlite::Result<RenameRow> {
    Ok(RenameRow {
        kind: row.get(0)?,
        table_name: row.get(1)?,
        old_name: row.get(2)?,
        new_name: row.get(3)?,
        created_by: row.get(4)?,
    })
}

fn revision(row: &Row<'_>) -> rusqlite::Result<MigrationRevision> {
    Ok(MigrationRevision {
        revision: row.get(0)?,
        filename: row.get(1)?,
        rule_count: row.get(2)?,
        note: row.get(3)?,
        uploaded_by: row.get(4)?,
        uploaded_at: row.get(5)?,
        source: row.get(6)?,
    })
}

fn rename_rows(
    conn: &Connection,
    base_id: i64,
    target_id: i64,
) -> rusqlite::Result<Vec<RenameRow>> {
    let mut stmt = conn.prepare(RENAME_ROWS)?;
    let rows = stmt.query_map([base_id, target_id], rename_row)?;
    rows.collect()
}

fn migration_revisions(
    conn: &Connection,
    from_id: i64,
    to_id: i64,
) -> rusqlite::Result<Vec<MigrationRevision>> {
    let mut stmt = conn.prepare(MIGRATION_REVISIONS)?;
    let rows = stmt.query_map([from_id, to_id], revision)?;
    rows.collect()
}

/// `collectMappingRefs`: 한쪽이라도 database_ids 에 속한 매핑을 모두 담는다 (rename 먼저, DMS 다음). 사용자는 id 대신 username 으로 담는다
pub fn collect_mapping_refs(
    conn: &Connection,
    database_ids: &[i64],
) -> rusqlite::Result<Vec<MappingRef>> {
    let ids = Value::from(database_ids).to_string();
    let rename_pairs: Vec<(i64, i64, (VersionKey, VersionKey))> = {
        let mut stmt = conn.prepare(RENAME_PAIRS)?;
        let rows = stmt.query_map([&ids], |row| {
            let base = VersionKey {
                schema: schema_key(row, 2)?,
                version_no: row.get(5)?,
            };
            let target = VersionKey {
                schema: schema_key(row, 6)?,
                version_no: row.get(9)?,
            };
            Ok((row.get(0)?, row.get(1)?, (base, target)))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let migration_pairs: Vec<(i64, i64, SchemaKey, SchemaKey, i64)> = {
        let mut stmt = conn.prepare(MIGRATION_PAIRS)?;
        let rows = stmt.query_map([&ids], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                schema_key(row, 2)?,
                schema_key(row, 5)?,
                row.get(8)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let renames = rename_pairs
        .into_iter()
        .map(|(base_id, target_id, (base, target))| {
            Ok(MappingRef::RenameSet(RenameSet {
                base,
                target,
                mappings: rename_rows(conn, base_id, target_id)?,
            }))
        });
    let migrations =
        migration_pairs
            .into_iter()
            .map(|(from_id, to_id, from, to, next_revision)| {
                Ok(MappingRef::MigrationPair(MigrationPair {
                    from,
                    to,
                    next_revision,
                    revisions: migration_revisions(conn, from_id, to_id)?,
                }))
            });
    renames.chain(migrations).collect()
}

fn schema_id_of(conn: &Connection, key: &SchemaKey) -> rusqlite::Result<Option<i64>> {
    conn.query_row(SCHEMA_ID, (&key.db_uid, &key.schema_name), |row| row.get(0))
        .optional()
}

fn version_id_of(conn: &Connection, key: &VersionKey) -> rusqlite::Result<Option<i64>> {
    let k = &key.schema;
    conn.query_row(
        VERSION_ID,
        (&k.db_uid, &k.schema_name, key.version_no),
        |row| row.get(0),
    )
    .optional()
}

fn schema_label(k: &SchemaKey) -> String {
    format!("`{} › {}`", k.db_name, k.schema_name)
}

fn version_label(k: &VersionKey) -> String {
    format!(
        "`{} › {} v{}`",
        k.schema.db_name, k.schema.schema_name, k.version_no
    )
}

/// `migrationPairLabel`: DMS 매핑 쌍 표시. 가져오기가 거부 대신 남기는 경고(import.rs)도 같은 형식을 쓴다
pub fn migration_pair_label(pair: &MigrationPair) -> String {
    format!("{} → {}", schema_label(&pair.from), schema_label(&pair.to))
}

/// `applyMappingRefs`: 받은 ref 를 대상 id 로 다시 잇는다. 한쪽이라도 대상에서 찾지 못하면 그 매핑만 빼고(dropped), 거부한 ref 는 아무것도 쓰지 않는다.
/// 트랜잭션은 호출자(가져오기)가 연다
pub fn apply_mapping_refs(
    conn: &Connection,
    refs: &[MappingRef],
    user_id_for: &mut UserIdFor<'_>,
) -> Result<RefReport, ApiError> {
    let mut report = RefReport::default();
    for r in refs {
        let outcome = match r {
            MappingRef::RenameSet(set) => apply_rename_set(conn, set, user_id_for)?,
            MappingRef::MigrationPair(pair) => apply_migration_pair(conn, pair, user_id_for)?,
        };
        match outcome {
            Outcome::Unchanged => {}
            Outcome::Added => report.added += 1,
            Outcome::Dropped(message) => report.dropped.push(message),
            Outcome::Warning(message) => report.warnings.push(message),
            Outcome::Rejection(message) => report.rejections.push(message),
        }
    }
    Ok(report)
}

/// 순서와 만든 사람은 보지 않는다
fn rename_set_key(rows: &[RenameRow]) -> Vec<(&str, Option<&str>, &str, &str)> {
    let mut keys: Vec<_> = rows
        .iter()
        .map(|r| {
            let table = r.table_name.as_deref();
            (
                r.kind.as_str(),
                table,
                r.old_name.as_str(),
                r.new_name.as_str(),
            )
        })
        .collect();
    keys.sort_unstable();
    keys
}

/// set 행은 '이 쌍에 명시적으로 저장했다'(빈 목록 포함)는 뜻이다. 대상이 저장한 적이 없을 때만 받고, 저장했으면 대상 것을 유지한다
fn apply_rename_set(
    conn: &Connection,
    set: &RenameSet,
    user_id_for: &mut UserIdFor<'_>,
) -> Result<Outcome, ApiError> {
    let label = format!(
        "{} ↔ {}",
        version_label(&set.base),
        version_label(&set.target)
    );
    let ids = (
        version_id_of(conn, &set.base)?,
        version_id_of(conn, &set.target)?,
    );
    let (Some(base_id), Some(target_id)) = ids else {
        return Ok(Outcome::Dropped(format!("{label} rename 매핑")));
    };
    if has_saved_renames(conn, base_id, target_id)? {
        let kept = rename_rows(conn, base_id, target_id)?;
        return Ok(if rename_set_key(&kept) == rename_set_key(&set.mappings) {
            Outcome::Unchanged
        } else {
            Outcome::Warning(format!(
                "{label} 의 rename 매핑이 서로 달라 이 서버의 것을 유지했습니다"
            ))
        });
    }
    conn.execute(
        "INSERT INTO rename_mapping_sets (base_version_id, target_version_id) VALUES (?, ?)",
        [base_id, target_id],
    )?;
    for m in &set.mappings {
        let created_by = user_id_for(&m.created_by)?;
        conn.execute(
            "INSERT INTO rename_mappings (base_version_id, target_version_id, kind, table_name, old_name, new_name, created_by)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            (base_id, target_id, &m.kind, &m.table_name, &m.old_name, &m.new_name, created_by),
        )?;
    }
    Ok(Outcome::Added)
}

/// 리비전 비교 키: (번호, 원문 sha256)
fn revision_keys(revisions: &[MigrationRevision]) -> Vec<String> {
    revisions
        .iter()
        .map(|r| format!("{}:{}", r.revision, sha256(&r.source)))
        .collect()
}

/// 버전 이어 붙이기(merge.rs)와 같은 규칙: 파일 리비전이 대상의 앞부분이면(뒤처진 파일·빈 파일·같은 파일) 붙일 것이 없고,
/// 대상이 파일의 앞부분이면 그 뒤를 같은 번호로 붙이되 대상에서 지운 번호는 되살리지 않는다. 어느 쪽도 아니면 갈라졌다
fn apply_migration_pair(
    conn: &Connection,
    pair: &MigrationPair,
    user_id_for: &mut UserIdFor<'_>,
) -> Result<Outcome, ApiError> {
    let label = migration_pair_label(pair);
    let ids = (
        schema_id_of(conn, &pair.from)?,
        schema_id_of(conn, &pair.to)?,
    );
    let (Some(from_id), Some(to_id)) = ids else {
        return Ok(Outcome::Dropped(format!("{label} DMS 매핑")));
    };
    let t = revision_keys(&migration_revisions(conn, from_id, to_id)?);
    // 받은 파일의 배열 순서는 믿지 않는다 — 번호 순이 아니면 아래 '지운 번호' 검사가 첫 리비전만 보고 지나친다
    let mut revisions = pair.revisions.clone();
    revisions.sort_by_key(|r| r.revision);
    let b = revision_keys(&revisions);
    let behind = is_prefix(&b, &t);
    if !behind && !is_prefix(&t, &b) {
        return Ok(Outcome::Rejection(format!(
            "{label} DMS 매핑 이력이 갈라졌습니다"
        )));
    }
    let next: Option<i64> = conn
        .query_row(
            "SELECT next_revision FROM migration_pairs WHERE from_schema_id = ? AND to_schema_id = ?",
            [from_id, to_id],
            |row| row.get(0),
        )
        .optional()?;
    // 대상이 파일의 앞부분이므로 t 는 b 보다 길지 않다
    let added = if behind {
        &[][..]
    } else {
        revisions.get(t.len()..).unwrap_or_default()
    };
    if let Some(first) = added.first()
        && first.revision < next.unwrap_or(1)
    {
        return Ok(Outcome::Rejection(format!(
            "{label} DMS 매핑에서 지운 리비전 r{} 을 되살리지 않습니다",
            first.revision
        )));
    }
    for r in added {
        let uploaded_by = user_id_for(&r.uploaded_by)?;
        conn.execute(
            "INSERT INTO migration_mappings (from_schema_id, to_schema_id, revision, filename, rule_count, note, uploaded_by, uploaded_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            (from_id, to_id, r.revision, &r.filename, r.rule_count, &r.note, uploaded_by, &r.uploaded_at),
        )?;
        conn.execute(
            "INSERT INTO migration_mapping_sources (migration_id, source) VALUES (?, ?)",
            (conn.last_insert_rowid(), &r.source),
        )?;
    }
    // 다음 번호는 양쪽 중 큰 값 — 어느 쪽에서 지운 번호도 다시 쓰지 않는다. 리비전을 모두 지운 쌍도 이 행으로 번호를 옮긴다
    conn.execute(
        "INSERT INTO migration_pairs (from_schema_id, to_schema_id, next_revision) VALUES (?, ?, ?)
         ON CONFLICT (from_schema_id, to_schema_id) DO UPDATE SET next_revision = max(next_revision, excluded.next_revision)",
        [from_id, to_id, pair.next_revision],
    )?;
    Ok(if !added.is_empty() || next.is_none() {
        Outcome::Added
    } else {
        Outcome::Unchanged
    })
}
