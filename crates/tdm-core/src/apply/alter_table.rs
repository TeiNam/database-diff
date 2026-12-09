//! apply/alter-table.ts: ALTER TABLE 한 문장. 절 순서와 무관하게 MySQL 과 같은 단계로 적용한다 (sql_table.cc mysql_prepare_alter_table):
//! 1) 기존 컬럼 삭제 2) 기존 컬럼 변경 — 이름은 문장 전 컬럼 기준 (RENAME COLUMN a TO b, b TO a 맞바꾸기가 된다) 3) 컬럼 추가
//! 4) 위치(FIRST·AFTER) — 3·4 는 컬럼을 더하는 절과 위치를 준 절을 절 순서대로 하나씩
//! 5) 키 삭제 → 남은 키에 컬럼 삭제·이름 변경 반영 (지우고 같은 이름으로 다시 더한 컬럼의 키는 남는다), 바꾼(MODIFY·CHANGE) 컬럼의 키 파트 길이·타입 맞춤 → 인덱스 이름 변경·가시성
//! 6) 키 추가(컬럼 정의 안의 PRIMARY KEY·UNIQUE 포함), FK 자동 인덱스, FK 이름 순 정렬 7) PRIMARY KEY 컬럼 NOT NULL, 검사(NOT NULL 이 된 SET NULL FK 컬럼 포함)·키 순서
//! 8) 테이블 옵션 9) 다른 테이블 FK 가 참조하는 컬럼 이름 10) 테이블 이름 변경
mod columns;
mod parse;

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use crate::apply::auto_index::{
    FkAutoIndexes, IndexRename, assert_targets_kept, classify_fk_indexes, index_parts, is_flagged,
    plan_auto_keys, rename_provenance, shrunk_indexes, sync_provenance, without_names,
};
use crate::apply::def_parser::{parse_index_body, parse_using};
use crate::apply::keys::{
    KeyDrop, KeyDropKind, KeyOrderContext, add_keys, assert_key_part_bytes,
    assert_readded_keys_fit, check_now_not_null, check_table, drop_keys, drop_sole_column_checks,
    enforce_primary_key_not_null, index_order, is_explicit_null, primary_key_has_nullable,
    refit_key_parts, remap_keys, rename_index, reorder_indexes, set_index_visibility,
    sort_foreign_keys,
};
use crate::apply::limits::{assert_foreign_key_count, assert_key_count};
use crate::apply::options::{assert_inno_db_table, set_option};
use crate::apply::state::{
    State, object_name, rename_ref_columns, replace_table, same_name, take_table,
};
use crate::apply::table_stmt::rename_table;
use crate::apply::types::{ConstraintItem, IndexItem, fail};
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::lexer::{Token, TokenType};
use crate::model::{Column, IndexKind, Table};
use columns::{ColumnChange, apply_column_clauses, key_drops};
use parse::{Clause, parse_clauses};

pub fn alter_table(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let name = object_name(c, st)?;
    let clauses = parse_clauses(c, st)?;
    if clauses.is_empty() {
        return fail("ALTER TABLE 에 바꿀 내용이 없습니다");
    }
    alter_with(st, name, &clauses)
}

/// CREATE [UNIQUE|FULLTEXT|SPATIAL] INDEX name [USING x] ON t (키 파트) [옵션] [ALGORITHM=…] [LOCK=…] = ALTER TABLE t ADD …
pub fn create_index(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let kind = if c.accept_word(&["UNIQUE"]) {
        IndexKind::Unique
    } else if c.accept_word(&["FULLTEXT"]) {
        IndexKind::Fulltext
    } else if c.accept_word(&["SPATIAL"]) {
        IndexKind::Spatial
    } else {
        IndexKind::Index
    };
    c.expect_word(&["INDEX"])?;
    let name = c.ident()?;
    let using = parse_using(c)?;
    c.expect_word(&["ON"])?;
    let table = object_name(c, st)?;
    let rest = without_algorithm_lock(c.toks.get(c.i..).unwrap_or_default());
    let mut index = parse_index_body(&mut Cursor::new(rest, c.src), kind, name)?;
    if let Some(using) = using
        && index.using.as_deref().is_none_or(str::is_empty)
    {
        index.using = Some(using);
    }
    let item = ConstraintItem::Index(IndexItem { index, named: true });
    alter_with(st, table, &[Clause::Key(item)])
}

