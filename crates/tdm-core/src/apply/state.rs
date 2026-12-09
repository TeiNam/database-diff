//! apply/state.ts: ALTER 적용 중 상태 — 작업용 모델 사본, 세션 값(FOREIGN_KEY_CHECKS·SQL_MODE·time_zone 이 UTC 인지·문자셋·콜레이션 — 모르는 값이면 그 까닭),
//! 기준 이름 추적, 참조 색인. 필드 설명은 TS State 와 같다 (state.ts)
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use crate::apply::lists::split_list;
use crate::apply::types::{ApplyDefaults, CLIENT_DEFAULTS, RE_EXPORT, fail};
use crate::cursor::Cursor;
use crate::diff::routine_name_key;
use crate::error::CoreError;
use crate::js::{quote_json_string, utf16_len, utf16_slice};
use crate::model::{Column, RoutineKind, SchemaModel, Table};

pub mod ordered_map;
pub use ordered_map::OrderedMap;

/// 이 실행(applyScript)이 아는 인덱스 출처. Auto: FK 가 자동으로 만든 인덱스, User: 직접 더한 인덱스·RENAME INDEX 한 인덱스. 기준 덤프에서 온 인덱스는 표에 없다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexProvenance {
    Auto,
    User,
}

/// 지금 이름 → 기준 버전 이름 (None: 스크립트에서 새로 만든 것). 끝에서 rename 매핑을 만들므로 JS Map 처럼 넣은 차례를 지킨다.
/// 테이블 키 표는 수천 개라 O(1) 로 지우는 OrderedMap, 테이블 안쪽 표는 컬럼 1,017개·키 64개가 한도라 IndexMap 이다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Origins {
    pub tables: OrderedMap<Option<String>>,
    /// 테이블(지금 이름) → (컬럼 지금 이름 → 기준 이름)
    pub columns: OrderedMap<IndexMap<String, Option<String>>>,
    pub indexes: OrderedMap<IndexMap<String, Option<String>>>,
    /// 테이블(지금 이름) → (인덱스 이름 소문자 → 출처). auto-index 가 적는다
    pub provenance: OrderedMap<IndexMap<String, IndexProvenance>>,
}

/// 부모 테이블을 같은 참조 컬럼 목록으로 참조하는 FK 들. columns: 참조 컬럼 (소문자, FK 에 쓴 차례), children: 그 FK 를 가진 테이블 → 그 테이블의 FK 수.
/// 자식 차례는 드러나지 않는다 (child_tables 는 모델 차례로 늘어놓는다) — HashMap 이다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefList {
    pub columns: Vec<String>,
    pub children: HashMap<String, usize>,
}

/// TS `string | Unknown`: 모르는 값은 왜 모르는지 밝힌 안내 글이다 (그 값을 모르게 만든 앞 문장)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionValue {
    Known(String),
    Unknown(String),
}

impl SessionValue {
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown(_))
    }
}

/// 모르는 값의 까닭 글 상한: 넘으면 가운데를 줄여 앞(가장 가까운 대입)과 끝(값을 처음 모르게 만든 까닭)을 남긴다. 길이는 UTF-16 단위다
const MAX_REASON: usize = 500;
const REASON_HEAD: usize = 200;
const ELIDED: &str = " … ";

/// 대리 쌍을 가르지 않는 자리 (UTF-16 단위): at 이 쌍의 뒤쪽이면 쌍 밖으로 옮긴다 (forward 면 뒤로, 아니면 앞으로)
fn outside_pair(text: &str, at: usize, forward: bool) -> usize {
    let mut units = 0;
    for c in text.chars() {
        let next = units + c.len_utf16();
        if next > at {
            return if units == at {
                at
            } else if forward {
                next
            } else {
                units
            };
        }
        units = next;
    }
    at
}

pub fn capped_reason(reason: &str) -> String {
    let len = utf16_len(reason);
    if len <= MAX_REASON {
        return reason.to_owned();
    }
    let tail = outside_pair(
        reason,
        len - (MAX_REASON - REASON_HEAD - utf16_len(ELIDED)),
        true,
    );
    let head = outside_pair(reason, REASON_HEAD, false);
    format!(
        "{}{ELIDED}{}",
        utf16_slice(reason, 0, head),
        utf16_slice(reason, tail, len)
    )
}

