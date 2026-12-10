//! diff.ts findRenameCandidates·pairCandidates: 이름만 다른 drop/add 쌍을 rename 후보로 제시한다 (자동 적용하지 않음)
use std::collections::HashSet;

use serde_json::Map;

use super::fields::canonical;
use super::{Change, Op, RenameKind, RenameMapping, TableDiff, has_text};
use crate::model::{Column, Index, IndexKind, Table};
use crate::print::print_column;

/// (op, 이름, from, to) 의 drop 마다 서명이 같은 첫 add(아직 쓰지 않은 이름)를 짝짓는다: (drop 이름, add 이름)
pub(crate) fn pair_candidates<'a, T: 'a>(
    changes: impl Iterator<Item = (Op, &'a str, Option<&'a T>, Option<&'a T>)>,
    sig: impl Fn(&T) -> String,
) -> Vec<(&'a str, &'a str)> {
    let mut drops = vec![];
    let mut adds = vec![];
    for (op, name, from, to) in changes {
        match (op, from, to) {
            (Op::Drop, Some(from), _) => drops.push((name, sig(from))),
            (Op::Add, _, Some(to)) => adds.push((name, sig(to))),
            _ => {}
        }
    }
    let mut used: HashSet<&str> = HashSet::new();
    drops
        .iter()
        .filter_map(|(drop, s)| {
            let (add, _) = adds.iter().find(|(add, a)| !used.contains(add) && a == s)?;
            used.insert(add);
            Some((*drop, *add))
        })
        .collect()
}

fn change_parts<T>(c: &Change<T>) -> (Op, &str, Option<&T>, Option<&T>) {
    (c.op, &c.name, c.from.as_ref(), c.to.as_ref())
}

pub(crate) fn candidate(
    kind: RenameKind,
    table: Option<&str>,
    (from, to): (&str, &str),
) -> RenameMapping {
    RenameMapping {
        kind,
        table: table.map(str::to_owned),
        from: from.to_owned(),
        to: to.to_owned(),
        allow_overlap: None,
        extra: Map::new(),
    }
}

pub(super) fn find_rename_candidates(tables: &[TableDiff]) -> Vec<RenameMapping> {
    let table_sig = |t: &Table| {
        let columns: Vec<String> = t.columns.iter().map(|c| print_column(c, false)).collect();
        columns.join("\n")
    };
    let table_changes = tables
        .iter()
        .map(|t| (t.op, t.name.as_str(), parsed(&t.from), parsed(&t.to)));
    let renamed_tables = pair_candidates(table_changes, table_sig)
        .into_iter()
        .map(|pair| candidate(RenameKind::Table, None, pair));
    let inner = tables
        .iter()
        .filter(|t| matches!(t.op, Op::Modify | Op::Rename))
        .flat_map(|t| {
            let columns = pair_candidates(t.columns.iter().map(change_parts), |c| {
                print_column(
                    &Column {
                        name: String::new(),
                        ..c.clone()
                    },
                    false,
                )
            });
            let not_primary = |i: &&Change<Index>| {
                i.from
                    .as_ref()
                    .or(i.to.as_ref())
                    .is_some_and(|x| x.kind != IndexKind::Primary)
            };
            let indexes = pair_candidates(
                t.indexes.iter().filter(not_primary).map(change_parts),
                |i| {
                    canonical(&Index {
                        name: String::new(),
                        ..i.clone()
                    })
                },
            );
            let table = Some(t.name.as_str());
            let columns = columns
                .into_iter()
                .map(move |pair| candidate(RenameKind::Column, table, pair));
            let indexes = indexes
                .into_iter()
                .map(move |pair| candidate(RenameKind::Index, table, pair));
            columns.chain(indexes).collect::<Vec<_>>()
        });
    renamed_tables.chain(inner).collect()
}

/// 파싱 실패 테이블은 컬럼 구성을 알 수 없으므로 후보에서 뺀다
fn parsed(t: &Option<Table>) -> Option<&Table> {
    t.as_ref().filter(|t| !has_text(&t.parse_error))
}
