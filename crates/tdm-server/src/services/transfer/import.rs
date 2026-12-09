//! 받은 .tdm 파일의 Database 들을 대상에 가져온다 (services/transfer/import.ts, 설계 6.1–6.5). Database 마다 새로 만들기·이어 붙이기·덮어쓰기 중
//! 하나로 처리하고 가져오는 쓰기는 모두 한 트랜잭션에서 한다 (완전성 증거 재판정만 커밋 뒤). 미리보기(dry_run)도 실제로 써 본 뒤 되돌리므로
//! 적용과 같은 판정·매핑 결과가 나온다
use std::collections::{HashMap, HashSet};
use std::path::Path;

use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use tdm_core::dialect::Dialect;

use crate::app::ApiError;
use crate::db::connection::with_tx;
use crate::errors::AppError;
use crate::repos::catalog::{delete_database, dialect_at};
use crate::schemas::name_schema;
use crate::services::evidence_backfill::backfill_evidence;
use crate::validate::{Schema, enumeration, object, record, string};

use super::bundle::{Bundle, open_bundle};
use super::format::{Lossy, MappingRef, database_uid_schema, same_schema};
use super::merge::{MergeIds, SchemaMergeReport, SchemaStatus, check_database, merge_database};
use super::refs::{
    RefReport, UserIdFor, apply_mapping_refs, collect_mapping_refs, migration_pair_label,
};

const BLOCKED: &str = "가져오지 못했습니다 — 미리보기에서 사유를 확인하세요";
/// 대상에 없는 Database id — 이 id 로 판정하면 파일의 Schema 가 모두 created 다 (만들지 못한 Database 의 요약)
const NO_TARGET: i64 = 0;
const REMOVED: &str = "
  SELECT count(DISTINCT s.id) AS schemas, count(v.id) AS versions
    FROM schemas s LEFT JOIN schema_versions v ON v.schema_id = s.id WHERE s.database_id = ?";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Create,
    Append,
    Overwrite,
}

impl ImportMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ImportMode::Create => "create",
            ImportMode::Append => "append",
            ImportMode::Overwrite => "overwrite",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "create" => Some(ImportMode::Create),
            "append" => Some(ImportMode::Append),
            "overwrite" => Some(ImportMode::Overwrite),
            _ => None,
        }
    }
}

/// name: 새로 만들 때의 이름 (덮어쓰기는 없으면 대상 이름을 유지한다), confirm_name: 덮어쓸 때 입력한 대상 Database 이름
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportChoice {
    pub mode: ImportMode,
    pub name: Option<String>,
    pub confirm_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStatus {
    Ok,
    UpToDate,
    Rejected,
    NeedsName,
}

impl ImportStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ImportStatus::Ok => "ok",
            ImportStatus::UpToDate => "up-to-date",
            ImportStatus::Rejected => "rejected",
            ImportStatus::NeedsName => "needs-name",
        }
    }
}

/// 덮어쓰면 지워질 Schema·버전 수
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Removed {
    pub schemas: i64,
    pub versions: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DatabaseImportReport {
    pub uid: String,
    pub name: String,
    pub target_name: Option<String>,
    pub mode: ImportMode,
    pub status: ImportStatus,
    pub schemas: Vec<SchemaMergeReport>,
    pub removed: Option<Removed>,
    pub reason: Option<String>,
}

impl DatabaseImportReport {
    /// Node 가 객체를 펼쳐 만든 키 순서: 덮어쓰며 새 이름이 필요한 보고만 reason 뒤에 removed 가 온다 (`{...createCopy(), removed}`)
    pub fn to_json(&self) -> Value {
        let mut out = json!({
            "uid": self.uid,
            "name": self.name,
            "targetName": self.target_name,
            "mode": self.mode.as_str(),
            "status": self.status.as_str(),
            "schemas": self.schemas.iter().map(SchemaMergeReport::to_json).collect::<Value>(),
        });
        let removed = self
            .removed
            .map(|r| json!({"schemas": r.schemas, "versions": r.versions}));
        let reason = self.reason.as_deref().map(Value::from);
        let tail = if self.status == ImportStatus::NeedsName {
            [("reason", reason), ("removed", removed)]
        } else {
            [("removed", removed), ("reason", reason)]
        };
        for (key, value) in tail {
            if let Some(value) = value {
                out[key] = value;
            }
        }
        out
    }
}

/// added_refs: 새로 이은 매핑 수 — 버전은 모두 최신이어도 매핑만 새로 생길 수 있다
#[derive(Debug, Clone, PartialEq)]
pub struct ImportReport {
    pub databases: Vec<DatabaseImportReport>,
    pub dropped: Vec<String>,
    pub warnings: Vec<String>,
    pub added_refs: usize,
    pub applied: bool,
}

impl ImportReport {
    pub fn to_json(&self) -> Value {
        json!({
            "databases": self.databases.iter().map(DatabaseImportReport::to_json).collect::<Value>(),
            "dropped": self.dropped,
            "warnings": self.warnings,
            "addedRefs": self.added_refs,
            "applied": self.applied,
        })
    }
}

/// choices 의 키: 파일 속 Database uid
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    pub choices: HashMap<String, ImportChoice>,
    pub importer_id: i64,
    pub dry_run: bool,
}

