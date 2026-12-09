//! FK 붙이기: 부모 검사·타입 비교·SET NULL, 받치는 인덱스(ensure_fk_indexes), 키 정의를 차례로 붙이는 add_keys
use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use super::{
    add_index, assert_distinct, assert_index_name_free, highest_fk_number, is_fk_key, leads_with,
    next_fk_name, unique_index_name,
};
use crate::apply::auto_index::{
    AutoKeyPlan, FkAutoIndexes, mark_provenance, plain_part, plan_auto_keys,
};
use crate::apply::limits::{assert_foreign_key_count, assert_key_count};
use crate::apply::normalize_mysql::{
    base_type, effective_collation, is_charset_type, is_int_type, table_charset,
};
use crate::apply::state::{IndexProvenance, State, find_column, find_table, need_column};
use crate::apply::types::{ConstraintItem, FkItem, RE_EXPORT, fail};
use crate::apply::unknown_session::fail_fk_check;
use crate::error::CoreError;
use crate::js::{StoredNum, number_to_string};
use crate::model::{Column, ForeignKey, Index, IndexKind, Table};

/// 스키마에 있는 FK 이름 (대소문자 무시): t 의 지금 FK 와 다른 테이블의 FK. st.fk_names(스키마 전체)에는 st.model 에 있는 t 의 옛 정의가 들어 있으므로
/// 그만큼 빼고 본다 (이 문장에서 지운 FK 와 같은 이름으로 다시 더하는 것은 add_keys 가 따로 1826 으로 막는다)
pub struct FkNames {
    own: HashSet<String>,
    /// st.model 에 있는 t 의 옛 FK 이름(소문자) → 개수
    old: HashMap<String, usize>,
}

impl FkNames {
    pub fn new(st: &State, t: &Table) -> Self {
        let own = t
            .foreign_keys
            .iter()
            .map(|f| f.name.to_lowercase())
            .collect();
        let mut old = HashMap::new();
        for f in find_table(st, &t.name).map_or(&[][..], |old| old.foreign_keys.as_slice()) {
            *old.entry(f.name.to_lowercase()).or_insert(0) += 1;
        }
        Self { own, old }
    }

    /// st.fk_names 는 부를 때 읽는다 (TS 도 st 를 붙잡아 두고 읽는다)
    pub fn has(&self, st: &State, name: &str) -> bool {
        let lower = name.to_lowercase();
        let in_other_table = st.fk_names.get(&lower).copied().unwrap_or(0)
            > self.old.get(&lower).copied().unwrap_or(0);
        self.own.contains(&lower) || in_other_table
    }

    /// 이 문장에서 더한 FK
    pub fn add(&mut self, name: &str) {
        self.own.insert(name.to_lowercase());
    }
}

