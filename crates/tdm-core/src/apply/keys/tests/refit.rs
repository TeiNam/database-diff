//! keys.test.ts: 컬럼을 바꾼 뒤 키 맞춤, checkNowNotNull·checkSetNullFks, columnKeyItems, enforcePrimaryKeyNotNull, assertReaddedKeysFit
use super::*;
use crate::apply::types::{ColumnSpec, DefaultSpec};

// ── 컬럼을 바꾼 뒤 키 맞춤 (MySQL 8.0.46·8.4.11 실측: ALTER TABLE … MODIFY) ──

/// child.name 은 varchar(20): KEY kp (name(10)), 함수 인덱스 파트 하나가 섞인 KEY kf
fn prefixed() -> Table {
    let c = add_index(
        table(&fresh(), "child"),
        &idx("kp", IndexKind::Index, &["name"], true, Some(10.0)),
    )
    .unwrap();
    let expr = IndexPart {
        column: None,
        expr: Some("`id` + 1".into()),
        length: None,
        desc: false,
    };
    let mut indexes = c.indexes.clone();
    indexes.push(index(
        "kf",
        IndexKind::Index,
        vec![expr, part("name", true, Some(5.0))],
    ));
    Table { indexes, ..c }
}

fn lengths_of(t: &Table, name: &str) -> Vec<Option<f64>> {
    let i = t.indexes.iter().find(|i| i.name == name).unwrap();
    i.parts.iter().map(|p| p.length).collect()
}

/// 새 길이가 prefix 이하이거나 prefix 를 가질 수 없는 타입이면 길이를 지우고, 더 길면 남긴다 (바꾸지 않은 컬럼은 그대로)
#[test]
fn refit_key_parts_drops_outgrown_prefixes() {
    let changed = set(&["name"]);
    let refit = |ty: &str, changed: &IndexSet<String>| {
        refit_key_parts(retype(&prefixed(), "name", ty), changed).unwrap()
    };
    assert_eq!(lengths_of(&refit("varchar(10)", &changed), "kp"), [None]);
    assert_eq!(lengths_of(&refit("varchar(3)", &changed), "kp"), [None]);
    assert_eq!(lengths_of(&refit("int", &changed), "kp"), [None]);
    assert_eq!(
        lengths_of(&refit("varchar(11)", &changed), "kp"),
        [Some(10.0)]
    );
    assert_eq!(lengths_of(&refit("text", &changed), "kp"), [Some(10.0)]);
    // 바꾼 컬럼이 없으면 손대지 않는다
    assert_eq!(
        lengths_of(&refit("varchar(3)", &IndexSet::new()), "kp"),
        [Some(10.0)]
    );
    assert_eq!(
        lengths_of(&refit("varchar(3)", &set(&["id"])), "kp"),
        [Some(10.0)]
    );
}

/// 함수 인덱스의 식 파트(column 없음)는 건너뛴다 (Rust 는 값을 넘겨받아 입력이 바뀔 수 없다)
#[test]
fn refit_key_parts_skips_expression_parts() {
    let t = retype(&prefixed(), "name", "varchar(5)");
    let next = refit_key_parts(t, &set(&["name"])).unwrap();
    let kf = next.indexes.iter().find(|i| i.name == "kf").unwrap();
    let expr = IndexPart {
        column: None,
        expr: Some("`id` + 1".into()),
        length: None,
        desc: false,
    };
    assert_eq!(kf.parts, [expr, part("name", true, None)]);
}

/// 새 타입이 키에 맞지 않으면 거부한다 (길이 없는 TEXT·BLOB 1170, JSON 3152, 문자열이 아닌 FULLTEXT 1283)
#[test]
fn refit_key_parts_refuses_types_that_do_not_fit() {
    // KEY code (code) — 길이 없는 키
    let p = table(&fresh(), "parent");
    let code = set(&["code"]);
    assert!(failure(refit_key_parts(retype(&p, "code", "text"), &code)).contains("1170"));
    assert!(failure(refit_key_parts(retype(&p, "code", "json"), &code)).contains("3152"));
    // prefix 는 먼저 없어진다
    assert!(
        failure(refit_key_parts(
            retype(&prefixed(), "name", "json"),
            &set(&["name"])
        ))
        .contains("3152")
    );
    assert!(refit_key_parts(retype(&p, "code", "int"), &code).is_ok());
    let ft = add_index(
        p.clone(),
        &idx("ft", IndexKind::Fulltext, &["note"], true, None),
    )
    .unwrap();
    let note = set(&["note"]);
    assert!(failure(refit_key_parts(retype(&ft, "note", "int"), &note)).contains("1283"));
    assert!(refit_key_parts(retype(&ft, "note", "mediumtext"), &note).is_ok());
    // 바꾼 컬럼으로 신고하지 않은 컬럼은 검사하지 않는다
    assert!(refit_key_parts(retype(&p, "code", "text"), &IndexSet::new()).is_ok());
}