/// DROP INDEX name ON t [ALGORITHM=…] [LOCK=…] = ALTER TABLE t DROP INDEX name
pub fn drop_index_on(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let name = c.ident()?;
    c.expect_word(&["ON"])?;
    let table = object_name(c, st)?;
    if let Some(t) = without_algorithm_lock(c.toks.get(c.i..).unwrap_or_default()).first() {
        return fail(format!("알 수 없는 내용입니다: {} (MySQL 1064)", t.v));
    }
    let what = if same_name(name, "PRIMARY") {
        KeyDropKind::Primary
    } else {
        KeyDropKind::Index
    };
    let name = name.to_owned();
    alter_with(st, table, &[Clause::DropKey(KeyDrop { what, name })])
}

/// 테이블을 꺼내 절을 적용하고 되돌려 놓는다 (state::take_table — 사본을 만들지 않는다)
fn alter_with(st: &mut State, name: &str, clauses: &[Clause]) -> Result<(), CoreError> {
    let before = take_table(st, name)?;
    assert_inno_db_table(&before)?;
    assert_foreign_key_count(&before)?;
    let (table, renamed) = apply_clauses(st, before, clauses)?;
    replace_table(st, name, table);
    // 9) 다른 테이블 FK 가 참조하는 컬럼 이름 (자기 참조는 remap_keys 가 고쳤다)
    rename_ref_columns(st, name, &renamed.into_iter().collect::<HashMap<_, _>>());
    let rename = clauses.iter().rev().find_map(|x| match x {
        Clause::RenameTable { to } => Some(to),
        _ => None,
    });
    match rename {
        Some(to) if to != name => rename_table(st, name, to),
        _ => Ok(()),
    }
}

/// 절을 MySQL 단계로 적용한 테이블과 이 문장에서 바뀐 컬럼 이름 (소문자 옛 이름 → 새 이름)
fn apply_clauses(
    st: &mut State,
    mut before: Table,
    clauses: &[Clause],
) -> Result<(Table, IndexMap<String, String>), CoreError> {
    let ColumnChange {
        columns,
        patches,
        dropped,
        renamed,
    } = apply_column_clauses(st, &before, clauses)?; // 1) ~ 4)
    let renames: Vec<IndexRename> = clauses
        .iter()
        .filter_map(|x| match x {
            Clause::RenameIndex(r) => Some(r.clone()),
            _ => None,
        })
        .collect();
    // 문장 시작에 아는 출처·덤프 이름으로 가린 FK 자동 인덱스. RENAME INDEX 가 건드린 옛 이름·새 이름은 뺀다 (자동 표시가 지워지고, 다른 인덱스가 그 이름을 이어받는다)
    let touched: Vec<&str> = renames
        .iter()
        .flat_map(|r| [r.old.as_str(), r.to.as_str()])
        .collect();
    let known = st.origins.provenance.get(&before.name);
    let flagged = without_names(&classify_fk_indexes(&before, known)?, &touched);
    // 키를 옮기기 전에 센다 — RENAME INDEX 를 이어 쓰면 지운 컬럼이 없어도 다른 문장 앞 키와 견준다 (shrunk_indexes)
    let parts_before = index_parts(&before);
    let (columns, shares) = take_columns(&mut before, columns, patches, clauses);
    let keeps_old_keys = reads_old_keys(&before, clauses);
    // 5) 키 삭제 → 컬럼 변화 반영 (지우는 컬럼만 쓰는 CHECK 도 함께) → 인덱스 이름 변경·가시성
    let t = keep_keys(
        &mut before,
        columns,
        keeps_old_keys,
        clauses,
        &dropped,
        &renamed,
    )?;
    let before = &before;
    let t = rename_indexes(st, drop_sole_column_checks(t, &dropped), &renames)?;
    let (t, targets) = set_visibility(t, clauses)?;
    let (t, existing) = add_constraints(st, before, t, clauses, &flagged, &renames, &parts_before)?; // 6)
    assert_targets_kept(&t, &targets)?; // 버려진 자동 인덱스에 ALTER INDEX 를 썼으면 1176
    let order = KeyOrderContext {
        before,
        before_columns: &before.columns,
        existing,
        renames: &renames,
    };
    let t = check_keys(st, t, clauses, &renamed, &order, shares)?; // 7)
    let t = finish_table(st, t, clauses, &dropped, &flagged)?; // 8)
    Ok((t, renamed))
}

