//! replace-pairs.ts: 같은 이름 객체의 삭제·재생성 쌍 (스펙 4.6, 12회차). 한쪽만 수동 확인이면 다른 쪽도 실행하지 않는다.
//! 바뀌는 루틴(DROP … IF EXISTS → CREATE), 테이블→뷰(DROP TABLE x → CREATE VIEW x), 뷰→테이블, 뷰 자리로 들어오는 테이블 rename
//! (DROP VIEW v → RENAME TABLE t TO v). CREATE 만 막히고 DROP 이 실행되면 객체가 사라지고, DROP 만 막히면 CREATE 가 실패한다
use indexmap::{IndexMap, IndexSet};

use crate::ddl::{Kind, Statement};
use crate::ddl_alter::is_manual;
use crate::diff::{Op, routine_name_key};

/// TS Set 은 넣은 순서를 지킨다 (IndexSet)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PairKeys {
    /// 테이블·뷰 이름 (TARGET)
    pub relations: IndexSet<String>,
    /// routine_pair_key
    pub routines: IndexSet<String>,
}

pub fn is_routine_statement(st: &Statement) -> bool {
    matches!(st.kind, Kind::Function | Kind::Procedure)
}

pub fn routine_pair_key(kind: Kind, object: &str) -> String {
    format!("{} {}", kind.as_str(), routine_name_key(object))
}

fn relation_names(st: &Statement) -> &[String] {
    match (&st.related, st.kind) {
        (Some(related), Kind::Table) => related,
        _ => std::slice::from_ref(&st.object),
    }
}

fn is_drop(st: &Statement) -> bool {
    st.op == Op::Drop
}

fn is_create(st: &Statement) -> bool {
    st.op == Op::Add || (st.kind == Kind::Table && st.op == Op::Rename)
}

/// 묶음 안에 수동 확인 문장과 실행 문장이 함께 있다
fn is_half_blocked(group: &[&Statement]) -> bool {
    group.iter().any(|st| is_manual(&st.body)) && group.iter().any(|st| !st.body.comment)
}

/// 키마다 문장을 모은다. 키는 처음 나온 순서다 (TS Map)
fn group_by<'a, K: AsRef<str>>(
    stmts: impl Iterator<Item = &'a Statement>,
    keys: impl Fn(&'a Statement) -> Vec<K>,
) -> IndexMap<String, Vec<&'a Statement>> {
    let mut out: IndexMap<String, Vec<&Statement>> = IndexMap::new();
    for st in stmts {
        for k in keys(st) {
            out.entry(k.as_ref().to_owned()).or_default().push(st);
        }
    }
    out
}

/// 한쪽만 수동 확인인 쌍의 키
pub fn half_blocked_pairs(stmts: &[Statement]) -> PairKeys {
    let relation_groups = group_by(stmts.iter().filter(|st| !is_routine_statement(st)), |st| {
        relation_names(st).to_vec()
    });
    let relations = relation_groups
        .into_iter()
        .filter(|(_, group)| {
            let drops = group.iter().copied().filter(|st| is_drop(st));
            let pair: Vec<&Statement> = drops
                .chain(group.iter().copied().filter(|st| is_create(st)))
                .collect();
            group.iter().any(|st| is_drop(st))
                && group.iter().any(|st| is_create(st))
                && is_half_blocked(&pair)
        })
        .map(|(name, _)| name)
        .collect();
    let routine_groups = group_by(stmts.iter().filter(|st| is_routine_statement(st)), |st| {
        vec![routine_pair_key(st.kind, &st.object)]
    });
    let routines = routine_groups
        .into_iter()
        .filter(|(_, group)| group.len() > 1 && is_half_blocked(group))
        .map(|(key, _)| key)
        .collect();
    PairKeys {
        relations,
        routines,
    }
}

pub const PAIR_NOTE: &str =
    "같은 이름 객체의 삭제·재생성은 함께 실행해야 합니다 (삭제만 실행하면 객체가 사라집니다)";

pub fn pair_reason(name: &str) -> String {
    format!(
        "{name}: 같은 이름 객체의 삭제·재생성 중 한쪽이 수동 확인이라 함께 실행하지 않습니다 — 직접 작성하세요"
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn st(object: &str, kind: &str, op: &str, manual: bool) -> serde_json::Value {
        let sql = if manual {
            "-- [수동 확인 필요] x\n-- DROP".to_owned()
        } else {
            format!("DROP {kind} `{object}`")
        };
        json!({"object": object, "kind": kind, "op": op, "sql": sql, "comment": manual})
    }

    /// 쌍의 키는 처음 나온 순서다 (TS Map·Set). 루틴 키는 종류와 대소문자를 무시한 이름이다 (routineNameKey)
    #[test]
    fn half_blocked_keys_in_first_seen_order() {
        let stmts: Vec<Statement> = serde_json::from_value(json!([
            st("B", "view", "drop", false),
            st("a", "table", "drop", false),
            st("B", "table", "add", true),
            st("a", "view", "add", true),
            st("c", "table", "drop", false),
            st("c", "view", "add", false),
            st("F", "function", "drop", false),
            st("f", "function", "add", true),
            st("f", "procedure", "add", true),
        ]))
        .unwrap();
        let pairs = half_blocked_pairs(&stmts);
        assert_eq!(pairs.relations.into_iter().collect::<Vec<_>>(), ["B", "a"]);
        assert_eq!(
            pairs.routines.into_iter().collect::<Vec<_>>(),
            ["function f"]
        );
    }
}
