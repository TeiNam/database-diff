//! PostgreSQL 스키마 비교. 결과는 MySQL `SchemaDiff` 모양을 따라 요약·카드·트리 화면을 함께 쓴다.
//! 이름은 대소문자를 구분해 그대로 짝짓는다 — MySQL 의 소문자 키(루틴 키, rename 충돌 검사)를 쓰지 않는다.
//! `from`·`to` 는 BASE·TARGET 원본의 사본이고, rename 을 반영해 고친 BASE 글은 비교에만 쓴다
use serde::{Deserialize, Serialize};

use super::ddl::fk_target;
use super::evidence::pg_target_evidence;
use super::model::{
    PgColumn, PgConstraint, PgConstraintKind, PgDialect, PgExtension, PgIndex, PgPartition,
    PgRoutine, PgSchemaModel, PgSequence, PgTable, PgType, PgView,
};
use crate::diff::{
    Change, Named, Op, RenameKind, RenameMapping, candidate, has_text, pair_candidates,
};
use crate::model::SchemaEvidence;
use crate::rename_check::{
    IgnoredRename, MAPPING_CONFLICT, NO_TABLE, Scope, conflicting_renames_by, reason_of,
};

mod objects;
mod rewrite;
mod tables;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgSchemaDiff {
    pub dialect: PgDialect,
    /// TARGET 스키마 이름
    pub schema: String,
    pub tables: Vec<PgTableDiff>,
    /// 뷰와 MV
    pub views: Vec<Change<PgView>>,
    /// 바뀌지 않은 뷰·MV (TARGET 정의). 바뀌는 테이블·함수를 읽는 뷰를 DDL 이 지웠다가 다시 만들 때 쓴다 (변경이 아니다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unchanged_views: Vec<PgView>,
    /// 그대로인(diff 에 없는) 테이블의 FK 가운데 바뀌는 테이블을 참조하는 것 (TARGET 정의, 같은 스키마). DDL 이 바뀌거나
    /// 없어질 키를 참조하는 FK 를 먼저 지웠다가 다시 더할 때 쓴다 (§8.1-1, 변경이 아니다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referencing_foreign_keys: Vec<PgReferencingForeignKey>,
    /// 함수와 프로시저 (이름 `fname(identity 인자 타입)`)
    pub routines: Vec<Change<PgRoutine>>,
    pub sequences: Vec<Change<PgSequence>>,
    pub types: Vec<Change<PgType>>,
    pub extensions: Vec<Change<PgExtension>>,
    pub rename_candidates: Vec<RenameMapping>,
    /// 적용하지 못한 rename 매핑과 이유 (MySQL 과 같은 문구)
    pub ignored_renames: Vec<IgnoredRename>,
    pub target_evidence: SchemaEvidence,
}

