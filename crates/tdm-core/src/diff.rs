//! diff.ts: 두 스키마 모델의 차이 계산. unknown 목록의 속성은 비교하지 않고 skipped 에 기록한다.
//! 입력 객체를 싣는 자리(`from`·`to`·`mapping`)는 같은 값의 사본이다 (판정 1·6, 조사 §1.3·§1.4: 소비자는 동일성에 기대지 않는다)
use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::api::{read_arg, to_json};
use crate::auto_name::renamed_fk_names;
use crate::completeness::target_evidence;
use crate::error::CoreError;
use crate::fk_retype::with_retyped_foreign_keys;
use crate::js::cmp_utf16;
use crate::manual_review::{ManualTable, find_manual_tables};
use crate::model::{
    Check, Column, Fidelity, ForeignKey, Index, IndexPart, Partitioning, Routine, RoutineKind,
    SchemaEvidence, SchemaModel, Table, View,
};
use crate::print::print_table;
use crate::rename_check::{IgnoredRename, conflicting_renames, find_ignored_renames};

mod candidates;
mod fields;
mod matching;
mod views_routines;

use candidates::find_rename_candidates;
pub(crate) use candidates::{candidate, pair_candidates};
use fields::{
    FK_FIELDS, check_changes, column_fields, field_diff, fk_equal, index_fields, option_changes,
    partition_change, with_implied_charset,
};
pub(crate) use matching::{Matched, Matching, Named, match_by_name};
use views_routines::{diff_routines, diff_views};

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    let arg = |i: usize| args.get(i).unwrap_or(&Value::Null);
    match name {
        "routineNameKey" => {
            Some(read_arg::<String>(name, arg(0)).map(|n| Value::String(routine_name_key(&n))))
        }
        "diffSchemas" => Some(diff_schemas_call(name, arg(0), arg(1), arg(2))),
        _ => None,
    }
}

/// renames 는 생략하거나 null 이면 TS 기본값 [] 이다
fn diff_schemas_call(
    name: &str,
    base: &Value,
    target: &Value,
    renames: &Value,
) -> Result<Value, CoreError> {
    let base: SchemaModel = read_arg(name, base)?;
    let target: SchemaModel = read_arg(name, target)?;
    let renames: Option<Vec<RenameMapping>> = read_arg(name, renames)?;
    to_json(
        name,
        &diff_schemas(&base, &target, &renames.unwrap_or_default()),
    )
}

/// MySQL 루틴 이름은 대소문자를 구분하지 않는다. 저장소·화면도 이 키로 같은 루틴을 찾는다 (JS toLowerCase 와 같다)
pub fn routine_name_key(name: &str) -> String {
    name.to_lowercase()
}

