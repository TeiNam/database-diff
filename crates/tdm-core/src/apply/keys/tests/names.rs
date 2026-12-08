//! keys.test.ts: FK 정렬·자동 번호, FK 자동 인덱스 이름 충돌, addKeys 의 출처 기록, check-constraints.test.ts 의 sortChecks, 이름 쪽 §5.2 위험
use super::*;
use crate::apply::auto_index::{FkAutoIndexes, plan_auto_keys};
use crate::apply::state::IndexProvenance;
use crate::model::Check;

fn fk_named(name: &str) -> ForeignKey {
    fk(true, &["pid"], "parent", &["id"], name).fk
}

fn sorted_names(names: &[&str]) -> Vec<String> {
    let fks = names.iter().map(|n| fk_named(n)).collect();
    sort_foreign_keys(fks).into_iter().map(|f| f.name).collect()
}

// ── FK 정렬·자동 번호 (MySQL 8.0.46·8.4.11 실측) ──

/// SHOW CREATE 가 찍은 순서: 제약 이름을 소문자로 바꿔 코드 포인트 순 (선언 순서와 상관없다)
#[test]
fn sort_foreign_keys_orders_lowercase_names_by_code_point() {
    let cases: [(&[&str], &[&str]); 8] = [
        // '_' < 글자
        (&["fkc", "fk_b", "fka"], &["fk_b", "fka", "fkc"]),
        // 숫자 < '_' < 글자
        (
            &["fk1", "fk_1", "fk_a", "fka", "fk0"],
            &["fk0", "fk1", "fk_1", "fk_a", "fka"],
        ),
        // 숫자로 읽지 않는다
        (
            &[
                "t_ibfk_10",
                "t_ibfk_2",
                "t_ibfk_1",
                "t_ibfk_9",
                "t_ibfk_20",
                "t_ibfk_100",
            ],
            &[
                "t_ibfk_1",
                "t_ibfk_10",
                "t_ibfk_100",
                "t_ibfk_2",
                "t_ibfk_20",
                "t_ibfk_9",
            ],
        ),
        // 대소문자 무시
        (
            &[
                "Zeta", "alpha", "Beta", "gamma", "ALPHA2", "beta_1", "Beta0", "aLPHA_",
            ],
            &[
                "alpha", "ALPHA2", "aLPHA_", "Beta", "Beta0", "beta_1", "gamma", "Zeta",
            ],
        ),
        // ASCII 구두점은 코드 포인트 순
        (
            &[
                "a_1", "a1", "a_a", "aa", "a0", "a$", "a-", "a.", "a[", "a^", "a~", "a]", "a@",
                "a#",
            ],
            &[
                "a#", "a$", "a-", "a.", "a0", "a1", "a@", "a[", "a]", "a^", "a_1", "a_a", "aa",
                "a~",
            ],
        ),
        (
            &["a9", "aa", "a10", "a1", "ab", "A2", "b0"],
            &["a1", "a10", "A2", "a9", "aa", "ab", "b0"],
        ),
        // 한글은 코드 포인트 순
        (
            &["fk_회원", "fk_주문", "fk_가", "fk_힣", "fk_a", "fk_z"],
            &["fk_a", "fk_z", "fk_가", "fk_주문", "fk_회원", "fk_힣"],
        ),
        (
            &["한", "漢", "あ", "ア", "가"],
            &["あ", "ア", "漢", "가", "한"],
        ),
    ];
    for (names, expected) in cases {
        assert_eq!(sorted_names(names), expected, "{names:?}");
        let reversed: Vec<&str> = names.iter().rev().copied().collect();
        assert_eq!(sorted_names(&reversed), expected, "{reversed:?}");
    }
}

/// 안정 정렬이다 (소문자가 같으면 원래 순서)
#[test]
fn sort_foreign_keys_is_stable() {
    assert_eq!(
        sorted_names(&["zz", "ä", "Ä", "aa"]),
        ["aa", "zz", "ä", "Ä"]
    );
    assert_eq!(sort_foreign_keys(vec![]), []);
}

