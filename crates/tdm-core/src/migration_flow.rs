//! migration-flow.ts: DMS 전환 매핑 + As-Is/To-Be 모델 → 전환 표(테이블·컬럼 대응과 상태)와 diff 용 rename 매핑.
//! TS 가 입력 모델 객체의 동일성을 키로 쓰는 Map·Set 은 배열 위치로 바꾼다 (같은 이름이 여럿이어도 TS 와 같은 결과)
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::api::{read_arg, to_json};
use crate::diff::{RenameKind, RenameMapping};
use crate::dms_mapping::{
    DmsColumnRename, DmsMapping, DmsRemovedColumn, DmsTableRename, compile_selection,
};
use crate::error::CoreError;
use crate::model::{Column, SchemaModel, Table};

/// conflict: 서로 다른 As-Is 원본이 같은 To-Be 목적지로 간다 (검증 완료가 아니다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TableFlowStatus {
    Ok,
    Conflict,
    MissingTarget,
    MissingSource,
    Excluded,
    UnmappedTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColumnFlowStatus {
    Renamed,
    Same,
    Conflict,
    Removed,
    Added,
    Dropped,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnFlow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_be: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_is_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_be_type: Option<String>,
    pub status: ColumnFlowStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableFlow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_be: Option<String>,
    pub status: TableFlowStatus,
    /// 테이블 rename 룰이 적용됨
    pub renamed: bool,
    pub columns: Vec<ColumnFlow>,
}

/// `Record<TableFlowStatus, number>`: 상태마다 테이블 수
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct TableFlowCounts {
    pub ok: f64,
    pub conflict: f64,
    pub missing_target: f64,
    pub missing_source: f64,
    pub excluded: f64,
    pub unmapped_target: f64,
}

/// `Record<ColumnFlowStatus, number>`: 상태마다 컬럼 수
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnFlowCounts {
    pub renamed: f64,
    pub same: f64,
    pub conflict: f64,
    pub removed: f64,
    pub added: f64,
    pub dropped: f64,
    pub missing: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationFlowTotals {
    pub tables: TableFlowCounts,
    pub columns: ColumnFlowCounts,
    /// 전환 대상 테이블 (ok + conflict + missing-target + missing-source)
    pub in_scope: f64,
    /// ok 이면서 컬럼 missing·conflict 가 없는 테이블
    pub verified: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationFlow {
    pub from_schema: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_schema: Option<String>,
    pub tables: Vec<TableFlow>,
    pub totals: MigrationFlowTotals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenameDirection {
    Forward,
    Reverse,
}

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "buildMigrationFlow" => Some(build_migration_flow_call(name, args)),
        "flowRenameMappings" => Some(flow_rename_mappings_call(name, args)),
        _ => None,
    }
}

fn arg(args: &[Value], i: usize) -> &Value {
    args.get(i).unwrap_or(&Value::Null)
}

fn build_migration_flow_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let base: SchemaModel = read_arg(name, arg(args, 0))?;
    let target: SchemaModel = read_arg(name, arg(args, 1))?;
    let mapping: DmsMapping = read_arg(name, arg(args, 2))?;
    to_json(name, &build_migration_flow(&base, &target, &mapping))
}

fn flow_rename_mappings_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let flow: MigrationFlow = read_arg(name, arg(args, 0))?;
    // 선택 인자: 없거나 null 이면 TS 기본값 'forward'
    let direction: Option<RenameDirection> = read_arg(name, arg(args, 1))?;
    to_json(
        name,
        &flow_rename_mappings(&flow, direction.unwrap_or(RenameDirection::Forward))?,
    )
}

/// 정확히 같은 이름을 먼저, 없으면 소문자로 찾는다 (같은 이름이 여럿이면 앞의 것). 찾은 것은 (배열 위치, 항목) 이다
struct NameIndex<'a, T> {
    exact: HashMap<&'a str, (usize, &'a T)>,
    folded: HashMap<String, (usize, &'a T)>,
}

