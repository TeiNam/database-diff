//! alter-table.ts 의 컬럼 단계: 1) 기존 컬럼 삭제 2) 기존 컬럼 변경 (이름은 문장 전 기준) 3) 컬럼 추가 4) 위치, 그리고 지우거나 이름을 바꾸는 컬럼의 의존 검사
use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use super::parse::{Clause, ColumnSet};
use crate::apply::keys::{
    KeyDrop, KeyDropKind, expr_uses, is_sole_column_check, partition_columns,
};
use crate::apply::limits::assert_column_count;
use crate::apply::normalize_mysql::{
    TableCharset, base_type, effective_collation, finalize_column, is_no_literal_default,
    normalize_default, table_charset,
};
use crate::apply::session::assert_utc_timestamp_default;
use crate::apply::state::{State, child_tables, find_column, is_referenced_column, same_name};
use crate::apply::types::{ColumnSpec, DefaultSpec, Position, RE_EXPORT, fail};
use crate::error::CoreError;
use crate::model::{Column, Table};

/// 컬럼 절을 적용한 결과. columns: 새 컬럼 목록 (None: 문장 앞 목록에 patches 만 덮어쓴다), dropped: 지운 컬럼 (소문자), renamed: 문장 전 이름(소문자) → 새 이름
pub(super) struct ColumnChange {
    pub columns: Option<Vec<Column>>,
    /// columns 가 None 일 때 문장 앞 목록에서 바꿀 (자리, 새 컬럼): 기본값·가시성만 바꾸는 ALTER COLUMN
    pub patches: Vec<(usize, Column)>,
    pub dropped: IndexSet<String>,
    pub renamed: IndexMap<String, String>,
}

/// 컬럼 목록의 한 자리. id: 옮기는 MODIFY·CHANGE 가 가리키는 이름표 (TS 는 객체 자체), from: 문장 전 이름 (새 컬럼은 없음)
struct Entry {
    id: usize,
    from: Option<String>,
    col: Column,
}

pub(super) fn key_drops(clauses: &[Clause]) -> Vec<KeyDrop> {
    clauses
        .iter()
        .filter_map(|x| match x {
            Clause::DropKey(d) => Some(d.clone()),
            _ => None,
        })
        .collect()
}

/// 단계 1) ~ 4). 컬럼이 많은 테이블에서 문장마다 컬럼을 모두 다시 훑지 않도록 (리뷰 4회차 M-2) 컬럼 절이 없는 문장(COMMENT·키·이름 변경)은 컬럼을 그대로 두고,
/// 컬럼 이름·자리가 그대로인 문장은 이름 중복 검사와 이름 추적을 건너뛴다 (결과가 같다)
pub(super) fn apply_column_clauses(
    st: &mut State,
    before: &Table,
    clauses: &[Clause],
) -> Result<ColumnChange, CoreError> {
    let dropped = dropped_columns(before, clauses)?;
    let adds = clauses
        .iter()
        .filter(|x| matches!(x, Clause::Add { .. }))
        .count();
    // 컬럼 1017개 한도 (1117) — 위치를 찾기 전에 보아 계산량을 묶는다
    assert_column_count(before.columns.len().saturating_sub(dropped.len()) + adds)?;
    if !clauses.iter().any(Clause::is_column) {
        let renamed = IndexMap::new();
        return Ok(ColumnChange {
            columns: None,
            patches: Vec::new(),
            dropped,
            renamed,
        });
    }
    let keeps_names = clauses.iter().all(Clause::keeps_column_names);
    let charset = table_charset(&before.options, &st.defaults)?;
    // 기본값·가시성만 바꾸는 문장은 목록을 다시 만들지 않는다 — 이름·자리·타입·NULL 허용이 그대로라 키 단계가 보는 것이 같다 (넓은 테이블에서 문장마다 컬럼을 모두 복사했다)
    let only_sets = clauses
        .iter()
        .filter(|x| x.is_column())
        .all(|x| matches!(x, Clause::AlterColumn { .. }));
    if only_sets {
        let patches = alter_column_patches(st, before, clauses, &charset)?;
        return Ok(ColumnChange {
            columns: None,
            patches,
            dropped,
            renamed: IndexMap::new(),
        });
    }
    let entries = arrange_columns(st, before, clauses, &charset, &dropped)?;
    if !keeps_names {
        assert_unique_columns(&entries)?;
    }
    let renamed: IndexMap<String, String> = entries
        .iter()
        .filter_map(|e| {
            let from = e.from.as_ref().filter(|from| **from != e.col.name)?;
            Some((from.to_lowercase(), e.col.name.clone()))
        })
        .collect();
    assert_no_dependents(st, before, &dropped, &renamed, &key_drops(clauses))?;
    if !keeps_names {
        update_column_origins(st, &before.name, &entries);
    }
    let columns = entries.into_iter().map(|e| e.col).collect();
    Ok(ColumnChange {
        columns: Some(columns),
        patches: Vec::new(),
        dropped,
        renamed,
    })
}