/// 새 테이블의 컬럼 (columns: 컬럼 절이 만든 목록, None 이면 문장 앞 목록에 patches 를 덮어쓴다). 그 목록이 None 이고 PRIMARY KEY 가 컬럼을 NOT NULL 로 바꾸지 않으면
/// (PRIMARY KEY 를 더하지 않고, 있는 PRIMARY KEY 컬럼이 모두 NOT NULL) 문장 앞 컬럼을 옮겨 쓴다 — TS 는 같은 배열을 나눠 써 문장마다 컬럼을 복사하지 않는다
/// (리뷰 4회차 M-2). 둘째 값: 옮겨 썼는가 — 키 단계가 컬럼을 바꾸지 않아 문장 앞 컬럼은 t 의 컬럼이다 (before.columns 는 비었다, check_keys).
/// patches 는 기본값·가시성만 바꿔 뒤 단계가 문장 앞 컬럼에서 읽는 것(이름·타입·NULL 허용·생성 컬럼)은 그대로다
fn take_columns(
    before: &mut Table,
    columns: Option<Vec<Column>>,
    patches: Vec<(usize, Column)>,
    clauses: &[Clause],
) -> (Vec<Column>, bool) {
    let shares =
        columns.is_none() && !adds_primary_key(clauses) && !primary_key_has_nullable(before);
    let mut columns = match columns {
        Some(columns) => columns,
        None if shares => std::mem::take(&mut before.columns),
        None => before.columns.clone(),
    };
    for (at, col) in patches {
        if let Some(slot) = columns.get_mut(at) {
            *slot = col;
        }
    }
    (columns, shares)
}

/// 키 단계 뒤가 문장 앞 키(before.indexes)를 읽는가. 읽지 않으면 키를 복사하지 않고 옮긴다 (넓은 테이블에서 문장마다 키 파트를 모두 복사했다).
/// 읽는 곳: 이 문장에서 더한 자기 참조 FK 의 문장 앞 인덱스 (1215), 함수 식 파트가 든 UNIQUE 키의 원래 순서 (index_order — 문장 앞 키나 이 문장에서 더한 키에만 있다).
/// 줄어든 키(shrunk_indexes)는 옮기기 전에 센 파트 수로 본다
fn reads_old_keys(before: &Table, clauses: &[Clause]) -> bool {
    clauses.iter().any(|x| matches!(x, Clause::Key(_)))
        || before
            .indexes
            .iter()
            .any(|i| i.parts.iter().any(|p| p.column.is_none()))
}

/// RENAME INDEX (쓴 차례): 인덱스 이름 추적과 출처도 옮긴다
fn rename_indexes(st: &mut State, t: Table, renames: &[IndexRename]) -> Result<Table, CoreError> {
    renames.iter().try_fold(t, |t, r| {
        let t = rename_index(t, &r.old, &r.to)?;
        move_index_origin(st, &t.name, &r.old, &r.to);
        rename_provenance(st, &t.name, &r.old, &r.to);
        Ok(t)
    })
}

