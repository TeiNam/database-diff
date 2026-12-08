//! state.test.ts 이식 + 위험 테스트 (origins 순서·cappedReason UTF-16·참조 색인·tableAt 자리 고치기)
use super::*;
use crate::apply::types::{DEFAULT_SQL_MODE, MYSQL_DEFAULTS, RE_EXPORT};
use crate::lexer::tokenize;
use serde_json::json;
use std::time::{Duration, Instant};

/// state.test.ts 의 base: td-export 덤프를 parseSqlDump 로 읽은 모델 (TS 로 뽑은 JSON — parse_dump 는 Task 6 이 옮긴다)
const BASE: &str = r#"{"name":"shop","tables":[{"kind":"table","name":"a","columns":[{"name":"id","type":"int","nullable":false,"invisible":false,"autoIncrement":false},{"name":"name","type":"varchar(10)","nullable":true,"invisible":false,"autoIncrement":false,"default":"NULL"}],"indexes":[{"name":"PRIMARY","kind":"PRIMARY","parts":[{"desc":false,"column":"id"}],"invisible":false},{"name":"idx_name","kind":"INDEX","parts":[{"desc":false,"column":"name"}],"invisible":false}],"foreignKeys":[],"checks":[],"options":[{"key":"ENGINE","value":"InnoDB"},{"key":"DEFAULT CHARSET","value":"utf8mb4"},{"key":"COLLATE","value":"utf8mb4_0900_ai_ci"}],"fidelity":"full"},{"kind":"table","name":"b","columns":[{"name":"id","type":"int","nullable":false,"invisible":false,"autoIncrement":false}],"indexes":[],"foreignKeys":[],"checks":[],"options":[{"key":"ENGINE","value":"InnoDB"},{"key":"DEFAULT CHARSET","value":"utf8mb4"},{"key":"COLLATE","value":"utf8mb4_0900_ai_ci"}],"fidelity":"full"}],"views":[],"routines":[]}"#;

fn base() -> SchemaModel {
    serde_json::from_str(BASE).unwrap()
}

fn fresh() -> State {
    initial_state(&base(), "shop", MYSQL_DEFAULTS.clone(), DEFAULT_SQL_MODE)
}

