//! 테이블 비교: 테이블 수준 필드, 컬럼, 제약, 인덱스, 하위 파티션. 이름은 대소문자를 구분해 그대로 짝짓고
//! rename 매핑(테이블·컬럼·인덱스)을 먼저 적용한다. BASE 글은 rename 을 반영해 고친 뒤 비교한다 (`rewrite.rs`)
use std::collections::{HashMap, HashSet};

use super::rewrite::Renames;
use super::{PgTableDiff, changed, effective_not_null_name, object_fields, sorted};
use crate::diff::{
    Change, Matched, Matching, Op, RenameKind, RenameMapping, has_text, mapping_of, match_by_name,
    overlap_of,
};
use crate::pg::lexer::find_top_level_keyword;
use crate::pg::model::{PgColumn, PgConstraint, PgIndex, PgPartition, PgSchemaModel, PgTable};

/// 비교하는 한쪽의 테이블. BASE 는 rename 을 반영하고, TARGET 은 빈 rename 으로 글 모양만 맞춘다
#[derive(Clone, Copy)]
struct Side<'a> {
    renames: &'a Renames,
    /// 그 쪽 테이블 이름 (BASE 는 BASE 이름)
    table: &'a str,
}

impl Side<'_> {
    fn text(&self, s: &str) -> String {
        self.renames.text(self.table, s)
    }

    fn opt(&self, s: &Option<String>) -> Option<String> {
        s.as_deref().map(|s| self.text(s))
    }
}

/// 테이블 diff 들과, 시퀀스 `ownedBy` 비교에도 쓰는 적용된 rename
pub(super) fn diff_tables(
    base: &PgSchemaModel,
    target: &PgSchemaModel,
    renames: &[RenameMapping],
) -> (Vec<PgTableDiff>, Renames) {
    let table_map = mapping_of(renames, RenameKind::Table, None);
    let none = HashSet::new();
    let pairs = match_by_name(
        &base.tables,
        &target.tables,
        &table_map,
        &none,
        |_, _| vec![],
    )
    .pairs;
    let applied = Renames {
        schema: base.name.clone(),
        tables: (pairs.iter())
            .filter(|(b, t)| b.name != t.name)
            .map(|(b, t)| (b.name.clone(), t.name.clone()))
            .collect(),
        columns: (pairs.iter())
            .map(|(b, t)| (b.name.clone(), column_renames(b, t, renames)))
            .collect(),
    };
    let plain = Renames {
        schema: target.name.clone(),
        ..Renames::default()
    };
    // 짝지은 테이블의 diff (TARGET 이름 → diff). 바뀐 것이 있으면 짝짓기에 표식을 돌려 modify 로 남긴다
    let mut details: HashMap<String, PgTableDiff> = HashMap::new();
    let changes = match_by_name(&base.tables, &target.tables, &table_map, &none, |b, t| {
        let base_side = Side {
            renames: &applied,
            table: &b.name,
        };
        let target_side = Side {
            renames: &plain,
            table: &t.name,
        };
        let d = diff_table(b, t, renames, base_side, target_side);
        let fields = if has_changes(&d) {
            vec!["definition".to_owned()]
        } else {
            vec![]
        };
        details.insert(t.name.clone(), d);
        fields
    })
    .changes;
    let tables = (changes.iter())
        .map(|c| table_change(c, &mut details))
        .collect();
    (tables, applied)
}

/// 짝짓기 결과 하나를 출력 diff 로. drop·add 는 빈 diff, 짝지은 것은 미리 만든 diff 에 op·oldName 을 얹는다
fn table_change(
    c: &Matched<'_, PgTable>,
    details: &mut HashMap<String, PgTableDiff>,
) -> PgTableDiff {
    let paired = matches!(c.op, Op::Modify | Op::Rename);
    match paired.then(|| details.remove(c.name())).flatten() {
        Some(d) => PgTableDiff {
            op: c.op,
            old_name: c.old_name(),
            ..d
        },
        None => PgTableDiff {
            old_name: c.old_name(),
            ..empty(c.op, c.name(), c.from.cloned(), c.to.cloned())
        },
    }
}

fn empty(op: Op, name: &str, from: Option<PgTable>, to: Option<PgTable>) -> PgTableDiff {
    PgTableDiff {
        op,
        name: name.to_owned(),
        old_name: None,
        from,
        to,
        fields: vec![],
        columns: vec![],
        constraints: vec![],
        indexes: vec![],
        partitions: vec![],
    }
}