/// ALTER COLUMN 절만 있는 문장: change_columns 와 같은 차례·검사로 바꿀 컬럼의 (자리, 새 컬럼). 지우거나 이름을 바꾸는 컬럼이 없어 의존 검사도 없다
fn alter_column_patches(
    st: &State,
    before: &Table,
    clauses: &[Clause],
    charset: &TableCharset,
) -> Result<Vec<(usize, Column)>, CoreError> {
    let mut patches: Vec<(usize, Column)> = Vec::new();
    for x in clauses {
        let Clause::AlterColumn { old, set } = x else {
            continue;
        };
        let key = old.to_lowercase();
        let found = before
            .columns
            .iter()
            .enumerate()
            .find(|(_, c)| c.name.to_lowercase() == key);
        let Some((at, col)) = found else {
            return fail(format!("컬럼 `{old}` 이 없습니다 (MySQL 1054)"));
        };
        if patches.iter().any(|(k, _)| *k == at) {
            return fail(format!(
                "한 문장에서 컬럼 `{old}` 을 두 번 바꿀 수 없습니다 (MySQL 1054)"
            ));
        }
        patches.push((at, set_column(st, col, set, charset)?));
    }
    Ok(patches)
}

/// 지우는 컬럼 (소문자 이름). 같은 컬럼을 두 번 지우면 MySQL 은 1091 (대소문자 무시, 실측)
fn dropped_columns(before: &Table, clauses: &[Clause]) -> Result<IndexSet<String>, CoreError> {
    let mut dropped = IndexSet::new();
    for x in clauses {
        let Clause::DropColumn { name } = x else {
            continue;
        };
        let Some(col) = find_column(&before.columns, name) else {
            return fail(format!("컬럼 `{name}` 이 없습니다 (MySQL 1091)"));
        };
        if !dropped.insert(col.name.to_lowercase()) {
            return fail(format!(
                "컬럼 `{name}` 을 두 번 지울 수 없습니다 (MySQL 1091)"
            ));
        }
    }
    Ok(dropped)
}

/// 단계 2) 기존 컬럼 변경 3) 컬럼 추가 4) 위치. 컬럼을 더하는 절과 FIRST·AFTER 를 준 MODIFY·CHANGE 는 절 순서대로 하나씩 목록에 넣는다 — MySQL 8.0.46·8.4.11 실측:
/// AFTER 는 그때까지 목록에 든 컬럼(바뀐 컬럼은 새 이름)만 보므로, 뒤 절에서 더하거나 옮기는 컬럼을 앞서 가리키면 1054. 옮기는 컬럼은 옮기기 전 자리에 있다가 자기 절 차례에 빠져나온다
fn arrange_columns(
    st: &State,
    before: &Table,
    clauses: &[Clause],
    charset: &TableCharset,
    dropped: &IndexSet<String>,
) -> Result<Vec<Entry>, CoreError> {
    let mut list: Vec<Entry> = before
        .columns
        .iter()
        .filter(|col| dropped.is_empty() || !dropped.contains(&col.name.to_lowercase()))
        .enumerate()
        .map(|(id, col)| Entry {
            id,
            from: Some(col.name.clone()),
            col: col.clone(),
        })
        .collect();
    let moved = change_columns(st, before, &mut list, clauses, charset)?;
    let mut next_id = list.len();
    for (k, x) in clauses.iter().enumerate() {
        match x {
            Clause::Add { spec, pos } => {
                let col = finalize_in(st, spec, charset)?;
                let e = Entry {
                    id: next_id,
                    from: None,
                    col,
                };
                next_id += 1;
                insert_entry(&mut list, e, pos.as_ref())?;
            }
            Clause::Modify { pos, .. } => {
                let at = moved
                    .get(&k)
                    .and_then(|id| list.iter().position(|e| e.id == *id));
                if let Some(at) = at {
                    let e = list.remove(at);
                    insert_entry(&mut list, e, pos.as_ref())?;
                }
            }
            _ => {}
        }
    }
    Ok(list)
}