impl<'a, T> NameIndex<'a, T> {
    fn new(items: &'a [T], name_of: impl Fn(&'a T) -> &'a str) -> Self {
        let mut exact = HashMap::new();
        let mut folded = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            let name = name_of(item);
            exact.entry(name).or_insert((i, item));
            folded.entry(name.to_lowercase()).or_insert((i, item));
        }
        Self { exact, folded }
    }

    fn get(&self, name: &str) -> Option<(usize, &'a T)> {
        self.exact
            .get(name)
            .or_else(|| self.folded.get(&name.to_lowercase()))
            .copied()
    }
}

/// 룰을 해석된 대상의 위치별로 묶는다 (룰 순서 유지, 대상이 없는 룰은 빠진다)
fn group_by<R>(rules: &[R], position_of: impl Fn(&R) -> Option<usize>) -> HashMap<usize, Vec<&R>> {
    let mut out: HashMap<usize, Vec<&R>> = HashMap::new();
    for r in rules {
        if let Some(position) = position_of(r) {
            out.entry(position).or_default().push(r);
        }
    }
    out
}

/// 한 번 만든 이름 해석·룰 묶음. 룰마다 테이블 목록을 다시 훑지 않도록 O(T+R) 로 만든다. 키는 As-Is 테이블 위치다
struct FlowIndex<'a> {
    base: NameIndex<'a, Table>,
    target: NameIndex<'a, Table>,
    table_rule: HashMap<usize, &'a DmsTableRename>,
    column_rules: HashMap<usize, Vec<&'a DmsColumnRename>>,
    removed_rules: HashMap<usize, Vec<&'a DmsRemovedColumn>>,
}

impl<'a> FlowIndex<'a> {
    fn new(base: &'a SchemaModel, target: &'a SchemaModel, mapping: &'a DmsMapping) -> Self {
        let base_index = NameIndex::new(&base.tables, |t| t.name.as_str());
        let resolve = |name: &str| base_index.get(name).map(|(i, _)| i);
        // 같은 As-Is 테이블로 풀리는 테이블 rename 이 여럿이면 첫 룰
        let table_rule = group_by(&mapping.tables, |r| resolve(&r.from))
            .into_iter()
            .filter_map(|(i, rules)| rules.first().map(|r| (i, *r)))
            .collect();
        let column_rules = group_by(&mapping.columns, |r| resolve(&r.table));
        let removed_rules = group_by(&mapping.removed_columns, |r| resolve(&r.table));
        Self {
            base: base_index,
            target: NameIndex::new(&target.tables, |t| t.name.as_str()),
            table_rule,
            column_rules,
            removed_rules,
        }
    }
}

/// 같은 목적지(대소문자 무시)로 이어진 짝 맞은 행이 둘 이상이면 conflict 로 바꾼다
trait FlowRow: Sized {
    /// 짝이 맞은 행(테이블 ok, 컬럼 renamed·same)의 목적지
    fn paired_to_be(&self) -> Option<&str>;
    fn into_conflict(self) -> Self;
}

impl FlowRow for TableFlow {
    fn paired_to_be(&self) -> Option<&str> {
        self.to_be
            .as_deref()
            .filter(|_| self.status == TableFlowStatus::Ok)
    }
    fn into_conflict(self) -> Self {
        Self {
            status: TableFlowStatus::Conflict,
            ..self
        }
    }
}

impl FlowRow for ColumnFlow {
    fn paired_to_be(&self) -> Option<&str> {
        let is_paired = matches!(
            self.status,
            ColumnFlowStatus::Renamed | ColumnFlowStatus::Same
        );
        self.to_be.as_deref().filter(|_| is_paired)
    }
    fn into_conflict(self) -> Self {
        Self {
            status: ColumnFlowStatus::Conflict,
            ..self
        }
    }
}

