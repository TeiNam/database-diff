//! keys.test.ts 이식 (앞부분): 이름 짓기, addIndex, addForeignKey·ensureFkIndexes, 삭제·이름 반영·검사, 키 파트 길이.
//! 뒤는 tests/ 아래 (fk: FK 받침 방향·타입 비교·경계 오류, refit: 컬럼을 바꾼 뒤 키 맞춤, names: FK 정렬·번호·출처, order: sortIndexes)
use super::*;
use crate::apply::state::{State, initial_state, replace_table};
use crate::apply::types::{
    ConstraintItem, DEFAULT_SQL_MODE, FkItem, IndexItem, MYSQL_DEFAULTS, RE_EXPORT,
    is_apply_failure,
};
use crate::model::{Fidelity, TableKind, TableOption};
use crate::parse_dump::parse_sql_dump;

mod fk;
mod names;
mod order;
mod refit;

const DUMP_BODY: &str = "CREATE TABLE `parent` (\n  `id` int unsigned NOT NULL,\n  `code` varchar(10) NOT NULL,\n  `note` text,\n  PRIMARY KEY (`id`),\n  KEY `code` (`code`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;\n\nCREATE TABLE `child` (\n  `id` int NOT NULL AUTO_INCREMENT,\n  `pid` int unsigned DEFAULT NULL,\n  `name` varchar(20) DEFAULT NULL,\n  PRIMARY KEY (`id`),\n  KEY `pid` (`pid`),\n  CONSTRAINT `child_ibfk_1` FOREIGN KEY (`pid`) REFERENCES `parent` (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";

/// TS `tdExport(body)` (td-export 0.1.52 머리·꼬리)
fn td_export(body: &str) -> String {
    format!(
        "/* Database : shop */\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\n{body}\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n"
    )
}

fn fresh() -> State {
    let model = parse_sql_dump(&td_export(DUMP_BODY)).unwrap().model;
    initial_state(&model, "shop", MYSQL_DEFAULTS.clone(), DEFAULT_SQL_MODE)
}

fn table(st: &State, name: &str) -> Table {
    st.model
        .tables
        .iter()
        .find(|t| t.name == name)
        .unwrap()
        .clone()
}

fn part(column: &str, desc: bool, length: Option<f64>) -> IndexPart {
    IndexPart {
        column: Some(column.to_owned()),
        expr: None,
        length,
        desc,
    }
}

fn index(name: &str, kind: IndexKind, parts: Vec<IndexPart>) -> Index {
    Index {
        name: name.to_owned(),
        kind,
        parts,
        using: None,
        key_block_size: StoredNum::Absent,
        parser: None,
        comment: None,
        invisible: false,
        unknown: None,
    }
}