/// 테이블 이름 → st.model.tables 안의 자리. 이름 목록은 늘 정확하고 (CREATE·DROP·RENAME TABLE 이 고친다), 자리는 DROP TABLE 뒤에 어긋날 수 있어
/// table_index 가 찾을 때 고친다. &State 로 찾는 곳이 많아 RefCell 에 둔다 (빌린 값을 밖에 들고 나가지 않으므로 빌림이 겹치지 않는다)
#[derive(Debug, Default)]
pub struct TableAt(RefCell<HashMap<String, usize>>);

impl TableAt {
    pub fn has(&self, name: &str) -> bool {
        self.0.try_borrow().is_ok_and(|m| m.contains_key(name))
    }

    pub fn get(&self, name: &str) -> Option<usize> {
        self.0.try_borrow().ok()?.get(name).copied()
    }

    pub fn set(&mut self, name: impl Into<String>, at: usize) {
        self.0.get_mut().insert(name.into(), at);
    }

    pub fn delete(&mut self, name: &str) {
        self.0.get_mut().remove(name);
    }

    /// table_index 가 찾은 자리로 고친다 (None: 그 이름의 테이블이 없다)
    fn fix(&self, name: &str, at: Option<usize>) {
        if let Ok(mut m) = self.0.try_borrow_mut() {
            match at {
                Some(k) => m.insert(name.to_owned(), k),
                None => m.remove(name),
            };
        }
    }
}

pub struct State {
    /// 작업용 사본 하나를 고쳐 쓴다 (입력 모델은 그대로, 실패하면 통째로 버린다)
    pub model: SchemaModel,
    pub schema_name: String,
    pub defaults: ApplyDefaults,
    pub fk_checks: bool,
    pub fk_checks_unknown: Option<String>,
    pub sql_mode: String,
    pub sql_mode_unknown: Option<String>,
    pub initial_sql_mode: String,
    pub sql_mode_guessed: bool,
    pub guessed_sql_modes: HashSet<String>,
    pub server_sql_mode_changed: bool,
    pub client_charset: SessionValue,
    pub connection_charset: SessionValue,
    pub connection_collation: SessionValue,
    pub results_charset: SessionValue,
    pub time_zone_utc: bool,
    pub time_zone_unknown: Option<String>,
    pub saved: HashMap<String, SessionValue>,
    pub forgotten: HashSet<String>,
    pub stored_call: Option<String>,
    pub origins: Origins,
    pub table_at: TableAt,
    /// 스키마의 FK 이름(소문자) → 개수
    pub fk_names: HashMap<String, usize>,
    /// FK 가 참조하는 테이블(부모) 이름 → 참조 컬럼 목록 키(소문자 JSON) → RefList. 다른 스키마를 참조하는 FK 는 세지 않는다
    pub ref_tables: HashMap<String, HashMap<String, RefList>>,
    /// 루틴 '<종류>:<이름 키>' (routine_key)
    pub routine_keys: HashSet<String>,
}

pub fn routine_key(kind: RoutineKind, name: &str) -> String {
    let kind = match kind {
        RoutineKind::Function => "function",
        RoutineKind::Procedure => "procedure",
    };
    format!("{kind}:{}", routine_name_key(name))
}

