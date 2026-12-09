//! rename-check.ts: 적용하지 못한 rename 매핑과 그 이유
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::diff::{Op, RenameKind, RenameMapping, TableDiff};
use crate::model::{SchemaModel, Table};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IgnoredRename {
    pub mapping: RenameMapping,
    pub reason: String,
}

/// 매핑 충돌 (17회차 2): 같은 범위(종류·TARGET 테이블)에서 서로 다른 원본이 같은 목적지로 가거나(다대일) 한 원본이 여러 목적지로
/// 가는(일대다) 매핑. 하나만 고르면 다른 원본이 소리 없이 DROP 되거나 뒤집은 역방향 매핑과 어긋난다.
/// MySQL(`conflicting_renames`)은 이름을 소문자로 접어 비교하고 (toLowerCase), PG 는 접지 않는다
/// (`conflicting_renames_by`). 똑같은 매핑의 반복은 충돌이 아니다.
/// `IgnoredRename.reason` 이다 (서버가 이 문구로 거른다)
pub const MAPPING_CONFLICT: &str = "매핑 충돌";

pub(crate) const NO_TABLE: &str = "테이블 없음";

/// 매핑을 비교할 이름 목록
pub(crate) struct Scope<'a> {
    pub base: Vec<&'a str>,
    pub target: Vec<&'a str>,
}

fn kind_name(kind: RenameKind) -> &'static str {
    match kind {
        RenameKind::Table => "table",
        RenameKind::Column => "column",
        RenameKind::Index => "index",
    }
}

/// renames 위치마다 충돌 여부. TS 는 매핑 객체의 Set 이지만 판정은 내용만 보므로 같은 객체는 같은 값이다.
/// 범위 키는 TS 처럼 NUL 로 잇는 문자열이다
pub fn conflicting_renames(renames: &[RenameMapping]) -> Vec<bool> {
    conflicting_renames_by(renames, str::to_lowercase)
}

/// `fold` 로 접은 이름으로 가리는 충돌 판정. MySQL 은 소문자로 접고, PG 는 대소문자를 구분하므로 그대로 둔다
pub(crate) fn conflicting_renames_by(
    renames: &[RenameMapping],
    fold: fn(&str) -> String,
) -> Vec<bool> {
    let key = |m: &RenameMapping, name: &str| {
        let table = m.table.as_deref().unwrap_or("");
        format!("{}\u{0}{table}\u{0}{}", kind_name(m.kind), fold(name))
    };
    // 범위·원본 → 목적지들, 범위·목적지 → 원본들
    let mut targets: HashMap<String, HashSet<String>> = HashMap::new();
    let mut sources: HashMap<String, HashSet<String>> = HashMap::new();
    for m in renames {
        targets
            .entry(key(m, &m.from))
            .or_default()
            .insert(fold(&m.to));
        sources
            .entry(key(m, &m.to))
            .or_default()
            .insert(fold(&m.from));
    }
    let many = |map: &HashMap<String, HashSet<String>>, k: String| {
        map.get(&k).is_some_and(|s| s.len() > 1)
    };
    renames
        .iter()
        .map(|m| many(&targets, key(m, &m.from)) || many(&sources, key(m, &m.to)))
        .collect()
}

