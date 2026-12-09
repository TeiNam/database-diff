//! TS apply/keys.ts: 인덱스·FK — 추가·삭제·이름 변경·자동 이름, FK 자동 인덱스, 문장 끝 테이블 검사, MySQL 키 저장 순서.
//! 테이블을 받는 함수는 값을 넘겨받아 새 테이블을 돌려준다 (TS 는 입력을 바꾸지 않고 새 객체를 만든다)
mod check;
mod columns;
mod fk;
mod order;
mod v8_sort;

use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};

pub use check::{check_table, partition_columns};
pub use fk::{
    FkIndexRequest, add_foreign_key, add_keys, check_now_not_null, check_set_null_fks,
    ensure_fk_indexes,
};
#[cfg(test)]
pub use order::sort_indexes;
pub use order::{KeyOrderContext, index_order, reorder_indexes};

use crate::apply::def_parser::is_digits;
use crate::apply::normalize_mysql::{
    TableCharset, base_type, column_maxlen, is_blob_type, table_charset,
};
use crate::apply::state::{find_column, need_column, same_name};
use crate::apply::types::{ColumnSpec, DefaultSpec, IndexItem, RE_EXPORT, fail};
use crate::convert_keys::{key_limit, part_bytes, row_format_of};
use crate::error::CoreError;
use crate::js::{StoredNum, cmp_utf16, number_to_string, to_number};
use crate::lexer::quoted_identifiers;
use crate::model::{Check, Column, ForeignKey, Index, IndexKind, IndexPart, Table};
use columns::ColumnLookup;
pub use columns::clear_positions;

/// DROP INDEX·DROP PRIMARY KEY·DROP FOREIGN KEY·DROP CHECK·DROP CONSTRAINT
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDropKind {
    Index,
    Primary,
    Fk,
    Check,
    Constraint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyDrop {
    pub what: KeyDropKind,
    pub name: String,
}

const LENGTH_TYPES: [&str; 4] = ["char", "varchar", "binary", "varbinary"];
const FULLTEXT_TYPES: [&str; 6] = [
    "char",
    "varchar",
    "tinytext",
    "text",
    "mediumtext",
    "longtext",
];

fn is_length_type(base: &str) -> bool {
    LENGTH_TYPES.contains(&base)
}

/// 인덱스 i 의 앞쪽 키 파트가 columns 와 이름·순서까지 같은지. 정렬 방향은 보지 않는다
/// (길이 있는 파트·식 파트·FULLTEXT·SPATIAL 은 FK 의 키가 될 수 없다)
fn is_fk_key(i: &Index, columns: &[String]) -> bool {
    if matches!(i.kind, IndexKind::Fulltext | IndexKind::Spatial) || i.parts.len() < columns.len() {
        return false;
    }
    columns
        .iter()
        .zip(&i.parts)
        .all(|(c, p)| p.length.is_none() && p.column.as_deref().is_some_and(|pc| same_name(pc, c)))
}

/// 새로 붙이는 FK 를 받치는 인덱스인지: is_fk_key 이고 FK 컬럼에 해당하는 앞쪽 파트가 모두 ASC 여야 한다 (MySQL 8.0.46 은 DESC 가 낀 인덱스를 받침으로
/// 치지 않는다). 이미 있는 FK 의 키를 확인하는 check_table 과 부모의 참조 키는 방향을 보지 않는다 (실측)
pub fn leads_with(i: &Index, columns: &[String]) -> bool {
    is_fk_key(i, columns) && i.parts.iter().take(columns.len()).all(|p| !p.desc)
}

/// MySQL 자동 인덱스 이름: 기준 이름이 이미 있으면 _2, _3 … (대소문자 무시)
pub fn unique_index_name(indexes: &[Index], base: &str) -> String {
    let taken: HashSet<String> = indexes.iter().map(|i| i.name.to_lowercase()).collect();
    if !taken.contains(&base.to_lowercase()) {
        return base.to_owned();
    }
    // 인덱스는 64개까지라 66번 안쪽에서 빈 이름이 나온다
    (2u64..)
        .map(|n| format!("{base}_{n}"))
        .find(|name| !taken.contains(&name.to_lowercase()))
        .unwrap_or_default()
}

/// 자동 FK 이름 '<테이블>_ibfk_<N>' 의 N 중 가장 큰 값 (없으면 0). 접두어는 대소문자를 구분하고, ASCII 숫자로만 된 꼬리만 센다.
/// 수는 JS Number 다 (자릿수가 많으면 2^53 너머는 반올림되고 아주 길면 Infinity)
fn highest_fk_number<'n>(table: &str, names: impl IntoIterator<Item = &'n str>) -> f64 {
    let prefix = format!("{table}_ibfk_");
    names
        .into_iter()
        .filter_map(|n| n.strip_prefix(prefix.as_str()))
        .filter(|tail| is_digits(tail))
        .map(to_number)
        .fold(0.0, f64::max)
}

