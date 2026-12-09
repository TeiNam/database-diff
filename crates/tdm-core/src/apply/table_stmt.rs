//! apply/table-stmt.ts: CREATE·DROP·RENAME TABLE
use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};

use crate::apply::def_parser::parse_table_item;
use crate::apply::keys::{
    add_keys, assert_key_part_bytes, check_set_null_fks, check_table, column_key_items,
    enforce_primary_key_not_null, index_order, is_explicit_null, reorder_indexes, sort_checks,
    sort_foreign_keys,
};
use crate::apply::limits::{assert_column_count, assert_key_count};
use crate::apply::lists::split_list;
use crate::apply::normalize_mysql::{
    TableCharset, canonical_charset, canonical_collation, charset_of_collation, finalize_column,
    primary_collation, table_charset,
};
use crate::apply::options::{innodb_engine_name, option_value, parse_common_option, set_option};
use crate::apply::session::assert_utc_timestamp_default;
use crate::apply::state::{
    State, append_table, child_names, forget_origins, move_origins, move_ref_table, name_taken,
    object_name, object_name_list, remove_tables, replace_table, same_name, take_table, track_new,
};
use crate::apply::types::{ColumnSpec, ConstraintItem, RE_EXPORT, TableItem, fail};
use crate::apply::unknown_session::{checks_foreign_keys, fail_fk_check};
use crate::auto_name::renamed_auto_name;
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::model::{Check, Fidelity, ForeignKey, Table, TableKind, TableOption};

/// 테이블(또는 뷰) 이름 변경: 다른 테이블 FK 의 참조 테이블과 자동 제약명('<옛>_ibfk_N'·'<옛>_chk_N')이 따라 바뀐다 (MySQL 8.0)
pub fn rename_table(st: &mut State, from: &str, to: &str) -> Result<(), CoreError> {
    if name_taken(st, to) {
        return fail(format!(
            "이름 `{to}` 인 테이블·뷰가 이미 있습니다 (MySQL 1050)"
        ));
    }
    if st.model.views.iter().any(|v| v.name == from) {
        for v in st.model.views.iter_mut().filter(|v| v.name == from) {
            v.name = to.to_owned();
        }
        return Ok(());
    }
    let t = take_table(st, from)?;
    let fk_names: Vec<String> = t
        .foreign_keys
        .iter()
        .map(|f| renamed_auto_name(&f.name, from, to, "ibfk"))
        .collect();
    assert_renamed_fk_names_free(st, &t, to, &fk_names)?;
    replace_table(st, from, renamed_table(t, from, to, fk_names));
    if st.ref_tables.contains_key(from) {
        refer_renamed(st, from, to);
        move_ref_table(st, from, to); // 자식 테이블 이름과 FK 이름·참조 컬럼은 그대로라 참조 색인은 부모 이름만 옮긴다
    }
    move_origins(&mut st.origins, from, to);
    Ok(())
}

/// 이름을 바꾼 테이블 (fk_names: FK 마다 새 이름). 자동 이름이 바뀌면 SHOW CREATE 의 FK·CHECK 순서(이름 순)도 달라진다 (MySQL 8.0.46·8.4.11 실측).
/// 이름이 안 바뀌면 순서를 건드리지 않는다
fn renamed_table(t: Table, from: &str, to: &str, fk_names: Vec<String>) -> Table {
    let fks_renamed = t
        .foreign_keys
        .iter()
        .zip(&fk_names)
        .any(|(f, n)| f.name != *n);
    let foreign_keys: Vec<ForeignKey> = t
        .foreign_keys
        .into_iter()
        .zip(fk_names)
        .map(|(f, name)| ForeignKey { name, ..f })
        .collect();
    let check_names: Vec<String> = t
        .checks
        .iter()
        .map(|k| renamed_auto_name(&k.name, from, to, "chk"))
        .collect();
    let checks_renamed = t.checks.iter().zip(&check_names).any(|(k, n)| k.name != *n);
    let checks: Vec<Check> = t
        .checks
        .into_iter()
        .zip(check_names)
        .map(|(k, name)| Check { name, ..k })
        .collect();
    Table {
        name: to.to_owned(),
        foreign_keys: if fks_renamed {
            sort_foreign_keys(foreign_keys)
        } else {
            foreign_keys
        },
        checks: if checks_renamed {
            sort_checks(checks)
        } else {
            checks
        },
        ..t
    }
}