/// `ImportChoicesSchema`
pub fn import_choices_schema() -> Schema {
    record(
        database_uid_schema(),
        object([
            ("mode", enumeration(&["create", "append", "overwrite"])),
            ("name", name_schema().optional()),
            ("confirmName", string().optional()),
        ]),
    )
}

/// [`import_choices_schema`] 를 통과한 값(zod 출력)
pub fn choices_from_json(value: &Value) -> HashMap<String, ImportChoice> {
    let text = |v: &Value, key: &str| v[key].as_str().map(str::to_owned);
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(uid, choice)| {
            let mode = ImportMode::parse(choice["mode"].as_str()?)?;
            let choice = ImportChoice {
                mode,
                name: text(choice, "name"),
                confirm_name: text(choice, "confirmName"),
            };
            Some((uid.clone(), choice))
        })
        .collect()
}

/// `importBundle`: 미리보기(dry_run)는 늘 되돌리고 applied:false 를 돌려준다. 적용은 거부·새 이름 필요가 하나라도 있으면 되돌리고 409 (details: 보고).
/// warn 은 Node 의 console.warn 자리다 (완전성 증거 재판정)
pub fn import_bundle(
    conn: &Connection,
    bundle_path: &Path,
    opts: &ImportOptions,
    warn: &mut dyn FnMut(&str),
) -> Result<ImportReport, ApiError> {
    let bundle = open_bundle(bundle_path)?;
    let report = commit_if(
        conn,
        || import_all(conn, &bundle, opts),
        |r| !opts.dry_run && !is_blocked(r),
    )?;
    if report.applied {
        return Ok(refresh_evidence(conn, report, warn));
    }
    if !opts.dry_run {
        let blocked = AppError::new(StatusCode::CONFLICT, BLOCKED).with_details(report.to_json());
        return Err(blocked.into());
    }
    Ok(report)
}

fn is_blocked_database(d: &DatabaseImportReport) -> bool {
    matches!(d.status, ImportStatus::Rejected | ImportStatus::NeedsName)
}

fn is_blocked(report: &ImportReport) -> bool {
    report.databases.iter().any(is_blocked_database)
}

/// 가져온 증거가 옛 규칙의 판정이면 다시 판정한다. 버전마다 트랜잭션을 열므로 커밋 뒤에 부른다 (Ruling 2).
/// 가져오기는 이미 커밋됐으므로 실패해도 가져오기 실패로 보이지 않게 경고만 남긴다 — 재판정은 멱등이라 다음 기동 때 다시 한다
fn refresh_evidence(
    conn: &Connection,
    report: ImportReport,
    warn: &mut dyn FnMut(&str),
) -> ImportReport {
    match backfill_evidence(conn, warn) {
        Ok(_) => report,
        Err(e) => {
            warn(&format!(
                "가져온 버전의 완전성 증거 재판정 실패 (가져오기는 완료됨): {e}"
            ));
            let warnings = [
                report.warnings,
                vec!["완전성 증거 재판정은 다음 기동 때 다시 합니다".to_owned()],
            ]
            .concat();
            ImportReport { warnings, ..report }
        }
    }
}

/// 트랜잭션을 끝내는 까닭: 써 본 것을 되돌리고 보고만 돌려주거나(Rollback), 오류다
enum Stop {
    Rollback(ImportReport),
    Failed(ApiError),
}

impl From<rusqlite::Error> for Stop {
    fn from(err: rusqlite::Error) -> Self {
        Stop::Failed(err.into())
    }
}