/// '<테이블>_ibfk_<N>': N 은 이 테이블의 같은 꼴 FK 번호 중 가장 큰 값 + 1
pub fn next_fk_name(t: &Table) -> String {
    let highest = highest_fk_number(&t.name, t.foreign_keys.iter().map(|f| f.name.as_str()));
    format!("{}_ibfk_{}", t.name, number_to_string(highest + 1.0))
}

/// SHOW CREATE 가 FK 를 찍는 순서 (MySQL 8.0.46·8.4.11 실측): 제약 이름을 소문자로 바꿔 코드 포인트 순으로 비교한다 (선언한 순서와 상관없다).
/// 한계: 라틴 확장 문자·그리스·키릴 문자는 MySQL 이 코드 포인트 순이 아니다 — 그래서 FK 를 더하거나 FK 이름이 달라질 때만 부른다. 소문자가 같으면 원래 순서 (안정 정렬)
pub fn sort_foreign_keys(fks: Vec<ForeignKey>) -> Vec<ForeignKey> {
    by_lower_name(fks, |f| &f.name)
}

/// SHOW CREATE 가 CHECK 를 찍는 순서도 같다 (8.0.46·8.4.11 실측: a-b < a1 < a_1 < alpha < ALPHA2 < Beta < t_chk_10 < t_chk_9 < Zeta < 한글)
pub fn sort_checks(checks: Vec<Check>) -> Vec<Check> {
    by_lower_name(checks, |k| &k.name)
}

/// 소문자 이름은 항목마다 한 번만 만든다. 비교는 JS 문자열 비교(UTF-16 코드 단위)이고 전순서라 안정 정렬 결과가 V8 과 같다 (판정 9)
fn by_lower_name<T>(items: Vec<T>, name: impl Fn(&T) -> &str) -> Vec<T> {
    let mut keyed: Vec<(String, T)> = items
        .into_iter()
        .map(|item| (name(&item).to_lowercase(), item))
        .collect();
    keyed.sort_by(|a, b| cmp_utf16(&a.0, &b.0));
    keyed.into_iter().map(|(_, item)| item).collect()
}

/// 식(생성 컬럼·CHECK·함수 인덱스)이 컬럼을 쓰는지. SHOW CREATE 의 식은 컬럼을 늘 백틱으로 쓴다
pub fn expr_uses(expr: &str, column: &str) -> bool {
    quoted_identifiers(expr)
        .unwrap_or_default()
        .iter()
        .any(|n| same_name(n, column))
}

/// 식이 쓰는 컬럼 이름 (소문자, 중복 없음, 처음 나온 차례)
pub fn expr_columns(expr: &str) -> IndexSet<String> {
    quoted_identifiers(expr)
        .unwrap_or_default()
        .iter()
        .map(|n| n.to_lowercase())
        .collect()
}

/// 지우는 컬럼 하나만 쓰는 CHECK: MySQL 은 컬럼과 함께 지운다 (8.0.46·8.4.11 실측). 다른 컬럼도 쓰는 CHECK 는 그 컬럼들을 모두 지워도 3959 다
pub fn is_sole_column_check(k: &Check, dropped: &IndexSet<String>) -> bool {
    let columns = expr_columns(&k.expr);
    columns.len() == 1 && columns.first().is_some_and(|c| dropped.contains(c))
}

/// 지우는 컬럼만 쓰는 CHECK 를 뺀 테이블. 지우는 컬럼이 없으면 식을 읽지 않고 그대로 돌려준다 (문장마다 모든 CHECK 식을 토큰으로 나누지 않는다)
pub fn drop_sole_column_checks(t: Table, dropped: &IndexSet<String>) -> Table {
    if dropped.is_empty() {
        return t;
    }
    let checks = t
        .checks
        .into_iter()
        .filter(|k| !is_sole_column_check(k, dropped))
        .collect();
    Table { checks, ..t }
}

