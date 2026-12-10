//! diff 응답 (services/diff-service.ts, 정찰 §5). DMS 전환 매핑에서 나온 rename 과 수동 rename 을 합쳐 core 의 diff·DDL 을 만든다.
//! 함수는 모두 부르는 쪽이 잡은 DB 연결 하나로 읽고 계산해 캐시에 넣는다 (판정 S9: 캐시를 비우는 삭제 라우트도 연결을 잡은 채 비운다)
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use tdm_core::canonical::canonical_json;
use tdm_core::ddl::{Statement, render_ddl};
use tdm_core::ddl_guard::hold_all_statements;
use tdm_core::dialect::Dialect;
use tdm_core::diff::{Op, RenameKind, RenameMapping};
use tdm_core::migration_flow::{RenameDirection, flow_rename_mappings};
use tdm_core::rename_check::MAPPING_CONFLICT;

use crate::app::ApiError;
use crate::errors::AppError;
use crate::repos::renames::{has_saved_renames, kind_name, list_renames};
use crate::repos::versions::{VersionDetail, VersionMeta, get_version_meta, load_version};
use crate::services::cache::AppCache;
use crate::services::diff_dialect::{AnyDiff, CROSS_DIALECT, CoreModel, TableRenames};
use crate::services::migration_service::{MigrationRef, migration_flow_for, migration_ref_for};
/// 재업로드는 stale 버전을 고치지 않고 새 버전 번호로 붙는다 (17회차 7)
const STALE_NOTE: &str = "예전 파서로 저장됐거나 원문과 대조할 수 없는 버전이 낀 비교라 어느 문장도 실행하지 않습니다 — 같은 원문을 다시 올리면 기존 버전을 고치지 않고 새 버전 번호로 추가되니 새 버전끼리 비교하세요";

/// `StaleModel`: 예전 파서로 저장된 모델(stale-model)인 BASE·TARGET 버전 (16회차 2)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleModel {
    /// 'base' | 'target'
    pub side: &'static str,
    pub version_id: i64,
    pub version_no: i64,
    pub reason: String,
}

/// `DiffResponse` (diff 캐시 값). renames 는 TS 의 `SourcedRename` 이다: extra 에 `source`('dms'|'manual')가,
/// 역쌍에 저장된 수동 매핑을 뒤집은 것이면 `reversed: true` 도 붙는다 (core 는 모르는 키를 지켜 ignoredRenames 로 돌려준다)
#[derive(Debug, Clone)]
pub struct DiffResponse {
    pub base: VersionMeta,
    pub target: VersionMeta,
    /// 저장된 모델 JSON 그대로 (`loadVersion(...).model`)
    pub base_model: Value,
    pub target_model: Value,
    pub diff: AnyDiff,
    pub statements: Vec<Statement>,
    pub ddl: String,
    pub renames: Vec<RenameMapping>,
    /// 있으면 실행 문장을 모두 수동 확인으로 돌린다
    pub stale_models: Vec<StaleModel>,
}

impl DiffResponse {
    /// `{base, target, baseModel, targetModel, diff, statements, ddl, renames, staleModels}`
    pub fn to_json(&self) -> Result<Value, ApiError> {
        let stale_models: Vec<Value> = self
            .stale_models
            .iter()
            .map(|m| json!({"side": m.side, "versionId": m.version_id, "versionNo": m.version_no, "reason": m.reason}))
            .collect();
        Ok(json!({
            "base": self.base.to_json(),
            "target": self.target.to_json(),
            "baseModel": self.base_model,
            "targetModel": self.target_model,
            "diff": self.diff.to_json()?,
            "statements": serde_json::to_value(&self.statements)?,
            "ddl": self.ddl,
            "renames": serde_json::to_value(&self.renames)?,
            "staleModels": stale_models,
        }))
    }
}

/// 비교에 쓰는 버전: 응답에 싣는 저장 모델 JSON(`detail.model`)과 core 가 읽은 모델
#[derive(Debug, Clone)]
pub struct LoadedVersion {
    pub detail: VersionDetail,
    pub model: CoreModel,
}

impl LoadedVersion {
    fn new(detail: VersionDetail) -> Result<Self, ApiError> {
        let model = match detail.version.dialect {
            Dialect::Mysql => CoreModel::Mysql(detail.schema_model()?),
            Dialect::Postgresql => CoreModel::Postgresql(detail.pg_schema_model()?),
        };
        Ok(Self { detail, model })
    }
}