/// ALTER INDEX … VISIBLE|INVISIBLE (쓴 차례). 둘째 값: 그 인덱스 이름 (assert_targets_kept)
fn set_visibility(t: Table, clauses: &[Clause]) -> Result<(Table, Vec<&str>), CoreError> {
    let mut t = t;
    let mut targets = Vec::new();
    for x in clauses {
        if let Clause::IndexVisibility { name, invisible } = x {
            t = set_index_visibility(t, name, *invisible)?;
            targets.push(name.as_str());
        }
    }
    Ok((t, targets))
}

/// 단계 5) 키 삭제 → 남은 키에 컬럼 삭제·이름 변경 반영 → 바꾼 컬럼의 키 파트 길이·타입 맞춤. 같은 문장에서 지우고 같은 이름으로 다시 더한 컬럼의 키 파트는
/// 새 컬럼에 남는다 (컬럼 이름이 같아졌을 뿐인 CHANGE·RENAME COLUMN 대상에는 안 남는다 — MySQL 8.0.46·8.4.11 실측)
fn keep_keys(
    before: &mut Table,
    columns: Vec<Column>,
    keeps_old_keys: bool,
    clauses: &[Clause],
    dropped: &IndexSet<String>,
    renamed: &IndexMap<String, String>,
) -> Result<Table, CoreError> {
    let added: HashSet<String> = clauses
        .iter()
        .filter_map(|x| match x {
            Clause::Add { spec, .. } => Some(spec.name.to_lowercase()),
            _ => None,
        })
        .collect();
    let readded: IndexSet<String> = dropped
        .iter()
        .filter(|n| added.contains(*n))
        .cloned()
        .collect();
    let gone: IndexSet<String> = dropped
        .iter()
        .filter(|n| !readded.contains(*n))
        .cloned()
        .collect();
    let t = drop_keys(
        with_columns(before, columns, keeps_old_keys),
        &key_drops(clauses),
    )?;
    let t = remap_keys(t, &gone, renamed);
    assert_readded_keys_fit(before, &t, &readded)?;
    let modified = clauses.iter().filter_map(|x| match x {
        Clause::Modify { spec, .. } => Some(spec.name.to_lowercase()),
        _ => None,
    });
    let changed: IndexSet<String> = modified.chain(readded).collect();
    refit_key_parts(t, &changed)
}

/// TS `{ ...before, columns }`: 컬럼만 바꾼 테이블. 뒤 단계가 문장 앞 테이블에서 읽는 것(이름·컬럼·키·FK)만 복사하고 나머지(CHECK·옵션·파티션 …)는
/// 옮긴다 — TS 는 나눠 써서 문장마다 CHECK 식·파티션 정의를 복사하지 않는다 (Task 14: 파티션 8,192개 × 작은 ALTER 많이가 14.5 초였다).
/// 키도 뒤 단계가 읽지 않으면 옮긴다 (keeps_old_keys — reads_old_keys, before.indexes 는 빈다)
fn with_columns(before: &mut Table, columns: Vec<Column>, keeps_old_keys: bool) -> Table {
    let indexes = match keeps_old_keys {
        true => before.indexes.clone(),
        false => std::mem::take(&mut before.indexes),
    };
    Table {
        kind: before.kind,
        name: before.name.clone(),
        columns,
        indexes,
        foreign_keys: before.foreign_keys.clone(),
        checks: std::mem::take(&mut before.checks),
        options: std::mem::take(&mut before.options),
        partition: before.partition.take(),
        fidelity: before.fidelity,
        unknown: before.unknown.take(),
        comparable_options: before.comparable_options.take(),
        parse_error: before.parse_error.take(),
        raw_ddl: before.raw_ddl.take(),
    }
}