pub fn initial_state(
    base: &SchemaModel,
    schema_name: &str,
    defaults: ApplyDefaults,
    sql_mode: &str,
) -> State {
    let model = base.clone();
    let mut origins = Origins::default();
    let mut table_at = TableAt::default();
    for (k, t) in model.tables.iter().enumerate() {
        track_new(&mut origins, t, true);
        if !table_at.has(&t.name) {
            table_at.set(t.name.as_str(), k); // 같은 이름이 둘이면 앞의 것 (find 와 같다)
        }
    }
    let client = || SessionValue::Known(CLIENT_DEFAULTS.charset.clone());
    let mut st = State {
        routine_keys: model
            .routines
            .iter()
            .map(|r| routine_key(r.kind, &r.name))
            .collect(),
        model,
        schema_name: schema_name.to_owned(),
        defaults,
        fk_checks: true,
        fk_checks_unknown: None,
        sql_mode: sql_mode.to_owned(),
        sql_mode_unknown: None,
        initial_sql_mode: sql_mode.to_owned(),
        sql_mode_guessed: true,
        guessed_sql_modes: HashSet::new(),
        server_sql_mode_changed: false,
        client_charset: client(),
        connection_charset: client(),
        connection_collation: SessionValue::Known(CLIENT_DEFAULTS.collation.clone()),
        results_charset: client(),
        time_zone_utc: false,
        time_zone_unknown: None,
        saved: HashMap::new(),
        forgotten: HashSet::new(),
        stored_call: None,
        origins,
        table_at,
        fk_names: HashMap::new(),
        ref_tables: HashMap::new(),
    };
    for t in &st.model.tables {
        count_foreign_keys(&mut st.fk_names, &mut st.ref_tables, t, 1);
    }
    st
}

/// 개수에 delta 를 더한다. 0 이하가 되면 항목을 지운다
fn add_count(counts: &mut HashMap<String, usize>, key: &str, delta: isize) {
    match counts
        .get(key)
        .copied()
        .unwrap_or(0)
        .checked_add_signed(delta)
    {
        Some(n) if n > 0 => {
            counts.insert(key.to_owned(), n);
        }
        _ => {
            counts.remove(key);
        }
    }
}

/// TS `JSON.stringify(columns)`: 참조 컬럼 목록 키
fn list_key(columns: &[String]) -> String {
    let quoted: Vec<String> = columns.iter().map(|c| quote_json_string(c)).collect();
    format!("[{}]", quoted.join(","))
}

/// 테이블의 FK 를 FK 이름 색인과 참조 색인에 더하거나 뺀다 (delta: 1·-1)
fn count_foreign_keys(
    fk_names: &mut HashMap<String, usize>,
    ref_tables: &mut HashMap<String, HashMap<String, RefList>>,
    t: &Table,
    delta: isize,
) {
    for f in &t.foreign_keys {
        add_count(fk_names, &f.name.to_lowercase(), delta);
        if f.ref_schema.is_none() {
            count_reference(ref_tables, &f.ref_table, &f.ref_columns, &t.name, delta);
        }
    }
}

/// FK 하나를 참조 색인(부모 → 참조 컬럼 목록 → 자식)에 더하거나 뺀다. 빈 항목은 지운다 — 부모 항목이 있으면 그 부모를 참조하는 FK 가 있다
fn count_reference(
    ref_tables: &mut HashMap<String, HashMap<String, RefList>>,
    parent: &str,
    ref_columns: &[String],
    child: &str,
    delta: isize,
) {
    let columns: Vec<String> = ref_columns.iter().map(|c| c.to_lowercase()).collect();
    let key = list_key(&columns);
    let lists = ref_tables.entry(parent.to_owned()).or_default();
    let list = lists.entry(key.clone()).or_insert_with(|| RefList {
        columns,
        children: HashMap::new(),
    });
    add_count(&mut list.children, child, delta);
    if list.children.is_empty() {
        lists.remove(&key);
    }
    if lists.is_empty() {
        ref_tables.remove(parent);
    }
}

/// 참조 컬럼 목록 하나를 부모의 목록 표에 넣는다. 같은 키의 목록이 이미 있으면 자식 수를 합친다 (없으면 목록을 그대로 옮긴다)
fn merge_ref_list(lists: &mut HashMap<String, RefList>, list: RefList) {
    let key = list_key(&list.columns);
    match lists.get_mut(&key) {
        None => {
            lists.insert(key, list);
        }
        Some(target) => {
            for (child, n) in &list.children {
                add_count(
                    &mut target.children,
                    child,
                    isize::try_from(*n).unwrap_or(isize::MAX),
                );
            }
        }
    }
}