/// `DiffInputs`: diff 계산 재료. PUT /diff/renames 가 한 번 읽은 버전·DMS rename 을 [`compute_diff`] 에 그대로 넘긴다
#[derive(Debug, Clone)]
pub struct DiffInputs {
    pub migration: Option<MigrationRef>,
    pub base: LoadedVersion,
    pub target: LoadedVersion,
    pub dms: Vec<RenameMapping>,
}

/// (kind, table, from, to) 의 `renameFullKey`
fn full_key(kind: RenameKind, table: Option<&str>, from: &str, to: &str) -> String {
    format!(
        "{}:{}:{from}>{to}",
        kind_name(kind),
        table.unwrap_or_default()
    )
}

/// `renameKey`: rename 대상 식별 키 (kind, table, from). 라우트와 공유한다
pub fn rename_key(r: &RenameMapping) -> String {
    format!(
        "{}:{}:{}",
        kind_name(r.kind),
        r.table.as_deref().unwrap_or_default(),
        r.from
    )
}

/// `renameFullKey`: 매핑 전체 식별 키 (kind, table, from, to)
pub fn rename_full_key(r: &RenameMapping) -> String {
    full_key(r.kind, r.table.as_deref(), &r.from, &r.to)
}

fn is_table(r: &&RenameMapping) -> bool {
    r.kind == RenameKind::Table
}

/// `retargetDms`: DMS 컬럼·인덱스 매핑의 table 은 DMS 테이블 대응의 TARGET 이름이다. 수동 테이블 rename 이 같은 원본 테이블을 다른 이름으로
/// 덮으면(members→member 를 members→customer 로) 최종 테이블 대응으로 table 을 다시 정한다. 최종 대응에서 원본 테이블이
/// 갈 곳이 없으면(다른 테이블이 그 이름을 차지) 그 매핑은 뺀다
pub fn retarget_dms(dms: &[RenameMapping], manual: &[RenameMapping]) -> Vec<RenameMapping> {
    let manual_tables: Vec<&RenameMapping> = manual.iter().filter(is_table).collect();
    if manual_tables.is_empty() {
        return dms.to_vec();
    }
    let dms_tables: Vec<&RenameMapping> = dms.iter().filter(is_table).collect();
    // JS Map 처럼 같은 키는 뒤의 것이 이긴다
    let dms_base_of: HashMap<&str, &str> = dms_tables
        .iter()
        .map(|r| (r.to.as_str(), r.from.as_str()))
        .collect();
    let manual_from: HashSet<&str> = manual_tables.iter().map(|r| r.from.as_str()).collect();
    let final_map: HashMap<&str, &str> = dms_tables
        .iter()
        .filter(|r| !manual_from.contains(r.from.as_str()))
        .chain(&manual_tables)
        .map(|r| (r.from.as_str(), r.to.as_str()))
        .collect();
    let final_targets: HashSet<&str> = final_map.values().copied().collect();
    let final_of = |base: &str| match final_map.get(base) {
        Some(to) => Some((*to).to_owned()),
        None => (!final_targets.contains(base)).then(|| base.to_owned()),
    };
    dms.iter()
        .filter_map(|r| {
            let Some(table) = r.table.as_deref().filter(|_| r.kind != RenameKind::Table) else {
                return Some(r.clone());
            };
            let moved = final_of(dms_base_of.get(table).copied().unwrap_or(table))?;
            Some(if moved == table {
                r.clone()
            } else {
                RenameMapping {
                    table: Some(moved),
                    ..r.clone()
                }
            })
        })
        .collect()
}

/// `{ ...r, source, reversed? }`
fn sourced(r: RenameMapping, source: &str, is_reversed: bool) -> RenameMapping {
    let mut extra = r.extra;
    extra.insert("source".into(), source.into());
    if is_reversed {
        extra.insert("reversed".into(), true.into());
    }
    RenameMapping { extra, ..r }
}

fn is_dms(r: &RenameMapping) -> bool {
    r.extra.get("source").and_then(Value::as_str) == Some("dms")
}

