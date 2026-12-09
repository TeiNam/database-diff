//! 문장 끝 테이블 검사 (MySQL 이 거부하는 상태): AUTO_INCREMENT(1075), 보이는 컬럼(4028), 파티션 키(1503), FK 를 받치는 인덱스(1553)
use std::collections::HashMap;

use indexmap::{IndexMap, IndexSet};

use super::{expr_columns, is_fk_key};
use crate::apply::state::{State, child_tables, has_other_child, ref_lists, same_name};
use crate::apply::types::fail;
use crate::error::CoreError;
use crate::lexer::{TokenType, tokenize};
use crate::model::{IndexKind, Partitioning, Table};

/// 파티션 식이 쓰는 컬럼 (소문자). HASH·RANGE·LIST 의 식은 컬럼을 백틱으로 찍고, KEY·COLUMNS 의 컬럼 목록은 백틱 없이 (필요할 때만 백틱) 찍는다 (8.0.46·8.4.11 실측).
/// 컬럼 목록이 없는 KEY () 는 PRIMARY KEY 를 쓰므로 빈 집합이다
pub fn partition_columns(p: &Partitioning) -> IndexSet<String> {
    if !(p.method.ends_with("COLUMNS") || p.method.ends_with("KEY")) {
        return expr_columns(&p.expr);
    }
    // 렉서 오류(LexError)면 빈 집합 (tokenize 는 LexError 만 낸다)
    let Ok(toks) = tokenize(&p.expr) else {
        return IndexSet::new();
    };
    toks.iter()
        .filter(|t| matches!(t.t, TokenType::Ident | TokenType::Word))
        .map(|t| t.v.to_lowercase())
        .collect()
}

/// PRIMARY KEY·UNIQUE 는 파티션 컬럼을 (prefix 없이) 모두 포함해야 한다 (MySQL 1503)
fn assert_partition_keys(t: &Table) -> Result<(), CoreError> {
    let columns = t
        .partition
        .as_ref()
        .map(partition_columns)
        .unwrap_or_default();
    if columns.is_empty() {
        return Ok(());
    }
    for i in &t.indexes {
        if !matches!(i.kind, IndexKind::Primary | IndexKind::Unique) {
            continue;
        }
        let have: IndexSet<String> = i
            .parts
            .iter()
            .filter(|p| p.length.is_none())
            .filter_map(|p| p.column.as_deref().map(str::to_lowercase))
            .collect();
        if columns.iter().all(|c| have.contains(c)) {
            continue;
        }
        let key = match i.kind {
            IndexKind::Primary => "PRIMARY KEY".to_owned(),
            _ => format!("UNIQUE 인덱스 `{}`", i.name),
        };
        let listed: Vec<String> = columns.iter().map(|c| format!("`{c}`")).collect();
        return fail(format!(
            "{key} 는 파티션 식이 쓰는 컬럼 {} 을 모두 포함해야 합니다 (MySQL 1503)",
            listed.join(", ")
        ));
    }
    Ok(())
}