fn mark_conflicts<R: FlowRow>(rows: Vec<R>) -> Vec<R> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for to_be in rows.iter().filter_map(R::paired_to_be) {
        *counts.entry(to_be.to_lowercase()).or_default() += 1;
    }
    rows.into_iter()
        .map(|r| {
            let is_conflict = r
                .paired_to_be()
                .is_some_and(|t| counts.get(&t.to_lowercase()).is_some_and(|&n| n > 1));
            if is_conflict { r.into_conflict() } else { r }
        })
        .collect()
}

/// 컬럼 목록이 없는 테이블 행 (excluded·missing-target·missing-source·unmapped-target)
fn bare_row(as_is: Option<&str>, to_be: Option<&str>, status: TableFlowStatus) -> TableFlow {
    TableFlow {
        as_is: as_is.map(str::to_owned),
        to_be: to_be.map(str::to_owned),
        status,
        renamed: false,
        columns: Vec::new(),
    }
}

pub fn build_migration_flow(
    base: &SchemaModel,
    target: &SchemaModel,
    mapping: &DmsMapping,
) -> MigrationFlow {
    let index = FlowIndex::new(base, target, mapping);
    let is_selected = compile_selection(mapping);
    // 짝이 된 TARGET 테이블의 위치
    let mut consumed = HashSet::new();
    let table_rows = base
        .tables
        .iter()
        .enumerate()
        .map(|(i, t)| table_row(i, t, is_selected(&t.name), &index, &mut consumed))
        .collect();
    let mut rows = mark_conflicts(table_rows);
    rows.extend(missing_source_rows(&index, mapping, &mut consumed));
    for (j, t) in target.tables.iter().enumerate() {
        if !consumed.contains(&j) {
            rows.push(bare_row(
                None,
                Some(&t.name),
                TableFlowStatus::UnmappedTarget,
            ));
        }
    }
    MigrationFlow {
        from_schema: mapping.from_schema.clone(),
        // TS 의 참·거짓 판정: 빈 문자열이면 키가 없다
        to_schema: mapping.to_schema.clone().filter(|s| !s.is_empty()),
        totals: totals_of(&rows),
        tables: rows,
    }
}

fn table_row(
    position: usize,
    as_is: &Table,
    is_selected: bool,
    index: &FlowIndex,
    consumed: &mut HashSet<usize>,
) -> TableFlow {
    if !is_selected {
        return bare_row(Some(&as_is.name), None, TableFlowStatus::Excluded);
    }
    let rule = index.table_rule.get(&position).copied();
    let Some((j, to_be)) = index.target.get(rule.map_or(&as_is.name, |r| &r.to)) else {
        return bare_row(
            Some(&as_is.name),
            rule.map(|r| r.to.as_str()),
            TableFlowStatus::MissingTarget,
        );
    };
    consumed.insert(j);
    let renames = index
        .column_rules
        .get(&position)
        .map_or(&[][..], Vec::as_slice);
    let removed = index
        .removed_rules
        .get(&position)
        .map_or(&[][..], Vec::as_slice);
    TableFlow {
        as_is: Some(as_is.name.clone()),
        to_be: Some(to_be.name.clone()),
        status: TableFlowStatus::Ok,
        renamed: rule.is_some(),
        columns: column_rows(as_is, to_be, renames, removed),
    }
}

