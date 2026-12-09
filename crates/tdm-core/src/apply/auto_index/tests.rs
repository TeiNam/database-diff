//! auto-index.test.ts 이식: 덤프에서 이름으로 가리기, 이 실행이 아는 출처, 새 키가 자동 키를 버리는 계획, 출처 표 (MySQL 8.0.46·8.4.11 실측)
use super::*;
use crate::apply::state::initial_state;
use crate::apply::types::{DEFAULT_SQL_MODE, FkItem, IndexItem, MYSQL_DEFAULTS};
use crate::js::StoredNum;
use crate::model::{Column, Fidelity, TableKind};
use crate::parse_dump::parse_sql_dump;

fn part(column: &str) -> IndexPart {
    IndexPart {
        column: Some(column.to_owned()),
        expr: None,
        length: None,
        desc: false,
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

fn plain(name: &str, cols: &[&str]) -> Index {
    index(
        name,
        IndexKind::Index,
        cols.iter().map(|c| part(c)).collect(),
    )
}

fn col(name: &str) -> Column {
    Column {
        name: name.to_owned(),
        r#type: "int".into(),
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

fn fk_of(name: &str, columns: &[&str]) -> ForeignKey {
    ForeignKey {
        name: name.to_owned(),
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        ref_schema: None,
        ref_table: "par".into(),
        ref_columns: vec!["id".into()],
        on_delete: None,
        on_update: None,
    }
}

fn table_named(name: &str, indexes: Vec<Index>, fks: Vec<ForeignKey>) -> Table {
    Table {
        kind: TableKind::Table,
        name: name.to_owned(),
        columns: vec![col("id"), col("x0"), col("x1")],
        indexes,
        foreign_keys: fks,
        checks: vec![],
        options: vec![],
        partition: None,
        fidelity: Fidelity::Full,
        unknown: None,
        comparable_options: None,
        parse_error: None,
        raw_ddl: None,
    }
}

/// TS `tableOf(indexes, fks)`: 테이블 t, 컬럼 id·x0·x1
fn table_of(indexes: Vec<Index>, fks: Vec<ForeignKey>) -> Table {
    table_named("t", indexes, fks)
}

/// TS `tableOf(indexes)` 의 기본 FK t_ibfk_1 (x0)
fn default_fks() -> Vec<ForeignKey> {
    vec![fk_of("t_ibfk_1", &["x0"])]
}

fn known(entries: &[(&str, IndexProvenance)]) -> IndexMap<String, IndexProvenance> {
    entries.iter().map(|(n, p)| ((*n).to_owned(), *p)).collect()
}

fn classes(t: &Table, known: Option<&IndexMap<String, IndexProvenance>>) -> Vec<String> {
    classify_fk_indexes(t, known)
        .unwrap()
        .generated
        .into_iter()
        .collect()
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

fn auto(generated: &[&str]) -> FkAutoIndexes {
    FkAutoIndexes {
        generated: generated.iter().map(|n| (*n).to_owned()).collect(),
    }
}

fn shrunk(list: &[&str]) -> IndexSet<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

/// plan.kept 의 인덱스 이름
fn kept_names(t: &Table, plan: &AutoKeyPlan) -> Vec<String> {
    plan.kept_indexes(t.indexes.clone())
        .into_iter()
        .map(|i| i.name)
        .collect()
}

fn plan(t: &Table, items: &[ConstraintItem], auto: &FkAutoIndexes, shrunk: &[&str]) -> AutoKeyPlan {
    plan_auto_keys(t, items, auto, &self::shrunk(shrunk)).unwrap()
}

// ── classifyFkIndexes — 덤프에서 이름으로 가리기 ──

#[test]
fn name_equal_to_fk_name_is_generated_ignoring_case() {
    assert_eq!(
        classes(
            &table_of(vec![plain("f", &["x0"])], vec![fk_of("f", &["x0"])]),
            None
        ),
        names(&["f"])
    );
    assert_eq!(
        classes(
            &table_of(vec![plain("F", &["x0"])], vec![fk_of("f", &["x0"])]),
            None
        ),
        names(&["f"])
    );
    // CONSTRAINT t_ibfk_1 로 직접 쓴 이름
    assert_eq!(
        classes(
            &table_of(vec![plain("t_ibfk_1", &["x0"])], default_fks()),
            None
        ),
        names(&["t_ibfk_1"])
    );
}

/// 자동 꼴 FK 의 첫 컬럼 이름·<컬럼>_N 인덱스도 직접 만든 것으로 본다 (자동이었다면 MySQL 과 다를 수 있는 한계)
#[test]
fn first_column_names_under_auto_named_fks_are_user_indexes() {
    for name in ["x0", "X0_2", "idx_user", "x0_x", "x0_", "x00", "k0"] {
        assert!(
            classes(&table_of(vec![plain(name, &["x0"])], default_fks()), None).is_empty(),
            "{name}"
        );
    }
}

#[test]
fn first_column_names_under_other_fk_names_are_user_indexes() {
    let none = Vec::<String>::new();
    assert_eq!(
        classes(
            &table_of(vec![plain("x0", &["x0"])], vec![fk_of("fk_a", &["x0"])]),
            None
        ),
        none
    );
    assert_eq!(
        classes(
            &table_of(vec![plain("x0_2", &["x0"])], vec![fk_of("f", &["x0"])]),
            None
        ),
        none
    );
    // 다른 테이블 이름의 자동 꼴
    assert_eq!(
        classes(
            &table_of(
                vec![plain("x0", &["x0"])],
                vec![fk_of("other_ibfk_1", &["x0"])]
            ),
            None
        ),
        none
    );
    assert_eq!(
        classes(
            &table_named(
                "u",
                vec![plain("x0", &["x0"])],
                vec![fk_of("u_ibfk_1", &["x0"])]
            ),
            None
        ),
        none
    );
    // 이름이 FK 이름이면 FK 이름 꼴과 상관없이 자동
    assert_eq!(
        classes(
            &table_of(vec![plain("fk_a", &["x0"])], vec![fk_of("fk_a", &["x0"])]),
            None
        ),
        names(&["fk_a"])
    );
}

#[test]
fn fk_name_equal_to_first_column_is_generated() {
    assert_eq!(
        classes(
            &table_of(vec![plain("x0", &["x0"])], vec![fk_of("x0", &["x0"])]),
            None
        ),
        names(&["x0"])
    );
}

/// 받치는 인덱스의 모양이 FK 컬럼 그대로인 일반 KEY 가 아니면 가리지 않는다 (UNIQUE·FULLTEXT·DESC·prefix 길이·컬럼이 더 많거나 적음)
#[test]
fn only_plain_keys_on_exact_fk_columns_are_candidates() {
    let fks = || vec![fk_of("f", &["x0"])];
    let odd = |kind: IndexKind, desc: bool, length: Option<f64>| {
        index(
            "f",
            kind,
            vec![IndexPart {
                desc,
                length,
                ..part("x0")
            }],
        )
    };
    for i in [
        odd(IndexKind::Unique, false, None),
        odd(IndexKind::Fulltext, false, None),
        odd(IndexKind::Index, true, None),
        odd(IndexKind::Index, false, Some(5.0)),
        plain("f", &["x0", "x1"]),
    ] {
        assert!(
            classes(&table_of(vec![i.clone()], fks()), None).is_empty(),
            "{i:?}"
        );
    }
    // FK (x0, x1) 보다 짧다
    assert!(
        classes(
            &table_of(vec![plain("f", &["x0"])], vec![fk_of("f", &["x0", "x1"])]),
            None
        )
        .is_empty()
    );
}

/// 그 앞쪽을 가진 다른 인덱스가 있거나 같은 모양이 둘이면 자동 키일 수 없다 (직접 만든 것)
#[test]
fn covered_or_twin_candidates_are_user_indexes() {
    let fks = || vec![fk_of("f", &["x0"])];
    let uq = index("uq", IndexKind::Unique, vec![part("x0"), part("x1")]);
    assert!(
        classes(
            &table_of(vec![plain("f", &["x0"]), plain("ix", &["x0", "x1"])], fks()),
            None
        )
        .is_empty()
    );
    // 앞쪽이 아니다
    assert_eq!(
        classes(
            &table_of(vec![plain("f", &["x0"]), plain("ix", &["x1", "x0"])], fks()),
            None
        ),
        names(&["f"])
    );
    assert!(classes(&table_of(vec![plain("f", &["x0"]), uq], fks()), None).is_empty());
    assert!(
        classes(
            &table_of(vec![plain("f", &["x0"]), plain("g", &["x0"])], fks()),
            None
        )
        .is_empty()
    );
}

#[test]
fn two_fks_on_one_index_classify_by_the_matching_name() {
    let t = table_of(
        vec![plain("f2", &["x0"])],
        vec![fk_of("f1", &["x0"]), fk_of("f2", &["x0"])],
    );
    assert_eq!(classes(&t, None), names(&["f2"]));
}

// ── classifyFkIndexes — 이 실행이 아는 출처 ──

/// FK 만 지운 뒤 남은 인덱스: 아는 auto 는 FK 가 없어도 그대로 돌려준다
#[test]
fn known_auto_survives_without_fks() {
    let orphan = table_of(vec![plain("f", &["x0"])], vec![]);
    assert!(classes(&orphan, None).is_empty());
    assert_eq!(
        classes(&orphan, Some(&known(&[("f", IndexProvenance::Auto)]))),
        names(&["f"])
    );
}

#[test]
fn known_user_is_never_generated() {
    let user = |n: &str| known(&[(n, IndexProvenance::User)]);
    assert!(
        classes(
            &table_of(vec![plain("f", &["x0"])], vec![fk_of("f", &["x0"])]),
            Some(&user("f"))
        )
        .is_empty()
    );
    assert!(
        classes(
            &table_of(vec![plain("x0", &["x0"])], default_fks()),
            Some(&user("x0"))
        )
        .is_empty()
    );
}

/// 이 실행이 FK 와 함께 만든 첫 컬럼 이름 인덱스는 자동이다
#[test]
fn known_auto_wins_over_the_dump_guess() {
    let t = table_of(vec![plain("x0", &["x0"])], default_fks());
    assert_eq!(
        classes(&t, Some(&known(&[("x0", IndexProvenance::Auto)]))),
        names(&["x0"])
    );
}

#[test]
fn provenance_of_missing_indexes_is_ignored_and_unknown_ones_are_guessed() {
    let t = table_of(
        vec![plain("f", &["x0"]), plain("ka", &["x1"])],
        vec![fk_of("f", &["x0"])],
    );
    let k = known(&[
        ("gone", IndexProvenance::Auto),
        ("ka", IndexProvenance::User),
    ]);
    assert_eq!(classes(&t, Some(&k)), names(&["f"]));
}

#[test]
fn known_provenance_ignores_case() {
    let t = table_of(vec![plain("F", &["x0"])], vec![]);
    assert_eq!(
        classes(&t, Some(&known(&[("f", IndexProvenance::Auto)]))),
        names(&["f"])
    );
}

// ── planAutoKeys ──

/// child: PRIMARY (id) + 자동 후보 pid (x0), FK t_ibfk_1
fn child() -> Table {
    table_of(
        vec![
            index("PRIMARY", IndexKind::Primary, vec![part("id")]),
            plain("pid", &["x0"]),
        ],
        default_fks(),
    )
}

fn idx(name: &str, kind: IndexKind, cols: &[&str], length: Option<f64>) -> ConstraintItem {
    let parts = cols
        .iter()
        .map(|c| IndexPart { length, ..part(c) })
        .collect();
    ConstraintItem::Index(IndexItem {
        index: index(name, kind, parts),
        named: true,
    })
}

fn fk(columns: &[&str], name: &str) -> ConstraintItem {
    ConstraintItem::Fk(FkItem {
        fk: fk_of(name, columns),
        index_name: None,
        named: true,
    })
}

/// 자동 인덱스는 같은 컬럼으로 시작하는 새 인덱스가 버린다 (종류·이름 상관없음), 새 키가 앞쪽을 갖지 못하면 남는다
#[test]
fn new_keys_with_the_same_leading_parts_discard_auto_indexes() {
    let child = child();
    let kept = |items: &[ConstraintItem], generated: &[&str]| {
        kept_names(&child, &plan(&child, items, &auto(generated), &[]))
    };
    let pid = ["pid"];
    assert_eq!(
        kept(&[idx("ix", IndexKind::Index, &["x0", "x1"], None)], &pid),
        names(&["PRIMARY"])
    );
    assert_eq!(
        kept(&[idx("uq", IndexKind::Unique, &["x0"], None)], &pid),
        names(&["PRIMARY"])
    );
    // 종류는 보지 않는다 (MySQL 도 FULLTEXT 가 버린다)
    assert_eq!(
        kept(&[idx("ft", IndexKind::Fulltext, &["x0"], None)], &pid),
        names(&["PRIMARY"])
    );
    assert_eq!(
        kept(&[idx("ix", IndexKind::Index, &["x1", "x0"], None)], &pid),
        names(&["PRIMARY", "pid"])
    );
    // prefix 길이가 다르면 다른 키 파트다
    assert_eq!(
        kept(&[idx("ix", IndexKind::Index, &["x0"], Some(5.0))], &pid),
        names(&["PRIMARY", "pid"])
    );
    // 자동 키가 아니면 버리지 않는다
    assert_eq!(
        kept(&[idx("ix", IndexKind::Index, &["x0"], None)], &[]),
        names(&["PRIMARY", "pid"])
    );
}

#[test]
fn new_fk_auto_keys_are_skipped_under_user_indexes_and_replace_auto_ones() {
    let child = child();
    let items = [fk(&["x0"], "again")];
    let user = plan(&child, &items, &auto(&[]), &[]);
    assert!(user.skipped.contains(&0));
    assert_eq!(kept_names(&child, &user), names(&["PRIMARY", "pid"]));
    let replaced = plan(&child, &items, &auto(&["pid"]), &[]);
    assert!(!replaced.skipped.contains(&0));
    assert_eq!(kept_names(&child, &replaced), names(&["PRIMARY"]));
}

/// ALTER INDEX … VISIBLE|INVISIBLE 의 대상이 같은 문장이 버린 자동 인덱스면 1176 (MySQL 8.0.46·8.4.11 실측). 표는 키를 더한 뒤의 것
#[test]
fn assert_targets_kept_refuses_discarded_auto_indexes() {
    let child = child();
    let after = |indexes: Vec<Index>| Table {
        indexes,
        ..child.clone()
    };
    let covering = [idx("ix", IndexKind::Index, &["x0", "x1"], None)];
    let kept =
        after(plan(&child, &covering, &auto(&["pid"]), &[]).kept_indexes(child.indexes.clone()));
    let e = assert_targets_kept(&kept, &["PID"]).unwrap_err();
    // 대소문자 무시, 입력한 이름으로 알린다
    assert_eq!(
        (e.kind, e.message.as_str()),
        (
            "ApplyFailure",
            "인덱스 `PID` 이 없습니다 — 같은 문장이 더하는 키가 FK 의 자동 인덱스 `PID` 를 먼저 버립니다 (MySQL 1176)"
        )
    );
    assert_eq!(assert_targets_kept(&kept, &["PRIMARY"]), Ok(()));
    // 같은 이름의 새 인덱스가 대신했다
    let mut replaced = kept.indexes.clone();
    replaced.push(plain("pid", &["x0", "x1"]));
    assert_eq!(assert_targets_kept(&after(replaced), &["pid"]), Ok(()));
    // 덮지 못하면 남는다
    let narrow = [idx("ix", IndexKind::Index, &["x1"], None)];
    let left =
        after(plan(&child, &narrow, &auto(&["pid"]), &[]).kept_indexes(child.indexes.clone()));
    assert_eq!(assert_targets_kept(&left, &["pid"]), Ok(()));
}

// ── planAutoKeys·shrunkIndexes — 줄어든 기존 키 ──

/// MySQL 8.0.46·8.4.11 실측: k (x1, x0) 에서 x1 을 지우면 자동 f (x0) 가 버려진다. 문장이 건드리지 않은 기존 키끼리는 서로 버리지 않는다
#[test]
fn shrunk_user_keys_discard_auto_indexes_with_the_same_leading_parts() {
    let t = table_of(vec![plain("k", &["x0"]), plain("f", &["x0"])], vec![]);
    assert_eq!(
        kept_names(&t, &plan(&t, &[], &auto(&["f"]), &["k"])),
        names(&["k"])
    );
    assert_eq!(
        kept_names(&t, &plan(&t, &[], &auto(&["f"]), &[])),
        names(&["k", "f"])
    );
    let longer = table_of(vec![plain("f", &["x0"]), plain("k", &["x0", "x1"])], vec![]);
    assert_eq!(
        kept_names(&longer, &plan(&longer, &[], &auto(&["f"]), &[])),
        names(&["f", "k"])
    );
}

#[test]
fn shorter_or_different_shrunk_keys_and_user_twins_discard_nothing() {
    for (t, generated, expected) in [
        (
            table_of(vec![plain("k", &["x0"]), plain("f", &["x0", "x2"])], vec![]),
            vec!["f"],
            ["k", "f"],
        ),
        (
            table_of(vec![plain("k", &["x1"]), plain("f", &["x0"])], vec![]),
            vec!["f"],
            ["k", "f"],
        ),
        (
            table_of(vec![plain("k", &["x0"]), plain("k0", &["x0"])], vec![]),
            vec![],
            ["k", "k0"],
        ),
    ] {
        assert_eq!(
            kept_names(&t, &plan(&t, &[], &auto(&generated), &["k"])),
            names(&expected)
        );
    }
}

/// 줄어든 자동 인덱스도 견준다: 직접 만든 키가 앞쪽을 가지면 버려지고, 다른 자동 인덱스와는 앞선 쪽이 버려진다
#[test]
fn shrunk_auto_indexes_lose_to_user_keys_and_to_later_auto_twins() {
    let t = table_of(vec![plain("k0", &["x0"]), plain("f", &["x0"])], vec![]);
    assert_eq!(
        kept_names(&t, &plan(&t, &[], &auto(&["f"]), &["f"])),
        names(&["k0"])
    );
    let twins = table_of(vec![plain("f2", &["x0"]), plain("f1", &["x0"])], vec![]);
    assert_eq!(
        kept_names(&twins, &plan(&twins, &[], &auto(&["f1", "f2"]), &["f1"])),
        names(&["f1"])
    );
    let ordered = table_of(vec![plain("f1", &["x0"]), plain("f2", &["x0"])], vec![]);
    assert_eq!(
        kept_names(
            &ordered,
            &plan(&ordered, &[], &auto(&["f1", "f2"]), &["f2"])
        ),
        names(&["f2"])
    );
}

/// before 보다 파트가 줄어든 인덱스 이름(소문자)만 돌려준다 — 컬럼 이름 변경·이름 변경만으로는 줄어든 것이 아니다
#[test]
fn shrunk_indexes_compare_with_the_old_definition() {
    let before = table_of(
        vec![
            plain("k", &["x1", "x0"]),
            plain("f", &["x0"]),
            plain("kz", &["x2"]),
        ],
        vec![],
    );
    let list = |t: &Table, renames: &[IndexRename]| {
        shrunk_indexes(&index_parts(&before), t, renames)
            .into_iter()
            .collect::<Vec<_>>()
    };
    let dropped = table_of(vec![plain("K", &["x0"]), plain("f", &["x0"])], vec![]);
    assert_eq!(list(&dropped, &[]), names(&["k"]));
    // 이름을 바꿨으면 옛 이름으로 before 를 찾는다
    let renamed = table_of(vec![plain("kk", &["x0"]), plain("f", &["x0"])], vec![]);
    let rename = IndexRename {
        old: "k".into(),
        to: "kk".into(),
    };
    assert_eq!(list(&renamed, &[rename]), names(&["kk"]));
    // 컬럼 이름만 바뀜
    let column_renamed = table_of(
        vec![
            plain("k", &["y1", "x0"]),
            plain("f", &["x0"]),
            plain("kz", &["x2"]),
        ],
        vec![],
    );
    assert!(list(&column_renamed, &[]).is_empty());
    assert!(list(&before, &[]).is_empty());
}

// ── withoutNames ──

#[test]
fn without_names_drops_names_ignoring_case_and_keeps_the_input() {
    let flagged = auto(&["f", "g"]);
    let next = without_names(&flagged, &["F", "none"]);
    assert_eq!(
        next.generated.into_iter().collect::<Vec<_>>(),
        names(&["g"])
    );
    assert_eq!(
        flagged.generated.into_iter().collect::<Vec<_>>(),
        names(&["f", "g"])
    );
}

// ── 출처 표 — markProvenance·renameProvenance·syncProvenance ──

fn fresh() -> State {
    let dump = "/* Database : shop */\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\nCREATE TABLE `t` (\n  `id` int NOT NULL,\n  `x0` int DEFAULT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n";
    let model = parse_sql_dump(dump).unwrap().model;
    initial_state(&model, "shop", MYSQL_DEFAULTS.clone(), DEFAULT_SQL_MODE)
}

fn entries(st: &State, table: &str) -> Vec<(String, IndexProvenance)> {
    st.origins
        .provenance
        .get(table)
        .map(|m| m.iter().map(|(k, v)| (k.clone(), *v)).collect())
        .unwrap_or_default()
}

fn pairs(list: &[(&str, IndexProvenance)]) -> Vec<(String, IndexProvenance)> {
    list.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

use IndexProvenance::{Auto, User};

#[test]
fn base_tables_have_no_known_provenance() {
    assert!(entries(&fresh(), "t").is_empty());
}

/// 이름을 소문자로 적고 기존 값을 덮어쓴다 — 앞서 읽은 표는 그대로다
#[test]
fn mark_provenance_lowercases_and_overwrites() {
    let mut st = fresh();
    mark_provenance(&mut st, "t", &["Ix", "f"], User);
    let before = st.origins.provenance.get("t").cloned().unwrap();
    mark_provenance(&mut st, "t", &["f"], Auto);
    assert_eq!(entries(&st, "t"), pairs(&[("ix", User), ("f", Auto)]));
    assert_eq!(
        before.into_iter().collect::<Vec<_>>(),
        pairs(&[("ix", User), ("f", User)])
    );
}

/// RENAME INDEX 는 자동 표시를 지운다 (8.0.46·8.4.11 실측): 옛 이름을 지우고 새 이름은 user
#[test]
fn rename_provenance_forgets_the_old_name_and_marks_the_new_one_user() {
    let mut st = fresh();
    mark_provenance(&mut st, "t", &["f"], Auto);
    rename_provenance(&mut st, "t", "F", "g");
    assert_eq!(entries(&st, "t"), pairs(&[("g", User)]));
    // 원래 이름으로 되돌려도 user
    rename_provenance(&mut st, "t", "g", "f");
    assert_eq!(entries(&st, "t"), pairs(&[("f", User)]));
    // 출처를 모르던 인덱스도 바꾸면 user 로 안다
    rename_provenance(&mut st, "t", "unknown", "h");
    assert_eq!(entries(&st, "t"), pairs(&[("f", User), ("h", User)]));
}

/// 남은 인덱스만 두고, 문장 시작에 덤프로 가린 auto 는 굳히며, 이 실행이 정한 값이 먼저다
#[test]
fn sync_provenance_keeps_remaining_indexes_and_fixes_flagged_ones() {
    let mut st = fresh();
    mark_provenance(&mut st, "t", &["kept", "gone", "f"], User);
    let t = table_of(
        vec![
            plain("kept", &["x0"]),
            plain("f", &["x0"]),
            plain("a", &["x1"]),
            plain("c", &["x1"]),
        ],
        vec![],
    );
    sync_provenance(&mut st, "t", &t, &auto(&["a", "f"])).unwrap();
    // gone 은 사라지고 c 는 모른다, f 는 이미 user 로 안다
    assert_eq!(
        entries(&st, "t"),
        pairs(&[("kept", User), ("f", User), ("a", Auto)])
    );
}

/// 출처를 모르는 채 FK 를 받치는 인덱스는 user 로 적는다 — 이미 있던 인덱스가 새 FK 를 받쳐도 FK 가 만든 것으로 오해하지 않는다
#[test]
fn sync_provenance_marks_unknown_fk_candidates_user() {
    let mut st = fresh();
    // 이름이 첫 컬럼이고 FK 이름이 자동 꼴
    let t = table_of(
        vec![plain("x0", &["x0"]), plain("ka", &["x1"])],
        default_fks(),
    );
    sync_provenance(&mut st, "t", &t, &auto(&[])).unwrap();
    // FK 를 받치지 않는 ka 는 모른다
    assert_eq!(entries(&st, "t"), pairs(&[("x0", User)]));
    mark_provenance(&mut st, "t", &["x0"], Auto);
    sync_provenance(&mut st, "t", &t, &auto(&[])).unwrap();
    // 아는 출처가 먼저
    assert_eq!(entries(&st, "t"), pairs(&[("x0", Auto)]));
    // 같은 모양이 둘이면 FK 의 자동 인덱스 후보가 아니다
    let covered = table_of(
        vec![plain("a", &["x0"]), plain("b", &["x0"])],
        default_fks(),
    );
    sync_provenance(&mut st, "t", &covered, &auto(&[])).unwrap();
    assert!(entries(&st, "t").is_empty());
}

/// §5.2 JS Map 차례: 있는 키에 다시 적으면 제자리, 지웠다 적으면 맨 뒤다 (바깥 표도 같다). 소문자는 Unicode 규칙이다 (İ → i̇)
#[test]
fn provenance_tables_keep_js_map_insertion_order() {
    let mut st = fresh();
    mark_provenance(&mut st, "u", &["a"], User);
    mark_provenance(&mut st, "t", &["a", "B", "c"], User);
    mark_provenance(&mut st, "t", &["a"], Auto);
    assert_eq!(
        entries(&st, "t"),
        pairs(&[("a", Auto), ("b", User), ("c", User)])
    );
    rename_provenance(&mut st, "t", "B", "b");
    assert_eq!(
        entries(&st, "t"),
        pairs(&[("a", Auto), ("c", User), ("b", User)])
    );
    mark_provenance(&mut st, "u", &["İ"], Auto);
    assert_eq!(entries(&st, "u"), pairs(&[("a", User), ("i\u{307}", Auto)]));
    let tables: Vec<&str> = st.origins.provenance.keys().map(String::as_str).collect();
    assert_eq!(tables, ["u", "t"]);
}

/// §5.2 FK 컬럼이 비면 경계 오류(kind Error)다 (TS 는 fk.columns[0].toLowerCase() 에서 TypeError — 손으로 고친 덤프의 `FOREIGN KEY ()` 만 이렇다, Task 11 리뷰 판정)
#[test]
fn fks_without_columns_are_boundary_errors() {
    let t = table_of(vec![plain("f", &["x0"])], vec![fk_of("f", &[])]);
    let err = classify_fk_indexes(&t, None).unwrap_err();
    assert_eq!(
        (err.kind, err.message.as_str()),
        ("Error", "FK `f` 에 컬럼이 없습니다")
    );
    let mut st = fresh();
    let err = sync_provenance(&mut st, "t", &t, &auto(&[])).unwrap_err();
    assert_eq!(err.kind, "Error");
}
