//! table-rename.ts: 테이블 rename 을 RENAME TABLE 문장으로 만든다. MySQL 의 RENAME TABLE 은 절을 앞에서부터 차례로 적용하므로
//! 연쇄(log→log_2025, log_new→log)는 비는 이름부터 옮기고, 맞바꾸기(a↔b)는 임시 이름을 거쳐 한 문장(원자적)으로 묶는다

use std::collections::{HashMap, HashSet};

use crate::diff::{Op, TableDiff};
use crate::lexer::quote_ident as q;

const TMP_PREFIX: &str = "__tdm_tmp_";

pub struct RenameGroup<'a> {
    /// 실행 순서대로 (옛 이름, 새 이름)
    pub clauses: Vec<(String, String)>,
    /// 이 묶음에 든 rename 테이블 (TABLE diff 순서)
    pub tables: Vec<&'a TableDiff>,
}

/// rename 의 옛 이름. rename 이면 늘 있다 (없으면 정의역 밖이라 빈 이름으로 본다)
fn old_name(d: &TableDiff) -> &str {
    d.old_name.as_deref().unwrap_or_default()
}

/// rename 끼리 이름이 얽힌 것(한 rename 의 새 이름이 다른 rename 의 옛 이름)을 한 묶음으로 모은다.
/// TS 는 TableDiff 객체를 키로 쓴다 (groupOf·seen) — 여기서는 rename 목록의 자리와 묶음 번호로 가른다
pub fn rename_groups<'a>(tables: &'a [TableDiff], taken: &HashSet<String>) -> Vec<RenameGroup<'a>> {
    let renames: Vec<&TableDiff> = tables.iter().filter(|d| d.op == Op::Rename).collect();
    // TS new Map: 옛 이름이 겹치면 뒤의 rename 이 남는다
    let by_old: HashMap<&str, usize> = renames
        .iter()
        .enumerate()
        .filter_map(|(i, d)| d.old_name.as_deref().map(|o| (o, i)))
        .collect();
    let mut groups: Vec<Vec<usize>> = vec![];
    let mut group_of: Vec<Option<usize>> = vec![None; renames.len()];
    for i in 0..renames.len() {
        if group_of[i].is_some() {
            continue;
        }
        let members = collect(i, &renames, &by_old);
        // 뒤에 모은 묶음이 앞 묶음의 테이블을 덮어쓸 수 있다 (TS groupOf.set 과 같다)
        for &m in &members {
            group_of[m] = Some(groups.len());
        }
        groups.push(members);
    }
    let mut used = taken.clone();
    let mut seen = HashSet::new();
    let mut out = vec![];
    for id in group_of.into_iter().flatten() {
        if !seen.insert(id) {
            continue;
        }
        let members = &groups[id];
        let pending = members
            .iter()
            .map(|&m| (old_name(renames[m]).to_owned(), renames[m].name.clone()))
            .collect();
        out.push(RenameGroup {
            clauses: order(pending, &mut used),
            tables: members.iter().map(|&m| renames[m]).collect(),
        });
    }
    out
}

pub fn rename_table_sql(clauses: &[(String, String)]) -> String {
    let parts: Vec<String> = clauses
        .iter()
        .map(|(from, to)| format!("{} TO {}", q(from), q(to)))
        .collect();
    format!("RENAME TABLE {}", parts.join(", "))
}

/// start 와 이름으로 이어진 rename 전부 (새 이름 = 다른 rename 의 옛 이름, 또는 그 반대). rename 목록 순서의 자리
fn collect(start: usize, renames: &[&TableDiff], by_old: &HashMap<&str, usize>) -> Vec<usize> {
    let mut found = vec![false; renames.len()];
    let mut stack = vec![start];
    while let Some(d) = stack.pop() {
        if found[d] {
            continue;
        }
        found[d] = true;
        if let Some(&next) = by_old.get(renames[d].name.as_str()) {
            stack.push(next);
        }
        let old = renames[d].old_name.as_deref();
        stack.extend((0..renames.len()).filter(|&p| Some(renames[p].name.as_str()) == old));
    }
    (0..renames.len()).filter(|&i| found[i]).collect()
}

/// 새 이름이 아직 다른 테이블의 이름이 아닌 절부터 내보낸다. 남은 것이 모두 순환이면 하나를 임시 이름으로 비켜 둔다
pub(crate) fn order(
    pending: Vec<(String, String)>,
    used: &mut HashSet<String>,
) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut rest = pending;
    while !rest.is_empty() {
        let free = rest
            .iter()
            .position(|(_, to)| !rest.iter().any(|(from, _)| from == to));
        if let Some(i) = free {
            out.push(rest.remove(i));
            continue;
        }
        let tmp = fresh_name(used);
        let from = std::mem::replace(&mut rest[0].0, tmp.clone());
        out.push((from, tmp));
    }
    out
}

fn fresh_name(used: &mut HashSet<String>) -> String {
    let name = (1..)
        .map(|n| format!("{TMP_PREFIX}{n}"))
        .find(|name| !used.contains(name))
        .unwrap_or_default();
    used.insert(name.clone());
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::diff_schemas;
    use crate::diff::tests::renames;
    use crate::parse_dump::parse_sql_dump;

    fn clauses(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|&(a, b)| (a.to_owned(), b.to_owned()))
            .collect()
    }

    /// 맞바꾸기는 이미 쓰는 이름을 피한 임시 이름 __tdm_tmp_N 을 거친다 (TS 탐침 /tmp/rust-core-t10/probe/risk.out swap taken)
    #[test]
    fn swap_goes_through_free_temp_name() {
        let model = |sql: &str| parse_sql_dump(sql).unwrap().model;
        let d = diff_schemas(
            &model("CREATE TABLE `a` (`x` int);\nCREATE TABLE `b` (`y` int);"),
            &model("CREATE TABLE `b` (`x` int);\nCREATE TABLE `a` (`y` int);"),
            &renames(
                r#"[{"kind":"table","from":"a","to":"b"},{"kind":"table","from":"b","to":"a"}]"#,
            ),
        );
        let taken: HashSet<String> = ["__tdm_tmp_1", "__tdm_tmp_3"].map(str::to_owned).into();
        let groups = rename_groups(&d.tables, &taken);
        let got: Vec<_> = groups.iter().map(|g| g.clauses.clone()).collect();
        assert_eq!(
            got,
            [clauses(&[
                ("a", "__tdm_tmp_2"),
                ("b", "a"),
                ("__tdm_tmp_2", "b")
            ])]
        );
        assert_eq!(groups[0].tables.len(), 2);
        assert_eq!(
            rename_table_sql(&groups[0].clauses),
            "RENAME TABLE `a` TO `__tdm_tmp_2`, `b` TO `a`, `__tdm_tmp_2` TO `b`"
        );
    }

    /// 연쇄는 새 이름이 다른 절의 옛 이름이 아닌 절부터 낸다. 임시 이름은 쓰지 않는다
    #[test]
    fn chain_moves_free_names_first() {
        let mut used = HashSet::new();
        let pending = clauses(&[("log_new", "log"), ("log", "log_2025")]);
        assert_eq!(
            order(pending, &mut used),
            clauses(&[("log", "log_2025"), ("log_new", "log")])
        );
        assert!(used.is_empty());
    }
}