/// 단계 6) 키 추가와 FK 자동 인덱스. 버려지지 않는 키만 세어도 64개를 넘으면 1069 — 이 문장의 키(더한 키·DROP COLUMN 으로 줄어든 키)가 FK 자동 인덱스를 대신하는지 본 뒤 붙인다.
/// 이름 없는 FK 번호는 이 문장 앞의 FK 이름(지우는 것 포함) 기준이고, FK 를 더했으면 SHOW CREATE 순서(이름 순)로 다시 놓는다.
/// 둘째 값: 문장 앞부터 있던 키의 수 (새 키 목록의 앞쪽 — index_order). parts_before: 문장 앞 키의 파트 수 (index_parts)
fn add_constraints(
    st: &mut State,
    before: &Table,
    t: Table,
    clauses: &[Clause],
    flagged: &FkAutoIndexes,
    renames: &[IndexRename],
    parts_before: &HashMap<String, usize>,
) -> Result<(Table, usize), CoreError> {
    let items: Vec<ConstraintItem> = clauses
        .iter()
        .filter_map(|x| match x {
            Clause::Key(item) => Some(item.clone()),
            _ => None,
        })
        .collect();
    let kept = t
        .indexes
        .iter()
        .filter(|i| !is_flagged(flagged, &i.name))
        .count();
    let added = items
        .iter()
        .filter(|i| matches!(i, ConstraintItem::Index(_)))
        .count();
    assert_key_count(kept + added)?;
    let plan = plan_auto_keys(
        &t,
        &items,
        flagged,
        &shrunk_indexes(parts_before, &t, renames),
    )?;
    let names_before: Vec<String> = before.foreign_keys.iter().map(|f| f.name.clone()).collect();
    let next = add_keys(
        st,
        t,
        &items,
        Some(&names_before),
        Some(&plan),
        Some(before),
    )?;
    let existing = plan.kept.len();
    if !items.iter().any(|i| matches!(i, ConstraintItem::Fk(_))) {
        return Ok((next, existing));
    }
    let foreign_keys = sort_foreign_keys(next.foreign_keys);
    Ok((
        Table {
            foreign_keys,
            ..next
        },
        existing,
    ))
}

/// 단계 7) PRIMARY KEY 컬럼 NOT NULL, 검사(NOT NULL 이 된 SET NULL FK 컬럼 포함), 키 순서.
/// shares: t 가 문장 앞 컬럼을 옮겨 받았다 — 키 단계가 바꾸지 않은 그 컬럼이 문장 앞 컬럼이다 (apply_clauses)
fn check_keys(
    st: &State,
    t: Table,
    clauses: &[Clause],
    renamed: &IndexMap<String, String>,
    order: &KeyOrderContext,
    shares: bool,
) -> Result<Table, CoreError> {
    let t = enforce_primary_key_not_null(t, &explicit_null_columns(clauses))?;
    let before_columns = if shares {
        &t.columns
    } else {
        order.before_columns
    };
    check_now_not_null(before_columns, &t, renamed)?;
    check_table(st, &t, renamed)?;
    let order = KeyOrderContext {
        before_columns,
        ..*order
    };
    let at = index_order(&t, Some(&order))?;
    Ok(reorder_indexes(t, &at))
}

/// 키 이름 추적·출처를 새 키 목록에 맞추고 8) 테이블 옵션을 바꾼다. 키 파트 바이트는 이 문장에서 바꾼 ROW_FORMAT 으로 본다
fn finish_table(
    st: &mut State,
    t: Table,
    clauses: &[Clause],
    dropped: &IndexSet<String>,
    flagged: &FkAutoIndexes,
) -> Result<Table, CoreError> {
    sync_index_origins(st, &t);
    sync_provenance(st, &t.name, &t, flagged)?;
    let options = clauses.iter().fold(t.options, |options, x| match x {
        Clause::SetOption { key, value } => set_option(&options, key, value.as_deref()),
        _ => options,
    });
    let t = Table { options, ..t };
    if changes_key_bytes(clauses, dropped) {
        assert_key_part_bytes(&t, &st.defaults)?;
    }
    Ok(t)
}