/// 적용되지 않은 rename 매핑과 그 이유 (입력 순서). UI 가 사용자에게 알려 준다
pub fn find_ignored_renames(
    base: &SchemaModel,
    target: &SchemaModel,
    tables: &[TableDiff],
    renames: &[RenameMapping],
) -> Vec<IgnoredRename> {
    let conflicts = conflicting_renames(renames);
    renames
        .iter()
        .zip(conflicts)
        .filter_map(|(m, conflict)| {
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

fn is_applied(m: &RenameMapping, tables: &[TableDiff]) -> bool {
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
        RenameKind::Column => table().is_some_and(|t| {
            t.columns
                .iter()
                .any(|c| is_mapped(c.op, &c.old_name, &c.name))
        }),
        RenameKind::Index => table().is_some_and(|t| {
            t.indexes
                .iter()
                .any(|c| is_mapped(c.op, &c.old_name, &c.name))
        }),
    }
}

/// column/index 는 TARGET 테이블과 짝지어진 BASE 테이블 안에서 찾는다
fn scope_of<'a>(
    m: &RenameMapping,
    base: &'a SchemaModel,
    target: &'a SchemaModel,
    tables: &[TableDiff],
) -> Option<Scope<'a>> {
    let table_names = |s: &'a SchemaModel| s.tables.iter().map(|t| t.name.as_str()).collect();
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
    let base_name = tables
        .iter()
        .find(|t| t.op == Op::Rename && Some(t.name.as_str()) == table)
        .and_then(|t| t.old_name.as_deref())
        .or(table)?;
    let from = base.tables.iter().find(|t| t.name == base_name)?;
    let names = |t: &'a Table| -> Vec<&'a str> {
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

pub(crate) fn reason_of(m: &RenameMapping, scope: &Scope) -> &'static str {
    let has = |names: &[&str], name: &str| names.contains(&name);
    if !has(&scope.base, &m.from) {
        "원본 없음"
    } else if !has(&scope.target, &m.to) {
        "대상 없음"
    } else if has(&scope.base, &m.to) || has(&scope.target, &m.from) {
        "이름 충돌"
    } else {
        "적용 불가"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn mapping(kind: &str, from: &str, to: &str, table: Option<&str>) -> RenameMapping {
        serde_json::from_value(json!({ "kind": kind, "table": table, "from": from, "to": to }))
            .unwrap()
    }

    fn table(from: &str, to: &str) -> RenameMapping {
        mapping("table", from, to, None)
    }

    fn flags(renames: &[RenameMapping]) -> Vec<bool> {
        conflicting_renames(renames)
    }

    /// 다대일·일대다는 충돌, 똑같은 매핑의 반복은 충돌이 아니다. 이름은 toLowerCase 로 비교한다
    #[test]
    fn many_to_one_and_one_to_many_conflict() {
        assert_eq!(
            flags(&[table("a", "b"), table("a", "c"), table("a", "b")]),
            [true, true, true]
        );
        assert_eq!(flags(&[table("a", "b"), table("a", "b")]), [false, false]);
        assert_eq!(flags(&[table("A", "b"), table("a", "c")]), [true, true]);
        assert_eq!(flags(&[table("a", "B"), table("a", "b")]), [false, false]);
        // İ 의 toLowerCase 는 i̇ (두 글자) 다
        assert_eq!(flags(&[table("İ", "x"), table("i̇", "y")]), [true, true]);
    }

    /// 조사 §5.2: 범위 키는 NUL 로 잇는 문자열이라 NUL 이 든 이름은 다른 범위와 겹칠 수 있다 (TS 와 같다)
    #[test]
    fn scope_keys_join_with_nul_like_ts() {
        assert_eq!(
            flags(&[
                mapping("column", "c", "x", Some("a\u{0}b")),
                mapping("column", "b\u{0}c", "y", Some("a")),
            ]),
            [true, true]
        );
        assert_eq!(
            flags(&[
                mapping("column", "a", "x", Some("t")),
                mapping("index", "a", "y", Some("t")),
                mapping("column", "a", "z", Some("u")),
            ]),
            [false, false, false]
        );
    }

    /// 적용된 매핑은 빼고, 나머지는 입력 순서대로 이유를 붙인다 (모르는 키는 mapping 에 남는다)
    #[test]
    fn reasons_for_ignored_renames_match_ts() {
        let col = |name: &str| json!({ "name": name, "type": "int", "nullable": true, "invisible": false, "autoIncrement": false });
        let ix =
            |name: &str| json!({ "name": name, "kind": "INDEX", "parts": [], "invisible": false });
        let table_json = |name: &str, cols: &[&str], ixs: &[&str]| {
            json!({
                "kind": "table", "name": name, "columns": cols.iter().map(|c| col(c)).collect::<Vec<_>>(),
                "indexes": ixs.iter().map(|i| ix(i)).collect::<Vec<_>>(),
                "foreignKeys": [], "checks": [], "options": [], "fidelity": "full"
            })
        };
        let model = |tables: Vec<Value>| -> SchemaModel {
            serde_json::from_value(json!({ "name": "s", "tables": tables, "views": [] })).unwrap()
        };
        let base = model(vec![
            table_json("t", &["a", "b", "c", "e"], &["ia", "i1"]),
            table_json("old", &["x"], &[]),
        ]);
        let target = model(vec![
            table_json("t", &["a2", "b", "d", "f"], &["ib", "ic", "i2"]),
            table_json("new", &["y"], &[]),
        ]);
        let change = |name: &str, old: &str| json!({ "op": "rename", "name": name, "oldName": old, "fields": [] });
        let diff = |op: &str,
                    name: &str,
                    old: Option<&str>,
                    columns: Vec<Value>,
                    indexes: Vec<Value>| {
            json!({
                "op": op, "name": name, "oldName": old, "columns": columns, "moved": [], "indexes": indexes,
                "foreignKeys": [], "checks": [], "options": [], "skipped": [], "unparsed": false
            })
        };
        let tables: Vec<TableDiff> = serde_json::from_value(json!([
            diff(
                "modify",
                "t",
                None,
                vec![change("a2", "a")],
                vec![change("i2", "i1")]
            ),
            diff("rename", "new", Some("old"), vec![], vec![]),
        ]))
        .unwrap();
        let mut with_source = table("q", "r");
        with_source.extra.insert("source".into(), json!("dms"));
        let renames = [
            table("old", "new"),
            mapping("column", "a", "a2", Some("t")),
            mapping("column", "zz", "d", Some("t")),
            mapping("column", "b", "qq", Some("t")),
            mapping("column", "c", "b", Some("t")),
            mapping("column", "e", "f", Some("t")),
            mapping("index", "ia", "ib", Some("t")),
            mapping("index", "ia", "ic", Some("t")),
            mapping("index", "i1", "i2", Some("t")),
            mapping("column", "a", "b", Some("nope")),
            mapping("column", "x", "y", Some("new")),
            table("zzz", "www"),
            mapping("column", "a", "b", None),
            with_source,
        ];
        // TS findIgnoredRenames 가 같은 입력으로 낸 값
        let expected: Value = serde_json::from_str(r#"[{"mapping":{"kind":"column","table":"t","from":"zz","to":"d"},"reason":"원본 없음"},{"mapping":{"kind":"column","table":"t","from":"b","to":"qq"},"reason":"대상 없음"},{"mapping":{"kind":"column","table":"t","from":"c","to":"b"},"reason":"이름 충돌"},{"mapping":{"kind":"column","table":"t","from":"e","to":"f"},"reason":"적용 불가"},{"mapping":{"kind":"index","table":"t","from":"ia","to":"ib"},"reason":"매핑 충돌"},{"mapping":{"kind":"index","table":"t","from":"ia","to":"ic"},"reason":"매핑 충돌"},{"mapping":{"kind":"column","table":"nope","from":"a","to":"b"},"reason":"테이블 없음"},{"mapping":{"kind":"column","table":"new","from":"x","to":"y"},"reason":"적용 불가"},{"mapping":{"kind":"table","from":"zzz","to":"www"},"reason":"원본 없음"},{"mapping":{"kind":"column","from":"a","to":"b"},"reason":"테이블 없음"},{"mapping":{"kind":"table","from":"q","to":"r","source":"dms"},"reason":"원본 없음"}]"#).unwrap();
        let ignored = find_ignored_renames(&base, &target, &tables, &renames);
        assert_eq!(serde_json::to_value(ignored).unwrap(), expected);
    }
}