/// work 를 한 트랜잭션에서 실행해 keep 이면 커밋하고(applied:true), 아니면 되돌리고 보고만 돌려준다
fn commit_if(
    conn: &Connection,
    work: impl FnOnce() -> Result<ImportReport, ApiError>,
    keep: impl FnOnce(&ImportReport) -> bool,
) -> Result<ImportReport, ApiError> {
    let done = with_tx(conn, || {
        let report = work().map_err(Stop::Failed)?;
        if !keep(&report) {
            return Err(Stop::Rollback(report));
        }
        Ok(ImportReport {
            applied: true,
            ..report
        })
    });
    match done {
        Ok(report) | Err(Stop::Rollback(report)) => Ok(report),
        Err(Stop::Failed(err)) => Err(err),
    }
}

struct SourceDatabase {
    id: i64,
    uid: String,
    name: String,
    description: Option<String>,
    created_at: String,
    dialect: Dialect,
}

struct TargetDatabase {
    id: i64,
    name: String,
    dialect: Dialect,
}

/// target 은 create 일 때만 없다 (plan_all 이 보장한다)
struct Plan {
    source: SourceDatabase,
    mode: ImportMode,
    choice: Option<ImportChoice>,
    target: Option<TargetDatabase>,
}

struct Ctx<'a> {
    conn: &'a Connection,
    bundle: &'a Connection,
    dry_run: bool,
}

/// ref 하나를 적용한 결과와 그 거부를 받을 Database
struct AppliedRef {
    owner: String,
    report: RefReport,
}

fn import_all(
    conn: &Connection,
    bundle: &Bundle,
    opts: &ImportOptions,
) -> Result<ImportReport, ApiError> {
    let plans = plan_all(conn, &bundle.conn, &opts.choices)?;
    let ctx = Ctx {
        conn,
        bundle: &bundle.conn,
        dry_run: opts.dry_run,
    };
    let mut users = UserLookup::new(conn, opts.importer_id);
    let user_id_for: &mut UserIdFor<'_> = &mut |username: &str| users.id_for(username);
    let preserved = preserved_refs(conn, &plans)?; // 덮어쓰며 지우기 전에 기억해 둔다
    let databases = plans
        .iter()
        .map(|plan| import_database(&ctx, plan, user_id_for))
        .collect::<Result<Vec<_>, _>>()?;
    // 막힌 Database(새 이름 필요·Schema 거부)에 닿는 ref 는 판정하지 않는다 — 적용되지 않을 매핑이 빠질 매핑·경고로 보이지 않게 한다
    let blocked: HashSet<&str> = databases
        .iter()
        .filter(|d| is_blocked_database(d))
        .map(|d| d.uid.as_str())
        .collect();
    let is_live = |r: &&MappingRef| !r.db_uids().iter().any(|uid| blocked.contains(uid));
    // 보존한 ref 를 먼저 붙인다 (Ruling 9) — 충돌하면 먼저 들어간 쪽이 남으므로 덮어쓰지 않은 Database 쪽의 이 서버 매핑이 유지된다.
    // ref 마다 따로 적용해 거부가 어느 Database 의 것인지 안다
    let mut apply_ref = |r: &MappingRef| -> Result<AppliedRef, ApiError> {
        let owner = owner_of(&databases, r)?;
        let report = apply_mapping_refs(conn, std::slice::from_ref(r), user_id_for)?;
        Ok(AppliedRef { owner, report })
    };
    let mut refs = Vec::new();
    for r in preserved.iter().filter(is_live) {
        refs.push(apply_ref(r)?);
    }
    for r in bundle.refs.iter().filter(is_live) {
        let applied = apply_ref(r)?;
        refs.push(kept_server_pair(&preserved, r, applied));
    }
    let warnings = plans
        .iter()
        .filter_map(renamed_warning)
        .chain(refs.iter().flat_map(|r| r.report.warnings.iter().cloned()))
        .collect();
    Ok(ImportReport {
        dropped: refs
            .iter()
            .flat_map(|r| r.report.dropped.iter().cloned())
            .collect(),
        warnings,
        added_refs: refs.iter().map(|r| r.report.added).sum(),
        databases: databases
            .into_iter()
            .map(|d| {
                let first = refs
                    .iter()
                    .filter(|r| r.owner == d.uid)
                    .find_map(|r| r.report.rejections.first())
                    .cloned();
                rejected_by(d, first)
            })
            .collect(),
        applied: false,
    })
}

