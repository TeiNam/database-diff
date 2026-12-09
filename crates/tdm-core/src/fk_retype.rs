//! fk-retype.ts: FK 로 묶인 컬럼의 타입·문자셋·콜레이션이 바뀌면 FK 정의가 같아도 다시 만들어야 한다. MODIFY 만 하면
//! FOREIGN_KEY_CHECKS=0 이어도 error 3780 (MySQL 8.0/8.4 실측). 그런 FK 를 'modify' 로 표시해 1단계 DROP·8단계 ADD 로 보낸다
use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use crate::auto_name::renamed_fk_names;
use crate::charset_ddl::effective_charset_changes;
use crate::diff::{Change, Op, TableDiff, has_text, sorted_utf16};
use crate::model::{ForeignKey, Table};

/// FK 변경 사유 표식 (fields). 정의는 같고 묶인 컬럼 타입이 바뀌어 다시 만든다
pub const RETYPED_FIELD: &str = "columnType";
const RETYPE_FIELDS: [&str; 3] = ["type", "charset", "collation"];

/// 테이블(TARGET 이름) → 타입·문자셋·콜레이션이 바뀌는 컬럼(TARGET 이름). 찾기만 하므로 순서는 없다
type Retyped = HashMap<String, HashSet<String>>;

/// 테이블 기본 문자셋을 상속하는 컬럼은 컬럼 diff 가 없어도 실효 문자셋이 바뀌므로 함께 본다 (CONVERT TO 도 error 3780).
/// 같은 테이블 이름이 또 나오면 TS Map 처럼 뒤의 것이 덮는다
fn retyped_columns<'a>(diffs: impl IntoIterator<Item = &'a TableDiff>) -> Retyped {
    diffs
        .into_iter()
        .filter_map(|d| {
            let columns = d
                .columns
                .iter()
                .filter(|c| {
                    matches!(c.op, Op::Modify | Op::Rename)
                        && c.fields.iter().any(|f| RETYPE_FIELDS.contains(&f.as_str()))
                })
                .map(|c| c.name.clone());
            let names: HashSet<String> = columns.chain(effective_charset_changes(d)).collect();
            (!names.is_empty()).then(|| (d.name.clone(), names))
        })
        .collect()
}

/// diffs: TARGET 이름 → 짝지어진 테이블의 diff. 묶인 컬럼 타입이 바뀌는 변경 없는 FK 를 modify 로 더한 새 diff 들
pub fn with_retyped_foreign_keys(
    diffs: IndexMap<String, TableDiff>,
) -> IndexMap<String, TableDiff> {
    let retyped = retyped_columns(diffs.values());
    if retyped.is_empty() {
        return diffs;
    }
    diffs
        .into_iter()
        .map(|(name, d)| (name, add_retyped(d, &retyped)))
        .collect()
}

/// FK 의 로컬 컬럼이나 (같은 스키마) 참조 컬럼 중 타입·문자셋·콜레이션이 바뀌는 것이 있는지
fn touches(table: &str, f: &ForeignKey, retyped: &Retyped) -> bool {
    let has = |t: &str, c: &String| retyped.get(t).is_some_and(|columns| columns.contains(c));
    f.columns.iter().any(|c| has(table, c))
        || (f.ref_schema.is_none() && f.ref_columns.iter().any(|c| has(&f.ref_table, c)))
}

fn add_retyped(d: TableDiff, retyped: &Retyped) -> TableDiff {
    let extra = match (&d.from, &d.to) {
        (Some(from), Some(to))
            if !d.unparsed && !has_text(&from.parse_error) && !has_text(&to.parse_error) =>
        {
            retyped_fks(&d, from, to, retyped)
        }
        _ => vec![],
    };
    if extra.is_empty() {
        return d;
    }
    TableDiff {
        foreign_keys: d.foreign_keys.into_iter().chain(extra).collect(),
        ..d
    }
}