/// 바깥 표(OrderedMap)·안쪽 표(IndexMap) 모두 넣은 차례로
fn entries<'m, V: Clone + 'm>(
    m: Option<impl IntoIterator<Item = (&'m String, &'m V)>>,
) -> Vec<(String, V)> {
    m.map(|m| m.into_iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

fn named(pairs: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
        .collect()
}

fn provenance(pairs: &[(&str, IndexProvenance)]) -> IndexMap<String, IndexProvenance> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

fn with_cursor<T>(src: &str, f: impl FnOnce(&mut Cursor) -> T) -> T {
    let toks = tokenize(src).unwrap();
    let mut c = Cursor::new(&toks, src);
    f(&mut c)
}

#[test]
fn initial_state_copies_the_model_and_starts_origins_from_current_names() {
    let mut st = fresh();
    assert_eq!(st.model, base());
    st.model.tables[0].name = "changed".into();
    assert_eq!(base().tables[0].name, "a");
    assert_eq!(
        entries(Some(&st.origins.tables)),
        named(&[("a", Some("a")), ("b", Some("b"))])
    );
    assert_eq!(
        entries(st.origins.columns.get("a")),
        named(&[("id", Some("id")), ("name", Some("name"))])
    );
    assert_eq!(
        entries(st.origins.indexes.get("a")),
        named(&[("PRIMARY", Some("PRIMARY")), ("idx_name", Some("idx_name"))])
    );
    // 세션 처음 값 (CLIENT_DEFAULTS)
    assert_eq!(st.client_charset, SessionValue::Known("utf8mb4".into()));
    assert_eq!(
        st.connection_collation,
        SessionValue::Known("utf8mb4_0900_ai_ci".into())
    );
    assert!(st.fk_checks && st.sql_mode_guessed && !st.time_zone_utc);
    assert_eq!(
        (st.sql_mode.as_str(), st.initial_sql_mode.as_str()),
        (DEFAULT_SQL_MODE, DEFAULT_SQL_MODE)
    );
}

#[test]
fn renaming_moves_column_and_index_origins_and_a_swap_keeps_both() {
    let mut st = fresh();
    move_origins(&mut st.origins, "a", "a2");
    assert_eq!(
        entries(Some(&st.origins.tables)),
        named(&[("b", Some("b")), ("a2", Some("a"))])
    );
    assert_eq!(
        entries(st.origins.columns.get("a2")),
        named(&[("id", Some("id")), ("name", Some("name"))])
    );
    assert!(!st.origins.columns.contains_key("a"));
    move_origins(&mut st.origins, "b", "a");
    move_origins(&mut st.origins, "a2", "b");
    assert_eq!(
        entries(Some(&st.origins.tables)),
        named(&[("a", Some("b")), ("b", Some("a"))])
    );
    assert_eq!(
        entries(st.origins.indexes.get("b")),
        named(&[("PRIMARY", Some("PRIMARY")), ("idx_name", Some("idx_name"))])
    );
}

/// 위험(Map 삽입 순서): 이미 있는 이름으로 옮기면 그 이름의 자리를 지키고 (JS Map.set), 없는 이름은 맨 뒤로 간다
#[test]
fn moving_onto_an_existing_name_keeps_its_position() {
    let mut st = fresh();
    move_origins(&mut st.origins, "b", "a");
    assert_eq!(
        entries(Some(&st.origins.tables)),
        named(&[("a", Some("b"))])
    );
    assert_eq!(
        entries(st.origins.columns.get("a")),
        named(&[("id", Some("id"))])
    );
    // 없는 이름에서 옮기면 아무것도 바뀌지 않는다
    move_origins(&mut st.origins, "zzz", "a");
    assert_eq!(
        entries(Some(&st.origins.tables)),
        named(&[("a", Some("b"))])
    );
}

#[test]
fn new_tables_have_no_origin_and_forgotten_tables_leave_tracking() {
    let mut st = fresh();
    let first = st.model.tables[0].clone();
    track_new(&mut st.origins, &first, false);
    assert_eq!(
        entries(Some(&st.origins.tables)),
        named(&[("a", None), ("b", Some("b"))])
    );
    assert_eq!(
        entries(st.origins.columns.get("a")),
        named(&[("id", None), ("name", None)])
    );
    forget_origins(&mut st.origins, &HashSet::from(["a"]));
    assert_eq!(
        entries(Some(&st.origins.tables)),
        named(&[("b", Some("b"))])
    );
    assert!(!st.origins.columns.contains_key("a"));
    assert!(!st.origins.indexes.contains_key("a"));
}

/// 위험(판정 12): 여러 이름을 한 번에 잊어도 남은 항목의 순서는 그대로다
#[test]
fn forgetting_several_names_keeps_the_order_of_the_rest() {
    let mut origins = Origins::default();
    for name in ["t1", "t2", "t3", "t4"] {
        origins.tables.insert(name.into(), Some(name.into()));
        origins
            .provenance
            .insert(name.into(), provenance(&[("k", IndexProvenance::User)]));
    }
    forget_origins(&mut origins, &HashSet::from(["t1", "t3", "missing"]));
    assert_eq!(
        entries(Some(&origins.tables)),
        named(&[("t2", Some("t2")), ("t4", Some("t4"))])
    );
    assert_eq!(origins.provenance.keys().collect::<Vec<_>>(), ["t2", "t4"]);
}

#[test]
fn need_table_refuses_missing_and_unparsed_tables_and_name_taken_sees_views() {
    let mut st = fresh();
    assert_eq!(need_table(&st, "a").unwrap().name, "a");
    let missing = need_table(&st, "A").unwrap_err();
    assert_eq!(
        (missing.kind, missing.message.as_str()),
        ("ApplyFailure", "테이블 `A` 이 없습니다 (MySQL 1146)")
    );
    st.model.views.push(
        serde_json::from_value(
            json!({ "kind": "view", "name": "v", "body": "select 1", "fidelity": "full" }),
        )
        .unwrap(),
    );
    assert!(name_taken(&st, "v"));
    assert!(name_taken(&st, "a"));
    assert!(!name_taken(&st, "zzz"));
    // 빈 parseError 는 거짓 (TS `if (t.parseError)`)
    st.model.tables[1].parse_error = Some(String::new());
    assert!(need_table(&st, "b").is_ok());
    st.model.tables[1].parse_error = Some("읽지 못함".into());
    assert_eq!(
        need_table(&st, "b").unwrap_err().message,
        format!("테이블 `b` 은 파싱하지 못한 정의라 바꿀 수 없습니다 — {RE_EXPORT}")
    );
}

#[test]
fn object_names_accept_only_the_current_schema_and_empty_list_items_are_1064() {
    let st = fresh();
    let one = |src: &str| with_cursor(src, |c| object_name(c, &st).map(str::to_owned));
    let list = |src: &str| {
        with_cursor(src, |c| {
            object_name_list(c, &st).map(|v| v.into_iter().map(str::to_owned).collect::<Vec<_>>())
        })
    };
    assert_eq!(one("t").unwrap(), "t");
    assert_eq!(one("`shop`.`t`").unwrap(), "t");
    let other = one("other.t").unwrap_err();
    assert_eq!(
        (other.kind, other.message.as_str()),
        (
            "ApplyFailure",
            "다른 스키마 `other` 의 객체는 바꿀 수 없습니다 — 이 버전은 스키마 `shop` 하나를 나타냅니다"
        )
    );
    assert_eq!(list("a, shop.b CASCADE").unwrap(), ["a", "b"]);
    assert_eq!(list("a RESTRICT").unwrap(), ["a"]);
    assert!(list("a,").unwrap_err().message.contains("1064"));
    let extra = list("a RESTRICT CASCADE").unwrap_err();
    assert_eq!(
        (extra.kind, extra.message.as_str()),
        (
            "ApplyFailure",
            "알 수 없는 내용입니다: CASCADE (MySQL 1064)"
        )
    );
    assert_eq!(list("other.t").unwrap_err().kind, "ApplyFailure");
}

/// MySQL 8.0.46 실측: DROP TABLE a RESTRICT, b · DROP TABLE a CASCADE, b CASCADE · DROP VIEW a RESTRICT, b 는 1064
#[test]
fn restrict_and_cascade_only_after_the_last_name() {
    let st = fresh();
    let list = |src: &str| with_cursor(src, |c| object_name_list(c, &st).map(|v| v.len()));
    assert_eq!(list("a, b RESTRICT").unwrap(), 2);
    assert_eq!(list("a, b CASCADE").unwrap(), 2);
    for src in [
        "a RESTRICT, b",
        "a CASCADE, b CASCADE",
        "a RESTRICT, b RESTRICT",
    ] {
        assert!(
            list(src).unwrap_err().message.ends_with("(MySQL 1064)"),
            "{src}"
        );
    }
    // 목록은 커서를 움직이지 않는다 (TS 도 c.toks.slice(c.i) 만 읽는다)
    with_cursor("DROP a", |c| {
        c.i = 1;
        assert_eq!(object_name_list(c, &st).unwrap(), ["a"]);
        assert_eq!(c.i, 1);
    });
}

#[test]
fn provenance_follows_renames_and_disappears_on_forget() {
    let mut st = fresh();
    assert!(st.origins.provenance.is_empty());
    st.origins.provenance.insert(
        "a".into(),
        provenance(&[("idx_name", IndexProvenance::Auto)]),
    );
    st.origins
        .provenance
        .insert("b".into(), provenance(&[("k", IndexProvenance::User)]));
    move_origins(&mut st.origins, "a", "a2");
    assert_eq!(
        st.origins.provenance.get("a2"),
        Some(&provenance(&[("idx_name", IndexProvenance::Auto)]))
    );
    assert!(!st.origins.provenance.contains_key("a"));
    move_origins(&mut st.origins, "b", "a");
    move_origins(&mut st.origins, "a2", "b");
    assert_eq!(
        st.origins.provenance.get("a"),
        Some(&provenance(&[("k", IndexProvenance::User)]))
    );
    assert_eq!(
        st.origins.provenance.get("b"),
        Some(&provenance(&[("idx_name", IndexProvenance::Auto)]))
    );
    // CREATE TABLE 은 addKeys 가 적어 둔 출처를 지우지 않는다
    let first = st.model.tables[0].clone();
    track_new(&mut st.origins, &first, false);
    assert_eq!(
        st.origins.provenance.get("a"),
        Some(&provenance(&[("k", IndexProvenance::User)]))
    );
    forget_origins(&mut st.origins, &HashSet::from(["a"]));
    assert!(!st.origins.provenance.contains_key("a"));
}

#[test]
fn moving_to_the_same_name_changes_nothing() {
    let mut st = fresh();
    st.origins.provenance.insert(
        "a".into(),
        provenance(&[("idx_name", IndexProvenance::User)]),
    );
    move_origins(&mut st.origins, "a", "a");
    assert_eq!(
        st.origins.provenance.get("a"),
        Some(&provenance(&[("idx_name", IndexProvenance::User)]))
    );
    assert_eq!(
        entries(Some(&st.origins.tables)),
        named(&[("a", Some("a")), ("b", Some("b"))])
    );
    assert_eq!(
        entries(st.origins.columns.get("a")),
        named(&[("id", Some("id")), ("name", Some("name"))])
    );
    assert_eq!(
        entries(st.origins.indexes.get("a")),
        named(&[("PRIMARY", Some("PRIMARY")), ("idx_name", Some("idx_name"))])
    );
}

const EMOJI: &str = "\u{1F600}";

#[test]
fn capped_reason_keeps_the_head_and_tail_within_500() {
    assert_eq!(capped_reason(&"a".repeat(500)), "a".repeat(500));
    let capped = capped_reason(&format!("{}{}", "a".repeat(300), "b".repeat(400)));
    assert_eq!(capped, format!("{} … {}", "a".repeat(200), "b".repeat(297)));
    // 길이는 UTF-16 단위다: 250자 이모지는 500 단위라 그대로, 251자는 줄인다
    assert_eq!(capped_reason(&EMOJI.repeat(250)), EMOJI.repeat(250));
    assert_eq!(
        capped_reason(&EMOJI.repeat(251)),
        format!("{} … {}", EMOJI.repeat(100), EMOJI.repeat(148))
    );
}

/// 위험(판정 5 를 쓰지 않는다): 잘리는 자리의 대리 쌍은 통째로 빼므로 U+FFFD 가 생기지 않고, 길이는 500 단위를 넘지 않는다
#[test]
fn capped_reason_never_splits_a_surrogate_pair() {
    for (text, out) in [
        // 앞이 쌍의 뒤쪽에서 끝나면 쌍 앞으로
        (
            format!("{}{EMOJI}{}", "a".repeat(199), "b".repeat(600)),
            format!("{} … {}", "a".repeat(199), "b".repeat(297)),
        ),
        // 끝이 쌍의 뒤쪽에서 시작하면 쌍 뒤로
        (
            format!("{}{EMOJI}{}", "x".repeat(600), "y".repeat(296)),
            format!("{} … {}", "x".repeat(200), "y".repeat(296)),
        ),
        // 쌍의 앞쪽에서 자르면 그대로 (쌍을 통째로 넣거나 뺀다)
        (
            format!("{}{EMOJI}{}", "x".repeat(601), "y".repeat(295)),
            format!("{} … {EMOJI}{}", "x".repeat(200), "y".repeat(295)),
        ),
        (
            format!("{}{EMOJI}{}", "a".repeat(200), "b".repeat(600)),
            format!("{} … {}", "a".repeat(200), "b".repeat(297)),
        ),
    ] {
        let capped = capped_reason(&text);
        assert!(crate::js::utf16_len(&capped) <= 500);
        assert!(!capped.contains('\u{FFFD}'));
        assert_eq!(capped, out);
    }
}

// ── 참조 색인 (fkNames·refTables) ──

/// p(자기 참조 FK) ← c1, c2 (참조 컬럼 대소문자 섞음), x 는 다른 스키마를 참조한다
fn fk_state() -> State {
    let table = |name: &str, fks: serde_json::Value| json!({ "kind": "table", "name": name, "columns": [], "indexes": [], "foreignKeys": fks, "checks": [], "options": [], "fidelity": "full" });
    let fk = |name: &str, refs: &str, column: &str| json!({ "name": name, "columns": ["c"], "refTable": refs, "refColumns": [column] });
    let model = json!({
        "name": "shop",
        "tables": [
            table("p", json!([fk("p_ibfk_1", "p", "id")])),
            table("c1", json!([fk("fk_c1", "p", "id")])),
            table("c2", json!([fk("FK_C2A", "p", "ID"), fk("fk_c2b", "p", "code")])),
            table("x", json!([{ "name": "fk_x", "columns": ["c"], "refSchema": "o", "refTable": "p", "refColumns": ["id"] }])),
        ],
        "views": [], "routines": []
    });
    initial_state(
        &serde_json::from_value(model).unwrap(),
        "shop",
        MYSQL_DEFAULTS.clone(),
        DEFAULT_SQL_MODE,
    )
}

fn children(st: &State, parent: &str, key: &str) -> Vec<(String, usize)> {
    let mut out: Vec<_> = st
        .ref_tables
        .get(parent)
        .and_then(|lists| lists.get(key))
        .map(|l| l.children.iter().map(|(k, n)| (k.clone(), *n)).collect())
        .unwrap_or_default();
    out.sort();
    out
}

fn kids(pairs: &[(&str, usize)]) -> Vec<(String, usize)> {
    pairs.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect()
}

fn table_names(tables: &[&Table]) -> Vec<String> {
    tables.iter().map(|t| t.name.clone()).collect()
}

#[test]
fn initial_state_indexes_foreign_keys() {
    let st = fk_state();
    let mut names: Vec<_> = st.fk_names.iter().map(|(k, n)| (k.clone(), *n)).collect();
    names.sort();
    assert_eq!(
        names,
        kids(&[
            ("fk_c1", 1),
            ("fk_c2a", 1),
            ("fk_c2b", 1),
            ("fk_x", 1),
            ("p_ibfk_1", 1)
        ])
    );
    assert_eq!(
        children(&st, "p", r#"["id"]"#),
        kids(&[("c1", 1), ("c2", 1), ("p", 1)])
    );
    assert_eq!(children(&st, "p", r#"["code"]"#), kids(&[("c2", 1)]));
    // 다른 스키마를 참조하는 FK 는 참조 색인에 없다
    assert_eq!(st.ref_tables.len(), 1);
    assert_eq!(table_names(&child_tables(&st, "p")), ["p", "c1", "c2"]);
    assert_eq!(child_names(&st, "p"), HashSet::from(["p", "c1", "c2"]));
    assert!(is_referenced_column(&st, "p", "ID"));
    assert!(!is_referenced_column(&st, "p", "c"));
    assert!(!is_referenced_column(&st, "nope", "id"));
    let lists = ref_lists(&st, "p");
    assert_eq!(lists.len(), 2);
    assert!(lists.iter().all(|l| has_other_child(l, "p")));
    let own_only = RefList {
        columns: vec!["id".into()],
        children: HashMap::from([("p".to_owned(), 1)]),
    };
    assert!(!has_other_child(&own_only, "p"));
    assert_eq!(
        routine_key(RoutineKind::Function, "F"),
        format!("function:{}", crate::diff::routine_name_key("F"))
    );
}

#[test]
fn replace_append_and_remove_keep_the_indexes_in_step() {
    let mut st = fk_state();
    // c1 의 FK 를 지운다
    let mut c1 = st.model.tables[1].clone();
    c1.foreign_keys.clear();
    replace_table(&mut st, "c1", c1);
    assert_eq!(
        children(&st, "p", r#"["id"]"#),
        kids(&[("c2", 1), ("p", 1)])
    );
    assert!(!st.fk_names.contains_key("fk_c1"));
    // 이름을 바꾸면 자리 표도 고친다
    let mut c2 = st.model.tables[2].clone();
    c2.name = "c2b".into();
    replace_table(&mut st, "c2", c2);
    assert_eq!(st.model.tables[2].name, "c2b");
    assert_eq!(
        (table_index(&st, "c2"), table_index(&st, "c2b")),
        (None, Some(2))
    );
    assert_eq!(children(&st, "p", r#"["code"]"#), kids(&[("c2b", 1)]));
    // 없는 테이블은 바꾸지 않는다
    let first = st.model.tables[0].clone();
    replace_table(&mut st, "nope", first);
    assert_eq!(st.model.tables.len(), 4);
    // 새 테이블은 맨 뒤
    let mut n = st.model.tables[0].clone();
    n.name = "n".into();
    n.foreign_keys[0].name = "n_ibfk_1".into();
    append_table(&mut st, n);
    assert_eq!(
        (table_index(&st, "n"), st.fk_names.get("n_ibfk_1")),
        (Some(4), Some(&1))
    );
    assert_eq!(table_names(&child_tables(&st, "p")), ["p", "c2b", "n"]);
    // 지우면 FK 를 빼고, 뒤 테이블의 어긋난 자리는 찾을 때 고친다
    remove_tables(&mut st, &HashSet::from(["p", "c1"]));
    assert_eq!(
        st.model
            .tables
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>(),
        ["c2b", "x", "n"]
    );
    assert_eq!(
        children(&st, "p", r#"["id"]"#),
        kids(&[("c2b", 1), ("n", 1)])
    );
    assert!(!st.fk_names.contains_key("p_ibfk_1"));
    assert_eq!(st.table_at.get("n"), Some(4));
    assert_eq!(find_table(&st, "n").map(|t| t.name.as_str()), Some("n"));
    assert_eq!(st.table_at.get("n"), Some(2));
    assert!(!st.table_at.has("p") && !name_taken(&st, "c1"));
    // 모델을 직접 줄여 이름이 사라졌으면 표에서도 지운다
    st.model.tables.truncate(1);
    assert_eq!(table_index(&st, "x"), None);
    assert!(!st.table_at.has("x"));
}

#[test]
fn the_first_of_two_tables_with_one_name_wins() {
    let mut model = base();
    let mut dup = model.tables[1].clone();
    dup.name = "a".into();
    model.tables.push(dup);
    let st = initial_state(&model, "shop", MYSQL_DEFAULTS.clone(), DEFAULT_SQL_MODE);
    assert_eq!(table_index(&st, "a"), Some(0));
    assert_eq!(find_table(&st, "a").map(|t| t.columns.len()), Some(2));
}

#[test]
fn move_ref_table_moves_or_merges_the_lists() {
    let mut st = fk_state();
    move_ref_table(&mut st, "p", "q");
    assert!(!st.ref_tables.contains_key("p"));
    assert_eq!(
        children(&st, "q", r#"["id"]"#),
        kids(&[("c1", 1), ("c2", 1), ("p", 1)])
    );
    // 이미 q 를 참조하는 목록이 있으면 같은 키끼리 합친다
    let mut st = fk_state();
    let mut extra = st.model.tables[1].clone();
    extra.name = "e".into();
    extra.foreign_keys[0].name = "fk_e".into();
    extra.foreign_keys[0].ref_table = "q".into();
    append_table(&mut st, extra.clone());
    let mut c1 = extra;
    c1.name = "c1".into();
    c1.foreign_keys[0].name = "fk_c1".into();
    replace_table(&mut st, "c1", c1);
    move_ref_table(&mut st, "p", "q");
    assert_eq!(
        children(&st, "q", r#"["id"]"#),
        kids(&[("c1", 1), ("c2", 1), ("e", 1), ("p", 1)])
    );
    assert_eq!(children(&st, "q", r#"["code"]"#), kids(&[("c2", 1)]));
    move_ref_table(&mut st, "nope", "q");
    assert_eq!(st.ref_tables.len(), 1);
}

#[test]
fn rename_ref_columns_rewrites_children_and_moves_the_list() {
    let mut st = fk_state();
    rename_ref_columns(
        &mut st,
        "p",
        &HashMap::from([("id".to_owned(), "PK".to_owned())]),
    );
    let refs = |st: &State, t: usize| -> Vec<Vec<String>> {
        st.model.tables[t]
            .foreign_keys
            .iter()
            .map(|f| f.ref_columns.clone())
            .collect()
    };
    assert_eq!(refs(&st, 1), [["PK"]]);
    assert_eq!(refs(&st, 2), [vec!["PK"], vec!["code"]]);
    // 부모 자신(자기 참조)은 replaceTable 이 새 정의로 세므로 그 자리에 남긴다
    assert_eq!(refs(&st, 0), [["id"]]);
    assert_eq!(children(&st, "p", r#"["id"]"#), kids(&[("p", 1)]));
    assert_eq!(
        children(&st, "p", r#"["pk"]"#),
        kids(&[("c1", 1), ("c2", 1)])
    );
    // 다른 스키마를 참조하는 FK 는 그대로
    assert_eq!(refs(&st, 3), [["id"]]);
    // 맞바꾸기: 옮길 목록을 모두 떼어 낸 뒤 넣는다
    let mut st = fk_state();
    rename_ref_columns(
        &mut st,
        "p",
        &HashMap::from([
            ("id".to_owned(), "code".to_owned()),
            ("code".to_owned(), "id".to_owned()),
        ]),
    );
    assert_eq!(refs(&st, 1), [["code"]]);
    assert_eq!(refs(&st, 2), [vec!["code"], vec!["id"]]);
    assert_eq!(
        children(&st, "p", r#"["id"]"#),
        kids(&[("c2", 1), ("p", 1)])
    );
    assert_eq!(
        children(&st, "p", r#"["code"]"#),
        kids(&[("c1", 1), ("c2", 1)])
    );
    // 바뀐 컬럼을 참조하는 목록이 없으면 아무것도 하지 않는다
    let before = st.model.clone();
    rename_ref_columns(
        &mut st,
        "p",
        &HashMap::from([("zzz".to_owned(), "y".to_owned())]),
    );
    rename_ref_columns(&mut st, "p", &HashMap::new());
    assert_eq!(st.model, before);
}

#[test]
fn columns_by_name_and_find_column_take_the_first_match_ignoring_case() {
    let st = fresh();
    let mut columns = st.model.tables[0].columns.clone();
    let mut dup = columns[0].clone();
    dup.name = "ID".into();
    dup.r#type = "bigint".into();
    columns.push(dup);
    assert_eq!(
        find_column(&columns, "Id").map(|c| c.r#type.as_str()),
        Some("int")
    );
    assert_eq!(find_column(&columns, "zzz"), None);
    let by_name = columns_by_name(&columns);
    assert_eq!(by_name.len(), 2);
    assert_eq!(by_name.get("id").map(|c| c.r#type.as_str()), Some("int"));
    assert!(same_name("İ", "i̇") && same_name("Straße", "STRAßE") && !same_name("a", "b"));
}

/// 계산량(판정 12): 이름 표 항목 하나를 옮기거나 지우는 데 테이블 수만큼 들면 1,000,000자 스크립트(apply-performance-*.test.ts)가 몇 초 걸린다.
/// 지금은 debug 빌드에서 옮기기 약 60 ms·지우기 약 45 ms (IndexMap 일 때 release 5.5 초·0.9 초) — 느린 CI 를 생각해 넉넉히 두되 release 의 옛 동작도 걸린다
const ORIGINS_BOUND: Duration = Duration::from_millis(500);

fn table_named(template: &Table, name: String) -> Table {
    Table {
        name,
        ..template.clone()
    }
}

/// apply-performance-lists.test.ts 'CREATE TABLE 많이 + RENAME TABLE 한 문장': 테이블 19,230개를 만든 차례대로 옮긴다
#[test]
fn renaming_thousands_of_tables_in_creation_order_stays_within_the_bound() {
    const TABLES: usize = 19_230; // 1,000,000 / 52
    let template = base().tables[1].clone();
    let mut origins = Origins::default();
    for k in 0..TABLES {
        track_new(
            &mut origins,
            &table_named(&template, format!("t{k}")),
            false,
        );
    }
    let started = Instant::now();
    for k in 0..TABLES {
        move_origins(&mut origins, &format!("t{k}"), &format!("bt{k}"));
    }
    let took = started.elapsed();
    assert!(took < ORIGINS_BOUND, "move_origins {TABLES}번: {took:?}");
    let renamed: Vec<String> = (0..TABLES).map(|k| format!("bt{k}")).collect();
    assert_eq!(origins.tables.keys().cloned().collect::<Vec<_>>(), renamed);
    assert_eq!(origins.columns.keys().cloned().collect::<Vec<_>>(), renamed);
    assert_eq!(origins.indexes.len(), TABLES);
}

/// apply-performance-hub.test.ts '자식 테이블 DROP·CREATE 번갈아': 테이블 3,002개 가운데 하나를 10,204번 지웠다 다시 만든다
#[test]
fn dropping_and_recreating_one_of_thousands_of_tables_stays_within_the_bound() {
    const TABLES: usize = 3_002;
    const DROPS: usize = 10_204;
    let template = base().tables[1].clone();
    let mut origins = Origins::default();
    for k in 0..TABLES {
        track_new(&mut origins, &table_named(&template, format!("t{k}")), true);
    }
    let again = table_named(&template, "t1".into());
    let started = Instant::now();
    for _ in 0..DROPS {
        forget_origins(&mut origins, &HashSet::from(["t1"]));
        track_new(&mut origins, &again, false);
    }
    let took = started.elapsed();
    assert!(took < ORIGINS_BOUND, "forget_origins {DROPS}번: {took:?}");
    assert_eq!(origins.tables.len(), TABLES);
    let keys: Vec<&String> = origins.tables.keys().collect();
    assert_eq!(
        (keys[0], keys[1], keys[TABLES - 1]),
        (&"t0".into(), &"t2".into(), &"t1".into())
    );
    assert_eq!(origins.tables.get("t1"), Some(&None)); // 다시 만든 테이블은 기준 이름이 없다
}