/// §5.2: 소문자 이름은 UTF-16 코드 단위로 견준다 (U+10000·😀 의 대리 쌍은 U+FF61 ｡ 보다 앞) — TS 탐침 값
#[test]
fn sort_foreign_keys_compares_utf16_code_units() {
    let names = ["｡", "😀", "ｚ", "\u{10000}", "Ａ", "ａ"];
    assert_eq!(
        sorted_names(&names),
        ["\u{10000}", "😀", "Ａ", "ａ", "ｚ", "｡"]
    );
}

/// check-constraints.test.ts: SHOW CREATE 가 CHECK 를 찍는 순서도 소문자 이름의 코드 포인트 순이다
#[test]
fn sort_checks_orders_like_foreign_keys() {
    let names = [
        "Zeta", "alpha", "Beta", "a_1", "a1", "a-b", "ALPHA2", "t_chk_9", "t_chk_10", "한글",
    ];
    let checks = names
        .iter()
        .map(|n| Check {
            name: (*n).to_owned(),
            expr: "(`a` > 0)".into(),
            enforced: true,
        })
        .collect();
    let sorted: Vec<String> = sort_checks(checks).into_iter().map(|k| k.name).collect();
    let expected = [
        "a-b", "a1", "a_1", "alpha", "ALPHA2", "Beta", "t_chk_10", "t_chk_9", "Zeta", "한글",
    ];
    assert_eq!(sorted, expected);
}

fn fk_table(names: &[&str]) -> Table {
    let fresh_child = table(&fresh(), "child");
    Table {
        name: "t".into(),
        foreign_keys: names.iter().map(|n| fk_named(n)).collect(),
        ..fresh_child
    }
}

/// §5.2: 자동 FK 번호는 JS Number 로 읽고 쓴다 (400자리 → Infinity, 10^21 → 1e+21, 2^53+1 → 2^53 + 1 의 반올림) — TS 탐침 값.
/// 숫자 꼬리는 ASCII 숫자만 (아라비아·전각 숫자는 세지 않는다)
#[test]
fn next_fk_name_reads_numbers_like_js() {
    let nines = format!("t_ibfk_{}", "9".repeat(400));
    assert_eq!(next_fk_name(&fk_table(&[&nines])), "t_ibfk_Infinity");
    assert_eq!(
        next_fk_name(&fk_table(&["t_ibfk_1000000000000000000000"])),
        "t_ibfk_1e+21"
    );
    assert_eq!(
        next_fk_name(&fk_table(&["t_ibfk_9007199254740993"])),
        "t_ibfk_9007199254740992"
    );
    assert_eq!(
        next_fk_name(&fk_table(&["t_ibfk_007", "t_ibfk_٣", "t_ibfk_３"])),
        "t_ibfk_8"
    );
}

/// §5.2: 자동 인덱스 이름은 소문자로 견준다 (İ 의 소문자 i̇ 는 두 글자라 'i̇_2' 가 'İ_2' 와 겹친다) — TS 탐침 값
#[test]
fn unique_index_name_compares_lowercase() {
    let taken = [
        index("İ", IndexKind::Index, vec![]),
        index("i\u{307}_2", IndexKind::Index, vec![]),
    ];
    assert_eq!(unique_index_name(&taken, "İ"), "İ_3");
}

/// 이름 없는 FK 번호: 문장 앞의 FK 이름(지우는 것 포함) 중 가장 큰 번호 + 1 부터, 이 문장에서 이름 없이 더한 FK 마다 하나씩
fn unnamed(column: &str) -> ConstraintItem {
    ConstraintItem::Fk(fk(false, &[column], "parent", &["id"], ""))
}

fn explicit(column: &str, name: &str) -> ConstraintItem {
    ConstraintItem::Fk(fk(true, &[column], "parent", &["id"], name))
}

fn with_cols(t: Table, names: &[&str]) -> Table {
    with_columns(t, names.iter().map(|n| col(n, "int unsigned")).collect())
}

fn numbers_after(
    before: &[&str],
    items: &[ConstraintItem],
    columns: &[&str],
) -> Result<Vec<String>, CoreError> {
    let mut st = fresh();
    let c = table(&st, "child");
    let base = Table {
        foreign_keys: vec![],
        indexes: c
            .indexes
            .iter()
            .filter(|i| i.name != "pid")
            .cloned()
            .collect(),
        ..c
    };
    let base = with_cols(base, columns);
    let t = add_keys(&mut st, base, items, Some(&strings(before)), None, None)?;
    Ok(t.foreign_keys.into_iter().map(|f| f.name).collect())
}