/// FK 를 붙인다 (받치는 인덱스는 ensure_fk_indexes 가 만든다). taken: 스키마에 이미 있는 FK 이름 (없으면 FkNames::new) — FK 이름은 스키마 안에서 유일하다.
/// defer_self_key: 자기 테이블을 참조하는 FK 의 부모 UNIQUE 검사(6125)를 부른 쪽이 문장의 키를 모두 더한 뒤에 한다 (add_keys)
pub fn add_foreign_key(
    st: &State,
    t: Table,
    item: &FkItem,
    generated_name: Option<&str>,
    taken: Option<&FkNames>,
    defer_self_key: bool,
) -> Result<Table, CoreError> {
    let written = &item.fk;
    if let Some(schema) = written
        .ref_schema
        .as_deref()
        .filter(|s| *s != st.schema_name)
    {
        return fail(format!(
            "다른 스키마 `{schema}` 를 참조하는 FK 는 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        ));
    }
    let columns = written
        .columns
        .iter()
        .map(|n| match find_column(&t.columns, n) {
            Some(c) => Ok(c.name.clone()),
            None => fail(format!("FK 컬럼 `{n}` 이 없습니다 (MySQL 1072)")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    assert_distinct(&columns)?;
    let name = match (item.named, generated_name) {
        (true, _) => written.name.clone(),
        (false, Some(generated)) => generated.to_owned(),
        (false, None) => next_fk_name(&t),
    };
    check_set_null(&t, &columns, written, &name)?;
    let is_self = written.ref_table == t.name;
    let ref_columns = {
        let parent = if is_self {
            Some(&t)
        } else {
            find_table(st, &written.ref_table)
        };
        match parent {
            None => {
                let topic = format!("참조하는 테이블 `{}` 이 없는 FK 는", written.ref_table);
                let refusal = format!(
                    "참조하는 테이블 `{}` 이 없습니다 (MySQL 1824)",
                    written.ref_table
                );
                fail_fk_check(st, &topic, &refusal)?;
                written.ref_columns.clone()
            }
            Some(parent) => {
                if parent.parse_error.is_some() {
                    return fail(format!(
                        "참조하는 테이블 `{}` 은 파싱하지 못한 정의라 FK 를 검사할 수 없습니다 — {RE_EXPORT}",
                        parent.name
                    ));
                }
                let refs = parent_columns(st, &t, &columns, &written.ref_columns, parent)?;
                if !(defer_self_key && is_self) {
                    assert_parent_unique_key(parent, &refs)?;
                }
                refs
            }
        }
    };
    let is_taken = match taken {
        Some(taken) => taken.has(st, &name),
        None => FkNames::new(st, &t).has(st, &name),
    };
    if is_taken {
        return fail(format!("FK 이름 `{name}` 이 이미 있습니다 (MySQL 1826)"));
    }
    // 결과 FK 에는 스키마 한정자를 남기지 않는다 (현재 스키마만 받는다)
    let fk = ForeignKey {
        name,
        columns,
        ref_schema: None,
        ref_columns,
        ..written.clone()
    };
    let mut foreign_keys = t.foreign_keys.clone();
    foreign_keys.push(fk);
    Ok(Table { foreign_keys, ..t })
}

fn is_set_null_fk(fk: &ForeignKey) -> bool {
    fk.on_delete.as_deref() == Some("SET NULL") || fk.on_update.as_deref() == Some("SET NULL")
}

/// ON DELETE·ON UPDATE SET NULL 은 NOT NULL 컬럼에 쓸 수 없다. 둘 중 하나만 SET NULL 이어도, 여러 컬럼 중 하나만 NOT NULL 이어도 같다
/// (MySQL 8.0.46 실측 1830 — 타입 검사 3780·부모 없음 1824 보다 먼저)
fn check_set_null(
    t: &Table,
    columns: &[String],
    fk: &ForeignKey,
    name: &str,
) -> Result<(), CoreError> {
    if !is_set_null_fk(fk) {
        return Ok(());
    }
    match first_column_where(&t.columns, columns, |c| !c.nullable)? {
        Some(c) => fail(set_null_on_not_null(&c.name, name)),
        None => Ok(()),
    }
}

/// TS `names.map((n) => findColumn(t, n)!).find(pred)`: 차례대로 보다 맞는 컬럼보다 없는 컬럼을 먼저 만나면 TS 는 TypeError 다 —
/// 손으로 고친 덤프(없는 컬럼을 가리키는 FK)로만 닿아 경계 오류(kind Error)로 낸다 (Task 11 리뷰 판정)
fn first_column_where<'c>(
    columns: &'c [Column],
    names: &[String],
    pred: impl Fn(&Column) -> bool,
) -> Result<Option<&'c Column>, CoreError> {
    for n in names {
        let c = need_column(columns, n)?;
        if pred(c) {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

fn set_null_on_not_null(column: &str, fk_name: &str) -> String {
    format!(
        "컬럼 `{column}` 은 NOT NULL 이라 FK `{fk_name}` 의 SET NULL 을 쓸 수 없습니다 (MySQL 1830)"
    )
}

/// 문장 끝 검사: SET NULL FK 의 컬럼이 NOT NULL 이면 1830. PRIMARY KEY 가 컬럼을 암묵적으로 NOT NULL 로 만드는 것은 FK 를 붙인 뒤에 정해지므로 키가 다 정해진 뒤 본다.
/// not_null_before: 이 문장 앞에 이미 NOT NULL 이던 컬럼 (소문자, 이 문장에서 바뀐 이름) — CREATE TABLE 은 비워 둔다
pub fn check_set_null_fks(t: &Table, not_null_before: &IndexSet<String>) -> Result<(), CoreError> {
    for fk in t.foreign_keys.iter().filter(|f| is_set_null_fk(f)) {
        let column = first_column_where(&t.columns, &fk.columns, |c| {
            !c.nullable && !not_null_before.contains(&c.name.to_lowercase())
        })?;
        if let Some(c) = column {
            return fail(set_null_on_not_null(&c.name, &fk.name));
        }
    }
    Ok(())
}

/// ALTER TABLE 의 문장 끝 검사: 이 문장에서 NOT NULL 이 된 컬럼과 이 문장이 더한 컬럼을 본다. before_columns: 문장 앞 컬럼, renamed: 이 문장에서 바뀐 컬럼 이름 (소문자 옛 이름 → 새 이름).
/// SET NULL FK 가 없으면 볼 것이 없다 — 컬럼이 많은 테이블에서 문장마다 컬럼을 훑지 않는다 (리뷰 4회차 M-2)
pub fn check_now_not_null(
    before_columns: &[Column],
    t: &Table,
    renamed: &IndexMap<String, String>,
) -> Result<(), CoreError> {
    if !t.foreign_keys.iter().any(is_set_null_fk) {
        return Ok(());
    }
    let not_null_before = before_columns
        .iter()
        .filter(|c| !c.nullable)
        .map(|c| {
            renamed
                .get(&c.name.to_lowercase())
                .unwrap_or(&c.name)
                .to_lowercase()
        })
        .collect();
    check_set_null_fks(t, &not_null_before)
}

/// 부모 쪽 검사: 참조 컬럼이 있고, 타입·콜레이션이 맞아야 한다 (3780). 돌려주는 값: 부모 컬럼 표기로 쓴 참조 컬럼 이름
fn parent_columns(
    st: &State,
    child: &Table,
    columns: &[String],
    ref_names: &[String],
    parent: &Table,
) -> Result<Vec<String>, CoreError> {
    let refs = ref_names
        .iter()
        .map(|n| match find_column(&parent.columns, n) {
            Some(c) => Ok(c),
            None => fail(format!(
                "참조 컬럼 `{}`.`{n}` 이 없습니다 (MySQL 3734)",
                parent.name
            )),
        })
        .collect::<Result<Vec<&Column>, _>>()?;
    if refs.len() != columns.len() {
        return fail("FK 컬럼 수와 참조 컬럼 수가 다릅니다 (MySQL 1239)");
    }
    for (n, b) in columns.iter().zip(&refs) {
        let a = need_column(&child.columns, n)?;
        if !fk_compatible(st, child, a, parent, b)? {
            return fail(format!(
                "FK 컬럼 `{}` 과 참조 컬럼 `{}` 의 타입·문자셋이 맞지 않습니다 (MySQL 3780)",
                a.name, b.name
            ));
        }
    }
    Ok(refs.iter().map(|r| r.name.clone()).collect())
}

/// 참조 컬럼에 정확히 맞는 PRIMARY KEY·UNIQUE 가 있어야 한다 (8.4 6125)
fn assert_parent_unique_key(parent: &Table, names: &[String]) -> Result<(), CoreError> {
    let is_standard = parent.indexes.iter().any(|i| {
        matches!(i.kind, IndexKind::Primary | IndexKind::Unique)
            && i.parts.len() == names.len()
            && is_fk_key(i, names)
    });
    if is_standard {
        return Ok(());
    }
    fail(format!(
        "참조 컬럼 ({}) 에 정확히 맞는 PRIMARY KEY·UNIQUE 인덱스가 없습니다 (MySQL 8.4 6125 — 8.0 은 일반 인덱스도 받지만 1차에서는 8.4 규칙을 따릅니다)",
        names.join(", ")
    ))
}

/// 이 문장에서 더한 자기 참조 FK 의 부모 키 (8.0.46·8.4.11 실측, 리뷰 1회차 M-3): UNIQUE 검사(6125)는 문장의 키를 모두 더한 뒤의 테이블로 한다.
/// ALTER TABLE 은 InnoDB 가 참조 컬럼의 인덱스를 문장 앞 테이블(before)에서 찾아, 같은 문장에서 더한 키만 있으면 1215 다
fn assert_self_parent_keys(
    t: &Table,
    fks: &[ForeignKey],
    before: Option<&Table>,
) -> Result<(), CoreError> {
    for fk in fks {
        assert_parent_unique_key(t, &fk.ref_columns)?;
        if before.is_some_and(|b| !b.indexes.iter().any(|i| is_fk_key(i, &fk.ref_columns))) {
            return fail(format!(
                "자기 테이블을 참조하는 FK `{}` 의 참조 컬럼 ({}) 에 문장 앞부터 있던 인덱스가 없습니다 — 같은 ALTER TABLE 에서 더한 키로는 FK 를 만들 수 없습니다 (MySQL 1215)",
                fk.name,
                fk.ref_columns.join(", ")
            ));
        }
    }
    Ok(())
}

/// 정수·DECIMAL 은 크기·부호까지 같아야 하고 (정수는 표시 폭을 보지 않는다), 문자열은 길이는 달라도 되지만 문자셋·콜레이션이 같아야 한다.
/// 테이블 기본 문자셋은 문자열 컬럼 쌍을 비교할 때만 읽는다 (차례: 자식 테이블 문자셋 → a 의 콜레이션 → 부모 테이블 문자셋 → b 의 콜레이션)
fn fk_compatible(
    st: &State,
    child: &Table,
    a: &Column,
    parent: &Table,
    b: &Column,
) -> Result<bool, CoreError> {
    if fk_kind(a) != fk_kind(b) {
        return Ok(false);
    }
    if !is_charset_type(base_type(&a.r#type)) {
        return Ok(true);
    }
    let left = effective_collation(a, &table_charset(&child.options, &st.defaults)?)?;
    let right = effective_collation(b, &table_charset(&parent.options, &st.defaults)?)?;
    Ok(left == right)
}

/// 비교용 종류: char·varchar 는 'string', binary·varbinary 는 'binary' (길이는 달라도 된다). 정수는 표시 폭을 뺀다 —
/// tinyint(1) ↔ tinyint, 5.7 덤프의 int(11) ↔ int 도 같은 타입이다 (8.0.46 실측). 나머지는 타입 원문
fn fk_kind(c: &Column) -> String {
    let base = base_type(&c.r#type);
    match base {
        "char" | "varchar" => "string".into(),
        "binary" | "varbinary" => "binary".into(),
        _ if is_int_type(base) => without_display_width(&c.r#type, base),
        _ => c.r#type.clone(),
    }
}

/// TS `type.replace(/^\w+\(\d+\)/, base)`: 맨 앞 `이름(숫자)` 를 이름으로 (base 는 맨 앞 `\w+` 이다)
fn without_display_width(column_type: &str, base: &str) -> String {
    let rest = &column_type[base.len()..];
    let width = rest
        .strip_prefix('(')
        .map(|r| r.bytes().take_while(|b| b.is_ascii_digit()).count())
        .filter(|&digits| digits > 0 && rest.as_bytes().get(digits + 1) == Some(&b')'));
    match width {
        Some(digits) => format!("{base}{}", &rest[digits + 2..]),
        None => column_type.to_owned(),
    }
}

/// ensure_fk_indexes 의 요청 하나: FK 이름, FOREIGN KEY 뒤에 쓴 인덱스 이름, CONSTRAINT 이름을 직접 썼는가
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FkIndexRequest {
    pub name: String,
    pub index_name: Option<String>,
    pub named: bool,
}

/// 이 문장에서 붙인 FK 에 받치는 인덱스가 없으면 만든다. 이름: CONSTRAINT 이름 → FOREIGN KEY 뒤에 쓴 인덱스 이름 (둘 다 직접 정한 이름이라 겹치면 1061) →
/// 첫 컬럼 (겹치면 _2 …). 받치는 인덱스가 이미 있으면 이름이 같아도 된다 (8.0.46·8.4.11 실측). known: added 가 하나일 때 그 FK (이름으로 다시 찾지 않는다)
pub fn ensure_fk_indexes(
    t: Table,
    added: &[FkIndexRequest],
    known: Option<&ForeignKey>,
) -> Result<Table, CoreError> {
    added.iter().try_fold(t, |next, a| {
        let fk = match known.filter(|k| k.name == a.name) {
            Some(fk) => fk.clone(),
            // TS 는 없는 FK 에서 TypeError — 부르는 쪽이 방금 붙인 FK 만 넘긴다 (판정 2)
            None => next
                .foreign_keys
                .iter()
                .find(|f| f.name == a.name)
                .cloned()
                .ok_or_else(|| {
                    CoreError::error(format!("ensure_fk_indexes: FK `{}` 이 없습니다", a.name))
                })?,
        };
        supporting_index(next, &fk, a)
    })
}

fn supporting_index(next: Table, fk: &ForeignKey, a: &FkIndexRequest) -> Result<Table, CoreError> {
    if next.indexes.iter().any(|i| leads_with(i, &fk.columns)) {
        return Ok(next);
    }
    let given = if a.named {
        Some(fk.name.clone())
    } else {
        a.index_name.clone()
    };
    if let Some(given) = &given {
        assert_index_name_free(&next.indexes, given)?;
    }
    let name = match given {
        Some(given) => given,
        None => {
            let Some(first) = fk.columns.first() else {
                return Err(CoreError::error(format!(
                    "ensure_fk_indexes: FK `{}` 에 컬럼이 없습니다",
                    fk.name
                )));
            };
            unique_index_name(&next.indexes, first)
        }
    };
    let index = Index {
        name,
        kind: IndexKind::Index,
        parts: fk.columns.iter().map(|c| plain_part(c)).collect(),
        using: None,
        key_block_size: StoredNum::Absent,
        parser: None,
        comment: None,
        invisible: false,
        unknown: None,
    };
    let mut indexes = next.indexes.clone();
    indexes.push(index);
    Ok(Table { indexes, ..next })
}

/// 인덱스·FK 정의를 차례로 붙이고, 붙인 FK 에 받치는 인덱스가 없으면 만든다 (ALTER TABLE ADD·CREATE TABLE 공용).
/// fk_names_before: 이 문장이 시작할 때 있던 FK 이름 (지우는 FK 포함, 없으면 t 의 FK 이름) — 이름 없는 FK 는 이 중 가장 큰 번호 + 1 부터 하나씩 번호를 받는다
/// (8.0.46·8.4.11 실측: 같은 문장에서 직접 쓴 이름은 번호에 영향을 주지 않고, 겹치면 1826). plan: 없으면 plan_auto_keys(t, items) 로 만든다.
/// before: ALTER TABLE 의 문장 앞 테이블 (자기 참조 FK 의 InnoDB 인덱스 검사). FK 를 붙인 뒤 sort_foreign_keys 를 부르는 것은 부른 쪽의 몫이다
pub fn add_keys(
    st: &mut State,
    t: Table,
    items: &[ConstraintItem],
    fk_names_before: Option<&[String]>,
    plan: Option<&AutoKeyPlan>,
    before: Option<&Table>,
) -> Result<Table, CoreError> {
    let own_names: Vec<String>;
    let names_before = match fk_names_before {
        Some(names) => names,
        None => {
            own_names = t.foreign_keys.iter().map(|f| f.name.clone()).collect();
            &own_names
        }
    };
    let default_plan;
    let plan = match plan {
        Some(plan) => plan,
        None => {
            default_plan = plan_auto_keys(&t, items, &FkAutoIndexes::default(), &IndexSet::new())?;
            &default_plan
        }
    };
    let table = t.name.clone();
    let mut generated = highest_fk_number(&table, names_before.iter().map(String::as_str));
    let mut taken = FkNames::new(st, &t);
    let mut self_refs: Vec<ForeignKey> = Vec::new();
    let mut next = Table {
        indexes: plan.kept_indexes(t.indexes),
        ..t
    };
    for (k, item) in items.iter().enumerate() {
        let item = match item {
            ConstraintItem::Index(i) => {
                next = add_index(next, i)?;
                // 직접 더한 인덱스: 이 실행이 안다
                mark_last(st, &table, &next, IndexProvenance::User);
                continue;
            }
            ConstraintItem::Fk(f) => f,
        };
        let generated_name = (!item.named).then(|| {
            generated += 1.0;
            format!("{table}_ibfk_{}", number_to_string(generated))
        });
        next = add_foreign_key(
            st,
            next,
            item,
            generated_name.as_deref(),
            Some(&taken),
            true,
        )?;
        assert_foreign_key_count(&next)?;
        let Some(fk) = next.foreign_keys.last().cloned() else {
            continue;
        };
        taken.add(&fk.name);
        if fk.ref_table == table && fk.ref_schema.is_none() {
            self_refs.push(fk.clone());
        }
        if plan.skipped.contains(&k) {
            continue;
        }
        let request = FkIndexRequest {
            name: fk.name.clone(),
            index_name: item.index_name.clone(),
            named: item.named,
        };
        let count = next.indexes.len();
        next = ensure_fk_indexes(next, &[request], Some(&fk))?;
        if next.indexes.len() > count {
            // FK 가 만든 인덱스
            mark_last(st, &table, &next, IndexProvenance::Auto);
        }
    }
    assert_key_count(next.indexes.len())?;
    assert_no_reused_fk_name(items, names_before)?;
    assert_self_parent_keys(&next, &self_refs, before)?;
    Ok(next)
}

fn mark_last(st: &mut State, table: &str, t: &Table, provenance: IndexProvenance) {
    if let Some(last) = t.indexes.last() {
        mark_provenance(st, table, &[last.name.as_str()], provenance);
    }
}

/// 같은 문장에서 지운 FK 와 같은 이름(대소문자 무시)으로 다시 더할 수 없다 — 받치는 인덱스가 있어도 1826 (인덱스 이름 충돌 1061 이 먼저 걸린다)
fn assert_no_reused_fk_name(
    items: &[ConstraintItem],
    names_before: &[String],
) -> Result<(), CoreError> {
    let before: HashSet<String> = names_before.iter().map(|n| n.to_lowercase()).collect();
    let reused = items.iter().find_map(|i| match i {
        ConstraintItem::Fk(f) if f.named && before.contains(&f.fk.name.to_lowercase()) => {
            Some(&f.fk.name)
        }
        _ => None,
    });
    match reused {
        Some(name) => fail(format!(
            "FK 이름 `{name}` 이 이미 있습니다 — 같은 문장에서 지운 FK 와 같은 이름으로 다시 더할 수 없습니다 (MySQL 1826)"
        )),
        None => Ok(()),
    }
}