/// `mergeRenames`: 같은 대상(kind, table, from)이면 수동 매핑이 DMS 매핑을 이긴다. DMS 컬럼·인덱스 매핑은 최종 테이블 대응으로 옮긴 뒤 비교한다
pub fn merge_renames(
    dms: &[RenameMapping],
    manual: &[RenameMapping],
    is_reversed: bool,
) -> Vec<RenameMapping> {
    let manual_keys: HashSet<String> = manual.iter().map(rename_key).collect();
    retarget_dms(dms, manual)
        .into_iter()
        .filter(|r| !manual_keys.contains(&rename_key(r)))
        .map(|r| sourced(r, "dms", false))
        .chain(
            manual
                .iter()
                .map(|r| sourced(r.clone(), "manual", is_reversed)),
        )
        .collect()
}

/// `invertRenames`: (base, target) 매핑을 (target, base) 방향으로 뒤집는다. column/index 의 table 은 새 TARGET(옛 BASE) 쪽 이름으로 바꾼다.
/// 테이블 대응은 뒤집은 수동 테이블 rename 이 우선이고, 없으면 (target, base) 방향 DMS 테이블 rename(옛 TARGET → 옛 BASE)을 쓴다
pub fn invert_renames(
    renames: &[RenameMapping],
    reverse_dms: &[RenameMapping],
) -> Vec<RenameMapping> {
    let old_table_name: HashMap<&str, &str> = reverse_dms
        .iter()
        .filter(is_table)
        .map(|r| (r.from.as_str(), r.to.as_str()))
        .chain(
            renames
                .iter()
                .filter(is_table)
                .map(|r| (r.to.as_str(), r.from.as_str())),
        )
        .collect();
    renames
        .iter()
        .map(|r| {
            let table = if r.kind == RenameKind::Table {
                None
            } else {
                let key = r.table.as_deref().unwrap_or_default();
                old_table_name
                    .get(key)
                    .map(|name| (*name).to_owned())
                    .or_else(|| r.table.clone())
            };
            RenameMapping {
                kind: r.kind,
                table,
                from: r.to.clone(),
                to: r.from.clone(),
                allow_overlap: None,
                extra: Map::new(),
            }
        })
        .collect()
}

/// `manualRenamesFor`: (이 쌍의 수동 매핑, 역쌍 매핑). 이 쌍에 저장한 적이 없으면(빈 목록 저장도 저장이다) 역쌍에 저장된 매핑을 돌려준다
/// (뒤집기는 DMS 를 읽은 뒤)
fn manual_renames_for(
    conn: &Connection,
    base_id: i64,
    target_id: i64,
) -> Result<(Vec<RenameMapping>, Option<Vec<RenameMapping>>), ApiError> {
    let forward = list_renames(conn, base_id, target_id)?;
    if !forward.is_empty() || base_id == target_id || has_saved_renames(conn, base_id, target_id)? {
        return Ok((forward, None));
    }
    let reverse = list_renames(conn, target_id, base_id)?;
    Ok((Vec::new(), (!reverse.is_empty()).then_some(reverse)))
}

/// `dmsRenamesFor`: 최신 전환 매핑에서 나온 rename (매핑이 없으면 빈 목록). 역쌍 매핑이면 뒤집어 쓴다 (되돌리기 DDL 에 DROP 대신 RENAME)
fn dms_renames_for(
    conn: &Connection,
    cache: &AppCache,
    migration: Option<MigrationRef>,
    base: &LoadedVersion,
    target: &LoadedVersion,
) -> Result<Vec<RenameMapping>, ApiError> {
    let Some(migration) = migration else {
        return Ok(Vec::new());
    };
    let (as_is, to_be) = match migration.direction {
        RenameDirection::Forward => (base, target),
        RenameDirection::Reverse => (target, base),
    };
    // 전환 매핑은 MySQL 쌍에만 있다 (ref_for 는 PG 쌍에서 매핑을 찾지 않는다)
    let (CoreModel::Mysql(as_is_model), CoreModel::Mysql(to_be_model)) =
        (&as_is.model, &to_be.model)
    else {
        return Ok(Vec::new());
    };
    let flow = migration_flow_for(
        conn,
        cache,
        migration.id,
        (as_is.detail.version.id, to_be.detail.version.id),
        Some((as_is_model, to_be_model)),
    )?;
    Ok(flow_rename_mappings(&flow, migration.direction)?)
}