// ── checkNowNotNull — NULL 허용이던 컬럼이 NOT NULL 이 된 SET NULL FK (MySQL 1830) ──

fn set_null(t: &Table, on_delete: &str) -> Table {
    let foreign_keys = t
        .foreign_keys
        .iter()
        .map(|f| ForeignKey {
            on_delete: Some(on_delete.to_owned()),
            ..f.clone()
        })
        .collect();
    Table {
        foreign_keys,
        ..t.clone()
    }
}

fn not_null(t: &Table, name: &str) -> Table {
    let columns = t
        .columns
        .iter()
        .map(|c| Column {
            nullable: c.nullable && c.name != name,
            ..c.clone()
        })
        .collect();
    Table {
        columns,
        ..t.clone()
    }
}

fn renamed_col(t: &Table, from: &str, to: &str) -> Table {
    let rename = |n: &String| if n == from { to.to_owned() } else { n.clone() };
    let columns = t
        .columns
        .iter()
        .map(|c| Column {
            name: rename(&c.name),
            ..c.clone()
        })
        .collect();
    let foreign_keys = t
        .foreign_keys
        .iter()
        .map(|f| ForeignKey {
            columns: f.columns.iter().map(rename).collect(),
            ..f.clone()
        })
        .collect();
    Table {
        columns,
        foreign_keys,
        ..t.clone()
    }
}

/// 이 문장에서 NOT NULL 이 된 컬럼이 SET NULL FK 에 있으면 거부하고, 이미 NOT NULL 이던 컬럼·SET NULL 이 아닌 FK 는 건드리지 않는다
#[test]
fn check_now_not_null_refuses_columns_made_not_null() {
    let before = set_null(&table(&fresh(), "child"), "SET NULL");
    let message = failure(check_now_not_null(
        &before.columns,
        &not_null(&before, "pid"),
        &no_renames(),
    ));
    assert!(
        message.contains("child_ibfk_1") && message.contains("1830"),
        "{message}"
    );
    // FK 밖 컬럼
    assert_eq!(
        check_now_not_null(&before.columns, &not_null(&before, "name"), &no_renames()),
        Ok(())
    );
    // 바뀐 것 없음
    assert_eq!(
        check_now_not_null(&before.columns, &before, &no_renames()),
        Ok(())
    );
    let cascade = set_null(&table(&fresh(), "child"), "CASCADE");
    assert_eq!(
        check_now_not_null(&cascade.columns, &not_null(&cascade, "pid"), &no_renames()),
        Ok(())
    );
    // 기준이 이미 NOT NULL (MySQL 이 만들 수 없는 상태) 이면 이 문장이 바꾼 것이 아니다
    let already_bad = not_null(&before, "pid");
    assert_eq!(
        check_now_not_null(&already_bad.columns, &already_bad, &no_renames()),
        Ok(())
    );
}

/// 이 문장이 더한 컬럼(기준에 없는 컬럼)이 NOT NULL 이 되어 SET NULL FK 에 있으면 거부한다
#[test]
fn check_now_not_null_covers_added_columns() {
    let before = table(&fresh(), "child");
    let mut added = before.clone();
    added.columns.push(Column {
        nullable: false,
        ..col("x", "int unsigned")
    });
    added.foreign_keys.push(ForeignKey {
        on_delete: Some("SET NULL".into()),
        ..fk(true, &["x"], "parent", &["id"], "child_ibfk_2").fk
    });
    let message = failure(check_now_not_null(&before.columns, &added, &no_renames()));
    assert!(
        message.contains("child_ibfk_2") && message.contains("1830"),
        "{message}"
    );
    let nullable = Table {
        columns: added
            .columns
            .iter()
            .map(|c| Column {
                nullable: true,
                ..c.clone()
            })
            .collect(),
        ..added.clone()
    };
    assert_eq!(
        check_now_not_null(&before.columns, &nullable, &no_renames()),
        Ok(())
    );
}

/// 이름이 바뀐 컬럼도 따라간다 (renamed: 소문자 옛 이름 → 새 이름)
#[test]
fn check_now_not_null_follows_renamed_columns() {
    let before = set_null(&table(&fresh(), "child"), "SET NULL");
    let renamed = map(&[("pid", "owner")]);
    let after = not_null(&renamed_col(&before, "pid", "owner"), "owner");
    assert!(failure(check_now_not_null(&before.columns, &after, &renamed)).contains("owner"));
    assert_eq!(
        check_now_not_null(
            &before.columns,
            &renamed_col(&before, "pid", "owner"),
            &renamed
        ),
        Ok(())
    );
}