/// 문장 앞 FK 이름 중 가장 큰 번호 + 1 부터 이름 없는 FK 마다 하나씩 (빈 번호는 되쓰지 않는다)
#[test]
fn add_keys_numbers_unnamed_fks_after_the_highest() {
    assert_eq!(
        numbers_after(&[], &[unnamed("a"), unnamed("b")], &["a", "b"]),
        Ok(strings(&["child_ibfk_1", "child_ibfk_2"]))
    );
    // 빈 번호(2)를 되쓰지 않는다
    assert_eq!(
        numbers_after(&["child_ibfk_1", "child_ibfk_3"], &[unnamed("a")], &["a"]),
        Ok(strings(&["child_ibfk_4"]))
    );
    // 지우는 FK 도 센다
    let both = numbers_after(
        &["child_ibfk_1", "child_ibfk_2"],
        &[unnamed("a"), unnamed("b")],
        &["a", "b"],
    );
    assert_eq!(both, Ok(strings(&["child_ibfk_3", "child_ibfk_4"])));
}

/// 같은 문장에서 직접 쓴 이름은 번호에 영향을 주지 않고 (겹치면 1826), 접두어는 대소문자를 구분하고 숫자가 아닌 꼬리는 세지 않는다
#[test]
fn add_keys_ignores_explicit_names_when_numbering() {
    let mixed = numbers_after(
        &[],
        &[explicit("a", "child_ibfk_7"), unnamed("b")],
        &["a", "b"],
    );
    assert_eq!(mixed, Ok(strings(&["child_ibfk_7", "child_ibfk_1"])));
    assert!(
        failure(numbers_after(
            &[],
            &[unnamed("a"), explicit("b", "child_ibfk_1")],
            &["a", "b"]
        ))
        .contains("1826")
    );
    assert!(
        failure(numbers_after(
            &[],
            &[explicit("a", "child_ibfk_1"), unnamed("b")],
            &["a", "b"]
        ))
        .contains("1826")
    );
    let odd = numbers_after(
        &["CHILD_IBFK_9", "child_ibfk_x", "child_ibfk_"],
        &[unnamed("a")],
        &["a"],
    );
    assert_eq!(odd, Ok(strings(&["child_ibfk_1"])));
}

/// 문장 앞 이름을 주지 않으면 그 테이블에 있는 FK 이름을 쓴다 (child_ibfk_1 다음은 _2)
#[test]
fn add_keys_defaults_to_the_table_fk_names() {
    let mut st = fresh();
    let c = with_cols(table(&st, "child"), &["extra"]);
    let t = add_keys(&mut st, c, &[unnamed("extra")], None, None, None).unwrap();
    let names: Vec<&str> = t.foreign_keys.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["child_ibfk_1", "child_ibfk_2"]);
}

// ── ensureFkIndexes·addKeys — FK 자동 인덱스 이름 충돌과 지운 FK 이름 ──

/// pid 를 받치는 인덱스가 없는 child: KEY pid (name) 만 있다 (이름만 pid)
fn unsupported() -> Table {
    let c = table(&fresh(), "child");
    let name_key = |name: &str| index(name, IndexKind::Index, vec![part("name", false, None)]);
    Table {
        foreign_keys: vec![fk(true, &["pid"], "parent", &["id"], "fk_x").fk],
        indexes: vec![c.indexes[0].clone(), name_key("pid"), name_key("fk_x")],
        ..c
    }
}

/// CONSTRAINT 이름·FOREIGN KEY 뒤 인덱스 이름이 겹치면 1061, 안 정했으면 _2 를 붙인다
#[test]
fn ensure_fk_indexes_name_conflicts() {
    let ensure = |r: FkIndexRequest| ensure_fk_indexes(unsupported(), &[r], None);
    assert!(failure(ensure(request("fk_x", None, true))).contains("(MySQL 1061)"));
    // 대소문자 무시
    assert!(failure(ensure(request("fk_x", Some("FK_X"), false))).contains("(MySQL 1061)"));
    let made = ensure(request("fk_x", None, false)).unwrap();
    assert_eq!(
        last(&made),
        &index("pid_2", IndexKind::Index, vec![part("pid", false, None)])
    );
    assert!(failure(ensure(request("fk_x", Some("PRIMARY"), false))).contains("(MySQL 1280)"));
}