/// PRIMARY KEY 에 들어간 컬럼은 NOT NULL 이 되고 DEFAULT NULL 은 없어진다
fn not_null(c: &Column) -> Column {
    if !c.nullable {
        return c.clone();
    }
    Column {
        nullable: false,
        default: c.default.clone().filter(|d| d != "NULL"),
        ..c.clone()
    }
}

/// char(10)·varbinary(8) 의 괄호 안 길이: 처음 나오는 `(숫자)` (TS `/\((\d+)\)/`, 없으면 NaN)
fn declared_length(column_type: &str) -> f64 {
    let b = column_type.as_bytes();
    for (at, _) in column_type.match_indices('(') {
        let digits = b[at + 1..]
            .iter()
            .take_while(|x| x.is_ascii_digit())
            .count();
        if digits > 0 && b.get(at + 1 + digits) == Some(&b')') {
            return to_number(&column_type[at + 1..at + 1 + digits]);
        }
    }
    f64::NAN
}

/// 한 키(인덱스·FK)에 같은 컬럼을 두 번 쓸 수 없다. 대소문자를 구분하지 않는다 (MySQL 8.0.46 실측: 인덱스 종류·길이와 상관없이 1060)
fn assert_distinct(columns: &[String]) -> Result<(), CoreError> {
    let first_at = |n: &str| columns.iter().position(|m| same_name(m, n));
    match columns
        .iter()
        .enumerate()
        .find(|(k, n)| first_at(n) != Some(*k))
    {
        Some((_, dup)) => fail(format!("키에 컬럼 `{dup}` 이 두 번 있습니다 (MySQL 1060)")),
        None => Ok(()),
    }
}

/// 컬럼 정의 안의 PRIMARY KEY(KEY)·UNIQUE [KEY] 는 MySQL 이 그 컬럼 하나짜리 인덱스로 바꾼다 (이름 없는 UNIQUE 는 add_index 가 컬럼 이름으로 짓는다).
/// PRIMARY KEY 가 먼저
pub fn column_key_items(spec: &ColumnSpec) -> Vec<IndexItem> {
    let item = |kind: IndexKind| {
        let is_primary = kind == IndexKind::Primary;
        let index = Index {
            name: if is_primary {
                "PRIMARY".into()
            } else {
                String::new()
            },
            kind,
            parts: vec![crate::apply::auto_index::plain_part(&spec.name)],
            using: None,
            key_block_size: StoredNum::Absent,
            parser: None,
            comment: None,
            invisible: false,
            unknown: None,
        };
        IndexItem {
            index,
            named: is_primary,
        }
    };
    let primary = spec.primary_key.then(|| item(IndexKind::Primary));
    let unique = spec.unique.then(|| item(IndexKind::Unique));
    primary.into_iter().chain(unique).collect()
}

/// 이름을 직접 정한 인덱스의 이름 검사: PRIMARY 는 1280, 이미 있으면 1061 (대소문자 무시). `_2` 를 붙여 피하지 않는다 (8.0.46·8.4.11 실측)
fn assert_index_name_free(indexes: &[Index], name: &str) -> Result<(), CoreError> {
    if same_name(name, "PRIMARY") {
        return fail("인덱스 이름으로 PRIMARY 는 쓸 수 없습니다 (MySQL 1280)");
    }
    if indexes.iter().any(|i| same_name(&i.name, name)) {
        return fail(format!(
            "인덱스 이름 `{name}` 이 이미 있습니다 (MySQL 1061)"
        ));
    }
    Ok(())
}