// ── checkSetNullFks — SET NULL FK 의 컬럼이 NOT NULL 이면 1830 ──

fn set_null_base() -> Table {
    let c = table(&fresh(), "child");
    let fk = ForeignKey {
        on_update: Some("SET NULL".into()),
        ..fk(true, &["pid"], "parent", &["id"], "child_ibfk_1").fk
    };
    Table {
        foreign_keys: vec![fk],
        ..c
    }
}

/// NOT NULL 이면 거부하고, NULL 허용·SET NULL 이 아닌 FK 는 건드리지 않는다. notNullBefore 에 든 컬럼은 건너뛴다
#[test]
fn check_set_null_fks_refuses_not_null_columns() {
    let bad = not_null(&set_null_base(), "pid");
    let message = failure(check_set_null_fks(&bad, &IndexSet::new()));
    assert!(
        message.contains("`pid` 은 NOT NULL 이라 FK `child_ibfk_1`") && message.contains("1830"),
        "{message}"
    );
    assert_eq!(
        check_set_null_fks(&set_null_base(), &IndexSet::new()),
        Ok(())
    );
    let mut cascade = bad.clone();
    cascade.foreign_keys[0].on_update = Some("CASCADE".into());
    assert_eq!(check_set_null_fks(&cascade, &IndexSet::new()), Ok(()));
    assert_eq!(check_set_null_fks(&bad, &set(&["pid"])), Ok(()));
    assert!(failure(check_set_null_fks(&bad, &set(&["other"]))).contains("1830"));
}

/// 손으로 고친 덤프의 SET NULL FK 가 없는 컬럼을 가리키면 TS 는 TypeError(`findColumn(...)!.nullable`) — 경계 오류(kind Error)로 낸다 (Task 11 리뷰 판정).
/// TS 의 find 처럼 앞 컬럼이 먼저 맞으면 1830 이다
#[test]
fn set_null_fks_on_missing_columns_are_boundary_errors() {
    let bad = not_null(&set_null_base(), "pid");
    let on = |columns: &[&str]| Table {
        foreign_keys: vec![ForeignKey {
            columns: strings(columns),
            ..bad.foreign_keys[0].clone()
        }],
        ..bad.clone()
    };
    let err = check_set_null_fks(&on(&["nope", "pid"]), &IndexSet::new()).unwrap_err();
    assert_eq!(
        (err.kind, err.message.as_str()),
        ("Error", "모델에 컬럼 `nope` 이 없습니다")
    );
    assert!(failure(check_set_null_fks(&on(&["pid", "nope"]), &IndexSet::new())).contains("1830"));
    let before = on(&["nope"]);
    let err = check_now_not_null(&before.columns, &before, &no_renames()).unwrap_err();
    assert_eq!(err.kind, "Error");
}

// ── columnKeyItems — 컬럼 정의 안의 PRIMARY KEY·UNIQUE ──

/// PRIMARY KEY 는 PRIMARY 이름의 인덱스, UNIQUE 는 이름 없는 UNIQUE 인덱스, 둘 다 있으면 PRIMARY KEY 가 먼저
#[test]
fn column_key_items_turn_column_keys_into_indexes() {
    let spec = |primary_key: bool, unique: bool| ColumnSpec {
        name: "c".into(),
        r#type: "int".into(),
        primary_key,
        unique,
        ..ColumnSpec::default()
    };
    let one = |name: &str, kind: IndexKind, named: bool| IndexItem {
        index: index(name, kind, vec![part("c", false, None)]),
        named,
    };
    assert_eq!(column_key_items(&spec(false, false)), []);
    assert_eq!(
        column_key_items(&spec(true, false)),
        [one("PRIMARY", IndexKind::Primary, true)]
    );
    assert_eq!(
        column_key_items(&spec(false, true)),
        [one("", IndexKind::Unique, false)]
    );
    let kinds: Vec<IndexKind> = column_key_items(&spec(true, true))
        .iter()
        .map(|i| i.index.kind)
        .collect();
    assert_eq!(kinds, [IndexKind::Primary, IndexKind::Unique]);
}

// ── enforcePrimaryKeyNotNull — PRIMARY KEY 컬럼은 NOT NULL ──

fn nullable_pk() -> Table {
    let t = table(&fresh(), "child");
    let columns = t
        .columns
        .iter()
        .map(|c| match c.name == "id" {
            true => Column {
                nullable: true,
                auto_increment: false,
                default: Some("NULL".into()),
                ..c.clone()
            },
            false => c.clone(),
        })
        .collect();
    Table { columns, ..t }
}

fn column<'t>(t: &'t Table, name: &str) -> &'t Column {
    t.columns.iter().find(|c| c.name == name).unwrap()
}