/// 바꾸는 절(MODIFY·CHANGE·RENAME COLUMN·ALTER COLUMN)을 컬럼에 적용한다. 돌려주는 값: 위치가 있는 MODIFY·CHANGE 절의 자리 → 그 컬럼의 id
/// (컬럼 정의(타입·이름)는 여기서 바뀌고, 자리는 arrange_columns 가 정한다)
fn change_columns(
    st: &State,
    before: &Table,
    list: &mut [Entry],
    clauses: &[Clause],
    charset: &TableCharset,
) -> Result<HashMap<usize, usize>, CoreError> {
    let mut touched: HashSet<String> = HashSet::new();
    let mut moved = HashMap::new();
    for (k, x) in clauses.iter().enumerate() {
        let (Clause::Modify { old, .. }
        | Clause::RenameColumn { old, .. }
        | Clause::AlterColumn { old, .. }) = x
        else {
            continue;
        };
        let key = old.to_lowercase();
        let found = list.iter_mut().find(|e| {
            e.from
                .as_deref()
                .is_some_and(|from| from.to_lowercase() == key)
        });
        let Some(e) = found else {
            return fail(format!("컬럼 `{old}` 이 없습니다 (MySQL 1054)"));
        };
        if !touched.insert(e.from.clone().unwrap_or_default()) {
            return fail(format!(
                "한 문장에서 컬럼 `{old}` 을 두 번 바꿀 수 없습니다 (MySQL 1054)"
            ));
        }
        match x {
            Clause::RenameColumn { to, .. } => e.col.name.clone_from(to),
            Clause::AlterColumn { set, .. } => e.col = set_column(st, &e.col, set, charset)?,
            Clause::Modify {
                spec, pos, rename, ..
            } => {
                e.col = modified_column(st, before, &e.col, spec, *rename, charset)?;
                if pos.is_some() {
                    moved.insert(k, e.id);
                }
            }
            _ => {}
        }
    }
    Ok(moved)
}

/// MODIFY·CHANGE 정의에는 AS 를 쓸 수 없으므로(파서가 거부한다) 생성 컬럼이면 일반 컬럼으로 바꾸는 절이다. STORED 는 바뀌지만 VIRTUAL 은 MySQL 이 거부한다 (실측 3106)
fn modified_column(
    st: &State,
    before: &Table,
    col: &Column,
    spec: &ColumnSpec,
    rename: bool,
    charset: &TableCharset,
) -> Result<Column, CoreError> {
    if col.generated.as_ref().is_some_and(|g| !g.stored) {
        return fail(format!(
            "VIRTUAL 생성 컬럼 `{}` 은 일반 컬럼으로 바꿀 수 없습니다 — 생성 컬럼의 STORED 여부는 바꿀 수 없습니다 (MySQL 3106)",
            col.name
        ));
    }
    if !rename && spec.name != col.name {
        return fail(format!(
            "MODIFY 에 쓴 이름 `{}` 이 컬럼 `{}` 과 대소문자가 다릅니다 — 이름을 바꾸려면 CHANGE 를 쓰세요",
            spec.name, col.name
        ));
    }
    let next = finalize_in(st, spec, charset)?;
    assert_retype_allowed(st, before, col, &next, charset)?;
    Ok(next)
}

/// ALTER COLUMN 절 (table: 테이블 기본 문자셋 — ENUM·SET 기본값의 멤버 찾기)
fn set_column(
    st: &State,
    col: &Column,
    set: &ColumnSet,
    table: &TableCharset,
) -> Result<Column, CoreError> {
    match set {
        ColumnSet::Default(value) => set_default(st, col, value, table),
        // DROP DEFAULT: DEFAULT 절이 없어진다. NULL 허용 컬럼도 `DEFAULT NULL` 이 사라진다 (MySQL 8.0.46·8.4.11 실측)
        ColumnSet::DropDefault => Ok(Column {
            default: None,
            ..col.clone()
        }),
        ColumnSet::Invisible(invisible) => Ok(Column {
            invisible: *invisible,
            ..col.clone()
        }),
    }
}