/// 받치는 인덱스가 있으면 새 인덱스를 만들지 않으므로 이름이 겹쳐도 된다
#[test]
fn ensure_fk_indexes_skips_supported_fks() {
    let mut supported = unsupported();
    supported.indexes.push(index(
        "fk_x_ok",
        IndexKind::Index,
        vec![part("pid", false, None)],
    ));
    let count = supported.indexes.len();
    let next = ensure_fk_indexes(supported, &[request("fk_x", None, true)], None).unwrap();
    assert_eq!(next.indexes.len(), count);
}

/// child_ibfk_1 을 지운 뒤의 child (extra 컬럼을 더했다)
fn gone(st: &State, extra_index: Option<Index>) -> Table {
    let c = with_columns(table(st, "child"), vec![col("extra", "int unsigned")]);
    let mut indexes: Vec<Index> = c
        .indexes
        .iter()
        .filter(|i| i.name != "pid")
        .cloned()
        .collect();
    indexes.extend(extra_index);
    Table {
        foreign_keys: vec![],
        indexes,
        ..c
    }
}

/// 문장 앞에 있던(지우는) FK 와 같은 이름(대소문자 무시)으로 직접 이름을 붙이면 1826 — 이름 없는 FK 는 상관없다
#[test]
fn add_keys_refuses_reusing_a_dropped_fk_name() {
    let mut st = fresh();
    let before = strings(&["child_ibfk_1"]);
    let mut add = |item: ConstraintItem| {
        let t = gone(&st, None);
        add_keys(&mut st, t, &[item], Some(&before), None, None).map(|t| {
            t.foreign_keys
                .into_iter()
                .map(|f| f.name)
                .collect::<Vec<_>>()
        })
    };
    assert!(failure(add(explicit("pid", "child_ibfk_1"))).contains("(MySQL 1826)"));
    assert!(failure(add(explicit("pid", "CHILD_IBFK_1"))).contains("(MySQL 1826)"));
    assert_eq!(
        add(explicit("pid", "child_ibfk_9")),
        Ok(strings(&["child_ibfk_9"]))
    );
    assert_eq!(add(unnamed("extra")), Ok(strings(&["child_ibfk_2"])));
}

/// 인덱스 이름 충돌(1061)이 FK 이름 중복(1826)보다 먼저 걸린다
#[test]
fn add_keys_index_name_conflicts_come_before_fk_names() {
    let mut st = fresh();
    let clash = index(
        "child_ibfk_1",
        IndexKind::Index,
        vec![part("pid", false, None)],
    );
    let t = gone(&st, Some(clash));
    let r = add_keys(
        &mut st,
        t,
        &[explicit("extra", "child_ibfk_1")],
        Some(&strings(&["child_ibfk_1"])),
        None,
        None,
    );
    assert!(failure(r).contains("(MySQL 1061)"));
}

// ── addKeys — 인덱스 출처 기록 ──

fn provenance(st: &State, name: &str) -> Vec<(String, IndexProvenance)> {
    let entries = st.origins.provenance.get(name);
    entries
        .map(|m| m.iter().map(|(k, v)| (k.clone(), *v)).collect())
        .unwrap_or_default()
}

fn pairs(list: &[(&str, IndexProvenance)]) -> Vec<(String, IndexProvenance)> {
    list.iter().map(|(n, p)| ((*n).to_owned(), *p)).collect()
}

/// 직접 더한 인덱스는 user, 자동 이름을 받은 것도 실제 이름으로 적는다
#[test]
fn add_keys_marks_user_indexes() {
    let mut st = fresh();
    let items = [
        ConstraintItem::Index(idx("ix_name", IndexKind::Index, &["name"], true, None)),
        ConstraintItem::Index(idx("", IndexKind::Unique, &["name"], false, None)),
    ];
    let c = table(&st, "child");
    add_keys(&mut st, c, &items, None, None, None).unwrap();
    assert_eq!(
        provenance(&st, "child"),
        pairs(&[
            ("ix_name", IndexProvenance::User),
            ("name", IndexProvenance::User)
        ])
    );
}