fn has_changes(d: &PgTableDiff) -> bool {
    !(d.fields.is_empty()
        && d.columns.is_empty()
        && d.constraints.is_empty()
        && d.indexes.is_empty()
        && d.partitions.is_empty())
}

/// 컬럼 짝짓기 (그 TARGET 테이블의 rename 매핑 우선)
fn match_columns<'a>(
    b: &'a PgTable,
    t: &'a PgTable,
    renames: &[RenameMapping],
    fields: impl FnMut(&PgColumn, &PgColumn) -> Vec<String>,
) -> Matching<'a, PgColumn> {
    let mapping = mapping_of(renames, RenameKind::Column, Some(&t.name));
    let overlap = overlap_of(renames, &t.name);
    match_by_name(&b.columns, &t.columns, &mapping, &overlap, fields)
}

/// 적용된 컬럼 rename (BASE 이름 → TARGET 이름)
fn column_renames(b: &PgTable, t: &PgTable, renames: &[RenameMapping]) -> HashMap<String, String> {
    let changes = match_columns(b, t, renames, |_, _| vec![]).changes;
    (changes.iter())
        .filter(|c| c.op == Op::Rename)
        .filter_map(|c| Some((c.from?.name.clone(), c.to?.name.clone())))
        .collect()
}

fn diff_table(
    b: &PgTable,
    t: &PgTable,
    renames: &[RenameMapping],
    base: Side,
    target: Side,
) -> PgTableDiff {
    let out = empty(Op::Modify, &t.name, Some(b.clone()), Some(t.clone()));
    let fields = object_fields(
        (&b.parse_error, &b.raw_ddl),
        (&t.parse_error, &t.raw_ddl),
        || {
            changed(&[
                ("comment", b.comment != t.comment),
                (
                    "partitionBy",
                    base.opt(&b.partition_by) != target.opt(&t.partition_by),
                ),
                ("relkind", b.relkind != t.relkind),
                ("server", b.server != t.server),
                ("options", b.options != t.options),
            ])
        },
    );
    // 파싱 실패 객체는 모델이 비어 있어 속을 비교하지 않는다 (원문 차이만)
    if has_text(&b.parse_error) || has_text(&t.parse_error) {
        return PgTableDiff { fields, ..out };
    }
    PgTableDiff {
        fields,
        columns: match_columns(b, t, renames, |x, y| column_fields(base, x, target, y))
            .into_changes(),
        constraints: diff_constraints(&b.constraints, &t.constraints, base, target),
        indexes: diff_indexes(b, t, renames, base, target),
        partitions: diff_partitions(&b.partitions, &t.partitions, base, target),
        ..out
    }
}