/// 모든 FK 의 참조 테이블 이름을 from 에서 to 로 바꾼 뒤 (RENAME TABLE) 참조 색인을 옮긴다 (FK_CHECKS=0 으로 to 를 미리 참조한 FK 와 합친다)
pub fn move_ref_table(st: &mut State, from: &str, to: &str) {
    let Some(lists) = st.ref_tables.remove(from) else {
        return;
    };
    match st.ref_tables.get_mut(to) {
        None => {
            st.ref_tables.insert(to.to_owned(), lists);
        }
        Some(target) => {
            for list in lists.into_values() {
                merge_ref_list(target, list);
            }
        }
    }
}

/// 부모 컬럼의 이름이 바뀌면 (renamed: 소문자 옛 이름 → 새 이름) 그 컬럼을 참조하는 다른 테이블 FK 의 참조 컬럼도 바뀐다 (MySQL 8.0).
/// 참조 색인에서 바뀐 컬럼이 든 목록의 자식만 고치고, 목록은 새 컬럼 목록 키로 통째로 옮긴다. FK 이름은 그대로라 FK 이름 색인은 건드리지 않는다
pub fn rename_ref_columns(st: &mut State, parent: &str, renamed: &HashMap<String, String>) {
    if renamed.is_empty() {
        return;
    }
    let children = move_ref_columns(&mut st.ref_tables, parent, renamed);
    let at: Vec<usize> = children.iter().filter_map(|n| table_index(st, n)).collect();
    for k in at {
        for f in &mut st.model.tables[k].foreign_keys {
            let changes = f.ref_table == parent
                && f.ref_schema.is_none()
                && f.ref_columns
                    .iter()
                    .any(|c| renamed.contains_key(&c.to_lowercase()));
            if changes {
                for c in &mut f.ref_columns {
                    if let Some(to) = renamed.get(&c.to_lowercase()) {
                        c.clone_from(to);
                    }
                }
            }
        }
    }
}

/// 바뀐 컬럼이 든 부모의 참조 컬럼 목록을 새 컬럼 목록 키로 옮기고, 옮긴 목록의 자식 이름을 돌려준다. 부모 자신(자기 참조 FK)은 replace_table 이 새 정의로
/// 이미 셌으므로 그 자리에 남긴다. 맞바꾸기(a → b, b → a)도 되도록 옮길 목록을 모두 떼어 낸 뒤 넣고, 같은 키의 목록이 이미 있으면 합친다
fn move_ref_columns(
    ref_tables: &mut HashMap<String, HashMap<String, RefList>>,
    parent: &str,
    renamed: &HashMap<String, String>,
) -> HashSet<String> {
    let Some(lists) = ref_tables.get_mut(parent) else {
        return HashSet::new();
    };
    let keys: Vec<String> = lists
        .iter()
        .filter(|(_, l)| {
            l.columns.iter().any(|c| renamed.contains_key(c))
                && !(l.children.contains_key(parent) && l.children.len() == 1)
        })
        .map(|(k, _)| k.clone())
        .collect();
    let mut moving = Vec::with_capacity(keys.len());
    for key in keys {
        let Some(mut list) = lists.remove(&key) else {
            continue;
        };
        if let Some(own) = list.children.remove(parent) {
            let children = HashMap::from([(parent.to_owned(), own)]);
            lists.insert(
                key,
                RefList {
                    columns: list.columns.clone(),
                    children,
                },
            );
        }
        list.columns = list
            .columns
            .iter()
            .map(|c| renamed.get(c).unwrap_or(c).to_lowercase())
            .collect();
        moving.push(list);
    }
    let mut children = HashSet::new();
    for list in moving {
        children.extend(list.children.keys().cloned());
        merge_ref_list(lists, list);
    }
    children
}

/// 부모 테이블을 참조하는 FK 의 참조 컬럼 목록들 (자기 참조 포함)
pub fn ref_lists<'s>(st: &'s State, parent: &str) -> Vec<&'s RefList> {
    st.ref_tables
        .get(parent)
        .map(|lists| lists.values().collect())
        .unwrap_or_default()
}