/// 룰이 가리키는 As-Is 테이블이 모델에 없으면 missing-source 로 드러낸다 (와일드카드 selection 은 제외)
fn missing_source_rows(
    index: &FlowIndex,
    mapping: &DmsMapping,
    consumed: &mut HashSet<usize>,
) -> Vec<TableFlow> {
    let names = mapping
        .selection
        .include
        .iter()
        .filter(|p| !p.contains('%'))
        .chain(mapping.tables.iter().map(|r| &r.from))
        .chain(mapping.columns.iter().map(|r| &r.table))
        .chain(mapping.removed_columns.iter().map(|r| &r.table));
    let mut rename_to: HashMap<String, &str> = HashMap::new();
    for r in &mapping.tables {
        rename_to.entry(r.from.to_lowercase()).or_insert(&r.to);
    }
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for name in names {
        let key = name.to_lowercase();
        if seen.contains(&key) || index.base.get(name).is_some() {
            continue;
        }
        let to_be_name = rename_to.get(&key).copied().unwrap_or(name);
        let to_be = index.target.get(to_be_name);
        if let Some((j, _)) = to_be {
            consumed.insert(j);
        }
        let shown = to_be.map_or(to_be_name, |(_, t)| t.name.as_str());
        rows.push(bare_row(
            Some(name),
            Some(shown),
            TableFlowStatus::MissingSource,
        ));
        seen.insert(key);
    }
    rows
}