/// 옛 이름을 참조하는 FK 의 참조 테이블을 새 이름으로 (다른 스키마를 참조하는 FK 는 그대로)
fn refer_renamed(st: &mut State, from: &str, to: &str) {
    let refers_from = |f: &ForeignKey| f.ref_table == from && f.ref_schema.is_none();
    for t in &mut st.model.tables {
        for f in t.foreign_keys.iter_mut().filter(|f| refers_from(f)) {
            f.ref_table = to.to_owned();
        }
    }
}

/// 테이블 이름을 바꾸면 자동 FK 이름 '<옛>_ibfk_N' 이 '<새>_ibfk_N' 이 된다. FK 이름은 스키마 안에서 유일하고 대소문자를 구분하지 않으므로, 바뀐 이름이 같은 테이블의 다른 FK 나
/// 다른 테이블의 FK 와 겹치면 1826 이다 (MySQL 8.0.46·8.4.11 실측: RENAME TABLE·ALTER TABLE … RENAME TO 모두). 다른 테이블의 FK 이름은 FK 이름 색인(st.fk_names — t 의 FK 도
/// 들어 있다)으로 본다 (리뷰 1회차 M-1: 모든 테이블의 FK 이름을 모으지 않는다). names: t 의 FK 마다 바뀐 이름
fn assert_renamed_fk_names_free(
    st: &State,
    t: &Table,
    to: &str,
    names: &[String],
) -> Result<(), CoreError> {
    let is_renamed = |k: usize, name: &str| t.foreign_keys.get(k).is_some_and(|f| f.name != name);
    if !names.iter().enumerate().any(|(k, n)| is_renamed(k, n)) {
        return Ok(()); // 바뀌는 이름이 없다
    }
    let own: Vec<String> = t
        .foreign_keys
        .iter()
        .map(|f| f.name.to_lowercase())
        .collect();
    let in_other_table = |lower: &str| {
        st.fk_names.get(lower).copied().unwrap_or(0) > own.iter().filter(|n| *n == lower).count()
    };
    let clash = names.iter().enumerate().find(|&(k, name)| {
        is_renamed(k, name)
            && (in_other_table(&name.to_lowercase())
                || names
                    .iter()
                    .enumerate()
                    .any(|(j, n)| j != k && same_name(n, name)))
    });
    match clash {
        Some((_, clash)) => fail(format!(
            "이름을 바꾸면 자동 FK 이름 `{clash}` 이 다른 FK 와 겹칩니다: `{}` → `{to}` (MySQL 1826)",
            t.name
        )),
        None => Ok(()),
    }
}