/// Database 마다 처리 방식을 정한다. 고른 방식이 대상과 맞지 않으면 쓰기 전에 400
fn plan_all(
    conn: &Connection,
    bundle: &Connection,
    choices: &HashMap<String, ImportChoice>,
) -> Result<Vec<Plan>, ApiError> {
    let sources: Vec<SourceDatabase> = {
        let mut stmt = bundle.prepare(
            "SELECT id, uid, name, description, created_at, dialect FROM databases ORDER BY name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SourceDatabase {
                id: row.get(0)?,
                uid: row.get::<_, Lossy>(1)?.0,
                name: row.get::<_, Lossy>(2)?.0,
                description: row.get::<_, Option<Lossy>>(3)?.map(|d| d.0),
                created_at: row.get::<_, Lossy>(4)?.0,
                // 옛 파일은 open_bundle 의 마이그레이션(011)이 mysql 로 채웠다
                dialect: dialect_at(row, 5)?,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let uids: HashSet<&str> = sources.iter().map(|s| s.uid.as_str()).collect();
    if choices.keys().any(|uid| !uids.contains(uid.as_str())) {
        return Err(bad_request("파일에 없는 Database 를 골랐습니다").into());
    }
    sources
        .into_iter()
        .map(|source| {
            let target = conn
                .query_row(
                    "SELECT id, name, dialect FROM databases WHERE uid = ?",
                    [&source.uid],
                    |row| {
                        Ok(TargetDatabase {
                            id: row.get(0)?,
                            name: row.get(1)?,
                            dialect: dialect_at(row, 2)?,
                        })
                    },
                )
                .optional()?;
            let choice = choices.get(&source.uid).cloned();
            let default_mode = if target.is_some() {
                ImportMode::Append
            } else {
                ImportMode::Create
            };
            let mode = choice.as_ref().map_or(default_mode, |c| c.mode);
            match (&target, mode) {
                (None, ImportMode::Append | ImportMode::Overwrite) => {
                    return Err(bad_request(format!(
                        "파일의 `{}` 가 이 서버에 없어 이어 붙이거나 덮어쓸 수 없습니다",
                        source.name
                    ))
                    .into());
                }
                (Some(t), ImportMode::Create) => {
                    return Err(bad_request(format!(
                        "파일의 `{}` 는 이 서버의 `{}` 와 같은 Database 라 새로 만들 수 없습니다",
                        source.name, t.name
                    ))
                    .into());
                }
                _ => {}
            }
            Ok(Plan {
                source,
                mode,
                choice,
                target,
            })
        })
        .collect()
}

fn bad_request(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, message)
}

/// 파일 속 사용자 이름 → 대상의 같은 이름 계정(username 은 COLLATE NOCASE 라 대소문자를 무시한다), 없으면 가져온 사람. 가져오기 한 번 동안 기억한다
struct UserLookup<'a> {
    conn: &'a Connection,
    importer_id: i64,
    ids: HashMap<String, i64>,
}

impl<'a> UserLookup<'a> {
    fn new(conn: &'a Connection, importer_id: i64) -> Self {
        Self {
            conn,
            importer_id,
            ids: HashMap::new(),
        }
    }

    fn id_for(&mut self, username: &str) -> rusqlite::Result<i64> {
        if let Some(&id) = self.ids.get(username) {
            return Ok(id);
        }
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM users WHERE username = ?",
                [username],
                |row| row.get(0),
            )
            .optional()?;
        let id = found.unwrap_or(self.importer_id);
        self.ids.insert(username.to_owned(), id);
        Ok(id)
    }
}

/// 덮어쓸 Database 와 덮어쓰지 않는 다른 Database 를 잇는 매핑 (설계 6.4). 덮어쓸 Database 안이나 그들끼리의 매핑은 파일의 것을 받는다
fn preserved_refs(conn: &Connection, plans: &[Plan]) -> rusqlite::Result<Vec<MappingRef>> {
    let overwritten: Vec<(&str, i64)> = plans
        .iter()
        .filter(|p| p.mode == ImportMode::Overwrite)
        .filter_map(|p| p.target.as_ref().map(|t| (p.source.uid.as_str(), t.id)))
        .collect();
    if overwritten.is_empty() {
        return Ok(Vec::new());
    }
    let uids: HashSet<&str> = overwritten.iter().map(|(uid, _)| *uid).collect();
    let ids: Vec<i64> = overwritten.iter().map(|(_, id)| *id).collect();
    let refs = collect_mapping_refs(conn, &ids)?;
    Ok(refs
        .into_iter()
        .filter(|r| r.db_uids().iter().any(|uid| !uids.contains(uid)))
        .collect())
}