/// ALTER COLUMN … SET DEFAULT 값 (MySQL 8.0.46·8.4.11 실측). TEXT·BLOB·JSON·GEOMETRY 는 NULL 이든 리터럴이든 1101 이다 (다른 오류보다 먼저).
/// 생성 컬럼(VIRTUAL·STORED)은 1221. AUTO_INCREMENT 컬럼은 값을 검증한 뒤 받지만 SHOW CREATE 에 기본값이 찍히지 않아 저장하지 않는다
fn set_default(
    st: &State,
    col: &Column,
    value: &DefaultSpec,
    table: &TableCharset,
) -> Result<Column, CoreError> {
    let base = base_type(&col.r#type);
    if is_no_literal_default(base) {
        return fail(format!(
            "{} 컬럼 `{}` 에는 기본값을 쓸 수 없습니다 (MySQL 1101)",
            base.to_uppercase(),
            col.name
        ));
    }
    if col.generated.is_some() {
        return fail(format!(
            "생성 컬럼 `{}` 에는 DEFAULT 를 쓸 수 없습니다 (MySQL 1221)",
            col.name
        ));
    }
    let normalized = normalize_default(value, col, table)?;
    assert_utc_timestamp_default(st, &col.name, &col.r#type, Some(value))?;
    let default = if col.auto_increment { None } else { normalized };
    Ok(Column {
        default,
        ..col.clone()
    })
}

/// 컬럼 정의 → Column. 세션 time_zone 을 UTC 로 정하지 않은 TIMESTAMP 리터럴 기본값은 받지 않는다 (값 검사(1067)가 먼저다)
fn finalize_in(st: &State, spec: &ColumnSpec, charset: &TableCharset) -> Result<Column, CoreError> {
    let col = finalize_column(spec, charset)?;
    assert_utc_timestamp_default(st, &spec.name, &spec.r#type, spec.default.as_ref())?;
    Ok(col)
}

fn insert_entry(list: &mut Vec<Entry>, e: Entry, pos: Option<&Position>) -> Result<(), CoreError> {
    match pos {
        None => list.push(e),
        Some(Position::First) => list.insert(0, e),
        Some(Position::After(after)) => {
            let key = after.to_lowercase();
            let Some(at) = list.iter().position(|x| x.col.name.to_lowercase() == key) else {
                return fail(format!(
                    "AFTER 에 쓴 컬럼 `{after}` 이 없습니다 (MySQL 1054)"
                ));
            };
            list.insert(at + 1, e);
        }
    }
    Ok(())
}

fn assert_unique_columns(entries: &[Entry]) -> Result<(), CoreError> {
    if entries.is_empty() {
        return fail("테이블의 모든 컬럼을 지울 수 없습니다 — DROP TABLE 을 쓰세요 (MySQL 1090)");
    }
    let mut seen = HashSet::new();
    for e in entries {
        if !seen.insert(e.col.name.to_lowercase()) {
            return fail(format!(
                "컬럼 `{}` 이 두 번 있습니다 (MySQL 1060)",
                e.col.name
            ));
        }
    }
    Ok(())
}

/// 지우거나 이름을 바꾸는 컬럼을 쓰는 것: 생성 컬럼(3108)·CHECK(3959, 그 컬럼만 쓰는 CHECK 를 지울 때는 제외)·함수 인덱스(3837)·파티션 식(3855)은 MySQL 이 거부하고,
/// 지우는 컬럼을 쓰는 FK 는 자기 쪽 1828, 다른 테이블(자기 참조 포함) 쪽 1829. 같은 문장에서 함께 지우는 키는 빼고 본다
fn assert_no_dependents(
    st: &State,
    t: &Table,
    dropped: &IndexSet<String>,
    renamed: &IndexMap<String, String>,
    key_drops: &[KeyDrop],
) -> Result<(), CoreError> {
    if dropped.is_empty() && renamed.is_empty() {
        return Ok(());
    }
    let key_dropped = |what: KeyDropKind, name: &str| {
        key_drops.iter().any(|d| {
            (d.what == what || d.what == KeyDropKind::Constraint) && same_name(&d.name, name)
        })
    };
    for name in dropped.iter().chain(renamed.keys()) {
        assert_no_expression_dependents(t, name, dropped, &key_dropped)?;
    }
    for name in dropped {
        let own = t.foreign_keys.iter().find(|f| {
            !key_dropped(KeyDropKind::Fk, &f.name) && f.columns.iter().any(|c| same_name(c, name))
        });
        if let Some(own) = own {
            return fail(format!(
                "FK `{}` 가 쓰는 컬럼 `{name}` 은 지울 수 없습니다 (MySQL 1828)",
                own.name
            ));
        }
        // 참조 색인: 아무 FK 도 참조하지 않는 컬럼이면 자식 테이블을 훑지 않는다
        if is_referenced_column(st, &t.name, name) {
            assert_no_child_reference(st, t, name, &key_dropped)?;
        }
    }
    Ok(())
}

/// 생성 컬럼·CHECK·파티션 식·함수 인덱스가 컬럼 name(소문자)을 쓰면 거부한다
fn assert_no_expression_dependents(
    t: &Table,
    name: &str,
    dropped: &IndexSet<String>,
    key_dropped: &impl Fn(KeyDropKind, &str) -> bool,
) -> Result<(), CoreError> {
    let refuse = |subject: &str, errno: u32| {
        fail(format!(
            "{subject} 쓰는 컬럼 `{name}` 은 지우거나 이름을 바꿀 수 없습니다 (MySQL {errno})"
        ))
    };
    let generated = t.columns.iter().find(|c| {
        c.generated
            .as_ref()
            .is_some_and(|g| !dropped.contains(&c.name.to_lowercase()) && expr_uses(&g.expr, name))
    });
    if let Some(g) = generated {
        return refuse(&format!("생성 컬럼 `{}` 이", g.name), 3108);
    }
    let check = t.checks.iter().find(|k| {
        !key_dropped(KeyDropKind::Check, &k.name)
            && expr_uses(&k.expr, name)
            && !is_sole_column_check(k, dropped)
    });
    if let Some(check) = check {
        return refuse(&format!("CHECK `{}` 이", check.name), 3959);
    }
    let lower = name.to_lowercase();
    if t.partition
        .as_ref()
        .is_some_and(|p| partition_columns(p).contains(&lower))
    {
        return refuse("파티션 식이", 3855);
    }
    let function = t.indexes.iter().find(|i| {
        !key_dropped(KeyDropKind::Index, &i.name)
            && i.parts
                .iter()
                .any(|p| p.expr.as_deref().is_some_and(|e| expr_uses(e, name)))
    });
    match function {
        Some(i) => refuse(&format!("함수 인덱스 `{}` 이", i.name), 3837),
        None => Ok(()),
    }
}

/// 다른 테이블(자기 참조 포함)의 FK 가 지우는 컬럼 name 을 참조하면 1829 (자기 참조 FK 를 같은 문장에서 지우면 뺀다).
/// ALTER 하는 테이블은 st.model 에서 꺼낸 자리라 이름과 옛 FK 만 남아 있다 (state::take_table)
fn assert_no_child_reference(
    st: &State,
    t: &Table,
    name: &str,
    key_dropped: &impl Fn(KeyDropKind, &str) -> bool,
) -> Result<(), CoreError> {
    for child in child_tables(st, &t.name) {
        let fk = child.foreign_keys.iter().find(|f| {
            f.ref_table == t.name
                && f.ref_schema.is_none()
                && !(child.name == t.name && key_dropped(KeyDropKind::Fk, &f.name))
                && f.ref_columns.iter().any(|c| same_name(c, name))
        });
        if let Some(fk) = fk {
            return fail(format!(
                "`{}` 의 FK `{}` 가 참조하는 컬럼 `{name}` 은 지울 수 없습니다 (MySQL 1829)",
                child.name, fk.name
            ));
        }
    }
    Ok(())
}

/// FK 로 이어진 컬럼(자기 FK 컬럼·다른 테이블이 참조하는 컬럼)의 타입·콜레이션 변경은 1차 범위 밖 (MySQL 3780 과 허용 사례를 가르지 않는다)
fn assert_retype_allowed(
    st: &State,
    t: &Table,
    old: &Column,
    next: &Column,
    charset: &TableCharset,
) -> Result<(), CoreError> {
    if old.r#type == next.r#type
        && effective_collation(old, charset)? == effective_collation(next, charset)?
    {
        return Ok(());
    }
    let linked = t
        .foreign_keys
        .iter()
        .any(|f| f.columns.iter().any(|c| same_name(c, &old.name)))
        || is_referenced_column(st, &t.name, &old.name);
    if linked {
        return fail(format!(
            "FK 로 이어진 컬럼 `{}` 의 타입·문자셋 변경은 1차 지원 범위가 아닙니다 — {RE_EXPORT}",
            old.name
        ));
    }
    Ok(())
}

/// 컬럼 이름 추적을 새 목록으로 (새 컬럼은 None, 남은 컬럼은 문장 전 이름의 기준 이름)
fn update_column_origins(st: &mut State, table: &str, entries: &[Entry]) {
    let before = st.origins.columns.get(table);
    let origin = |from: &Option<String>| {
        let from = from.as_ref()?;
        before.and_then(|m| m.get(from)).cloned().flatten()
    };
    let next: IndexMap<String, Option<String>> = entries
        .iter()
        .map(|e| (e.col.name.clone(), origin(&e.from)))
        .collect();
    st.origins.columns.insert(table.to_owned(), next);
}