pub fn add_index(t: Table, item: &IndexItem) -> Result<Table, CoreError> {
    let parts = item
        .index
        .parts
        .iter()
        .map(|p| {
            key_column(&t, p).map(|c| IndexPart {
                column: Some(c.name.clone()),
                ..p.clone()
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let names: Vec<String> = parts.iter().filter_map(|p| p.column.clone()).collect();
    assert_distinct(&names)?;
    let written = without_innodb_hash(
        &t,
        Index {
            parts,
            ..item.index.clone()
        },
    );
    check_key_parts(&t, &written)?;
    let parts = written
        .parts
        .iter()
        .map(|p| without_hidden_length(&t, written.kind, p))
        .collect();
    let index = Index { parts, ..written };
    if index.kind == IndexKind::Primary {
        return add_primary_key(t, index, &names);
    }
    let name = match (item.named, names.first()) {
        (true, _) => index.name.clone(),
        (false, Some(first)) => unique_index_name(&t.indexes, first),
        // TS 는 parts[0] 이 없어 TypeError — 정의 파서가 빈 키 파트를 막는다 (판정 2)
        (false, None) => return Err(CoreError::error("add_index: 키 파트가 없습니다")),
    };
    assert_index_name_free(&t.indexes, &name)?;
    let mut indexes = t.indexes.clone();
    indexes.push(Index { name, ..index });
    Ok(Table { indexes, ..t })
}

/// 키 파트의 컬럼. 식 파트는 정의 파서가 막아 오지 않는다 (TS 는 TypeError — 경계 오류, 판정 2)
fn key_column<'t>(t: &'t Table, p: &IndexPart) -> Result<&'t Column, CoreError> {
    let Some(name) = p.column.as_deref() else {
        return Err(CoreError::error(
            "add_index: 식 파트는 컬럼 키로 더할 수 없습니다",
        ));
    };
    match find_column(&t.columns, name) {
        Some(c) => Ok(c),
        None => fail(format!("키 컬럼 `{name}` 이 없습니다 (MySQL 1072)")),
    }
}

fn add_primary_key(t: Table, index: Index, names: &[String]) -> Result<Table, CoreError> {
    if t.indexes.iter().any(|i| i.kind == IndexKind::Primary) {
        return fail("PRIMARY KEY 가 이미 있습니다 (MySQL 1068)");
    }
    if index.invisible {
        return fail("PRIMARY KEY 는 INVISIBLE 로 둘 수 없습니다 (MySQL 3522)");
    }
    let pk: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let columns = t
        .columns
        .iter()
        .map(|c| {
            if pk.contains(&c.name.to_lowercase()) {
                not_null(c)
            } else {
                c.clone()
            }
        })
        .collect();
    let mut indexes = t.indexes.clone();
    indexes.push(Index {
        name: "PRIMARY".into(),
        ..index
    });
    Ok(Table {
        columns,
        indexes,
        ..t
    })
}

/// InnoDB 는 USING HASH 를 BTREE 로 만들고 SHOW CREATE 에서 지운다 (USING BTREE 는 남긴다 — MySQL 8.0 실측). ENGINE 옵션이 없는 테이블은 InnoDB 로 본다
fn without_innodb_hash(t: &Table, index: Index) -> Index {
    let engine = t
        .options
        .iter()
        .find(|o| o.key == "ENGINE")
        .map_or("InnoDB", |o| o.value.as_str());
    if index.using.as_deref() != Some("HASH") || engine != "InnoDB" {
        return index;
    }
    Index {
        using: None,
        ..index
    }
}

/// MySQL 이 SHOW CREATE 에 찍지 않는 키 파트 길이는 모델에도 남기지 않는다 (8.0.46 실측): FULLTEXT 는 어떤 길이를 받아도 찍지 않고,
/// char·varchar·binary·varbinary 는 컬럼 길이와 같은 prefix 길이를 전체 컬럼으로 본다. TEXT·BLOB 의 길이는 늘 찍힌다
fn without_hidden_length(t: &Table, kind: IndexKind, part: &IndexPart) -> IndexPart {
    // check_key_parts 가 먼저 컬럼을 찾았다
    let (Some(length), Ok(col)) = (part.length, part_column(t, part)) else {
        return part.clone();
    };
    let is_whole_column =
        is_length_type(base_type(&col.r#type)) && length == declared_length(&col.r#type);
    if kind != IndexKind::Fulltext && !is_whole_column {
        return part.clone();
    }
    IndexPart {
        length: None,
        ..part.clone()
    }
}

/// 키 파트의 컬럼. 식 파트이거나 컬럼이 모델에 없으면 TS 는 TypeError 다 — 경계 오류(kind Error)로 낸다 (Task 11 리뷰 판정, 판정 2)
fn part_column<'t>(t: &'t Table, p: &IndexPart) -> Result<&'t Column, CoreError> {
    match p.column.as_deref() {
        Some(name) => need_column(&t.columns, name),
        None => Err(CoreError::error("키 파트에 컬럼이 없습니다")),
    }
}

/// TS `findColumn(t, p.column!)!`: 컬럼 파트만 닿는다 (add_index 가 컬럼을 이미 찾았다). 없으면 경계 오류다 (Task 11 리뷰 판정)
fn check_key_parts(t: &Table, index: &Index) -> Result<(), CoreError> {
    for p in &index.parts {
        check_key_part(part_column(t, p)?, index.kind, p.length)?;
    }
    Ok(())
}

fn check_key_part(col: &Column, kind: IndexKind, length: Option<f64>) -> Result<(), CoreError> {
    let base = base_type(&col.r#type);
    let name = &col.name;
    if base == "json" {
        return fail(format!(
            "JSON 컬럼 `{name}` 에는 인덱스를 직접 만들 수 없습니다 (MySQL 3152)"
        ));
    }
    if kind == IndexKind::Fulltext {
        if !FULLTEXT_TYPES.contains(&base) {
            return fail(format!(
                "FULLTEXT 인덱스에는 문자열 컬럼만 쓸 수 있습니다: `{name}` (MySQL 1283)"
            ));
        }
        return Ok(());
    }
    let Some(length) = length else {
        if is_blob_type(base) {
            return fail(format!(
                "TEXT·BLOB 컬럼 `{name}` 의 인덱스에는 길이가 필요합니다 (MySQL 1170)"
            ));
        }
        return Ok(());
    };
    if !is_blob_type(base) && !is_length_type(base) {
        return fail(format!(
            "`{name}` 에는 길이 있는 키 파트를 쓸 수 없습니다 (MySQL 1089)"
        ));
    }
    if is_length_type(base) && length > declared_length(&col.r#type) {
        return fail(format!(
            "키 파트 길이가 컬럼 `{name}` 의 길이보다 깁니다 (MySQL 1089)"
        ));
    }
    Ok(())
}

/// 문장 끝 검사: 키 파트 하나의 바이트 한도 (ROW_FORMAT 이 COMPACT·REDUNDANT 이면 767, 그 밖은 3072 — 8.0.46·8.4.11 실측). 엄격하지 않은 세션은 넘는 일반 인덱스의
/// 키 파트를 prefix 로 줄여 받으므로 재추출 안내로 거부한다. 문장 끝 테이블의 키를 모두 본다. FULLTEXT·SPATIAL 은 한도가 없다
pub fn assert_key_part_bytes(t: &Table, defaults: &TableCharset) -> Result<(), CoreError> {
    // TS `rowFormat ? … : ''`: 빈 값은 없는 것과 같다
    let row_format = row_format_of(t).filter(|f| !f.is_empty());
    let limit = key_limit(row_format).part;
    let charset = table_charset(&t.options, defaults)?;
    // 컬럼이 많은 테이블에서 키 파트마다 컬럼 목록을 훑지 않는다
    let mut columns = ColumnLookup::new(&t.name, &t.columns);
    for i in &t.indexes {
        if matches!(i.kind, IndexKind::Fulltext | IndexKind::Spatial) {
            continue;
        }
        for p in &i.parts {
            // 식 파트는 0 바이트
            let Some(col) = p.column.as_deref().and_then(|n| columns.get(n)) else {
                continue;
            };
            let bytes = part_bytes(Some(&col.r#type), p.length, column_maxlen(col, &charset));
            if bytes <= limit {
                continue;
            }
            let shown = row_format
                .map(|f| format!(" (ROW_FORMAT={f})"))
                .unwrap_or_default();
            return fail(format!(
                "인덱스 `{}` 의 키 파트 `{}` 이 {} 바이트로 {} 바이트를 넘습니다{shown} — 엄격 SQL_MODE 의 MySQL 은 1071 로 거부하고, 엄격하지 않은 세션은 일반 인덱스를 prefix 로 줄여 받습니다 — {RE_EXPORT}",
                i.name,
                col.name,
                number_to_string(bytes),
                number_to_string(limit)
            ));
        }
    }
    Ok(())
}

/// 컬럼 정의가 NULL 이나 DEFAULT NULL 을 직접 썼는가 (PRIMARY KEY 에 들어가면 1171)
pub fn is_explicit_null(s: &ColumnSpec) -> bool {
    s.nullable == Some(true) || s.default == Some(DefaultSpec::Null)
}

/// 문장 끝 검사: PRIMARY KEY 에 든 컬럼은 NOT NULL 이다 — `DEFAULT NULL` 은 없어지고 다른 기본값은 남는다 (8.0.46·8.4.11 실측). 키가 다 정해진 뒤에 부른다.
/// explicit_null: 이 문장의 컬럼 정의가 NULL 이나 DEFAULT NULL 을 명시한 컬럼의 (최종) 이름, 소문자 — PRIMARY KEY 에 있으면 1171
pub fn enforce_primary_key_not_null(
    t: Table,
    explicit_null: &IndexSet<String>,
) -> Result<Table, CoreError> {
    let Some(members) = primary_key_members(&t) else {
        return Ok(t);
    };
    let is_member = |k: usize| members.contains(&k);
    if !explicit_null.is_empty() {
        let bad = t
            .columns
            .iter()
            .enumerate()
            .find(|(k, c)| is_member(*k) && explicit_null.contains(&c.name.to_lowercase()));
        if let Some((_, c)) = bad {
            return fail(format!(
                "PRIMARY KEY 컬럼 `{}` 은 NULL 일 수 없습니다 (MySQL 1171)",
                c.name
            ));
        }
    }
    if members.iter().all(|&k| !t.columns[k].nullable) {
        return Ok(t);
    }
    let next = t
        .columns
        .iter()
        .enumerate()
        .map(|(k, c)| if is_member(k) { not_null(c) } else { c.clone() })
        .collect();
    Ok(Table { columns: next, ..t })
}

/// PRIMARY KEY 파트 컬럼의 자리 (PRIMARY KEY 가 없으면 None)
fn primary_key_members(t: &Table) -> Option<HashSet<usize>> {
    let pk = t.indexes.iter().find(|i| i.kind == IndexKind::Primary)?;
    let mut columns = ColumnLookup::new(&t.name, &t.columns);
    let members = pk
        .parts
        .iter()
        .filter_map(|p| p.column.as_deref().and_then(|n| columns.position(n)))
        .collect();
    Some(members)
}

/// enforce_primary_key_not_null 이 컬럼을 바꾸는가: PRIMARY KEY 파트에 NULL 허용 컬럼이 있다
pub fn primary_key_has_nullable(t: &Table) -> bool {
    primary_key_members(t).is_some_and(|members| {
        members
            .iter()
            .any(|&k| t.columns.get(k).is_some_and(|c| c.nullable))
    })
}

/// 컬럼 정의를 바꾼(MODIFY·CHANGE) 뒤 그 컬럼을 쓰는 기존 키를 새 정의에 맞춘다 (8.0.46·8.4.11 실측, sql_table.cc mysql_prepare_alter_table):
/// prefix 는 새 타입이 prefix 를 가질 수 없거나 새 길이가 prefix 이하이면 오류 없이 없어지고, 그 뒤 새 타입이 키에 맞는지 다시 본다 (1170·3152·1283).
/// changed: 정의를 바꾼 컬럼의 새 이름(소문자)
pub fn refit_key_parts(t: Table, changed: &IndexSet<String>) -> Result<Table, CoreError> {
    if changed.is_empty() {
        return Ok(t);
    }
    let is_changed = |p: &IndexPart| {
        p.column
            .as_deref()
            .is_some_and(|c| changed.contains(&c.to_lowercase()))
    };
    let mut indexes = Vec::with_capacity(t.indexes.len());
    for i in &t.indexes {
        if !i.parts.iter().any(is_changed) {
            indexes.push(i.clone());
            continue;
        }
        let parts = i
            .parts
            .iter()
            .map(|p| match is_changed(p) {
                true => Ok(without_outgrown_length(part_column(&t, p)?, p)),
                false => Ok(p.clone()),
            })
            .collect::<Result<Vec<IndexPart>, CoreError>>()?;
        // 식 파트(column 없음)는 건너뛴다
        for p in parts.iter().filter(|p| is_changed(p)) {
            check_key_part(part_column(&t, p)?, i.kind, p.length)?;
        }
        indexes.push(Index { parts, ..i.clone() });
    }
    Ok(Table { indexes, ..t })
}

/// prefix 가 새 정의에서 쓸모없으면 지운다: prefix 를 가질 수 없는 타입이거나 새 길이가 prefix 이하 (TEXT·BLOB 의 prefix 는 늘 남는다).
/// 괄호가 없는 타입은 길이(NaN)를 알 수 없으니 prefix 를 남긴다
fn without_outgrown_length(col: &Column, part: &IndexPart) -> IndexPart {
    let Some(length) = part.length else {
        return part.clone();
    };
    let base = base_type(&col.r#type);
    let full = declared_length(&col.r#type);
    let is_kept = is_blob_type(base) || (is_length_type(base) && (full.is_nan() || length < full));
    if is_kept {
        return part.clone();
    }
    IndexPart {
        length: None,
        ..part.clone()
    }
}

/// 키 모양: 정수 부호는 키 길이에 영향이 없다 (`int` ≡ `int unsigned`). 나머지는 타입 원문이 같아야 같은 모양이다
fn key_shape(column_type: &str) -> &str {
    column_type.strip_suffix(" unsigned").unwrap_or(column_type)
}

/// 같은 문장에서 지우고 같은 이름으로 다시 더한 컬럼에도 그 컬럼을 쓰던 키 파트가 따라오고, MySQL 은 옛 키 파트의 바이트 길이를 새 컬럼에 prefix 로 넘긴다
/// (8.0.46·8.4.11 실측). 모양이 같은 타입이면 문제없고 (FULLTEXT 는 길이를 보지 않는다), 그 밖은 결과를 재현하지 못하므로 거부한다.
/// t: 키 삭제·컬럼 반영을 마친 테이블, readded: 지우고 다시 더한 컬럼 이름(소문자)
pub fn assert_readded_keys_fit(
    before: &Table,
    t: &Table,
    readded: &IndexSet<String>,
) -> Result<(), CoreError> {
    for name in readded {
        let (Some(old), Some(new)) = (
            find_column(&before.columns, name),
            find_column(&t.columns, name),
        ) else {
            continue;
        };
        let is_keyed = t.indexes.iter().any(|i| {
            i.kind != IndexKind::Fulltext
                && i.parts
                    .iter()
                    .any(|p| p.column.as_deref().is_some_and(|c| same_name(c, name)))
        });
        if is_keyed && key_shape(&old.r#type) != key_shape(&new.r#type) {
            return fail(format!(
                "키에 든 컬럼 `{}` 을 지우고 같은 문장에서 다른 타입({} → {})으로 다시 더하면 MySQL 이 옛 키 파트 길이를 prefix 로 넘겨 결과가 달라집니다 — MODIFY·CHANGE 를 쓰거나 {RE_EXPORT}",
                new.name, old.r#type, new.r#type
            ));
        }
    }
    Ok(())
}

pub fn drop_keys(t: Table, drops: &[KeyDrop]) -> Result<Table, CoreError> {
    drops.iter().try_fold(t, drop_key)
}

fn drop_key(t: Table, d: &KeyDrop) -> Result<Table, CoreError> {
    use KeyDropKind::{Check, Constraint, Fk, Primary};
    let is_pk =
        d.what == Primary || (d.what == KeyDropKind::Index && same_name(&d.name, "PRIMARY"));
    let index = match d.what {
        _ if is_pk => t.indexes.iter().position(|i| i.kind == IndexKind::Primary),
        KeyDropKind::Index | Constraint => t.indexes.iter().position(|i| {
            same_name(&i.name, &d.name)
                && (d.what == KeyDropKind::Index || i.kind == IndexKind::Unique)
        }),
        _ => None,
    };
    if let Some(at) = index {
        return Ok(Table {
            indexes: without_at(&t.indexes, at),
            ..t
        });
    }
    if matches!(d.what, Fk | Constraint)
        && let Some(at) = t
            .foreign_keys
            .iter()
            .position(|f| same_name(&f.name, &d.name))
    {
        return Ok(Table {
            foreign_keys: without_at(&t.foreign_keys, at),
            ..t
        });
    }
    if matches!(d.what, Check | Constraint)
        && let Some(at) = t.checks.iter().position(|k| same_name(&k.name, &d.name))
    {
        return Ok(Table {
            checks: without_at(&t.checks, at),
            ..t
        });
    }
    fail(missing_key(d))
}

fn without_at<T: Clone>(list: &[T], at: usize) -> Vec<T> {
    list.iter()
        .enumerate()
        .filter(|(k, _)| *k != at)
        .map(|(_, x)| x.clone())
        .collect()
}

fn missing_key(d: &KeyDrop) -> String {
    let name = &d.name;
    match d.what {
        KeyDropKind::Check => format!("CHECK `{name}` 이 없습니다 (MySQL 3821)"),
        KeyDropKind::Constraint => format!("제약 `{name}` 이 없습니다 (MySQL 3940)"),
        KeyDropKind::Fk => format!("FK `{name}` 이 없습니다 (MySQL 1091)"),
        KeyDropKind::Index | KeyDropKind::Primary => {
            format!("인덱스 `{name}` 이 없습니다 (MySQL 1091)")
        }
    }
}

/// 컬럼 삭제·이름 변경을 남은 인덱스·자기 FK 에 반영한다 (dropped: 지운 컬럼 이름(소문자), renamed: 문장 전 이름(소문자) → 새 이름). 둘 다 없으면 그대로 돌려준다
pub fn remap_keys(
    t: Table,
    dropped: &IndexSet<String>,
    renamed: &IndexMap<String, String>,
) -> Table {
    if dropped.is_empty() && renamed.is_empty() {
        return t;
    }
    let rename = |n: &String| {
        renamed
            .get(&n.to_lowercase())
            .cloned()
            .unwrap_or_else(|| n.clone())
    };
    let indexes = t
        .indexes
        .iter()
        .filter_map(|i| {
            let parts: Vec<IndexPart> = i
                .parts
                .iter()
                .filter(|p| {
                    p.column
                        .as_deref()
                        .is_none_or(|c| !dropped.contains(&c.to_lowercase()))
                })
                .map(|p| IndexPart {
                    column: p.column.as_ref().map(rename),
                    ..p.clone()
                })
                .collect();
            (!parts.is_empty()).then(|| Index { parts, ..i.clone() })
        })
        .collect();
    let foreign_keys = t
        .foreign_keys
        .iter()
        .map(|f| {
            let is_self = f.ref_table == t.name && f.ref_schema.is_none();
            let ref_columns = if is_self {
                f.ref_columns.iter().map(rename).collect()
            } else {
                f.ref_columns.clone()
            };
            ForeignKey {
                columns: f.columns.iter().map(rename).collect(),
                ref_columns,
                ..f.clone()
            }
        })
        .collect();
    Table {
        indexes,
        foreign_keys,
        ..t
    }
}

pub fn rename_index(t: Table, from: &str, to: &str) -> Result<Table, CoreError> {
    let Some(at) = t.indexes.iter().position(|i| same_name(&i.name, from)) else {
        return fail(format!("인덱스 `{from}` 이 없습니다 (MySQL 1176)"));
    };
    if t.indexes[at].kind == IndexKind::Primary || same_name(to, "PRIMARY") {
        return fail("PRIMARY KEY 의 이름은 바꿀 수 없습니다 (MySQL 1280)");
    }
    if !same_name(from, to) && t.indexes.iter().any(|i| same_name(&i.name, to)) {
        return fail(format!("인덱스 이름 `{to}` 이 이미 있습니다 (MySQL 1061)"));
    }
    let indexes = replaced_at(&t.indexes, at, |i| Index {
        name: to.to_owned(),
        ..i.clone()
    });
    Ok(Table { indexes, ..t })
}

pub fn set_index_visibility(t: Table, name: &str, invisible: bool) -> Result<Table, CoreError> {
    let Some(at) = t.indexes.iter().position(|i| same_name(&i.name, name)) else {
        return fail(format!("인덱스 `{name}` 이 없습니다 (MySQL 1176)"));
    };
    if t.indexes[at].kind == IndexKind::Primary && invisible {
        return fail("PRIMARY KEY 는 INVISIBLE 로 둘 수 없습니다 (MySQL 3522)");
    }
    let indexes = replaced_at(&t.indexes, at, |i| Index {
        invisible,
        ..i.clone()
    });
    Ok(Table { indexes, ..t })
}

fn replaced_at<T: Clone>(list: &[T], at: usize, f: impl Fn(&T) -> T) -> Vec<T> {
    list.iter()
        .enumerate()
        .map(|(k, x)| if k == at { f(x) } else { x.clone() })
        .collect()
}

#[cfg(test)]
mod tests;