/// Ruling 21: 덮어쓰며 보존한 이 서버의 DMS 매핑과 같은 쌍의 파일 매핑이 거부되면(갈라짐·지운 리비전) 거부가 아니라 경고다 — rename 매핑처럼 이 서버의 것을 유지한다.
/// 거부한 ref 는 아무것도 쓰지 않으므로(apply_mapping_refs) 파일의 리비전은 붙지 않는다
fn kept_server_pair(preserved: &[MappingRef], r: &MappingRef, applied: AppliedRef) -> AppliedRef {
    let MappingRef::MigrationPair(pair) = r else {
        return applied;
    };
    let is_preserved = preserved.iter().any(|p| {
        matches!(p, MappingRef::MigrationPair(p) if same_schema(&p.from, &pair.from) && same_schema(&p.to, &pair.to))
    });
    if applied.report.rejections.is_empty() || !is_preserved {
        return applied;
    }
    let warning = format!(
        "이 서버의 {} DMS 매핑을 유지했습니다 (파일의 것과 갈라짐)",
        migration_pair_label(pair)
    );
    let warnings = [applied.report.warnings, vec![warning]].concat();
    AppliedRef {
        report: RefReport {
            rejections: Vec::new(),
            warnings,
            ..applied.report
        },
        ..applied
    }
}

/// ref 가 닿는 Database 가운데 보고 순서로 첫 Database. 파일 ref 는 open_bundle 이, 보존 ref 는 덮어쓰는 Database 가 늘 한쪽에 있게 한다
fn owner_of(databases: &[DatabaseImportReport], r: &MappingRef) -> Result<String, ApiError> {
    let uids = r.db_uids();
    databases
        .iter()
        .find(|d| uids.contains(&d.uid.as_str()))
        .map(|d| d.uid.clone())
        // 불변식이 깨졌으면 거부를 엉뚱한 Database 에 붙이지 않고 멈춘다 (트랜잭션이 되돌린다)
        .ok_or_else(|| ApiError::Unhandled("가져오는 Database 와 닿지 않는 매핑 ref 입니다".into()))
}

/// 보고의 앞 네 키 (`ReportHead`)
struct Head {
    uid: String,
    name: String,
    target_name: Option<String>,
    mode: ImportMode,
}

impl Head {
    fn report(self, status: ImportStatus, schemas: Vec<SchemaMergeReport>) -> DatabaseImportReport {
        DatabaseImportReport {
            uid: self.uid,
            name: self.name,
            target_name: self.target_name,
            mode: self.mode,
            status,
            schemas,
            removed: None,
            reason: None,
        }
    }
}