fn column(as_is: Option<&Column>, to_be: Option<&Column>, status: ColumnFlowStatus) -> ColumnFlow {
    ColumnFlow {
        as_is: as_is.map(|c| c.name.clone()),
        to_be: to_be.map(|c| c.name.clone()),
        as_is_type: as_is.map(|c| c.r#type.clone()),
        to_be_type: to_be.map(|c| c.r#type.clone()),
        status,
    }
}

/// 룰 이름만 있는 행 (모델에 없는 As-Is 컬럼을 가리키는 룰, 짝 없는 rename 의 목적지)
fn named(
    as_is: Option<&str>,
    to_be: Option<&str>,
    as_is_type: Option<&str>,
    status: ColumnFlowStatus,
) -> ColumnFlow {
    ColumnFlow {
        as_is: as_is.map(str::to_owned),
        to_be: to_be.map(str::to_owned),
        as_is_type: as_is_type.map(str::to_owned),
        to_be_type: None,
        status,
    }
}

/// As-Is 컬럼 하나의 행. 짝이 된 To-Be 컬럼의 위치를 used 에 넣는다
fn as_is_column_row(
    c: &Column,
    is_removed: bool,
    rule: Option<&DmsColumnRename>,
    resolve_to_be: &NameIndex<Column>,
    used: &mut HashSet<usize>,
) -> ColumnFlow {
    if is_removed {
        return column(Some(c), None, ColumnFlowStatus::Removed);
    }
    let Some((j, matched)) = resolve_to_be.get(rule.map_or(&c.name, |r| &r.to)) else {
        return match rule {
            Some(r) => named(
                Some(&c.name),
                Some(&r.to),
                Some(&c.r#type),
                ColumnFlowStatus::Missing,
            ),
            None => column(Some(c), None, ColumnFlowStatus::Dropped),
        };
    };
    used.insert(j);
    let is_renamed = rule.is_some() && matched.name != c.name;
    let status = if is_renamed {
        ColumnFlowStatus::Renamed
    } else {
        ColumnFlowStatus::Same
    };
    column(Some(c), Some(matched), status)
}

fn column_rows(
    as_is: &Table,
    to_be: &Table,
    renames: &[&DmsColumnRename],
    removed: &[&DmsRemovedColumn],
) -> Vec<ColumnFlow> {
    let resolve_as_is = NameIndex::new(&as_is.columns, |c| c.name.as_str());
    let resolve_to_be = NameIndex::new(&to_be.columns, |c| c.name.as_str());
    let position = |name: &str| resolve_as_is.get(name).map(|(i, _)| i);
    let rename_of = group_by(renames, |r| position(&r.from));
    let removed_set: HashSet<usize> = removed.iter().filter_map(|r| position(&r.column)).collect();
    // 짝이 된 To-Be 컬럼의 위치
    let mut used = HashSet::new();
    let mut rows: Vec<ColumnFlow> = as_is
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let rule = rename_of
                .get(&i)
                .and_then(|rules| rules.first())
                .map(|r| **r);
            as_is_column_row(c, removed_set.contains(&i), rule, &resolve_to_be, &mut used)
        })
        .collect();
    let unresolved_renames = renames.iter().filter(|r| position(&r.from).is_none());
    rows.extend(
        unresolved_renames
            .map(|r| named(Some(&r.from), Some(&r.to), None, ColumnFlowStatus::Missing)),
    );
    let unresolved_removed = removed.iter().filter(|r| position(&r.column).is_none());
    rows.extend(
        unresolved_removed.map(|r| named(Some(&r.column), None, None, ColumnFlowStatus::Missing)),
    );
    let added = to_be
        .columns
        .iter()
        .enumerate()
        .filter(|(j, _)| !used.contains(j));
    rows.extend(added.map(|(_, c)| column(None, Some(c), ColumnFlowStatus::Added)));
    mark_conflicts(rows)
}

fn totals_of(rows: &[TableFlow]) -> MigrationFlowTotals {
    let table_count = |status| rows.iter().filter(|r| r.status == status).count() as f64;
    let column_count = |status| {
        rows.iter()
            .flat_map(|r| &r.columns)
            .filter(|c| c.status == status)
            .count() as f64
    };
    let tables = TableFlowCounts {
        ok: table_count(TableFlowStatus::Ok),
        conflict: table_count(TableFlowStatus::Conflict),
        missing_target: table_count(TableFlowStatus::MissingTarget),
        missing_source: table_count(TableFlowStatus::MissingSource),
        excluded: table_count(TableFlowStatus::Excluded),
        unmapped_target: table_count(TableFlowStatus::UnmappedTarget),
    };
    let columns = ColumnFlowCounts {
        renamed: column_count(ColumnFlowStatus::Renamed),
        same: column_count(ColumnFlowStatus::Same),
        conflict: column_count(ColumnFlowStatus::Conflict),
        removed: column_count(ColumnFlowStatus::Removed),
        added: column_count(ColumnFlowStatus::Added),
        dropped: column_count(ColumnFlowStatus::Dropped),
        missing: column_count(ColumnFlowStatus::Missing),
    };
    let is_verified = |r: &&TableFlow| {
        r.status == TableFlowStatus::Ok
            && !r.columns.iter().any(|c| {
                matches!(
                    c.status,
                    ColumnFlowStatus::Missing | ColumnFlowStatus::Conflict
                )
            })
    };
    MigrationFlowTotals {
        in_scope: tables.ok + tables.conflict + tables.missing_target + tables.missing_source,
        verified: rows.iter().filter(is_verified).count() as f64,
        tables,
        columns,
    }
}

/// 전환 표에서 짝이 맞은 컬럼. overlap: 이름이 겹쳐도 되는 컬럼 rename — To-Be 이름이 지워질(remove-column) As-Is 컬럼과 같거나,
/// As-Is 이름이 To-Be 신규(added) 컬럼과 같다. 겹친 컬럼은 따로 DROP·ADD 되므로 rename 을 먼저 맞춰야 값이 맞는다
struct PairedColumn<'a> {
    as_is: &'a str,
    to_be: &'a str,
    overlap: bool,
}

/// 범위 밖: ok·conflict 행과 그 짝 맞은 컬럼은 buildMigrationFlow 가 늘 두 이름을 채운다 (TS 는 `!` 로 있다고 본다)
fn without_names() -> CoreError {
    CoreError::error(
        "core 인자 JSON 을 읽을 수 없습니다: flowRenameMappings: ok·conflict 행과 그 짝 맞은 컬럼에는 asIs·toBe 가 있어야 합니다",
    )
}

