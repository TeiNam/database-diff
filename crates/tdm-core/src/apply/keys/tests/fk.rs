//! keys.test.ts 이식 (FK 부분): 받치는 인덱스의 정렬 방향, addForeignKey 의 타입 비교·키 중복·SET NULL·부모 상태, §5.2 경계 오류
use super::*;

// ── FK 를 받치는 인덱스의 정렬 방향 (MySQL 8.0.46 실측) ──

/// 새 FK 를 받치려면 FK 컬럼에 해당하는 앞쪽 파트가 모두 ASC 여야 한다 (뒤쪽 파트의 DESC 는 상관없다)
#[test]
fn leads_with_needs_ascending_leading_parts() {
    let a = strings(&["a"]);
    assert!(leads_with(&key_of(&[("a", false)]), &a));
    assert!(!leads_with(&key_of(&[("a", true)]), &a));
    assert!(leads_with(&key_of(&[("a", false), ("b", true)]), &a));
    assert!(!leads_with(&key_of(&[("a", true), ("b", false)]), &a));
    assert!(!leads_with(
        &key_of(&[("a", false), ("b", true)]),
        &strings(&["a", "b"])
    ));
}

fn with_desc_pid(t: &Table) -> Table {
    let indexes = t
        .indexes
        .iter()
        .map(|i| match i.name == "pid" {
            true => Index {
                parts: vec![part("pid", true, None)],
                ..i.clone()
            },
            false => i.clone(),
        })
        .collect();
    Table {
        indexes,
        ..t.clone()
    }
}

/// FK 컬럼에 DESC 인덱스뿐이면 받치는 인덱스를 새로 만든다
#[test]
fn desc_only_keys_get_a_new_supporting_index() {
    let st = fresh();
    let desc_only = with_desc_pid(&table(&st, "child"));
    let added = add_foreign_key(
        &st,
        desc_only,
        &fk(true, &["pid"], "parent", &["id"], "fk_desc"),
        None,
        None,
        false,
    )
    .unwrap();
    let next = ensure_fk_indexes(added, &[request("fk_desc", None, true)], None).unwrap();
    assert_eq!(names_of(&next.indexes), ["PRIMARY", "pid", "fk_desc"]);
    assert_eq!(last(&next).parts, [part("pid", false, None)]);
}

/// 부모의 참조 키와 문장 끝 검사는 방향을 보지 않는다 (PRIMARY KEY (id DESC) 도 참조 키이고, 마지막 키를 지우면 1553, ASC 를 지우고 DESC 를 더해도 FK 는 남는다)
#[test]
fn parent_keys_and_end_checks_ignore_direction() {
    let mut st = fresh();
    let p = table(&st, "parent");
    let indexes = p
        .indexes
        .iter()
        .map(|i| match i.kind == IndexKind::Primary {
            true => Index {
                parts: vec![part("id", true, None)],
                ..i.clone()
            },
            false => i.clone(),
        })
        .collect();
    let desc_parent = Table { indexes, ..p };
    replace_table(&mut st, "parent", desc_parent.clone());
    // child_ibfk_1 은 PRIMARY KEY (id DESC) 를 참조 키로 쓴다
    assert_eq!(check_table(&st, &desc_parent, &no_renames()), Ok(()));
    let again = fk(true, &["pid"], "parent", &["id"], "fk_again");
    assert!(add_foreign_key(&st, table(&st, "child"), &again, None, None, false).is_ok());
    let no_pk = drop_keys(desc_parent, &[drop(KeyDropKind::Primary, "PRIMARY")]).unwrap();
    assert!(failure(check_table(&st, &no_pk, &no_renames())).contains("1553"));
    // DROP INDEX pid, ADD INDEX (pid DESC) 한 문장도 MySQL 이 받는다
    assert_eq!(
        check_table(&st, &with_desc_pid(&table(&st, "child")), &no_renames()),
        Ok(())
    );
}

// ── addForeignKey — 타입 비교·키 중복·SET NULL·부모 상태 (MySQL 8.0.46 실측) ──