/// `ViewDiff.op`·`RoutineDiff.op` 은 TS 에서 `'add'|'drop'|'modify'` 로 좁지만 같은 표기라 이 타입을 쓴다
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Add,
    Drop,
    Modify,
    Rename,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change<T> {
    pub op: Op,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<T>,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionChange {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// `TableDiff.partition`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartitionChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Partitioning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Partitioning>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDiff {
    pub op: Op,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Table>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Table>,
    pub columns: Vec<Change<Column>>,
    /// 위치가 바뀐 컬럼 (TARGET 이름)
    pub moved: Vec<String>,
    pub indexes: Vec<Change<Index>>,
    pub foreign_keys: Vec<Change<ForeignKey>>,
    pub checks: Vec<Change<Check>>,
    pub options: Vec<OptionChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partition: Option<PartitionChange>,
    /// partial 출처라 비교하지 못한 속성 ('column.charset' 등)
    pub skipped: Vec<String>,
    /// 파싱 실패 객체의 원문이 달라졌음
    pub unparsed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewDiff {
    pub op: Op,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<View>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<View>,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutineDiff {
    pub op: Op,
    pub kind: RoutineKind,
    /// TARGET 표기 (drop 은 BASE 표기)
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Routine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Routine>,
    pub fields: Vec<String>,
}

/// `RenameMapping.kind`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenameKind {
    Table,
    Column,
    Index,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameMapping {
    pub kind: RenameKind,
    /// column·index: TARGET 테이블명
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    pub from: String,
    pub to: String,
    /// column 전용: 겹치는 같은 이름 컬럼이 따로 삭제·추가됨이 확인된 rename
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_overlap: Option<bool>,
    /// 판정 6: 모르는 키(서버가 붙이는 `source`·`reversed` 등)를 그대로 지킨다. `ignoredRenames[].mapping` 으로 나간다
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiff {
    pub tables: Vec<TableDiff>,
    pub views: Vec<ViewDiff>,
    pub rename_candidates: Vec<RenameMapping>,
    /// 적용하지 못한 rename 매핑과 이유
    pub ignored_renames: Vec<IgnoredRename>,
    pub partial: bool,
    pub routines: Vec<RoutineDiff>,
    /// 한쪽이라도 MD 출처라 루틴을 비교하지 않음
    pub routines_unknown: bool,
    /// BASE·TARGET 의 모든 테이블·뷰 이름
    pub object_names: Vec<String>,
    pub manual_tables: Vec<ManualTable>,
    /// BASE·TARGET 스키마 이름. 옛 JSON 에는 없다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_names: Option<Vec<String>>,
    /// TARGET 완전성 증거. 옛 JSON 에는 없다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_evidence: Option<SchemaEvidence>,
}

/// 뷰 본문의 한정자 중 로컬로 보는 스키마 이름 (schemaNames). 스키마 이름을 모르면 None — 한정자를 보지 않는다(로컬로 본다)
pub fn local_schemas(diff: &SchemaDiff) -> Option<HashSet<String>> {
    diff.schema_names
        .as_ref()
        .filter(|names| !names.is_empty())
        .map(|names| names.iter().cloned().collect())
}

/// JS 참인 문자열인가 (없음·빈 문자열은 거짓): `if (t.parseError)`·`if (!d.oldName)` 같은 판정
pub(crate) fn has_text(value: &Option<String>) -> bool {
    value.as_ref().is_some_and(|v| !v.is_empty())
}

/// 기본 sort() 순서(UTF-16 코드 단위)로 정렬한 목록. cmp_utf16 은 전순서다 (판정 9)
pub(crate) fn sorted_utf16<S: AsRef<str>>(mut items: Vec<S>) -> Vec<S> {
    items.sort_by(|a, b| cmp_utf16(a.as_ref(), b.as_ref()));
    items
}

/// 비교용 표식: 삭제되는 BASE 컬럼 이름 앞에 붙여 TARGET 의 같은 이름 컬럼과 다르게 만든다 (식별자에 나올 수 없는 문자)
const DROPPED_MARK: &str = "\u{0}dropped:";
pub fn diff_schemas(
    base: &SchemaModel,
    target: &SchemaModel,
    renames: &[RenameMapping],
) -> SchemaDiff {
    // 매핑 충돌(다대일·일대다)은 어느 것도 적용하지 않는다 — ignoredRenames 에 '매핑 충돌' 로 남고 DDL 가드가 관련 테이블을 막는다.
    // TS 는 충돌 매핑을 객체 Set 으로 가린다. 판정은 내용만 보므로 배열 위치로 가린다
    let conflicts = conflicting_renames(renames);
    let usable: Vec<RenameMapping> = renames
        .iter()
        .zip(&conflicts)
        .filter(|(_, conflict)| !**conflict)
        .map(|(r, _)| r.clone())
        .collect();
    let tables = diff_tables(&base.tables, &target.tables, &usable);
    let models = [base, target];
    let objects: Vec<(&str, Fidelity)> = models
        .iter()
        .flat_map(|m| m.tables.iter().map(|t| (t.name.as_str(), t.fidelity)))
        .chain(
            models
                .iter()
                .flat_map(|m| m.views.iter().map(|v| (v.name.as_str(), v.fidelity))),
        )
        .collect();
    let routines_unknown =
        base.routines_unknown == Some(true) || target.routines_unknown == Some(true);
    let object_names: IndexSet<&str> = objects.iter().map(|(name, _)| *name).collect();
    let schema_names: IndexSet<&str> = [base.name.as_str(), target.name.as_str()]
        .into_iter()
        .filter(|n| !n.is_empty())
        .collect();
    SchemaDiff {
        views: diff_views(&base.views, &target.views),
        rename_candidates: find_rename_candidates(&tables),
        ignored_renames: find_ignored_renames(base, target, &tables, renames),
        partial: objects.iter().any(|(_, f)| *f == Fidelity::Partial),
        routines: if routines_unknown {
            vec![]
        } else {
            diff_routines(&base.routines, &target.routines)
        },
        routines_unknown,
        object_names: object_names.into_iter().map(str::to_owned).collect(),
        manual_tables: find_manual_tables(base, target, &tables),
        schema_names: Some(schema_names.into_iter().map(str::to_owned).collect()),
        target_evidence: Some(target_evidence(target)),
        tables,
    }
}

/// 적용된 rename (BASE 이름 → TARGET 이름). InnoDB 는 RENAME TABLE·RENAME/CHANGE COLUMN 때 다른 테이블 FK 의
/// 참조 테이블·참조 컬럼도 따라 옮기므로, FK 는 BASE 참조에 이 rename 을 적용한 값으로 TARGET 과 비교한다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppliedRenames {
    pub tables: HashMap<String, String>,
    /// BASE 테이블명 → (BASE 컬럼명 → TARGET 컬럼명)
    pub columns: HashMap<String, HashMap<String, String>>,
}

fn diff_tables(base: &[Table], target: &[Table], renames: &[RenameMapping]) -> Vec<TableDiff> {
    let table_map = mapping_of(renames, RenameKind::Table, None);
    let no_overlap = HashSet::new();
    let pairs = match_by_name(base, target, &table_map, &no_overlap, |_, _| vec![]).pairs;
    let applied = AppliedRenames {
        tables: pairs
            .iter()
            .filter(|(b, t)| b.name != t.name)
            .map(|(b, t)| (b.name.clone(), t.name.clone()))
            .collect(),
        columns: pairs
            .iter()
            .map(|(b, t)| (b.name.clone(), applied_column_renames(b, t, renames)))
            .collect(),
    };
    // 묶인 컬럼 타입이 바뀌는 FK 는 다른 테이블의 컬럼 변경을 봐야 알 수 있어, 짝지은 테이블 diff 를 모두 만든 뒤 더한다.
    // 같은 TARGET 이름의 짝이 여럿이면 TS Map 처럼 처음 자리에 마지막 값이 남는다 (IndexMap)
    let details = with_retyped_foreign_keys(
        pairs
            .iter()
            .map(|(b, t)| (t.name.clone(), diff_table(b, t, renames, Some(&applied))))
            .collect(),
    );
    let changes = match_by_name(base, target, &table_map, &no_overlap, |_, t| {
        if details.get(&t.name).is_some_and(has_changes) {
            vec!["definition".to_owned()]
        } else {
            vec![]
        }
    })
    .changes;
    changes
        .into_iter()
        .map(|c| table_change(&c, &details))
        .collect()
}

/// 짝짓기 결과를 출력할 테이블 diff 로: drop·add 는 빈 diff, 짝지은 것은 미리 만든 diff 에 op·oldName 을 얹는다
fn table_change(c: &Matched<'_, Table>, details: &IndexMap<String, TableDiff>) -> TableDiff {
    let name = c.name();
    match (c.op, details.get(name)) {
        (Op::Modify | Op::Rename, Some(d)) => TableDiff {
            op: c.op,
            old_name: c.old_name(),
            ..d.clone()
        },
        (op, _) => TableDiff {
            old_name: c.old_name(),
            ..empty_diff(op, name, c.from.cloned(), c.to.cloned())
        },
    }
}

/// 컬럼 짝짓기 (rename 매핑 우선). diff_table 과 적용된 컬럼 rename 계산이 함께 쓴다
fn match_columns<'a>(
    b: &'a Table,
    t: &'a Table,
    renames: &[RenameMapping],
    fields: impl FnMut(&Column, &Column) -> Vec<String>,
) -> Matching<'a, Column> {
    let mapping = mapping_of(renames, RenameKind::Column, Some(&t.name));
    match_by_name(
        &b.columns,
        &t.columns,
        &mapping,
        &overlap_of(renames, &t.name),
        fields,
    )
}

fn applied_column_renames(
    b: &Table,
    t: &Table,
    renames: &[RenameMapping],
) -> HashMap<String, String> {
    renamed_pairs(&match_columns(b, t, renames, |_, _| vec![]).changes)
}

/// 적용된 rename 의 BASE 이름 → TARGET 이름. 같은 BASE 이름이면 TS Map 처럼 마지막 것이 남는다
fn renamed_pairs<T: Named>(changes: &[Matched<'_, T>]) -> HashMap<String, String> {
    changes
        .iter()
        .filter(|c| c.op == Op::Rename)
        .filter_map(|c| Some((c.from?.name().to_owned(), c.to?.name().to_owned())))
        .collect()
}

/// BASE FK 의 참조를 rename 적용 후 값으로 바꾼 사본. 다른 스키마를 가리키는 FK 는 그대로 둔다
fn renamed_reference(fk: &ForeignKey, applied: &AppliedRenames) -> ForeignKey {
    if fk.ref_schema.is_some() {
        return fk.clone();
    }
    let columns = applied.columns.get(&fk.ref_table);
    ForeignKey {
        ref_table: applied
            .tables
            .get(&fk.ref_table)
            .unwrap_or(&fk.ref_table)
            .clone(),
        ref_columns: fk
            .ref_columns
            .iter()
            .map(|c| columns.and_then(|m| m.get(c)).unwrap_or(c).clone())
            .collect(),
        ..fk.clone()
    }
}

/// 단독 호출(context 없음)이면 이 테이블 자신의 rename 만 안다 (자기 참조 FK)
fn own_renames(b: &Table, t: &Table, columns: &HashMap<String, String>) -> AppliedRenames {
    let tables = if b.name == t.name {
        HashMap::new()
    } else {
        HashMap::from([(b.name.clone(), t.name.clone())])
    };
    AppliedRenames {
        tables,
        columns: HashMap::from([(b.name.clone(), columns.clone())]),
    }
}

/// 키 파트의 컬럼 이름을 바꾼 인덱스 사본 (비교용)
fn renamed_parts(i: &Index, rename: impl Fn(&str) -> String) -> Index {
    let parts = i
        .parts
        .iter()
        .map(|p| IndexPart {
            column: p.column.as_deref().map(&rename),
            ..p.clone()
        })
        .collect();
    Index { parts, ..i.clone() }
}

pub fn diff_table(
    b: &Table,
    t: &Table,
    renames: &[RenameMapping],
    context: Option<&AppliedRenames>,
) -> TableDiff {
    let base = empty_diff(Op::Modify, &t.name, Some(b.clone()), Some(t.clone()));
    if has_text(&b.parse_error) || has_text(&t.parse_error) {
        return TableDiff {
            unparsed: print_table(b, true) != print_table(t, true),
            ..base
        };
    }
    let mut skipped = HashSet::new();
    let columns = match_columns(b, t, renames, |x, y| {
        column_fields(
            &with_implied_charset(x),
            &with_implied_charset(y),
            &mut skipped,
        )
    });
    let base_order: Vec<&str> = columns.pairs.iter().map(|(_, y)| y.name.as_str()).collect();
    let in_base: HashSet<&str> = base_order.iter().copied().collect();
    let target_order: Vec<&str> = t
        .columns
        .iter()
        .map(|c| c.name.as_str())
        .filter(|n| in_base.contains(n))
        .collect();
    let keep = lcs(&base_order, &target_order);
    // RENAME/CHANGE COLUMN 은 인덱스·FK 의 컬럼 참조를 자동 갱신하므로, 적용된 rename 을 BASE 사본에 반영해 비교한다
    let applied = renamed_pairs(&columns.changes);
    // 삭제되는 BASE 컬럼은 같은 이름으로 들어오는 다른 컬럼(x→y, 기존 y 삭제)과 구별한다. MySQL 은 그 컬럼을 쓰던 인덱스를
    // 지우거나 줄이므로, 그 컬럼을 참조하던 인덱스·FK·CHECK 는 TARGET 과 같아 보여도 다시 만든다
    let dropped: HashSet<&str> = columns
        .changes
        .iter()
        .filter(|c| c.op == Op::Drop)
        .map(|c| c.name())
        .collect();
    let rename_col = |n: &str| {
        if dropped.contains(n) {
            format!("{DROPPED_MARK}{n}")
        } else {
            applied.get(n).map_or(n, String::as_str).to_owned()
        }
    };
    let own;
    let refs = match context {
        Some(refs) => refs,
        None => {
            own = own_renames(b, t, &applied);
            &own
        }
    };
    let index_map = mapping_of(renames, RenameKind::Index, Some(&t.name));
    let indexes = match_by_name(
        &b.indexes,
        &t.indexes,
        &index_map,
        &HashSet::new(),
        |x, y| index_fields(&renamed_parts(x, rename_col), y, &mut skipped),
    );
    let fk_names = renamed_fk_names(&b.foreign_keys, &b.name, &t.name);
    let base_fks: Vec<ForeignKey> = b
        .foreign_keys
        .iter()
        .zip(fk_names)
        .map(|(f, name)| ForeignKey { name, ..f.clone() })
        .collect();
    let foreign_keys = match_by_name(
        &base_fks,
        &t.foreign_keys,
        &HashMap::new(),
        &HashSet::new(),
        |x, y| {
            let compared = ForeignKey {
                columns: x.columns.iter().map(|c| rename_col(c)).collect(),
                ..renamed_reference(x, refs)
            };
            field_diff(&compared, y, &FK_FIELDS, &mut skipped, "fk.", fk_equal)
        },
    );
    let checks = check_changes(b, t, &mut skipped, &dropped);
    let options = option_changes(b, t, &mut skipped);
    let partition = partition_change(b, t, &mut skipped);
    TableDiff {
        columns: columns.into_changes(),
        moved: target_order
            .iter()
            .filter(|n| !keep.contains(*n))
            .map(|n| (*n).to_owned())
            .collect(),
        indexes: indexes.into_changes(),
        foreign_keys: foreign_keys.into_changes(),
        checks,
        options,
        partition,
        skipped: sorted_utf16(skipped.into_iter().collect()),
        ..base
    }
}

fn empty_diff(op: Op, name: &str, from: Option<Table>, to: Option<Table>) -> TableDiff {
    TableDiff {
        op,
        name: name.to_owned(),
        old_name: None,
        from,
        to,
        columns: vec![],
        moved: vec![],
        indexes: vec![],
        foreign_keys: vec![],
        checks: vec![],
        options: vec![],
        partition: None,
        skipped: vec![],
        unparsed: false,
    }
}

fn has_changes(d: &TableDiff) -> bool {
    d.unparsed
        || !d.columns.is_empty()
        || !d.moved.is_empty()
        || !d.indexes.is_empty()
        || !d.foreign_keys.is_empty()
        || !d.checks.is_empty()
        || !d.options.is_empty()
        || d.partition.is_some()
}

/// 같은 원본의 매핑이 여러 개면 처음 것만 쓴다 (목적지가 다른 매핑은 diff_schemas 가 매핑 충돌로 먼저 뺀다 — 남는 것은 똑같은 매핑의 반복)
pub(crate) fn mapping_of<'r>(
    renames: &'r [RenameMapping],
    kind: RenameKind,
    table: Option<&str>,
) -> HashMap<&'r str, &'r str> {
    let mut out = HashMap::new();
    let in_scope =
        |r: &&RenameMapping| r.kind == kind && table.is_none_or(|t| r.table.as_deref() == Some(t));
    for r in renames.iter().filter(in_scope) {
        out.entry(r.from.as_str()).or_insert(r.to.as_str());
    }
    out
}

/// 이름 겹침을 허용한 컬럼 rename 의 원본 이름 (TARGET 테이블 기준)
pub(crate) fn overlap_of<'r>(renames: &'r [RenameMapping], table: &str) -> HashSet<&'r str> {
    renames
        .iter()
        .filter(|r| {
            r.kind == RenameKind::Column
                && r.table.as_deref() == Some(table)
                && r.allow_overlap == Some(true)
        })
        .map(|r| r.from.as_str())
        .collect()
}