/// 충돌 컬럼도 넘긴다 — diff 가 매핑 충돌(x→z·y→z)·이름 충돌(같은 이름 z 가 있는데 x→z)로 판정해 그 테이블 문장을 막는다
fn paired_columns(columns: &[ColumnFlow]) -> Result<Vec<PairedColumn<'_>>, CoreError> {
    let lower_names =
        |status: ColumnFlowStatus, pick: fn(&ColumnFlow) -> Option<&String>| -> HashSet<String> {
            columns
                .iter()
                .filter(|c| c.status == status)
                .filter_map(pick)
                .map(|n| n.to_lowercase())
                .collect()
        };
    let removed = lower_names(ColumnFlowStatus::Removed, |c| c.as_is.as_ref());
    let added = lower_names(ColumnFlowStatus::Added, |c| c.to_be.as_ref());
    columns
        .iter()
        .filter(|c| {
            matches!(
                c.status,
                ColumnFlowStatus::Renamed | ColumnFlowStatus::Same | ColumnFlowStatus::Conflict
            )
        })
        .map(|c| {
            let (Some(as_is), Some(to_be)) = (c.as_is.as_deref(), c.to_be.as_deref()) else {
                return Err(without_names());
            };
            let overlap =
                removed.contains(&to_be.to_lowercase()) || added.contains(&as_is.to_lowercase());
            Ok(PairedColumn {
                as_is,
                to_be,
                overlap,
            })
        })
        .collect()
}

fn rename(
    kind: RenameKind,
    table: Option<&str>,
    from: &str,
    to: &str,
    allow_overlap: Option<bool>,
) -> RenameMapping {
    RenameMapping {
        kind,
        table: table.map(str::to_owned),
        from: from.to_owned(),
        to: to.to_owned(),
        allow_overlap,
        extra: Map::new(),
    }
}

/// 전환 표 → diff 용 rename 매핑. 이름은 모델의 실제 표기로 맞춘다.
/// forward(BASE = As-Is): As-Is → To-Be, 컬럼 매핑의 table 은 TARGET 인 To-Be 테이블명.
/// reverse(BASE = To-Be): To-Be → As-Is 로 뒤집고, 컬럼 매핑의 table 은 TARGET 인 As-Is 테이블명.
/// remove-column 은 역방향에선 ADD COLUMN 이 되므로 따로 넘기지 않고 diff 에 맡긴다. rename 대상이 지워질 컬럼과 겹치면 allowOverlap 을 붙인다.
/// 충돌(conflict) 테이블은 테이블 매핑만 넘긴다 (컬럼 매핑은 어느 원본의 것인지 정할 수 없다).
/// 전환 표는 대소문자를 무시해 같다고 보지만 diffSchemas 는 구분하므로, 표기만 달라도 rename 으로 넘겨 DROP+ADD 를 막는다
pub fn flow_rename_mappings(
    flow: &MigrationFlow,
    direction: RenameDirection,
) -> Result<Vec<RenameMapping>, CoreError> {
    let is_reverse = direction == RenameDirection::Reverse;
    let mut out = Vec::new();
    for row in flow
        .tables
        .iter()
        .filter(|r| matches!(r.status, TableFlowStatus::Ok | TableFlowStatus::Conflict))
    {
        let (Some(as_is), Some(to_be)) = (row.as_is.as_deref(), row.to_be.as_deref()) else {
            return Err(without_names());
        };
        let columns = if row.status == TableFlowStatus::Ok {
            paired_columns(&row.columns)?
        } else {
            Vec::new()
        };
        let (from, to) = if is_reverse {
            (to_be, as_is)
        } else {
            (as_is, to_be)
        };
        if from != to {
            out.push(rename(RenameKind::Table, None, from, to, None));
        }
        for c in columns.iter().filter(|c| c.as_is != c.to_be) {
            let (column_from, column_to) = if is_reverse {
                (c.to_be, c.as_is)
            } else {
                (c.as_is, c.to_be)
            };
            out.push(rename(
                RenameKind::Column,
                Some(to),
                column_from,
                column_to,
                c.overlap.then_some(true),
            ));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