/// 그대로인 테이블의 FK 하나
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgReferencingForeignKey {
    /// FK 가 있는 테이블 (TARGET 이름 — diff 에 없는 테이블이라 BASE 이름과 같다)
    pub table: String,
    pub constraint: PgConstraint,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgTableDiff {
    pub op: Op,
    /// TARGET 이름 (drop 은 BASE 이름)
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<PgTable>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<PgTable>,
    /// 테이블 수준에서 바뀐 것: `comment`·`partitionBy`·`relkind`·`server`·`options`, 원문이 다르면 `rawDdl`
    pub fields: Vec<String>,
    pub columns: Vec<Change<PgColumn>>,
    pub constraints: Vec<Change<PgConstraint>>,
    /// 하위 파티션의 인덱스를 포함한다
    pub indexes: Vec<Change<PgIndex>>,
    pub partitions: Vec<Change<PgPartition>>,
}

macro_rules! named {
    ($($t:ty),*) => {
        $(impl Named for $t {
            fn name(&self) -> &str {
                &self.name
            }
        })*
    };
}

named!(
    PgTable,
    PgColumn,
    PgConstraint,
    PgIndex,
    PgPartition,
    PgView,
    PgRoutine,
    PgSequence,
    PgType,
    PgExtension
);

pub fn diff_pg_schemas(
    base: &PgSchemaModel,
    target: &PgSchemaModel,
    renames: &[RenameMapping],
) -> PgSchemaDiff {
    // 매핑 충돌(다대일·일대다)은 어느 것도 적용하지 않는다 (MySQL 과 같다). 이름은 접지 않고 견준다
    let conflicts = conflicting_renames_by(renames, str::to_owned);
    let usable: Vec<RenameMapping> = (renames.iter().zip(&conflicts))
        .filter(|(_, conflict)| !**conflict)
        .map(|(r, _)| r.clone())
        .collect();
    let (tables, applied) = tables::diff_tables(base, target, &usable);
    let views = objects::diff_views(&base.views, &target.views);
    PgSchemaDiff {
        dialect: PgDialect::Postgresql,
        schema: target.name.clone(),
        unchanged_views: unchanged_views(&base.views, &target.views, &views),
        referencing_foreign_keys: referencing_foreign_keys(target, &tables),
        views,
        routines: objects::diff_routines(&base.routines, &target.routines),
        sequences: objects::diff_sequences(&base.sequences, &target.sequences, &applied),
        types: objects::diff_types(&base.types, &target.types),
        extensions: objects::diff_extensions(&base.extensions, &target.extensions),
        rename_candidates: rename_candidates(&tables),
        ignored_renames: ignored_renames(base, target, &tables, renames, &conflicts),
        target_evidence: pg_target_evidence(target),
        tables,
    }
}

/// 양쪽에 있고 변경이 없는 뷰·MV 의 TARGET 정의 (TARGET 순서)
fn unchanged_views(base: &[PgView], target: &[PgView], changes: &[Change<PgView>]) -> Vec<PgView> {
    let paired = |v: &&PgView| base.iter().any(|b| b.name == v.name);
    let changed = |v: &&PgView| changes.iter().any(|c| c.name == v.name);
    (target.iter().filter(paired))
        .filter(|v| !changed(v))
        .cloned()
        .collect()
}

/// 그대로인(diff 에 없는) TARGET 테이블의 FK 가운데 같은 스키마의 바뀌는 테이블(TARGET 이름)을 참조하는 것
fn referencing_foreign_keys(
    target: &PgSchemaModel,
    tables: &[PgTableDiff],
) -> Vec<PgReferencingForeignKey> {
    let in_diff = |name: &str| tables.iter().any(|d| d.name == name);
    (target.tables.iter())
        .filter(|t| !in_diff(&t.name))
        .flat_map(|t| {
            (t.constraints.iter())
                .filter(|c| c.kind == PgConstraintKind::Foreign)
                .filter(|c| fk_target(&target.name, &c.def).is_some_and(|(r, _)| in_diff(&r)))
                .map(|c| PgReferencingForeignKey {
                    table: t.name.clone(),
                    constraint: c.clone(),
                })
        })
        .collect()
}

/// 바뀐 것이 하나도 없다 (rename 후보·무시한 매핑은 변경이 아니다)
pub fn is_empty(diff: &PgSchemaDiff) -> bool {
    diff.tables.is_empty()
        && diff.views.is_empty()
        && diff.routines.is_empty()
        && diff.sequences.is_empty()
        && diff.types.is_empty()
        && diff.extensions.is_empty()
}

/// NOT NULL 제약의 실효 이름. PG18 은 기본 이름 `{table}_{column}_not_null` 이 아닐 때만 원문에 이름을 적는다.
/// NOT NULL 이 아니면 None
pub fn effective_not_null_name(table: &str, column: &PgColumn) -> Option<String> {
    let default = || format!("{table}_{}_not_null", column.name);
    (column.not_null).then(|| column.not_null_name.clone().unwrap_or_else(default))
}

/// `(필드, 다른가)` 중 다른 것의 이름 (순서 그대로)
fn changed(fields: &[(&str, bool)]) -> Vec<String> {
    let differs = fields.iter().filter(|(_, differs)| *differs);
    differs.map(|(field, _)| (*field).to_owned()).collect()
}

fn sorted<T: Ord>(mut items: Vec<T>) -> Vec<T> {
    items.sort();
    items
}

/// `(parseError, rawDdl)`
type Source<'a> = (&'a Option<String>, &'a Option<String>);

/// 파싱 실패 객체는 모델이 비어 있어 원문(`rawDdl`)만 견준다. 그 밖에는 모델 필드를 견주고, 모델에 담지 못한
/// 원문(왕복 불일치)이 다르면 `rawDdl` 을 더한다
fn object_fields(a: Source, b: Source, fields: impl FnOnce() -> Vec<String>) -> Vec<String> {
    let raw = (a.1 != b.1).then(|| "rawDdl".to_owned());
    if has_text(a.0) || has_text(b.0) {
        return raw.into_iter().collect();
    }
    fields().into_iter().chain(raw).collect()
}

/// 사용자 확인용 rename 후보 (자동 적용하지 않는다). 지운·더한 테이블의 (컬럼 이름, 타입) 목록이 같으면 table 후보,
/// 짝지은 테이블에서 type·notNull·default 가 같은 지운 컬럼과 더한 컬럼이 서로 하나뿐이면 column 후보다
fn rename_candidates(tables: &[PgTableDiff]) -> Vec<RenameMapping> {
    let changes = (tables.iter()).map(|t| (t.op, t.name.as_str(), parsed(&t.from), parsed(&t.to)));
    // 컬럼 순서는 비교하지 않는다
    let columns = |t: &PgTable| {
        let list = t
            .columns
            .iter()
            .map(|c| format!("{}\u{0}{}", c.name, c.r#type));
        sorted(list.collect()).join("\n")
    };
    let renamed_tables = pair_candidates(changes, columns)
        .into_iter()
        .map(|pair| candidate(RenameKind::Table, None, pair));
    let renamed_columns = (tables.iter())
        .filter(|t| matches!(t.op, Op::Modify | Op::Rename))
        .flat_map(column_candidates);
    renamed_tables.chain(renamed_columns).collect()
}

/// 파싱 실패 테이블은 컬럼 구성을 알 수 없어 후보에서 뺀다
fn parsed(t: &Option<PgTable>) -> Option<&PgTable> {
    t.as_ref().filter(|t| !has_text(&t.parse_error))
}

fn column_key(c: &PgColumn) -> (&str, bool, Option<&str>) {
    (&c.r#type, c.not_null, c.default.as_deref())
}

/// `list` 에서 `c` 와 type·notNull·default 가 같은 컬럼이 하나뿐이면 그것
fn only_alike<'a>(c: &PgColumn, list: &[&'a PgColumn]) -> Option<&'a PgColumn> {
    let mut same = list
        .iter()
        .copied()
        .filter(|x| column_key(x) == column_key(c));
    match (same.next(), same.next()) {
        (Some(x), None) => Some(x),
        _ => None,
    }
}

fn column_candidates(t: &PgTableDiff) -> Vec<RenameMapping> {
    let side = |op: Op| -> Vec<&PgColumn> {
        let changes = t.columns.iter().filter(|c| c.op == op);
        changes
            .filter_map(|c| c.from.as_ref().or(c.to.as_ref()))
            .collect()
    };
    let (dropped, added) = (side(Op::Drop), side(Op::Add));
    (dropped.iter())
        .filter_map(|d| {
            let a = only_alike(d, &added)?;
            let back = only_alike(a, &dropped)?;
            (back.name == d.name)
                .then(|| candidate(RenameKind::Column, Some(&t.name), (&d.name, &a.name)))
        })
        .collect()
}

/// 적용되지 않은 rename 매핑과 이유 (입력 순서). 문구와 이유 판정은 MySQL `find_ignored_renames` 와 같다
fn ignored_renames(
    base: &PgSchemaModel,
    target: &PgSchemaModel,
    tables: &[PgTableDiff],
    renames: &[RenameMapping],
    conflicts: &[bool],
) -> Vec<IgnoredRename> {
    (renames.iter().zip(conflicts))
        .filter_map(|(m, &conflict)| {
            let reason = if conflict {
                MAPPING_CONFLICT
            } else if is_applied(m, tables) {
                return None;
            } else {
                scope_of(m, base, target, tables).map_or(NO_TABLE, |scope| reason_of(m, &scope))
            };
            Some(IgnoredRename {
                mapping: m.clone(),
                reason: reason.to_owned(),
            })
        })
        .collect()
}

fn is_applied(m: &RenameMapping, tables: &[PgTableDiff]) -> bool {
    let is_mapped = |op: Op, old_name: &Option<String>, name: &str| {
        op == Op::Rename && old_name.as_deref() == Some(m.from.as_str()) && name == m.to
    };
    let table = || {
        tables.iter().find(|x| {
            m.table.as_deref() == Some(x.name.as_str()) && matches!(x.op, Op::Modify | Op::Rename)
        })
    };
    match m.kind {
        RenameKind::Table => tables.iter().any(|t| is_mapped(t.op, &t.old_name, &t.name)),
        RenameKind::Column => table()
            .is_some_and(|t| (t.columns.iter()).any(|c| is_mapped(c.op, &c.old_name, &c.name))),
        RenameKind::Index => table()
            .is_some_and(|t| (t.indexes.iter()).any(|c| is_mapped(c.op, &c.old_name, &c.name))),
    }
}

/// column·index 매핑은 TARGET 테이블과, 그와 짝지은 BASE 테이블 안에서 찾는다
fn scope_of<'a>(
    m: &RenameMapping,
    base: &'a PgSchemaModel,
    target: &'a PgSchemaModel,
    tables: &[PgTableDiff],
) -> Option<Scope<'a>> {
    let table_names = |s: &'a PgSchemaModel| s.tables.iter().map(|t| t.name.as_str()).collect();
    if m.kind == RenameKind::Table {
        return Some(Scope {
            base: table_names(base),
            target: table_names(target),
        });
    }
    let table = m.table.as_deref();
    let to = target
        .tables
        .iter()
        .find(|t| Some(t.name.as_str()) == table)?;
    let base_name = (tables.iter())
        .find(|t| t.op == Op::Rename && Some(t.name.as_str()) == table)
        .and_then(|t| t.old_name.as_deref())
        .or(table)?;
    let from = base.tables.iter().find(|t| t.name == base_name)?;
    let names = |t: &'a PgTable| -> Vec<&'a str> {
        if m.kind == RenameKind::Column {
            t.columns.iter().map(|c| c.name.as_str()).collect()
        } else {
            t.indexes.iter().map(|i| i.name.as_str()).collect()
        }
    };
    Some(Scope {
        base: names(from),
        target: names(to),
    })
}

#[cfg(test)]
mod tests;