/// 정수 표시 폭은 타입 비교에 쓰지 않는다 (tinyint(1) ↔ tinyint, 5.7 덤프의 int(11) ↔ int). 부호·크기가 다르면 여전히 3780
#[test]
fn integer_display_widths_are_ignored_but_sign_and_size_are_not() {
    let mut st = fresh();
    let p = table(&st, "parent");
    let c = table(&st, "child");
    let item = fk(true, &["pid"], "parent", &["id"], "fk_w");
    let add = |st: &State, t: Table| add_foreign_key(st, t, &item, None, None, false);
    replace_table(&mut st, "parent", retype(&p, "id", "tinyint"));
    assert!(add(&st, retype(&c, "pid", "tinyint(1)")).is_ok());
    replace_table(&mut st, "parent", retype(&p, "id", "int(11) unsigned"));
    // child.pid 는 int unsigned
    assert!(add(&st, c.clone()).is_ok());
    // 부호가 다르다
    assert!(failure(add(&st, retype(&c, "pid", "int(11)"))).contains("3780"));
    replace_table(&mut st, "parent", retype(&p, "id", "smallint"));
    // 크기가 다르다
    assert!(failure(add(&st, retype(&c, "pid", "tinyint(1)"))).contains("3780"));
}

/// 한 키에 같은 컬럼을 두 번 쓰면 1060 (인덱스는 종류와 대소문자에 상관없이, FK 는 부모 검사보다 먼저)
#[test]
fn duplicate_key_columns_are_1060() {
    let st = fresh();
    let c = table(&st, "child");
    for item in [
        idx("d1", IndexKind::Index, &["name", "name"], true, None),
        idx("d2", IndexKind::Unique, &["name", "NAME"], true, None),
        idx("d3", IndexKind::Fulltext, &["name", "name"], true, None),
    ] {
        assert!(
            failure(add_index(c.clone(), &item)).contains("1060"),
            "{item:?}"
        );
    }
    let no_pk = drop_keys(c.clone(), &[drop(KeyDropKind::Primary, "PRIMARY")]).unwrap();
    assert!(
        failure(add_index(
            no_pk,
            &idx("PRIMARY", IndexKind::Primary, &["id", "ID"], true, None)
        ))
        .contains("1060")
    );
    let twice = fk(false, &["pid", "PID"], "nope", &["id", "id"], "");
    assert!(failure(add_foreign_key(&st, c.clone(), &twice, None, None, false)).contains("1060"));
    let ok = add_index(
        c,
        &idx("ok", IndexKind::Index, &["name", "pid"], true, None),
    )
    .unwrap();
    assert_eq!(last(&ok).parts.len(), 2);
}

/// ON DELETE·ON UPDATE SET NULL 은 NOT NULL 컬럼에 쓸 수 없다 (1830 — 타입 검사 3780·부모 없음 1824 보다 먼저)
#[test]
fn set_null_on_not_null_columns_is_1830() {
    let st = fresh();
    let c = table(&st, "child");
    let add = |item: FkItem| add_foreign_key(&st, c.clone(), &item, None, None, false);
    // child.id 는 NOT NULL (int ↔ int unsigned 라 3780 이기도 하지만 1830 이 먼저)
    let not_null = fk(true, &["id"], "parent", &["id"], "fk_sn");
    let set_null = Some("SET NULL");
    for item in [
        with_actions(&not_null, set_null, None),
        with_actions(&not_null, None, set_null),
        with_actions(&not_null, Some("CASCADE"), set_null),
        with_actions(&fk(true, &["id"], "nope", &["id"], "fk_sn"), set_null, None),
        // 다중 컬럼 중 하나만 NOT NULL
        with_actions(
            &fk(true, &["pid", "id"], "parent", &["id", "code"], "fk_sn"),
            set_null,
            None,
        ),
    ] {
        assert!(failure(add(item.clone())).contains("1830"), "{item:?}");
    }
    // SET NULL 이 아니면 기존 검사 그대로
    assert!(failure(add(with_actions(&not_null, Some("CASCADE"), None))).contains("3780"));
    // pid 는 NULL 허용
    let nullable = with_actions(
        &fk(true, &["pid"], "parent", &["id"], "fk_ok"),
        set_null,
        set_null,
    );
    let t = add(nullable).unwrap();
    let added = t.foreign_keys.last().unwrap();
    assert_eq!(
        (added.on_delete.as_deref(), added.on_update.as_deref()),
        (set_null, set_null)
    );
}