/// `refFor`: 버전이 없으면 404, 두 버전의 dialect 가 다르면 400 이다 (diff 와 rename 저장이 모두 여기를 지난다).
/// PG 는 전환 매핑이 없고, 정의 글의 스키마 한정자를 다시 쓰지 않으므로 이름이 같은 스키마끼리만 비교한다
fn ref_for(
    conn: &Connection,
    base_id: i64,
    target_id: i64,
) -> Result<Option<MigrationRef>, ApiError> {
    let base = get_version_meta(conn, base_id)?;
    let target = get_version_meta(conn, target_id)?;
    if base.dialect != target.dialect {
        return Err(AppError::new(StatusCode::BAD_REQUEST, CROSS_DIALECT).into());
    }
    match base.dialect {
        Dialect::Mysql => migration_ref_for(conn, &base, &target),
        Dialect::Postgresql if base.schema_name == target.schema_name => Ok(None),
        Dialect::Postgresql => {
            let message = format!(
                "PostgreSQL 은 이름이 같은 스키마끼리만 비교합니다 ({} ↔ {})",
                base.schema_name, target.schema_name
            );
            Err(AppError::new(StatusCode::BAD_REQUEST, message).into())
        }
    }
}

/// `loadDiffInputs(db, cache, baseId, targetId)`: 버전이 없으면 404
pub fn load_diff_inputs(
    conn: &Connection,
    cache: &AppCache,
    base_id: i64,
    target_id: i64,
) -> Result<DiffInputs, ApiError> {
    let migration = ref_for(conn, base_id, target_id)?;
    inputs_with(conn, cache, base_id, target_id, migration)
}

/// `loadDiffInputs(..., ref)`. 두 버전을 다 읽은 뒤에 모델을 core 모델로 바꾼다 (TS 처럼 없는 버전의 404 가 먼저다)
fn inputs_with(
    conn: &Connection,
    cache: &AppCache,
    base_id: i64,
    target_id: i64,
    migration: Option<MigrationRef>,
) -> Result<DiffInputs, ApiError> {
    let base = load_version(conn, base_id)?;
    let target = load_version(conn, target_id)?;
    let (base, target) = (LoadedVersion::new(base)?, LoadedVersion::new(target)?);
    let dms = dms_renames_for(conn, cache, migration, &base, &target)?;
    Ok(DiffInputs {
        migration,
        base,
        target,
        dms,
    })
}

/// `forwardApplied` 의 결과: 역쌍(정방향) diff 에서 최종 적용된 rename 키와 그 diff
struct ForwardApplied {
    keys: HashSet<String>,
    diff: Arc<DiffResponse>,
}

/// `forwardApplied`: 역쌍(정방향) diff 에서 최종 적용된 rename (renameFullKey 형식)과 그 diff 의 테이블 대응. 매핑 충돌(다대일·일대다)로 빠진 매핑도
/// 넣는다 — 뒤집은 매핑을 이 방향에서도 넘겨야 diff 가 같은 충돌로 판정해 관련 문장을 막는다 (빼면 DROP·CREATE 가 실행 문장이 된다, 17회차 2)
fn forward_applied(
    conn: &Connection,
    cache: &AppCache,
    base_id: i64,
    target_id: i64,
) -> Result<ForwardApplied, ApiError> {
    let forward = compute_diff(conn, cache, base_id, target_id, None)?;
    let conflicted: Vec<String> = forward
        .diff
        .ignored_renames()
        .iter()
        .filter(|r| r.reason == MAPPING_CONFLICT)
        .map(|r| rename_full_key(&r.mapping))
        .collect();
    let keys = applied_rename_keys(&forward.diff)
        .into_iter()
        .chain(conflicted)
        .collect();
    Ok(ForwardApplied {
        keys,
        diff: forward,
    })
}