/// 최장 공통 부분 수열에 든 이름 (TS Set: 같은 이름은 한 번, 처음 넣은 순서). 동점이면 a 쪽을 넘긴다 (`dp[i+1][j] >= dp[i][j+1]`)
pub fn lcs<'a>(a: &[&'a str], b: &[&str]) -> IndexSet<&'a str> {
    let width = b.len() + 1;
    let at = |dp: &[u32], i: usize, j: usize| dp.get(i * width + j).copied().unwrap_or(0);
    let mut dp = vec![0u32; (a.len() + 1) * width];
    for (i, x) in a.iter().enumerate().rev() {
        for (j, y) in b.iter().enumerate().rev() {
            let value = if x == y {
                at(&dp, i + 1, j + 1) + 1
            } else {
                at(&dp, i + 1, j).max(at(&dp, i, j + 1))
            };
            if let Some(cell) = dp.get_mut(i * width + j) {
                *cell = value;
            }
        }
    }
    let mut out = IndexSet::new();
    let (mut i, mut j) = (0, 0);
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        if x == y {
            out.insert(*x);
            i += 1;
            j += 1;
        } else if at(&dp, i + 1, j) >= at(&dp, i, j + 1) {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// 테스트 도우미(모델 만들기·값 비교)는 charset_ddl·fk_retype·manual_review 테스트도 쓴다
#[cfg(test)]
pub(crate) mod tests;