/// 다시 만들 FK: 이미 바뀐 FK 는 빼고, rename 뒤 이름으로 BASE 짝이 있는 것만. from 은 그 BASE FK 를 TARGET 이름으로 고친 사본이다
fn retyped_fks(
    d: &TableDiff,
    from: &Table,
    to: &Table,
    retyped: &Retyped,
) -> Vec<Change<ForeignKey>> {
    let changed: HashSet<&str> = d.foreign_keys.iter().map(|f| f.name.as_str()).collect();
    let names = renamed_fk_names(&from.foreign_keys, &from.name, &to.name);
    // TS names.indexOf: 같은 이름이 여럿이면 처음 위치 (뒤에서부터 넣어 앞의 것이 남는다)
    let first: HashMap<&str, usize> = names
        .iter()
        .enumerate()
        .rev()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    to.foreign_keys
        .iter()
        .filter_map(|fk| {
            let base = from.foreign_keys.get(*first.get(fk.name.as_str())?)?;
            if changed.contains(fk.name.as_str()) || !touches(&d.name, fk, retyped) {
                return None;
            }
            Some(Change {
                op: Op::Modify,
                name: fk.name.clone(),
                old_name: None,
                from: Some(ForeignKey {
                    name: fk.name.clone(),
                    ..base.clone()
                }),
                to: Some(fk.clone()),
                fields: vec![RETYPED_FIELD.to_owned()],
            })
        })
        .collect()
}

/// 묶음의 대표. TS 재귀 find 를 반복으로 옮겼다 (긴 사슬도 스택을 쓰지 않는다). parent 는 대표끼리만 이으므로 순환이 없다
fn root<'a>(parent: &HashMap<&'a str, &'a str>, name: &'a str) -> &'a str {
    let mut current = name;
    while let Some(&p) = parent.get(current) {
        if p == current {
            break;
        }
        current = p;
    }
    current
}