/// CREATE TABLE [IF NOT EXISTS] name (정의…) [옵션…]. LIKE·SELECT·파티션은 1차 범위 밖
pub fn create_table(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let if_not_exists = c.accept_word(&["IF", "NOT", "EXISTS"]);
    let name = object_name(c, st)?;
    if !c.is_op("(") {
        return fail(format!(
            "CREATE TABLE … LIKE·SELECT 는 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        ));
    }
    if name_taken(st, name) {
        if if_not_exists {
            return Ok(()); // MySQL 은 경고만 남기고 아무것도 하지 않는다 (같은 덩어리에 뒤 문장이 있으면 apply_statement 가 먼저 거부했다)
        }
        return fail(format!("테이블 `{name}` 이 이미 있습니다 (MySQL 1050)"));
    }
    let items = split_list(c.paren_tokens()?, "테이블 정의")?
        .into_iter()
        .map(|toks| parse_table_item(&mut Cursor::new(toks, c.src)))
        .collect::<Result<Vec<_>, _>>()?;
    let options = create_options(c, st)?;
    let charset = table_charset(&options, &st.defaults)?;
    let specs: Vec<&ColumnSpec> = items
        .iter()
        .filter_map(|i| match i {
            TableItem::Column(spec) => Some(spec),
            TableItem::Constraint(_) => None,
        })
        .collect();
    let t = new_table(st, name, &specs, options, &charset)?;
    let explicit_null: IndexSet<String> = specs
        .iter()
        .filter(|s| is_explicit_null(s))
        .map(|s| s.name.to_lowercase())
        .collect();
    let t = add_table_keys(st, t, &items, &explicit_null)?;
    track_new(&mut st.origins, &t, false);
    append_table(st, t);
    Ok(())
}

/// 컬럼 정의 → 키 없는 새 테이블. 컬럼 없이 키만 쓴 정의는 1072 (MySQL 8.0.46·8.4.11 실측; 빈 괄호는 1064), 같은 이름(대소문자 무시)은 1060
fn new_table(
    st: &State,
    name: &str,
    specs: &[&ColumnSpec],
    options: Vec<TableOption>,
    charset: &TableCharset,
) -> Result<Table, CoreError> {
    if specs.is_empty() {
        return fail(
            "키·FK 가 쓸 컬럼이 없습니다 — 테이블에는 컬럼이 하나 이상 있어야 합니다 (MySQL 1072)",
        );
    }
    let mut seen = HashSet::new();
    for s in specs {
        if !seen.insert(s.name.to_lowercase()) {
            return fail(format!("컬럼 `{}` 이 두 번 있습니다 (MySQL 1060)", s.name));
        }
    }
    assert_column_count(specs.len())?;
    let columns = specs
        .iter()
        .map(|s| finalize_column(s, charset))
        .collect::<Result<Vec<_>, _>>()?;
    for s in specs {
        // UTC 로 정하지 않은 세션의 TIMESTAMP 리터럴 기본값 (값 검사(1067)가 먼저다)
        assert_utc_timestamp_default(st, &s.name, &s.r#type, s.default.as_ref())?;
    }
    Ok(Table {
        kind: TableKind::Table,
        name: name.to_owned(),
        columns,
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
        checks: Vec::new(),
        options,
        partition: None,
        fidelity: Fidelity::Full,
        unknown: None,
        comparable_options: None,
        parse_error: None,
        raw_ddl: None,
    })
}

/// 키는 쓴 차례대로 들어간다: 컬럼 안 PRIMARY KEY·UNIQUE(column_key_items)는 그 컬럼 정의를 쓴 자리에서, 표 수준 키·FK 는 쓴 자리에서 (ALTER 의 column_keys 와 같다).
/// SHOW CREATE 의 같은 무리 안 순서가 이 차례다 (sort_indexes). add_keys 가 인덱스 출처(provenance)도 적는다.
/// explicit_null: NULL 이나 DEFAULT NULL 을 직접 쓴 컬럼 (소문자)
fn add_table_keys(
    st: &mut State,
    t: Table,
    items: &[TableItem],
    explicit_null: &IndexSet<String>,
) -> Result<Table, CoreError> {
    let key_items: Vec<ConstraintItem> = items
        .iter()
        .flat_map(|i| match i {
            TableItem::Column(spec) => column_key_items(spec)
                .into_iter()
                .map(ConstraintItem::Index)
                .collect(),
            TableItem::Constraint(item) => vec![item.clone()],
        })
        .collect();
    // 인덱스 정의만 세어도 64개를 넘으면 1069 (FK 자동 인덱스는 add_keys 가 센다)
    let indexes = key_items
        .iter()
        .filter(|i| matches!(i, ConstraintItem::Index(_)))
        .count();
    assert_key_count(indexes)?;
    let t = add_keys(st, t, &key_items, None, None, None)?;
    let t = enforce_primary_key_not_null(t, explicit_null)?; // PRIMARY KEY 컬럼은 NOT NULL, NULL 을 직접 쓴 컬럼이면 1171
    check_set_null_fks(&t, &IndexSet::new())?; // FK 를 붙인 뒤에 PRIMARY KEY 가 컬럼을 NOT NULL 로 만들었으면 add_foreign_key 의 검사가 놓친다 (1830)
    check_table(st, &t, &IndexMap::new())?;
    assert_key_part_bytes(&t, &st.defaults)?;
    let at = index_order(&t, None)?;
    let t = reorder_indexes(t, &at);
    let foreign_keys = sort_foreign_keys(t.foreign_keys);
    Ok(Table { foreign_keys, ..t })
}

/// CREATE TABLE 의 테이블 옵션 → SHOW CREATE 모양 (ENGINE·DEFAULT CHARSET 은 늘 있고, COLLATE 는 shows_collate 일 때만)
fn create_options(c: &mut Cursor, st: &State) -> Result<Vec<TableOption>, CoreError> {
    let (mut charset, mut collation) = (None, None);
    let mut rest: Vec<TableOption> = Vec::new();
    while !c.done() {
        c.accept_word(&["DEFAULT"]);
        if let Some(common) = parse_common_option(c)? {
            rest = set_option(&rest, &common.key, common.value.as_deref());
        } else if c.accept_word(&["ENGINE"]) {
            innodb_engine_name(option_value(c)?)?; // InnoDB 만 받는다 (그 밖의 엔진은 RE_EXPORT 로 거부)
        } else if c.accept_word(&["CHARACTER", "SET"]) || c.accept_word(&["CHARSET"]) {
            charset = Some(canonical_charset(option_value(c)?)?);
        } else if c.accept_word(&["COLLATE"]) {
            collation = Some(canonical_collation(option_value(c)?)?);
        } else if c.accept_word(&["AUTO_INCREMENT"]) {
            option_value(c)?;
        } else if c.is_word(&["PARTITION"]) {
            return fail(format!(
                "파티션 절은 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
            ));
        } else {
            // CREATE TABLE … SELECT 와 모델에 없는 옵션
            let at = c.peek(0).map_or("(끝)", |t| t.v.as_str());
            return fail(format!(
                "지원하지 않는 테이블 옵션입니다: {at} — {RE_EXPORT}"
            ));
        }
        c.accept_op(",");
    }
    shown_options(st, charset, collation, rest)
}

/// [ENGINE, DEFAULT CHARSET, (COLLATE), …rest]. 문자셋만 쓰면 그 기본 콜레이션, 둘 다 없으면 스키마 기본값이다
fn shown_options(
    st: &State,
    charset: Option<&str>,
    collation: Option<String>,
    rest: Vec<TableOption>,
) -> Result<Vec<TableOption>, CoreError> {
    let coll = match (collation, charset) {
        (Some(coll), _) => coll,
        (None, Some(charset)) => primary_collation(charset)?.to_owned(),
        (None, None) => st.defaults.collation.clone(),
    };
    let cs = charset_of_collation(&coll)?;
    if let Some(charset) = charset
        && charset != cs
    {
        return fail(format!(
            "COLLATE {coll} 은 문자셋 {charset} 의 콜레이션이 아닙니다 (MySQL 1253)"
        ));
    }
    // 기본 문자셋이 binary 인 테이블은 MySQL 이 CHAR·VARCHAR·TEXT 컬럼을 BINARY·VARBINARY·BLOB 으로 바꾼다 (8.0.46·8.4.11 실측) — 컬럼 쪽 CHARACTER SET binary 와 같은 이유로 거부한다
    if cs == "binary" {
        return fail(format!(
            "테이블 문자셋 binary 는 MySQL 이 문자열 컬럼을 BINARY·VARBINARY·BLOB 으로 바꿔 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        ));
    }
    let option = |key: &str, value: &str| TableOption {
        key: key.to_owned(),
        value: value.to_owned(),
    };
    let collate = shows_collate(cs, &coll)?.then(|| option("COLLATE", &coll));
    let shown = [option("ENGINE", "InnoDB"), option("DEFAULT CHARSET", cs)];
    Ok(shown.into_iter().chain(collate).chain(rest).collect())
}

/// SHOW CREATE TABLE 은 utf8mb4 의 콜레이션은 늘 찍고 (기본 utf8mb4_0900_ai_ci 도), 그 밖의 문자셋은 그 문자셋의 기본 콜레이션이면 찍지 않는다 (MySQL 8.0.46·8.4.11 실측).
/// 안 찍은 옵션이 모델에 있으면 덤프를 읽은 모델과 달라 비교에서 CONVERT TO CHARACTER SET 변경으로 잡힌다
fn shows_collate(charset: &str, collation: &str) -> Result<bool, CoreError> {
    Ok(charset == "utf8mb4" || collation != primary_collation(charset)?)
}

/// DROP TABLE [IF EXISTS] a [, b …] [RESTRICT|CASCADE]. 하나라도 없으면(IF EXISTS 제외) 아무것도 지우지 않는다
pub fn drop_table(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let if_exists = c.accept_word(&["IF", "EXISTS"]);
    let mut targets: HashSet<&str> = HashSet::new();
    for n in object_name_list(c, st)? {
        if st.table_at.has(n) {
            targets.insert(n);
        } else if !if_exists {
            return fail(format!("테이블 `{n}` 이 없습니다 (MySQL 1051)"));
        }
    }
    assert_unreferenced(st, &targets)?;
    remove_tables(st, &targets);
    forget_origins(&mut st.origins, &targets);
    Ok(())
}

/// 참조 색인: 지우는 테이블을 함께 지우지 않는 테이블이 참조할 때만, 알릴 FK 를 찾으려고 모든 테이블을 차례로 본다 (3730)
fn assert_unreferenced(st: &State, targets: &HashSet<&str>) -> Result<(), CoreError> {
    let referenced = || {
        targets.iter().any(|n| {
            child_names(st, n)
                .iter()
                .any(|child| !targets.contains(child))
        })
    };
    if !checks_foreign_keys(st) || !referenced() {
        return Ok(());
    }
    for child in &st.model.tables {
        if targets.contains(child.name.as_str()) {
            continue;
        }
        let fk = child
            .foreign_keys
            .iter()
            .find(|f| f.ref_schema.is_none() && targets.contains(f.ref_table.as_str()));
        let Some(fk) = fk else {
            continue;
        };
        let refused = format!(
            "`{}` 의 FK `{}` 가 참조하는 테이블 `{}`",
            child.name, fk.name, fk.ref_table
        );
        fail_fk_check(
            st,
            &format!("{refused} 을 지우는 문장은"),
            &format!("{refused} 은 지울 수 없습니다 (MySQL 3730)"),
        )?;
    }
    Ok(())
}

/// RENAME TABLE a TO b [, c TO d …] — 앞에서부터 차례로 (맞바꾸기는 임시 이름을 거친다)
pub fn rename_tables(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    for toks in split_list(c.toks.get(c.i..).unwrap_or_default(), "RENAME TABLE")? {
        let mut one = Cursor::new(toks, c.src);
        let from = object_name(&mut one, st)?;
        one.expect_word(&["TO"])?;
        let to = object_name(&mut one, st)?;
        if let Some(t) = one.peek(0) {
            return fail(format!("알 수 없는 내용입니다: {}", t.v));
        }
        rename_table(st, from, to)?;
    }
    Ok(())
}