/// 문장 끝 검사: AUTO_INCREMENT 는 하나이고 인덱스 첫 컬럼(1075), 보이는 컬럼 하나 이상(4028), 파티션 컬럼을 모두 포함한 PRIMARY KEY·UNIQUE(1503),
/// 모든 FK 에 받치는 인덱스 — 자기 쪽과 부모 쪽 (1553, 정렬 방향은 보지 않는다). renamed: 이 문장에서 바뀐 t 의 컬럼 이름 (다른 테이블 FK 의 참조 이름은 아직 옛 이름)
pub fn check_table(
    st: &State,
    t: &Table,
    renamed: &IndexMap<String, String>,
) -> Result<(), CoreError> {
    let autos: Vec<&str> = t
        .columns
        .iter()
        .filter(|c| c.auto_increment)
        .map(|c| c.name.as_str())
        .collect();
    if autos.len() > 1 {
        return fail("AUTO_INCREMENT 컬럼은 하나만 둘 수 있습니다 (MySQL 1075)");
    }
    if let Some(auto) = autos.first() {
        let is_first = |i: &crate::model::Index| {
            i.parts
                .first()
                .and_then(|p| p.column.as_deref())
                .is_some_and(|c| same_name(c, auto))
        };
        if !t.indexes.iter().any(is_first) {
            return fail(format!(
                "AUTO_INCREMENT 컬럼 `{auto}` 은 인덱스의 첫 컬럼이어야 합니다 (MySQL 1075)"
            ));
        }
    }
    if t.columns.iter().all(|c| c.invisible) {
        return fail("보이는 컬럼이 하나 이상 있어야 합니다 (MySQL 4028)");
    }
    assert_partition_keys(t)?;
    let mut keys = KeyLookup::new(t);
    for fk in &t.foreign_keys {
        if !keys.has(&fk.columns) {
            return fail(format!(
                "FK `{}` 에 필요한 인덱스를 지울 수 없습니다 (MySQL 1553)",
                fk.name
            ));
        }
    }
    // 다른 테이블 FK 는 참조 컬럼 목록마다 한 번 본다 (참조 색인 — 자식 테이블이 수천 개여도 문장마다 훑지 않는다). 걸리면 모든 테이블을 차례로 보던 때와
    // 같은 FK 를 알리려고 자식 테이블을 st.model 순서로 다시 본다
    let rename = |n: &String| renamed.get(n).cloned().unwrap_or_else(|| n.clone());
    let is_broken = ref_lists(st, &t.name).into_iter().any(|list| {
        has_other_child(list, &t.name)
            && !keys.has(&list.columns.iter().map(rename).collect::<Vec<_>>())
    });
    if is_broken {
        for child in child_tables(st, &t.name) {
            if child.name != t.name {
                check_child(&mut keys, t, child, false, renamed)?;
            }
        }
    }
    check_child(&mut keys, t, t, true, renamed)
}

/// child 의 FK 중 t 를 참조하는 것이 t 의 키를 쓰는지. is_self: child 가 t 자신이다 (TS `child === t` — 참조 이름이 이미 새 이름이다)
fn check_child(
    keys: &mut KeyLookup,
    t: &Table,
    child: &Table,
    is_self: bool,
    renamed: &IndexMap<String, String>,
) -> Result<(), CoreError> {
    for fk in &child.foreign_keys {
        if fk.ref_table != t.name || fk.ref_schema.is_some() {
            continue;
        }
        let refs: Vec<String> = match is_self {
            true => fk.ref_columns.clone(),
            false => fk
                .ref_columns
                .iter()
                .map(|n| {
                    renamed
                        .get(&n.to_lowercase())
                        .cloned()
                        .unwrap_or_else(|| n.clone())
                })
                .collect(),
        };
        if !keys.has(&refs) {
            return fail(format!(
                "`{}` 의 FK `{}` 가 쓰는 인덱스를 지울 수 없습니다 (MySQL 1553)",
                child.name, fk.name
            ));
        }
    }
    Ok(())
}

/// 컬럼 목록 → 그 컬럼으로 시작하는 키가 t 에 있는가 (is_fk_key). 같은 컬럼의 FK 가 많아도 컬럼 목록마다 한 번만 키를 훑는다.
/// 열쇠는 소문자 컬럼 목록 그대로다 (TS JSON.stringify — ["a,b"] 와 ["a","b"] 는 다르다)
struct KeyLookup<'t> {
    t: &'t Table,
    seen: HashMap<Vec<String>, bool>,
}

impl<'t> KeyLookup<'t> {
    fn new(t: &'t Table) -> Self {
        Self {
            t,
            seen: HashMap::new(),
        }
    }

    fn has(&mut self, columns: &[String]) -> bool {
        let key: Vec<String> = columns.iter().map(|c| c.to_lowercase()).collect();
        if let Some(&known) = self.seen.get(&key) {
            return known;
        }
        let found = self.t.indexes.iter().any(|i| is_fk_key(i, columns));
        self.seen.insert(key, found);
        found
    }
}