/// FK 가 새로 만든 인덱스는 auto, 받치는 인덱스가 있어 만들지 않았으면 적지 않는다
#[test]
fn add_keys_marks_auto_indexes_only_when_made() {
    let mut st = fresh();
    let c = with_columns(table(&st, "child"), vec![col("pid2", "int unsigned")]);
    let items = [explicit("pid2", "fk_p2"), explicit("pid", "fk_again")];
    add_keys(&mut st, c, &items, None, None, None).unwrap();
    // pid 는 KEY pid 가 받친다
    assert_eq!(
        provenance(&st, "child"),
        pairs(&[("fk_p2", IndexProvenance::Auto)])
    );
}

/// 새 FK 가 대신한 옛 자동 인덱스는 표에서 이름이 바뀐다 (옛 이름은 plan 이 버리고 새 이름이 auto).
/// TS 는 plan 과 addKeys 에 다른 항목 객체를 넘기지만 버려진 항목이 없어 결과가 같다 — Rust 는 같은 항목을 넘긴다
#[test]
fn add_keys_with_a_plan_marks_the_replacing_index() {
    let mut st = fresh();
    let c = table(&st, "child");
    let items = [explicit("pid", "again")];
    let auto = FkAutoIndexes {
        generated: set(&["pid"]),
    };
    let plan = plan_auto_keys(&c, &items, &auto, &IndexSet::new()).unwrap();
    add_keys(
        &mut st,
        c,
        &items,
        Some(&strings(&["child_ibfk_1"])),
        Some(&plan),
        None,
    )
    .unwrap();
    assert_eq!(
        provenance(&st, "child"),
        pairs(&[("again", IndexProvenance::Auto)])
    );
}

/// §5.2: checkTable 의 키 표는 컬럼 목록을 통째로 열쇠로 쓴다 (["a,b"] 와 ["a","b"] 는 다른 목록이다)
#[test]
fn check_table_key_lookup_keeps_column_lists_apart() {
    let st = fresh();
    let c = with_columns(
        table(&st, "child"),
        vec![col("a,b", "int unsigned"), col("a", "int"), col("b", "int")],
    );
    let mut indexes = c.indexes.clone();
    indexes.push(index(
        "k_ab",
        IndexKind::Index,
        vec![part("a,b", false, None)],
    ));
    let mut foreign_keys = c.foreign_keys.clone();
    foreign_keys.push(fk(true, &["a,b"], "parent", &["id"], "fk_comma").fk);
    foreign_keys.push(fk(true, &["a", "b"], "parent", &["id", "code"], "fk_pair").fk);
    let t = Table {
        indexes,
        foreign_keys,
        ..c
    };
    let message = failure(check_table(&st, &t, &no_renames()));
    assert!(
        message.contains("`fk_pair`") && message.contains("1553"),
        "{message}"
    );
}

/// §5.2: declaredLength 는 괄호 안 ASCII 숫자만 읽는다 — 괄호가 없으면 NaN 이라 길이 비교가 늘 거짓이다 (prefix 가 남는다)
#[test]
fn declared_length_without_parentheses_keeps_prefixes() {
    // varchar 만 쓰면 길이를 알 수 없다 (MySQL 은 받지 않는 타입이지만 모델로는 들어올 수 있다)
    let t = with_columns(table(&fresh(), "child"), vec![col("v", "varchar")]);
    let refit = refit_key_parts(
        Table {
            indexes: vec![index(
                "kv",
                IndexKind::Index,
                vec![part("v", false, Some(4.0))],
            )],
            ..t.clone()
        },
        &set(&["v"]),
    )
    .unwrap();
    assert_eq!(refit.indexes[0].parts[0].length, Some(4.0));
    // addIndex 의 길이 검사(길이 > NaN)도 거짓이라 받는다
    let added = add_index(t, &idx("kw", IndexKind::Index, &["v"], true, Some(9.0))).unwrap();
    assert_eq!(last(&added).parts[0].length, Some(9.0));
}