/// 두 테이블의 문자셋은 문자열 컬럼 쌍을 비교할 때만 읽는다 (정수 FK 가 모르는 문자셋 때문에 거부되지 않는다)
#[test]
fn table_charsets_are_read_only_for_string_pairs() {
    let mut st = fresh();
    let c = table(&st, "child");
    let option = |key: &str, value: &str| TableOption {
        key: key.to_owned(),
        value: value.to_owned(),
    };
    // 지원 문자셋 목록에 없다
    let odd = Table {
        options: vec![
            option("ENGINE", "InnoDB"),
            option("DEFAULT CHARSET", "latin5"),
        ],
        ..c
    };
    assert!(
        add_foreign_key(
            &st,
            odd.clone(),
            &fk(true, &["pid"], "parent", &["id"], "fk_odd"),
            None,
            None,
            false
        )
        .is_ok()
    );
    let parent = add_index(
        table(&st, "parent"),
        &idx("u_code", IndexKind::Unique, &["code"], true, None),
    )
    .unwrap();
    replace_table(&mut st, "parent", parent);
    // 문자열 쌍은 비교하려고 읽는다
    let strings = fk(true, &["name"], "parent", &["code"], "fk_odd2");
    assert!(failure(add_foreign_key(&st, odd, &strings, None, None, false)).contains("1115"));
}

/// 부모가 파싱하지 못한 정의면 3734 대신 재추출 안내로 거부한다 (FOREIGN_KEY_CHECKS=0 이어도)
#[test]
fn unparsed_parents_are_refused_with_re_export() {
    let mut st = fresh();
    let broken = Table {
        kind: TableKind::Table,
        name: "parent".into(),
        columns: vec![],
        indexes: vec![],
        foreign_keys: vec![],
        checks: vec![],
        options: vec![],
        partition: None,
        fidelity: Fidelity::Full,
        unknown: None,
        comparable_options: None,
        parse_error: Some("해석 실패".into()),
        raw_ddl: Some("CREATE TABLE parent (".into()),
    };
    replace_table(&mut st, "parent", broken);
    let c = table(&st, "child");
    let item = fk(true, &["pid"], "parent", &["id"], "fk_pe");
    let message = failure(add_foreign_key(&st, c.clone(), &item, None, None, false));
    assert!(
        message.contains(RE_EXPORT) && !message.contains("3734"),
        "{message}"
    );
    st.fk_checks = false;
    assert!(failure(add_foreign_key(&st, c, &item, None, None, false)).contains(RE_EXPORT));
}

/// §5.2 경계: TS 가 TypeError 로 끝나는 입력 (식 파트를 add_index 로 더함, 없는 FK 의 인덱스) 은 경계 오류(Error)다 — 정의 파서가 막아 실제 흐름에는 없다
#[test]
fn inputs_that_crash_ts_are_boundary_errors() {
    let st = fresh();
    let expr = IndexItem {
        index: index(
            "kf",
            IndexKind::Index,
            vec![IndexPart {
                column: None,
                expr: Some("`id` + 1".into()),
                length: None,
                desc: false,
            }],
        ),
        named: true,
    };
    assert_eq!(
        add_index(table(&st, "child"), &expr).unwrap_err().kind,
        "Error"
    );
    let missing = ensure_fk_indexes(table(&st, "child"), &[request("nope", None, true)], None);
    assert_eq!(missing.unwrap_err().kind, "Error");
}