/// `forwardKeyOf`: 이 방향 매핑을 뒤집은 정방향 매핑의 키. column/index 의 table(이 방향 TARGET = 정방향 BASE 이름)은 정방향 TARGET 이름으로 바꾼다
fn forward_key_of(r: &RenameMapping, forward: &[TableRenames<'_>]) -> String {
    if r.kind == RenameKind::Table {
        return full_key(RenameKind::Table, None, &r.to, &r.from);
    }
    // TS `t.oldName === r.table`: 둘 다 없음(undefined)도 같다
    let table = forward
        .iter()
        .find(|t| t.old_name == r.table.as_deref())
        .map(|t| t.name)
        .or(r.table.as_deref());
    full_key(r.kind, table, &r.to, &r.from)
}

/// `appliedRenameKeys`: diff 결과의 rename op (renameFullKey 형식)
fn applied_rename_keys(diff: &AnyDiff) -> HashSet<String> {
    let tables = diff.table_renames();
    let renamed_tables = (tables.iter()).filter(|t| t.op == Op::Rename).map(|t| {
        full_key(
            RenameKind::Table,
            None,
            t.old_name.unwrap_or_default(),
            t.name,
        )
    });
    let members = tables.iter().flat_map(|t| {
        let columns = (t.columns.iter()).map(|(from, to)| (RenameKind::Column, *from, *to));
        let indexes = (t.indexes.iter()).map(|(from, to)| (RenameKind::Index, *from, *to));
        columns
            .chain(indexes)
            .map(|(kind, from, to)| full_key(kind, Some(t.name), from, to))
    });
    renamed_tables.chain(members).collect()
}

/// `reversedRenames`: 역쌍 수동 매핑을 뒤집어 쓰는 경우. 역쌍(정방향) diff 에서 최종 적용된(DMS·수동을 합친 결과의) rename 만 뒤집는다.
/// 같은 대상 매핑·충돌로 빠진 수동 매핑과, 수동 매핑에 덮여 정방향에서 쓰이지 않은 DMS 매핑은 이 방향에서도 쓰지 않는다
fn reversed_renames(
    dms: &[RenameMapping],
    reverse: &[RenameMapping],
    forward: &ForwardApplied,
) -> Vec<RenameMapping> {
    let applied: Vec<RenameMapping> = reverse
        .iter()
        .filter(|r| forward.keys.contains(&rename_full_key(r)))
        .cloned()
        .collect();
    let manual = invert_renames(&applied, dms);
    let forward_tables = forward.diff.diff.table_renames();
    merge_renames(dms, &manual, true)
        .into_iter()
        .filter(|r| !is_dms(r) || forward.keys.contains(&forward_key_of(r, &forward_tables)))
        .collect()
}

/// `staleModelsOf`: stale 버전이 낀 diff 의 실행 문장을 모두 수동 확인으로 돌린다 (저장 모델이 원문과 달라 어떤 문장이 원문과 다른 모델에서 나왔는지 모른다)
fn stale_models_of(base: &VersionDetail, target: &VersionDetail) -> Vec<StaleModel> {
    [("base", base), ("target", target)]
        .into_iter()
        .filter_map(|(side, v)| {
            v.stale_reason.as_ref().map(|reason| StaleModel {
                side,
                version_id: v.version.id,
                version_no: v.version.version_no,
                reason: reason.clone(),
            })
        })
        .collect()
}

/// `${staleModels[0].reason} (v${staleModels.map((m) => m.versionNo).join('·v')})`
fn hold_reason(stale: &[StaleModel]) -> Option<String> {
    let first = stale.first()?;
    let numbers: Vec<String> = stale.iter().map(|m| m.version_no.to_string()).collect();
    Some(format!("{} (v{})", first.reason, numbers.join("·v")))
}

fn direction_name(direction: RenameDirection) -> &'static str {
    match direction {
        RenameDirection::Forward => "forward",
        RenameDirection::Reverse => "reverse",
    }
}

/// 버전 내용은 불변이라 캐시 키는 (base, target, 전환 매핑 방향·id, 수동 rename 매핑과 그 출처 방향)뿐이다
fn cache_key(
    (base_id, target_id): (i64, i64),
    migration: Option<MigrationRef>,
    forward: &[RenameMapping],
    reverse: Option<&[RenameMapping]>,
) -> Result<String, ApiError> {
    let source = migration.map_or_else(
        || "none".to_owned(),
        |m| format!("{}:{}", direction_name(m.direction), m.id),
    );
    let manual = match reverse {
        Some(reverse) => format!("rev:{}", canonical_json(&serde_json::to_value(reverse)?)),
        None => format!("fwd:{}", canonical_json(&serde_json::to_value(forward)?)),
    };
    Ok(format!("{base_id}:{target_id}:{source}:{manual}"))
}