/// 부모 테이블을 참조하는 FK 가 있는 테이블 이름 (자기 참조 포함)
pub fn child_names<'s>(st: &'s State, parent: &str) -> HashSet<&'s str> {
    ref_lists(st, parent)
        .into_iter()
        .flat_map(|list| list.children.keys().map(String::as_str))
        .collect()
}

/// child_names 의 테이블을 st.model.tables 순서로 (모든 테이블을 차례로 훑던 검사와 같은 테이블을 먼저 만난다)
pub fn child_tables<'s>(st: &'s State, parent: &str) -> Vec<&'s Table> {
    let mut at: Vec<usize> = child_names(st, parent)
        .into_iter()
        .filter_map(|n| table_index(st, n))
        .collect();
    at.sort(); // 판정 9: 안정 정렬만 쓴다 (이름마다 자리가 달라 같은 값은 없다)
    at.into_iter().map(|k| &st.model.tables[k]).collect()
}

/// 참조 컬럼 목록에 parent 말고 다른 테이블의 FK 가 있는가 (자기 참조는 그 테이블의 FK 로 따로 본다)
pub fn has_other_child(list: &RefList, parent: &str) -> bool {
    list.children.keys().any(|child| child != parent)
}

/// parent 의 컬럼(이름 대소문자 무시)을 참조하는 FK 가 있는가 (자기 참조 포함)
pub fn is_referenced_column(st: &State, parent: &str, column: &str) -> bool {
    let column = column.to_lowercase();
    ref_lists(st, parent)
        .iter()
        .any(|list| list.columns.contains(&column))
}

/// 테이블의 이름 추적을 시작한다 (from_base: 기준 버전에 있던 테이블이면 지금 이름이 곧 기준 이름). 출처 표는 건드리지 않는다 — CREATE TABLE 은 키를 더할 때 이미 적었다
pub fn track_new(origins: &mut Origins, t: &Table, from_base: bool) {
    let origin = |name: &str| from_base.then(|| name.to_owned());
    origins.tables.insert(t.name.clone(), origin(&t.name));
    let columns = t
        .columns
        .iter()
        .map(|c| (c.name.clone(), origin(&c.name)))
        .collect();
    origins.columns.insert(t.name.clone(), columns);
    let indexes = t
        .indexes
        .iter()
        .map(|i| (i.name.clone(), origin(&i.name)))
        .collect();
    origins.indexes.insert(t.name.clone(), indexes);
}

/// 항목을 from 에서 to 로 옮긴다 (JS `m.set(to, m.get(from)); m.delete(from)`: to 가 있으면 그 자리, 없으면 맨 뒤)
fn move_entry<V>(m: &mut OrderedMap<V>, from: &str, to: &str) {
    if let Some(v) = m.shift_remove(from) {
        m.insert(to.to_owned(), v);
    }
}

pub fn move_origins(origins: &mut Origins, from: &str, to: &str) {
    if from == to {
        return; // 옮긴 뒤 from 을 지우므로 같은 이름이면 항목이 사라진다
    }
    move_entry(&mut origins.tables, from, to);
    move_entry(&mut origins.columns, from, to);
    move_entry(&mut origins.indexes, from, to);
    move_entry(&mut origins.provenance, from, to);
}

/// 지운 테이블들을 추적에서 뺀다 (TS 는 이름마다 Map.delete). 차례를 지키며 이름마다 O(1) 로 지운다
pub fn forget_origins(origins: &mut Origins, names: &HashSet<&str>) {
    for name in names {
        origins.tables.shift_remove(name);
        origins.columns.shift_remove(name);
        origins.indexes.shift_remove(name);
        origins.provenance.shift_remove(name);
    }
}

/// 컬럼·인덱스·제약 이름은 대소문자를 구분하지 않는다
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn find_column<'c>(columns: &'c [Column], name: &str) -> Option<&'c Column> {
    columns.iter().find(|c| same_name(&c.name, name))
}