fn idx(name: &str, kind: IndexKind, cols: &[&str], named: bool, length: Option<f64>) -> IndexItem {
    let parts = cols.iter().map(|c| part(c, false, length)).collect();
    IndexItem {
        index: index(name, kind, parts),
        named,
    }
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

fn fk(named: bool, columns: &[&str], ref_table: &str, ref_columns: &[&str], name: &str) -> FkItem {
    FkItem {
        fk: ForeignKey {
            name: name.to_owned(),
            columns: strings(columns),
            ref_schema: None,
            ref_table: ref_table.to_owned(),
            ref_columns: strings(ref_columns),
            on_delete: None,
            on_update: None,
        },
        index_name: None,
        named,
    }
}

fn col(name: &str, column_type: &str) -> Column {
    Column {
        name: name.to_owned(),
        r#type: column_type.to_owned(),
        charset: None,
        collation: None,
        generated: None,
        nullable: true,
        srid: StoredNum::Absent,
        storage: None,
        column_format: None,
        invisible: false,
        default: Some("NULL".into()),
        on_update: None,
        auto_increment: false,
        comment: None,
        unknown: None,
    }
}

fn with_columns(t: Table, cols: Vec<Column>) -> Table {
    let columns = t.columns.iter().cloned().chain(cols).collect();
    Table { columns, ..t }
}

fn retype(t: &Table, name: &str, column_type: &str) -> Table {
    let columns = t
        .columns
        .iter()
        .map(|c| match c.name == name {
            true => Column {
                r#type: column_type.to_owned(),
                ..c.clone()
            },
            false => c.clone(),
        })
        .collect();
    Table {
        columns,
        ..t.clone()
    }
}

fn with_actions(item: &FkItem, on_delete: Option<&str>, on_update: Option<&str>) -> FkItem {
    let fk = ForeignKey {
        on_delete: on_delete.map(str::to_owned),
        on_update: on_update.map(str::to_owned),
        ..item.fk.clone()
    };
    FkItem { fk, ..item.clone() }
}

fn key_of(parts: &[(&str, bool)]) -> Index {
    index(
        "k",
        IndexKind::Index,
        parts.iter().map(|(c, desc)| part(c, *desc, None)).collect(),
    )
}

fn names_of(indexes: &[Index]) -> Vec<&str> {
    indexes.iter().map(|i| i.name.as_str()).collect()
}

fn last(t: &Table) -> &Index {
    t.indexes.last().unwrap()
}

fn set(list: &[&str]) -> IndexSet<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

fn map(list: &[(&str, &str)]) -> IndexMap<String, String> {
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// ApplyFailure 의 메시지 (TS `toThrow(/…/)` 는 이 메시지에 대어 본다)
fn failure<T: std::fmt::Debug>(r: Result<T, CoreError>) -> String {
    let e = r.unwrap_err();
    assert!(is_apply_failure(&e), "{e:?}");
    e.message
}

fn drop(what: KeyDropKind, name: &str) -> KeyDrop {
    KeyDrop {
        what,
        name: name.to_owned(),
    }
}

fn request(name: &str, index_name: Option<&str>, named: bool) -> FkIndexRequest {
    FkIndexRequest {
        name: name.to_owned(),
        index_name: index_name.map(str::to_owned),
        named,
    }
}

fn no_renames() -> IndexMap<String, String> {
    IndexMap::new()
}

// ── 이름 짓기 ──

/// 자동 인덱스 이름은 첫 컬럼, 겹치면 _2 …; FK 는 <테이블>_ibfk_<최대+1>
#[test]
fn index_and_fk_names() {
    let st = fresh();
    assert_eq!(
        unique_index_name(&table(&st, "parent").indexes, "code"),
        "code_2"
    );
    assert_eq!(
        unique_index_name(&table(&st, "parent").indexes, "note"),
        "note"
    );
    assert_eq!(next_fk_name(&table(&st, "child")), "child_ibfk_2");
}

// ── addIndex ──

#[test]
fn innodb_drops_using_hash_and_keeps_using_btree() {
    let st = fresh();
    let with_using = |using: &str| IndexItem {
        index: Index {
            using: Some(using.to_owned()),
            ..idx("h", IndexKind::Index, &["name"], true, None).index
        },
        named: true,
    };
    assert_eq!(
        last(&add_index(table(&st, "child"), &with_using("HASH")).unwrap()).using,
        None
    );
    assert_eq!(
        last(&add_index(table(&st, "child"), &with_using("BTREE")).unwrap())
            .using
            .as_deref(),
        Some("BTREE")
    );
    // ENGINE 옵션이 없는 테이블도 InnoDB 로 보아 USING HASH 를 지운다 (options 와 같은 판단)
    let c = table(&st, "child");
    let options = c
        .options
        .iter()
        .filter(|o| o.key != "ENGINE")
        .cloned()
        .collect();
    let no_engine = Table { options, ..c };
    assert_eq!(
        last(&add_index(no_engine, &with_using("HASH")).unwrap()).using,
        None
    );
}

/// 이름 없는 UNIQUE 는 첫 컬럼 이름, PRIMARY KEY 는 컬럼을 NOT NULL 로 만든다
#[test]
fn unnamed_unique_takes_the_first_column_and_primary_key_makes_not_null() {
    let st = fresh();
    let u = add_index(
        table(&st, "child"),
        &idx("", IndexKind::Unique, &["name"], false, None),
    )
    .unwrap();
    assert_eq!(
        (last(&u).name.as_str(), last(&u).kind),
        ("name", IndexKind::Unique)
    );
    let no_pk = drop_keys(
        table(&st, "child"),
        &[drop(KeyDropKind::Primary, "PRIMARY")],
    )
    .unwrap();
    let p = add_index(
        no_pk,
        &idx("PRIMARY", IndexKind::Primary, &["name"], true, None),
    )
    .unwrap();
    let name = p.columns.iter().find(|c| c.name == "name").unwrap();
    assert!(!name.nullable);
    assert_eq!(name.default, None);
}

#[test]
fn add_index_refusals() {
    for (name, item, errno) in [
        (
            "child",
            idx("PRIMARY", IndexKind::Primary, &["name"], true, None),
            "1068",
        ),
        (
            "child",
            idx("x", IndexKind::Index, &["nope"], true, None),
            "1072",
        ),
        (
            "child",
            idx("pid", IndexKind::Index, &["name"], true, None),
            "1061",
        ),
        (
            "parent",
            idx("n", IndexKind::Index, &["note"], true, None),
            "1170",
        ),
        (
            "parent",
            idx("n", IndexKind::Index, &["code"], true, Some(20.0)),
            "1089",
        ),
        (
            "parent",
            idx("f", IndexKind::Fulltext, &["id"], true, None),
            "1283",
        ),
    ] {
        let st = fresh();
        let message = failure(add_index(table(&st, name), &item));
        assert!(message.contains(errno), "{name} {item:?}: {message}");
    }
}

// ── addForeignKey / ensureFkIndexes ──

/// 이름 없는 FK 는 다음 ibfk 번호, 받치는 인덱스가 없으면 자동 인덱스 (CONSTRAINT 이름 또는 첫 컬럼)
#[test]
fn fks_take_the_next_number_and_get_supporting_indexes() {
    let st = fresh();
    let c = table(&st, "child");
    let with_col = with_columns(c.clone(), vec![col("pid2", "int unsigned")]);
    let unnamed = add_foreign_key(
        &st,
        with_col.clone(),
        &fk(false, &["pid2"], "parent", &["id"], ""),
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(unnamed.foreign_keys.last().unwrap().name, "child_ibfk_2");
    let made = ensure_fk_indexes(
        unnamed.clone(),
        &[request("child_ibfk_2", None, false)],
        None,
    )
    .unwrap();
    assert_eq!(
        (last(&made).name.as_str(), &last(&made).parts),
        ("pid2", &vec![part("pid2", false, None)])
    );
    let named = add_foreign_key(
        &st,
        with_col,
        &fk(true, &["pid2"], "parent", &["id"], "fk_p2"),
        None,
        None,
        false,
    )
    .unwrap();
    let name_of = |t: Table, r: FkIndexRequest| {
        last(&ensure_fk_indexes(t, &[r], None).unwrap())
            .name
            .clone()
    };
    assert_eq!(
        name_of(named.clone(), request("fk_p2", None, true)),
        "fk_p2"
    );
    // CONSTRAINT 이름이 먼저
    assert_eq!(
        name_of(named, request("fk_p2", Some("ix_p2"), true)),
        "fk_p2"
    );
    assert_eq!(
        name_of(unnamed, request("child_ibfk_2", Some("ix_p2"), false)),
        "ix_p2"
    );
    // KEY pid 가 받친다
    let reuse = add_foreign_key(
        &st,
        c.clone(),
        &fk(true, &["pid"], "parent", &["id"], "fk_again"),
        None,
        None,
        false,
    )
    .unwrap();
    let kept = ensure_fk_indexes(reuse, &[request("fk_again", None, true)], None).unwrap();
    assert_eq!(kept.indexes.len(), c.indexes.len());
}

/// 부모 없음(FOREIGN_KEY_CHECKS=1)·타입 다름·표준 키 아님·이름 겹침은 거부, FOREIGN_KEY_CHECKS=0 이면 부모가 없어도 된다
#[test]
fn add_foreign_key_refusals_and_fk_checks_off() {
    let mut st = fresh();
    let c = table(&st, "child");
    let add = |st: &State, item: FkItem| add_foreign_key(st, c.clone(), &item, None, None, false);
    assert!(failure(add(&st, fk(false, &["pid"], "nope", &["id"], ""))).contains("1824"));
    // int ↔ int unsigned
    assert!(failure(add(&st, fk(false, &["id"], "parent", &["id"], ""))).contains("3780"));
    // KEY code 는 UNIQUE 가 아니다
    assert!(failure(add(&st, fk(false, &["name"], "parent", &["code"], ""))).contains("6125"));
    assert!(
        failure(add(
            &st,
            fk(true, &["pid"], "parent", &["id"], "child_ibfk_1")
        ))
        .contains("1826")
    );
    st.fk_checks = false;
    assert_eq!(
        add(&st, fk(false, &["pid"], "nope", &["id"], ""))
            .unwrap()
            .foreign_keys
            .len(),
        2
    );
}

#[test]
fn add_keys_appends_definitions_and_supporting_indexes() {
    let mut st = fresh();
    let c = table(&st, "child");
    let t = add_keys(
        &mut st,
        c.clone(),
        &[ConstraintItem::Index(idx(
            "ix_name",
            IndexKind::Index,
            &["name"],
            true,
            None,
        ))],
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(names_of(&t.indexes), ["PRIMARY", "pid", "ix_name"]);
    let with_col = with_columns(c, vec![col("pid2", "int unsigned")]);
    let with_fk = add_keys(
        &mut st,
        with_col,
        &[ConstraintItem::Fk(fk(
            false,
            &["pid2"],
            "parent",
            &["id"],
            "",
        ))],
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(with_fk.foreign_keys.last().unwrap().name, "child_ibfk_2");
    assert_eq!(last(&with_fk).name, "pid2");
}

// ── 삭제·이름 반영·검사·순서 ──

#[test]
fn drop_keys_drops_primary_by_index_name_and_refuses_missing_keys() {
    let st = fresh();
    let t = drop_keys(table(&st, "child"), &[drop(KeyDropKind::Index, "primary")]).unwrap();
    assert!(!t.indexes.iter().any(|i| i.kind == IndexKind::Primary));
    assert!(
        failure(drop_keys(
            table(&st, "child"),
            &[drop(KeyDropKind::Index, "nope")]
        ))
        .contains("1091")
    );
    assert!(
        failure(drop_keys(
            table(&st, "child"),
            &[drop(KeyDropKind::Check, "nope")]
        ))
        .contains("3821")
    );
}

/// 지운 컬럼은 키 파트에서 빠지고(다 빠지면 인덱스도 없어진다) 바뀐 이름은 따라간다
#[test]
fn remap_keys_follows_dropped_and_renamed_columns() {
    let st = fresh();
    let c = table(&st, "child");
    let mut indexes = c.indexes.clone();
    indexes.push(index(
        "pn",
        IndexKind::Index,
        vec![part("pid", false, None), part("name", false, None)],
    ));
    indexes.push(index(
        "only_name",
        IndexKind::Index,
        vec![part("name", false, None)],
    ));
    let r = remap_keys(
        Table { indexes, ..c },
        &set(&["name"]),
        &map(&[("pid", "parent_id")]),
    );
    let pn = r.indexes.iter().find(|i| i.name == "pn").unwrap();
    assert_eq!(pn.parts, vec![part("parent_id", false, None)]);
    assert!(!r.indexes.iter().any(|i| i.name == "only_name"));
    assert_eq!(r.foreign_keys[0].columns, ["parent_id"]);
}

/// FK 를 받치는 인덱스·부모 키를 지우면 1553, 키 없는 AUTO_INCREMENT 는 1075
#[test]
fn check_table_refuses_missing_fk_keys_and_unkeyed_auto_increment() {
    let st = fresh();
    let without = |name: &str, d: KeyDrop| drop_keys(table(&st, name), &[d]).unwrap();
    let check = |t: Table| failure(check_table(&st, &t, &no_renames()));
    assert!(check(without("child", drop(KeyDropKind::Index, "pid"))).contains("1553"));
    assert!(check(without("parent", drop(KeyDropKind::Primary, "PRIMARY"))).contains("1553"));
    assert!(check(without("child", drop(KeyDropKind::Primary, "PRIMARY"))).contains("1075"));
}

/// UNIQUE(NULL 없음) → UNIQUE(NULL 있음) → 일반 → FULLTEXT, 같은 무리는 원래 순서
#[test]
fn sort_indexes_orders_unique_plain_and_fulltext() {
    let st = fresh();
    let mut t = add_index(
        table(&st, "child"),
        &idx("ft", IndexKind::Fulltext, &["name"], true, None),
    )
    .unwrap();
    t = add_index(t, &idx("u_name", IndexKind::Unique, &["name"], true, None)).unwrap();
    t = add_index(t, &idx("u_id", IndexKind::Unique, &["id"], true, None)).unwrap();
    let sorted = sort_indexes(&t, None).unwrap();
    assert_eq!(
        names_of(&sorted),
        ["PRIMARY", "u_id", "u_name", "pid", "ft"]
    );
}

// ── 스키마 한정자·인덱스 이름 변경·보이기·식 검사 ──

/// 현재 스키마 한정자는 지우고, 다른 스키마는 재추출 안내와 함께 거부
#[test]
fn add_foreign_key_drops_the_current_schema_and_refuses_others() {
    let st = fresh();
    let qualified = |schema: &str| {
        let mut item = fk(true, &["pid"], "parent", &["id"], "fk_q");
        item.fk.ref_schema = Some(schema.to_owned());
        item
    };
    let t = add_foreign_key(
        &st,
        table(&st, "child"),
        &qualified("shop"),
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(t.foreign_keys.last().unwrap().ref_schema, None);
    let other = failure(add_foreign_key(
        &st,
        table(&st, "child"),
        &qualified("other"),
        None,
        None,
        false,
    ));
    assert!(other.contains(RE_EXPORT));
}

/// 대상만 바꾸고 입력은 그대로 두며, PRIMARY·없는 인덱스·겹치는 이름은 거부
#[test]
fn rename_index_and_set_index_visibility() {
    let st = fresh();
    let c = table(&st, "child");
    assert_eq!(
        names_of(&rename_index(c.clone(), "PID", "pid_x").unwrap().indexes),
        ["PRIMARY", "pid_x"]
    );
    assert_eq!(names_of(&c.indexes), ["PRIMARY", "pid"]);
    assert!(failure(rename_index(c.clone(), "nope", "x")).contains("1176"));
    assert!(failure(rename_index(c.clone(), "pid", "PRIMARY")).contains("1280"));
    assert!(failure(rename_index(c.clone(), "PRIMARY", "x")).contains("1280"));
    let two = add_index(
        c.clone(),
        &idx("ix_name", IndexKind::Index, &["name"], true, None),
    )
    .unwrap();
    assert!(failure(rename_index(two.clone(), "pid", "IX_NAME")).contains("1061"));
    // 대소문자만 바꾸는 이름 변경은 허용
    assert_eq!(
        rename_index(two, "pid", "PID").unwrap().indexes[1].name,
        "PID"
    );
    let hidden = set_index_visibility(c.clone(), "pid", true).unwrap();
    assert!(
        hidden
            .indexes
            .iter()
            .find(|i| i.name == "pid")
            .unwrap()
            .invisible
    );
    assert!(c.indexes.iter().all(|i| !i.invisible));
    assert!(failure(set_index_visibility(c.clone(), "primary", true)).contains("3522"));
    assert!(failure(set_index_visibility(c, "nope", true)).contains("1176"));
}

/// 백틱 식별자만 컬럼으로 본다 (문자열·부분 일치 제외)
#[test]
fn expr_uses_reads_quoted_identifiers_only() {
    assert!(expr_uses("(`a` + `B`)", "b"));
    assert!(!expr_uses("concat('a',`ab`)", "a"));
    assert!(!expr_uses("(`a` + 1)", "ab"));
}

/// 이 문장에서 바뀐 컬럼 이름(renamed)으로 다른 테이블 FK 의 옛 참조 이름을 따라가고, 보이는 컬럼이 없으면 4028
#[test]
fn check_table_follows_renamed_parent_columns_and_needs_a_visible_column() {
    let st = fresh();
    let p = table(&st, "parent");
    let renamed = remap_keys(p.clone(), &IndexSet::new(), &map(&[("id", "pk")]));
    assert!(failure(check_table(&st, &renamed, &no_renames())).contains("1553"));
    assert_eq!(check_table(&st, &renamed, &map(&[("id", "pk")])), Ok(()));
    let columns = p
        .columns
        .iter()
        .map(|c| Column {
            invisible: true,
            ..c.clone()
        })
        .collect();
    let hidden = Table { columns, ..p };
    assert!(failure(check_table(&st, &hidden, &no_renames())).contains("4028"));
}

// ── 키 파트 길이 — SHOW CREATE 에 찍히지 않는 길이는 남기지 않는다 (MySQL 8.0.46 실측) ──

/// 컬럼 길이와 같은 prefix 길이는 지우고, 짧은 길이와 TEXT 의 길이는 남긴다
#[test]
fn add_index_drops_whole_column_prefix_lengths() {
    let p = with_columns(
        table(&fresh(), "parent"),
        vec![
            col("c5", "char(5)"),
            col("vb", "varbinary(8)"),
            col("b4", "binary(4)"),
        ],
    );
    let parts_of = |kind: IndexKind, column: &str, length: f64| {
        let item = idx(
            &format!("k_{column}_{length}"),
            kind,
            &[column],
            true,
            Some(length),
        );
        last(&add_index(p.clone(), &item).unwrap()).parts.clone()
    };
    assert_eq!(
        parts_of(IndexKind::Index, "code", 10.0),
        [part("code", false, None)]
    );
    assert_eq!(
        parts_of(IndexKind::Unique, "c5", 5.0),
        [part("c5", false, None)]
    );
    assert_eq!(
        parts_of(IndexKind::Index, "vb", 8.0),
        [part("vb", false, None)]
    );
    assert_eq!(
        parts_of(IndexKind::Index, "b4", 4.0),
        [part("b4", false, None)]
    );
    // 컬럼보다 짧으면 진짜 prefix
    assert_eq!(
        parts_of(IndexKind::Index, "code", 9.0),
        [part("code", false, Some(9.0))]
    );
    // TEXT 의 길이는 늘 찍힌다
    assert_eq!(
        parts_of(IndexKind::Index, "note", 255.0),
        [part("note", false, Some(255.0))]
    );
    // 파트마다 따로 보고 DESC 는 그대로
    let mixed = IndexItem {
        index: index(
            "k_mixed",
            IndexKind::Index,
            vec![part("code", true, Some(10.0)), part("c5", false, Some(3.0))],
        ),
        named: true,
    };
    assert_eq!(
        last(&add_index(p, &mixed).unwrap()).parts,
        [part("code", true, None), part("c5", false, Some(3.0))]
    );
}

/// FULLTEXT 는 길이를 받아도 SHOW CREATE 에 찍지 않으므로 지운다 (컬럼보다 길어도 MySQL 은 받는다)
#[test]
fn fulltext_drops_every_length() {
    let p = table(&fresh(), "parent");
    let parts_of = |name: &str, column: &str, length: f64| {
        last(
            &add_index(
                p.clone(),
                &idx(name, IndexKind::Fulltext, &[column], true, Some(length)),
            )
            .unwrap(),
        )
        .parts
        .clone()
    };
    assert_eq!(
        parts_of("ft_code", "code", 20.0),
        [part("code", false, None)]
    );
    assert_eq!(
        parts_of("ft_note", "note", 5.0),
        [part("note", false, None)]
    );
}

/// 길이를 지운 인덱스는 FK 를 받친다 (KEY (c(10)) 가 varchar(10) 전체 키라 자동 인덱스를 따로 만들지 않는다)
#[test]
fn whole_column_prefix_supports_fks() {
    let c = with_columns(table(&fresh(), "child"), vec![col("c10", "varchar(10)")]);
    let t = add_index(c, &idx("kc", IndexKind::Index, &["c10"], true, Some(10.0))).unwrap();
    assert!(leads_with(last(&t), &strings(&["c10"])));
}