fn import_database(
    ctx: &Ctx<'_>,
    plan: &Plan,
    user_id_for: &mut UserIdFor<'_>,
) -> Result<DatabaseImportReport, ApiError> {
    let Plan {
        source,
        mode,
        choice,
        target,
    } = plan;
    let head = Head {
        uid: source.uid.clone(),
        name: source.name.clone(),
        target_name: target.as_ref().map(|t| t.name.clone()),
        mode: *mode,
    };
    let chosen_name = choice.as_ref().and_then(|c| c.name.as_deref());
    let Some(target) = target else {
        return create_copy(
            ctx,
            source,
            chosen_name.unwrap_or(&source.name),
            head,
            user_id_for,
        );
    };
    // 같은 uid 는 같은 dialect 라는 전제(dialect 는 바꿀 수 없다)가 깨졌다 — 이어 붙이지도 덮어쓰지도 않는다
    if source.dialect != target.dialect {
        let reason = format!(
            "dialect 가 다릅니다 (파일 {}, 이 앱 {})",
            source.dialect.as_str(),
            target.dialect.as_str()
        );
        return Ok(DatabaseImportReport {
            reason: Some(reason),
            ..head.report(ImportStatus::Rejected, Vec::new())
        });
    }
    if *mode == ImportMode::Append {
        let ids = MergeIds {
            bundle_db_id: source.id,
            target_db_id: target.id,
        };
        let schemas = merge_database(ctx.conn, ctx.bundle, ids, user_id_for)?;
        if let Some(rejected) = schemas.iter().find(|s| s.status == SchemaStatus::Rejected) {
            let reason = rejected.reason.clone();
            return Ok(DatabaseImportReport {
                reason,
                ..head.report(ImportStatus::Rejected, schemas)
            });
        }
        let changed = schemas.iter().any(|s| s.status != SchemaStatus::UpToDate);
        let status = if changed {
            ImportStatus::Ok
        } else {
            ImportStatus::UpToDate
        };
        return Ok(head.report(status, schemas));
    }
    // 덮어쓰기 (설계 6.4): 지워질 수를 세고, 적용할 때만 대상 이름을 확인한 뒤 지우고 새로 만든다. 확인이 틀리면 지우지 않는다.
    // 이름은 고른 것이 없으면 대상 이름을 유지한다 — 그래서 새 이름 요구는 고른 이름이 다른 Database 와 겹칠 때만 생긴다
    let removed = ctx.conn.query_row(REMOVED, [target.id], |row| {
        Ok(Removed {
            schemas: row.get(0)?,
            versions: row.get(1)?,
        })
    })?;
    let confirmed =
        choice.as_ref().and_then(|c| c.confirm_name.as_deref()) == Some(target.name.as_str());
    if !ctx.dry_run && !confirmed {
        return Ok(DatabaseImportReport {
            removed: Some(removed),
            reason: Some("확인용 이름이 일치하지 않습니다".to_owned()),
            ..head.report(ImportStatus::Rejected, would_create(ctx, source)?)
        });
    }
    delete_database(ctx.conn, target.id, &target.name)?;
    let copy = create_copy(
        ctx,
        source,
        chosen_name.unwrap_or(&target.name),
        head,
        user_id_for,
    )?;
    Ok(DatabaseImportReport {
        removed: Some(removed),
        ..copy
    })
}

/// 새로 만들기 (설계 6.2): uid·이름·설명·만든 시각·dialect 를 보존해 행을 만들고 Schema 를 통째로 옮긴다. 이름은 databases.name UNIQUE 라 겹치면 새 이름을 받는다
fn create_copy(
    ctx: &Ctx<'_>,
    source: &SourceDatabase,
    name: &str,
    head: Head,
    user_id_for: &mut UserIdFor<'_>,
) -> Result<DatabaseImportReport, ApiError> {
    let taken = ctx
        .conn
        .query_row(
            "SELECT 1 AS taken FROM databases WHERE name = ?",
            [name],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if taken {
        let reason =
            format!("같은 이름의 다른 Database `{name}` 가 있습니다 — 새 이름을 입력하세요");
        return Ok(DatabaseImportReport {
            reason: Some(reason),
            ..head.report(ImportStatus::NeedsName, would_create(ctx, source)?)
        });
    }
    let row = (
        &source.uid,
        name,
        &source.description,
        &source.created_at,
        source.dialect.as_str(),
    );
    ctx.conn.execute(
        "INSERT INTO databases (uid, name, description, created_at, dialect) VALUES (?, ?, ?, ?, ?)",
        row,
    )?;
    let ids = MergeIds {
        bundle_db_id: source.id,
        target_db_id: ctx.conn.last_insert_rowid(),
    };
    let schemas = merge_database(ctx.conn, ctx.bundle, ids, user_id_for)?;
    Ok(head.report(ImportStatus::Ok, schemas))
}

fn would_create(
    ctx: &Ctx<'_>,
    source: &SourceDatabase,
) -> Result<Vec<SchemaMergeReport>, ApiError> {
    let ids = MergeIds {
        bundle_db_id: source.id,
        target_db_id: NO_TARGET,
    };
    check_database(ctx.conn, ctx.bundle, ids)
}

/// ref 거부(그 Database 의 첫 거부)를 그 Database 의 거부로 올린다. 사유가 이미 있으면 처음 것을 둔다
fn rejected_by(d: DatabaseImportReport, first: Option<String>) -> DatabaseImportReport {
    match first {
        None => d,
        Some(first) => DatabaseImportReport {
            status: ImportStatus::Rejected,
            reason: d.reason.clone().or(Some(first)),
            ..d
        },
    }
}

fn renamed_warning(plan: &Plan) -> Option<String> {
    let target = plan.target.as_ref()?;
    (plan.mode == ImportMode::Append && target.name != plan.source.name).then(|| {
        format!(
            "파일의 `{}` 를 이 서버의 `{}` 에 이어 붙였습니다",
            plan.source.name, target.name
        )
    })
}