/// TS `findColumn(t, name)!`: 정의가 가리키는 컬럼이 모델에 없으면 TS 는 TypeError 다. 손으로 고친 덤프로만 닿아 경계 오류(kind Error)로 낸다 (Task 11 리뷰 판정, 판정 2)
pub fn need_column<'c>(columns: &'c [Column], name: &str) -> Result<&'c Column, CoreError> {
    find_column(columns, name)
        .ok_or_else(|| CoreError::error(format!("모델에 컬럼 `{name}` 이 없습니다")))
}

/// 컬럼 이름(소문자) → 컬럼. 같은 이름이 둘이면 앞의 것 (find_column 과 같다). 키 파트마다 컬럼을 찾는 곳은 이 표를 쓴다.
/// shortcut: TS 는 같은 컬럼 배열이면 만든 표를 다시 쓰는데(WeakMap) 여기서는 부를 때마다 만든다 — 컬럼은 1017개까지라 문장마다 O(컬럼)이다
pub fn columns_by_name(columns: &[Column]) -> HashMap<String, &Column> {
    let mut by_name = HashMap::with_capacity(columns.len());
    for c in columns {
        by_name.entry(c.name.to_lowercase()).or_insert(c);
    }
    by_name
}

/// 테이블 이름은 대소문자를 구분한다 (Linux 기본 lower_case_table_names=0). st.model.tables 안의 자리. 표의 자리가 어긋났으면 다시 찾아 고친다
pub fn table_index(st: &State, name: &str) -> Option<usize> {
    let at = st.table_at.get(name)?;
    if st.model.tables.get(at).is_some_and(|t| t.name == name) {
        return Some(at);
    }
    let found = st.model.tables.iter().position(|t| t.name == name);
    st.table_at.fix(name, found);
    found
}

pub fn find_table<'s>(st: &'s State, name: &str) -> Option<&'s Table> {
    table_index(st, name).map(|k| &st.model.tables[k])
}

/// 테이블·뷰는 이름 공간을 함께 쓴다
pub fn name_taken(st: &State, name: &str) -> bool {
    st.table_at.has(name) || st.model.views.iter().any(|v| v.name == name)
}

pub fn need_table<'s>(st: &'s State, name: &str) -> Result<&'s Table, CoreError> {
    let Some(t) = find_table(st, name) else {
        return fail(format!("테이블 `{name}` 이 없습니다 (MySQL 1146)"));
    };
    if t.parse_error.as_deref().is_some_and(|e| !e.is_empty()) {
        return fail(format!(
            "테이블 `{name}` 은 파싱하지 못한 정의라 바꿀 수 없습니다 — {RE_EXPORT}"
        ));
    }
    Ok(t)
}

/// need_table 의 테이블을 꺼낸다 (ALTER·RENAME TABLE 이 고친 뒤 replace_table 로 되돌린다 — 사본을 만들지 않는다, 판정 12). 그 자리에는 이름·종류·FK 만 남긴다:
/// 꺼낸 동안 st.model 에서 이 테이블을 읽는 것은 이름(table_index)과 옛 FK(FkNames·replace_table 의 개수·자기 참조 FK 의 자식 검사)뿐이다.
/// 꺼낸 뒤 실패하면 되돌려 놓지 않는다 — apply_script 는 실패한 상태를 통째로 버린다
pub fn take_table(st: &mut State, name: &str) -> Result<Table, CoreError> {
    need_table(st, name)?;
    let Some(slot) = table_index(st, name).and_then(|at| st.model.tables.get_mut(at)) else {
        return fail(format!("테이블 `{name}` 이 없습니다 (MySQL 1146)"));
    };
    let stub = Table {
        kind: slot.kind,
        name: slot.name.clone(),
        columns: Vec::new(),
        indexes: Vec::new(),
        foreign_keys: slot.foreign_keys.clone(),
        checks: Vec::new(),
        options: Vec::new(),
        partition: None,
        fidelity: slot.fidelity,
        unknown: None,
        comparable_options: None,
        parse_error: None,
        raw_ddl: None,
    };
    Ok(std::mem::replace(slot, stub))
}