/// FK 로 묶여 타입·문자셋·콜레이션이 함께 바뀌는 테이블 묶음 (TARGET 이름 → 묶음의 테이블, 기본 sort 순서). 묶음 중 한 테이블의 문장만
/// 실행하면 다른 테이블의 FK 해제·재추가가 없어 error 3780 으로 실패하므로 객체 카드 복사는 묶음 전체의 문장을 함께 낸다.
/// 묶음 순서는 출력(`Statement.depends`)에 보이므로 UTF-16 순서로 정렬한다 (판정 9: cmp_utf16 은 전순서)
pub fn retype_groups(tables: &[TableDiff]) -> IndexMap<String, Vec<String>> {
    let retyped = retyped_columns(tables);
    let names: IndexSet<&str> = tables.iter().map(|d| d.name.as_str()).collect();
    let mut parent: HashMap<&str, &str> = HashMap::new();
    for d in tables {
        let linked = d
            .foreign_keys
            .iter()
            .filter(|f| f.op == Op::Modify)
            .filter_map(|f| {
                f.to.as_ref().filter(|to| {
                    to.ref_schema.is_none()
                        && names.contains(to.ref_table.as_str())
                        && touches(&d.name, to, &retyped)
                })
            });
        for to in linked {
            let (a, b) = (root(&parent, &d.name), root(&parent, &to.ref_table));
            if a != b {
                parent.insert(a, b);
            }
        }
    }
    let mut groups: HashMap<&str, Vec<&str>> = HashMap::new();
    for &name in &names {
        groups.entry(root(&parent, name)).or_default().push(name);
    }
    let sorted: HashMap<&str, Vec<String>> = groups
        .into_iter()
        .filter(|(_, g)| g.len() > 1)
        .map(|(r, g)| (r, sorted_utf16(g.into_iter().map(str::to_owned).collect())))
        .collect();
    names
        .iter()
        .filter_map(|&name| {
            let group = sorted.get(root(&parent, name))?;
            Some((name.to_owned(), group.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::diff::tests::{col, fk, idx, model, same, summary, table};
    use crate::diff::{Change, Op, diff_schemas};
    use crate::model::ForeignKey;

    /// 묶인 컬럼 타입이 바뀌면 변경 없는 FK 를 columnType 으로 다시 만든다. 묶음은 기본 sort(UTF-16) 순서다:
    /// '😀'(U+D83D…) 가 '｡'(U+FF61) 보다 앞선다 — UTF-8 바이트 순서와 반대다 (TS 탐침 L)
    #[test]
    fn retyped_fk_is_recreated_and_groups_sort_utf16() {
        let parent = |ty: &str| {
            table(
                json!({"name": "｡", "columns": [col("a", ty)], "indexes": [idx("PRIMARY", "PRIMARY", &["a"])]}),
            )
        };
        let child = |ty: &str| {
            table(
                json!({"name": "😀", "columns": [col("a", ty)], "foreignKeys": [fk("f", &["a"], "｡", &["a"])]}),
            )
        };
        let d = diff_schemas(
            &model(&[parent("int"), child("int")]),
            &model(&[parent("bigint"), child("bigint")]),
            &[],
        );
        let tables: Vec<_> = d
            .tables
            .iter()
            .map(|t| (t.op, &t.name, summary(&t.foreign_keys)))
            .collect();
        same(
            &tables,
            r#"[["modify","｡",[]],["modify","😀",[["modify","f",["columnType"]]]]]"#,
        );
        let from = d.tables[1].foreign_keys[0].from.as_ref().map(|f| &f.name);
        assert_eq!(from.map(String::as_str), Some("f"));
        let groups: Vec<_> = retype_groups(&d.tables).into_iter().collect();
        same(&groups, r#"[["｡",["😀","｡"]],["😀",["😀","｡"]]]"#);
    }

    /// 타입이 바뀐 컬럼 a 와 다음 테이블을 참조하는 FK 를 가진 diff (TS find 재귀 :54 의 사슬)
    fn chained(i: usize, last: usize) -> TableDiff {
        let next = format!("t{}", (i + 1).min(last));
        TableDiff {
            op: Op::Modify,
            name: format!("t{i}"),
            old_name: None,
            from: None,
            to: None,
            columns: vec![Change {
                op: Op::Modify,
                name: "a".into(),
                old_name: None,
                from: None,
                to: None,
                fields: vec!["type".into()],
            }],
            moved: vec![],
            indexes: vec![],
            foreign_keys: vec![Change {
                op: Op::Modify,
                name: "f".into(),
                old_name: None,
                from: None,
                to: Some(ForeignKey {
                    name: "f".into(),
                    columns: vec!["a".into()],
                    ref_schema: None,
                    ref_table: next,
                    ref_columns: vec!["a".into()],
                    on_delete: None,
                    on_update: None,
                }),
                fields: vec![RETYPED_FIELD.into()],
            }],
            checks: vec![],
            options: vec![],
            partition: None,
            skipped: vec![],
            unparsed: false,
        }
    }

    /// 조사 §5.2 재귀 find :54 는 반복으로 옮겼다: 긴 사슬도 스택을 쓰지 않는다. 묶음은 이름순 (t10 < t2)
    #[test]
    fn retype_groups_follow_long_chains() {
        let tables: Vec<TableDiff> = (0..12).map(|i| chained(i, 11)).collect();
        let groups = retype_groups(&tables);
        assert_eq!(groups.len(), 12);
        same(
            &groups["t0"],
            r#"["t0","t1","t10","t11","t2","t3","t4","t5","t6","t7","t8","t9"]"#,
        );
        let names: Vec<String> = (0..=200_000).map(|i| format!("t{i}")).collect();
        let deep: HashMap<&str, &str> = names
            .windows(2)
            .map(|w| (w[0].as_str(), w[1].as_str()))
            .collect();
        assert_eq!(root(&deep, "t0"), "t200000");
    }

    fn sql_tables(base: &str, target: &str) -> Vec<TableDiff> {
        let model = |sql: &str| crate::parse_dump::parse_sql_dump(sql).unwrap().model;
        diff_schemas(&model(base), &model(target), &[]).tables
    }

    fn parent(name: &str, ty: &str) -> String {
        format!(
            "CREATE TABLE `{name}` (\n  `id` {ty} NOT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB;"
        )
    }

    fn child(name: &str, ty: &str, reference: &str) -> String {
        format!(
            "CREATE TABLE `{name}` (\n  `id` int NOT NULL,\n  `pid` {ty} DEFAULT NULL,\n  KEY `fk_{name}` (`pid`),\n  CONSTRAINT `fk_{name}` FOREIGN KEY (`pid`) REFERENCES {reference} (`id`)\n) ENGINE=InnoDB;"
        )
    }

    fn groups_of(tables: &[TableDiff]) -> Vec<(String, Vec<String>)> {
        retype_groups(tables).into_iter().collect()
    }

    /// carry(Task 8 리뷰 Minor 3): 다른 스키마 참조(refSchema)·새로 추가하는 FK(op add)·diff 밖 테이블 참조는 묶지 않는다
    /// (TS 탐침 /tmp/rust-core-t10/probe/carry.out R1·R2·R3)
    #[test]
    fn retype_groups_skip_unlinkable_fks() {
        let r1 = sql_tables(
            &[parent("p", "int"), child("c", "int", "`other`.`p`")].join("\n"),
            &[parent("p", "bigint"), child("c", "bigint", "`other`.`p`")].join("\n"),
        );
        same(
            &r1.iter()
                .map(|d| (d.op, &d.name, summary(&d.foreign_keys)))
                .collect::<Vec<_>>(),
            r#"[["modify","p",[]],["modify","c",[["modify","fk_c",["columnType"]]]]]"#,
        );
        let plain_child =
            "CREATE TABLE `c` (\n  `id` int NOT NULL,\n  `pid` int DEFAULT NULL\n) ENGINE=InnoDB;";
        let r2 = sql_tables(
            &[parent("p", "int"), plain_child.to_owned()].join("\n"),
            &[parent("p", "bigint"), child("c", "bigint", "`p`")].join("\n"),
        );
        same(
            &r2.iter()
                .map(|d| (d.op, &d.name, summary(&d.foreign_keys)))
                .collect::<Vec<_>>(),
            r#"[["modify","p",[]],["modify","c",[["add","fk_c",[]]]]]"#,
        );
        let r3 = sql_tables(
            &[parent("p", "int"), child("c", "int", "`p`")].join("\n"),
            &[parent("p", "int"), child("c", "bigint", "`p`")].join("\n"),
        );
        same(
            &r3.iter()
                .map(|d| (d.op, &d.name, summary(&d.foreign_keys)))
                .collect::<Vec<_>>(),
            r#"[["modify","c",[["modify","fk_c",["columnType"]]]]]"#,
        );
        for tables in [r1, r2, r3] {
            assert!(groups_of(&tables).is_empty());
        }
    }

    /// carry: 서로 묶이지 않은 묶음은 따로 낸다. 키 순서는 TABLE diff 순서다 (탐침 R4)
    #[test]
    fn retype_groups_keep_separate_groups() {
        let tables = sql_tables(
            &[
                parent("p1", "int"),
                child("c1", "int", "`p1`"),
                parent("p2", "int"),
                child("c2", "int", "`p2`"),
            ]
            .join("\n"),
            &[
                parent("p1", "bigint"),
                child("c1", "bigint", "`p1`"),
                parent("p2", "bigint"),
                child("c2", "bigint", "`p2`"),
            ]
            .join("\n"),
        );
        same(
            &groups_of(&tables),
            r#"[["p1",["c1","p1"]],["c1",["c1","p1"]],["p2",["c2","p2"]],["c2",["c2","p2"]]]"#,
        );
    }
}