/// PRIMARY KEY 의 컬럼만 NOT NULL 로 만든다: DEFAULT NULL 은 없애고 다른 기본값은 남긴다
#[test]
fn enforce_primary_key_not_null_makes_pk_columns_not_null() {
    let t = nullable_pk();
    let next = enforce_primary_key_not_null(t.clone(), &IndexSet::new()).unwrap();
    let id = Column {
        nullable: false,
        default: None,
        ..col("id", "int")
    };
    assert_eq!(column(&next, "id"), &id);
    // PK 밖 컬럼은 그대로
    assert_eq!(column(&next, "name"), column(&t, "name"));
    let mut with_default = t.clone();
    with_default.columns[0].default = Some("'7'".into());
    let kept = enforce_primary_key_not_null(with_default, &IndexSet::new()).unwrap();
    assert_eq!(
        (
            column(&kept, "id").nullable,
            column(&kept, "id").default.as_deref()
        ),
        (false, Some("'7'"))
    );
}

/// PRIMARY KEY 가 없으면 아무것도 하지 않고, NULL 을 명시한 PK 컬럼(explicitNull, 소문자)은 1171
#[test]
fn enforce_primary_key_not_null_without_pk_and_explicit_null() {
    let no_pk = Table {
        indexes: vec![],
        ..table(&fresh(), "child")
    };
    assert_eq!(
        enforce_primary_key_not_null(no_pk.clone(), &set(&["id"])),
        Ok(no_pk)
    );
    assert!(failure(enforce_primary_key_not_null(nullable_pk(), &set(&["id"]))).contains("1171"));
    assert!(enforce_primary_key_not_null(nullable_pk(), &set(&["name"])).is_ok());
}

/// isExplicitNull: NULL 이나 DEFAULT NULL 을 직접 썼는가
#[test]
fn is_explicit_null_reads_null_and_default_null() {
    let spec = |nullable: Option<bool>, default: Option<DefaultSpec>| ColumnSpec {
        nullable,
        default,
        ..ColumnSpec::default()
    };
    assert!(is_explicit_null(&spec(Some(true), None)));
    assert!(is_explicit_null(&spec(None, Some(DefaultSpec::Null))));
    assert!(!is_explicit_null(&spec(
        Some(false),
        Some(DefaultSpec::Number("1".into()))
    )));
    assert!(!is_explicit_null(&spec(None, None)));
}

// ── assertReaddedKeysFit — 지우고 같은 이름으로 다시 더한 컬럼 ──

/// 키 모양이 같은 타입은 받고 (정수 부호만 다른 경우 포함), 타입이 다르면 재추출 안내로 거부한다
#[test]
fn assert_readded_keys_fit_compares_key_shapes() {
    // pid int unsigned 는 KEY pid 와 FK 에 든다
    let t = table(&fresh(), "child");
    let pid = set(&["pid"]);
    assert_eq!(assert_readded_keys_fit(&t, &t, &pid), Ok(()));
    assert_eq!(
        assert_readded_keys_fit(&t, &retype(&t, "pid", "int"), &pid),
        Ok(())
    );
    assert!(
        failure(assert_readded_keys_fit(
            &t,
            &retype(&t, "pid", "bigint unsigned"),
            &pid
        ))
        .contains(RE_EXPORT)
    );
    assert!(
        failure(assert_readded_keys_fit(
            &t,
            &retype(&t, "pid", "varchar(5)"),
            &pid
        ))
        .contains(RE_EXPORT)
    );
}

/// 키에 들지 않은 컬럼·FULLTEXT 키의 컬럼·옛 컬럼이 없는 이름·다시 더하지 않은 컬럼은 상관없다
#[test]
fn assert_readded_keys_fit_ignores_unkeyed_and_fulltext_columns() {
    let t = table(&fresh(), "child");
    let pid = set(&["pid"]);
    let no_key = Table {
        indexes: t
            .indexes
            .iter()
            .filter(|i| i.name != "pid")
            .cloned()
            .collect(),
        ..t.clone()
    };
    assert_eq!(
        assert_readded_keys_fit(&t, &retype(&no_key, "pid", "varchar(5)"), &pid),
        Ok(())
    );
    let ft = add_index(
        table(&fresh(), "parent"),
        &idx("ft_note", IndexKind::Fulltext, &["note"], true, None),
    )
    .unwrap();
    assert_eq!(
        assert_readded_keys_fit(&ft, &retype(&ft, "note", "varchar(30)"), &set(&["note"])),
        Ok(())
    );
    assert_eq!(assert_readded_keys_fit(&t, &t, &set(&["nope"])), Ok(()));
    assert_eq!(
        assert_readded_keys_fit(&t, &retype(&t, "pid", "varchar(5)"), &IndexSet::new()),
        Ok(())
    );
}