/// name 자리의 테이블을 next 로 바꾼다. 이름이 바뀌면 표도 고친다 (RENAME)
pub fn replace_table(st: &mut State, name: &str, next: Table) {
    let Some(at) = table_index(st, name) else {
        return;
    };
    // 이름과 FK 가 그대로면 더하고 빼는 셈이 서로 지워진다 — 건너뛴다 (작은 ALTER 마다 FK 를 다시 세지 않는다)
    let old = &st.model.tables[at];
    if next.name != old.name || next.foreign_keys != old.foreign_keys {
        // 새 정의를 먼저 센다: 그대로인 FK 는 개수가 0 이 되지 않아 항목을 지웠다 다시 넣지 않는다
        count_foreign_keys(&mut st.fk_names, &mut st.ref_tables, &next, 1);
        count_foreign_keys(&mut st.fk_names, &mut st.ref_tables, old, -1);
    }
    let renamed = next.name != name;
    let next_name = next.name.clone();
    st.model.tables[at] = next;
    if renamed {
        st.table_at.delete(name);
        st.table_at.set(next_name, at);
    }
}

/// 새 테이블을 맨 뒤에 둔다 (CREATE TABLE)
pub fn append_table(st: &mut State, t: Table) {
    st.table_at.set(t.name.as_str(), st.model.tables.len());
    count_foreign_keys(&mut st.fk_names, &mut st.ref_tables, &t, 1);
    st.model.tables.push(t);
}

/// 테이블을 지운다 (DROP TABLE). 뒤의 테이블 자리는 table_index 가 찾을 때 고친다
pub fn remove_tables(st: &mut State, names: &HashSet<&str>) {
    for t in &st.model.tables {
        if names.contains(t.name.as_str()) {
            count_foreign_keys(&mut st.fk_names, &mut st.ref_tables, t, -1);
        }
    }
    st.model.tables.retain(|t| !names.contains(t.name.as_str()));
    for n in names {
        st.table_at.delete(n);
    }
}

/// 스키마 한정 이름: `cur`.`t` 는 현재 스키마일 때만 받는다
pub fn object_name<'a>(c: &mut Cursor<'a>, st: &State) -> Result<&'a str, CoreError> {
    let first = c.ident()?;
    if !c.accept_op(".") {
        return Ok(first);
    }
    if first != st.schema_name {
        return fail(format!(
            "다른 스키마 `{first}` 의 객체는 바꿀 수 없습니다 — 이 버전은 스키마 `{}` 하나를 나타냅니다",
            st.schema_name
        ));
    }
    c.ident()
}

/// 'a [, b …] [RESTRICT|CASCADE]' 이름 목록 (DROP TABLE·DROP VIEW). c 는 목록 앞이고 움직이지 않는다. RESTRICT·CASCADE 는 마지막 이름 뒤에만 쓸 수 있다
pub fn object_name_list<'a>(c: &Cursor<'a>, st: &State) -> Result<Vec<&'a str>, CoreError> {
    let items = split_list(c.toks.get(c.i..).unwrap_or_default(), "이름")?;
    let last = items.len() - 1;
    let mut names = Vec::with_capacity(items.len());
    for (k, toks) in items.into_iter().enumerate() {
        let mut one = Cursor::new(toks, c.src);
        names.push(object_name(&mut one, st)?);
        if k == last && !one.accept_word(&["RESTRICT"]) {
            one.accept_word(&["CASCADE"]);
        }
        if let Some(t) = one.peek(0) {
            return fail(format!("알 수 없는 내용입니다: {} (MySQL 1064)", t.v));
        }
    }
    Ok(names)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::apply::types::{DEFAULT_SQL_MODE, MYSQL_DEFAULTS};

    /// 테이블이 없는 스키마 s 의 처음 상태
    pub fn empty_state() -> State {
        let model =
            serde_json::from_str(r#"{"name":"s","tables":[],"views":[],"routines":[]}"#).unwrap();
        initial_state(&model, "s", MYSQL_DEFAULTS.clone(), DEFAULT_SQL_MODE)
    }
}

#[cfg(test)]
mod tests;