/// `computeDiff`: inputs 가 없으면 버전·DMS rename 을 읽는다 (캐시 miss 때만). 결과는 연결을 잡은 채 캐시에 넣는다
pub fn compute_diff(
    conn: &Connection,
    cache: &AppCache,
    base_id: i64,
    target_id: i64,
    inputs: Option<DiffInputs>,
) -> Result<Arc<DiffResponse>, ApiError> {
    let (forward, reverse) = manual_renames_for(conn, base_id, target_id)?;
    let migration = match &inputs {
        Some(inputs) => inputs.migration,
        None => ref_for(conn, base_id, target_id)?,
    };
    let key = cache_key(
        (base_id, target_id),
        migration,
        &forward,
        reverse.as_deref(),
    )?;
    if let Some(cached) = cache.diff.get(&key) {
        return Ok(cached);
    }
    let DiffInputs {
        base, target, dms, ..
    } = match inputs {
        Some(inputs) => inputs,
        None => inputs_with(conn, cache, base_id, target_id, migration)?,
    };
    let renames = match &reverse {
        Some(reverse) => {
            let applied = forward_applied(conn, cache, target_id, base_id)?;
            reversed_renames(&dms, reverse, &applied)
        }
        None => merge_renames(&dms, &forward, false),
    };
    let diff = AnyDiff::of(&base.model, &target.model, &renames)?;
    let stale_models = stale_models_of(&base.detail, &target.detail);
    let generated = diff.statements()?;
    let statements = match hold_reason(&stale_models) {
        Some(reason) => hold_all_statements(generated, &reason, STALE_NOTE),
        None => generated,
    };
    let ddl = render_ddl(&statements, diff.partial());
    let result = Arc::new(DiffResponse {
        base: base.detail.version,
        target: target.detail.version,
        base_model: base.detail.model,
        target_model: target.detail.model,
        diff,
        statements,
        ddl,
        renames,
        stale_models,
    });
    cache.diff.set(key, Arc::clone(&result));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(kind: RenameKind, table: Option<&str>, from: &str, to: &str) -> RenameMapping {
        RenameMapping {
            kind,
            table: table.map(str::to_owned),
            from: from.into(),
            to: to.into(),
            allow_overlap: None,
            extra: Map::new(),
        }
    }

    /// 수동 테이블 rename 이 DMS 테이블 대응을 덮으면 DMS 컬럼 매핑의 table 이 옮겨지고, 갈 곳이 없으면 빠진다
    #[test]
    fn retarget_moves_or_drops_dms_column_mappings() {
        let dms = [
            mapping(RenameKind::Table, None, "members", "member"),
            mapping(RenameKind::Column, Some("member"), "nick", "nickname"),
            mapping(RenameKind::Column, Some("orders"), "a", "b"),
        ];
        let manual = [
            mapping(RenameKind::Table, None, "members", "customer"),
            mapping(RenameKind::Table, None, "x", "orders"),
        ];
        let out = retarget_dms(&dms, &manual);
        assert_eq!(
            out,
            [
                mapping(RenameKind::Table, None, "members", "member"),
                mapping(RenameKind::Column, Some("customer"), "nick", "nickname"),
            ]
        );
        // 수동 테이블 rename 이 없으면 그대로다
        assert_eq!(retarget_dms(&dms, &[]), dms);
    }

    /// 뒤집은 column 의 table 은 뒤집은 수동 테이블 rename, 없으면 역방향 DMS 테이블 rename 의 이름이다
    #[test]
    fn invert_uses_manual_then_reverse_dms_table_names() {
        let renames = [
            mapping(RenameKind::Table, None, "members", "member"),
            mapping(RenameKind::Column, Some("member"), "nick", "nickname"),
            mapping(RenameKind::Column, Some("orders"), "a", "b"),
        ];
        let reverse_dms = [mapping(RenameKind::Table, None, "orders", "tb_order")];
        assert_eq!(
            invert_renames(&renames, &reverse_dms),
            [
                mapping(RenameKind::Table, None, "member", "members"),
                mapping(RenameKind::Column, Some("members"), "nickname", "nick"),
                mapping(RenameKind::Column, Some("tb_order"), "b", "a"),
            ]
        );
    }

    /// 보류 사유는 첫 stale 버전의 사유와 모든 stale 버전 번호다
    #[test]
    fn hold_reason_lists_all_stale_version_numbers() {
        let stale = |side, version_no| StaleModel {
            side,
            version_id: version_no,
            version_no,
            reason: format!("사유{version_no}"),
        };
        assert_eq!(hold_reason(&[]), None);
        assert_eq!(
            hold_reason(&[stale("base", 3), stale("target", 5)]).as_deref(),
            Some("사유3 (v3·v5)")
        );
    }
}