/// 키 파트의 바이트나 한도를 바꿀 수 있는 문장인가 (assert_key_part_bytes): 키 추가, 키에 든 컬럼의 정의(MODIFY·CHANGE, 지우고 다시 더한 컬럼 — 옛 키 파트를 이어받는다),
/// ROW_FORMAT. 새 컬럼의 ADD 와 그 밖의 절(COMMENT·이름 변경·기본값·삭제 …)만 쓴 문장은 키 파트 바이트도 한도도 그대로라 테이블의 키 파트를 다시 훑지 않는다 (리뷰 4회차 M-2).
/// dropped: 이 문장에서 지운 컬럼 (소문자)
fn changes_key_bytes(clauses: &[Clause], dropped: &IndexSet<String>) -> bool {
    clauses.iter().any(|x| match x {
        Clause::Modify { .. } | Clause::Key(_) => true,
        Clause::Add { spec, .. } => dropped.contains(&spec.name.to_lowercase()),
        Clause::SetOption { key, .. } => key == "ROW_FORMAT",
        _ => false,
    })
}

/// PRIMARY KEY 를 더하는 절이 있는가 (add_keys 가 그 컬럼을 NOT NULL 로 바꾼다)
fn adds_primary_key(clauses: &[Clause]) -> bool {
    clauses.iter().any(|x| {
        matches!(x, Clause::Key(ConstraintItem::Index(item)) if item.index.kind == IndexKind::Primary)
    })
}

/// 이 문장의 컬럼 정의가 NULL 이나 DEFAULT NULL 을 쓴 컬럼의 (최종) 이름, 소문자 — PRIMARY KEY 에 있으면 1171 (enforce_primary_key_not_null)
fn explicit_null_columns(clauses: &[Clause]) -> IndexSet<String> {
    clauses
        .iter()
        .filter_map(|x| match x {
            Clause::Add { spec, .. } | Clause::Modify { spec, .. } if is_explicit_null(spec) => {
                Some(spec.name.to_lowercase())
            }
            _ => None,
        })
        .collect()
}

/// RENAME INDEX: 인덱스 이름 추적을 옛 이름(대소문자 무시)에서 새 이름으로 옮긴다 (JS Map 의 delete 뒤 set — 새 이름은 맨 뒤)
fn move_index_origin(st: &mut State, table: &str, from: &str, to: &str) {
    let Some(m) = st.origins.indexes.get_mut(table) else {
        return;
    };
    let Some(key) = m.keys().find(|k| same_name(k, from)).cloned() else {
        return;
    };
    if let Some(origin) = m.shift_remove(&key) {
        m.insert(to.to_owned(), origin);
    }
}

/// 키 목록에 맞춰 인덱스 이름 추적을 정리한다 (지운 키는 빠지고 새 키는 None)
fn sync_index_origins(st: &mut State, t: &Table) {
    let current = st.origins.indexes.get(&t.name);
    let next: IndexMap<String, Option<String>> = t
        .indexes
        .iter()
        .map(|i| {
            let origin = current.and_then(|m| m.get(&i.name)).cloned().flatten();
            (i.name.clone(), origin)
        })
        .collect();
    st.origins.indexes.insert(t.name.clone(), next);
}

/// 끝의 ALGORITHM [=] x · LOCK [=] x 는 스키마에 영향이 없어 뺀다. JS `/^(ALGORITHM|LOCK)$/i` 는 ASCII 로만 접는다
fn without_algorithm_lock(mut toks: &[Token]) -> &[Token] {
    let is_key = |t: &Token| {
        t.t == TokenType::Word
            && (t.v.eq_ignore_ascii_case("ALGORITHM") || t.v.eq_ignore_ascii_case("LOCK"))
    };
    loop {
        toks = match toks {
            [rest @ .., key, eq, _] if is_key(key) && eq.t == TokenType::Op && eq.v == "=" => rest,
            [rest @ .., key, _] if is_key(key) => rest,
            _ => return toks,
        };
    }
}

#[cfg(test)]
mod tests;