/// 컬럼 순서는 비교하지 않는다. NOT NULL 이름은 양쪽 다 NOT NULL 이고 한쪽 이상이 이름을 적었을 때만
/// 각자의 테이블·컬럼 이름으로 낸 실효 이름을 견준다 — PG17 이하는 이름을 적지 않고, PG18 은 RENAME 뒤에도 옛 이름을 지킨다.
/// NO INHERIT 도 양쪽 다 NOT NULL 일 때만 견준다 (한쪽만이면 notNull 이 이미 바뀌었다)
fn column_fields(base: Side, x: &PgColumn, target: Side, y: &PgColumn) -> Vec<String> {
    let named = x.not_null_name.is_some() || y.not_null_name.is_some();
    let names_differ =
        effective_not_null_name(base.table, x) != effective_not_null_name(target.table, y);
    let generated =
        |side: Side, c: &PgColumn| c.generated.as_ref().map(|g| (side.text(&g.expr), g.stored));
    changed(&[
        ("type", x.r#type != y.r#type),
        ("collation", x.collation != y.collation),
        ("notNull", x.not_null != y.not_null),
        (
            "notNullName",
            x.not_null && y.not_null && named && names_differ,
        ),
        (
            "notNullNoInherit",
            x.not_null && y.not_null && x.not_null_no_inherit != y.not_null_no_inherit,
        ),
        ("identity", x.identity != y.identity),
        ("generated", generated(base, x) != generated(target, y)),
        ("default", base.opt(&x.default) != target.opt(&y.default)),
        ("comment", x.comment != y.comment),
        ("fdwOptions", x.fdw_options != y.fdw_options),
    ])
}

fn diff_constraints(
    b: &[PgConstraint],
    t: &[PgConstraint],
    base: Side,
    target: Side,
) -> Vec<Change<PgConstraint>> {
    let changes = match_by_name(b, t, &HashMap::new(), &HashSet::new(), |x, y| {
        changed(&[("def", base.text(&x.def) != target.text(&y.def))])
    })
    .into_changes();
    merge_renames(changes, |x| base.text(&x.def), |y| target.text(&y.def))
}

fn diff_indexes(
    b: &PgTable,
    t: &PgTable,
    renames: &[RenameMapping],
    base: Side,
    target: Side,
) -> Vec<Change<PgIndex>> {
    let mapping = mapping_of(renames, RenameKind::Index, Some(&t.name));
    let changes = match_by_name(&b.indexes, &t.indexes, &mapping, &HashSet::new(), |x, y| {
        let ((on_x, sig_x), (on_y, sig_y)) = (index_key(base, x), index_key(target, y));
        changed(&[("table", on_x != on_y), ("def", sig_x != sig_y)])
    })
    .into_changes();
    merge_renames(changes, |x| index_key(base, x), |y| index_key(target, y))
}

/// (ON 대상, (UNIQUE 여부, `USING` 뒤 글)). 정의 글의 이름·ON 대상은 뺀다 — ON 대상은 rename 을 반영한
/// `table` 로 따로 견주어, 다른 하위 파티션의 같은 모양 인덱스를 이름 바꾸기로 합치지 않는다
fn index_key(side: Side, i: &PgIndex) -> (String, (bool, String)) {
    const USING: &str = "USING";
    let unique = i.def.starts_with("CREATE UNIQUE INDEX ");
    let tail = find_top_level_keyword(&i.def, USING)
        .and_then(|at| i.def.get(at + USING.len()..))
        .unwrap_or(&i.def);
    (side.renames.table_name(&i.table), (unique, side.text(tail)))
}

fn diff_partitions(
    b: &[PgPartition],
    t: &[PgPartition],
    base: Side,
    target: Side,
) -> Vec<Change<PgPartition>> {
    // 하위 파티션 제약·외부 컬럼 옵션 (순서는 비교하지 않는다)
    let constraints = |side: Side, p: &PgPartition| {
        sorted(
            (p.constraints.iter())
                .map(|c| (c.name.clone(), side.text(&c.def)))
                .collect(),
        )
    };
    let column_options = |side: Side, p: &PgPartition| {
        let options = p.column_options.iter();
        sorted(
            options
                .map(|o| {
                    (
                        side.renames.column_name(side.table, &o.column),
                        o.options.clone(),
                    )
                })
                .collect(),
        )
    };
    match_by_name(b, t, &HashMap::new(), &HashSet::new(), |x, y| {
        changed(&[
            ("of", base.renames.table_name(&x.of) != y.of),
            ("bound", x.bound != y.bound),
            (
                "partitionBy",
                base.opt(&x.partition_by) != target.opt(&y.partition_by),
            ),
            ("server", x.server != y.server),
            ("options", x.options != y.options),
            (
                "columnOptions",
                column_options(base, x) != column_options(target, y),
            ),
            (
                "constraints",
                constraints(base, x) != constraints(target, y),
            ),
            ("comment", x.comment != y.comment),
        ])
    })
    .into_changes()
}

/// 같은 테이블에서 지운 것과 더한 것의 열쇠가 같으면 이름 바꾸기 하나로 합친다 (지운 자리에, 앞에서부터 짝짓는다).
/// 결과 상태가 DROP+CREATE 와 같고 더 싸다
fn merge_renames<T, K: PartialEq>(
    changes: Vec<Change<T>>,
    base_key: impl Fn(&T) -> K,
    target_key: impl Fn(&T) -> K,
) -> Vec<Change<T>> {
    let (added, rest): (Vec<Change<T>>, Vec<Change<T>>) =
        changes.into_iter().partition(|c| c.op == Op::Add);
    let mut added: Vec<Option<(Option<K>, Change<T>)>> = (added.into_iter())
        .map(|c| Some((c.to.as_ref().map(&target_key), c)))
        .collect();
    let merged: Vec<Change<T>> = (rest.into_iter())
        .map(|c| {
            let key = (c.op == Op::Drop)
                .then(|| c.from.as_ref().map(&base_key))
                .flatten();
            let hit = key.and_then(|k| {
                added
                    .iter()
                    .position(|a| matches!(a, Some((Some(ak), _)) if *ak == k))
            });
            match hit.and_then(|j| added.get_mut(j)).and_then(Option::take) {
                Some((_, add)) => Change {
                    op: Op::Rename,
                    name: add.name,
                    old_name: Some(c.name),
                    from: c.from,
                    to: add.to,
                    fields: vec![],
                },
                None => c,
            }
        })
        .collect();
    let left = added.into_iter().flatten().map(|(_, c)| c);
    merged.into_iter().chain(left).collect()
}
