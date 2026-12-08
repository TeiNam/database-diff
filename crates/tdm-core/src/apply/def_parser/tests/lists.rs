//! def-parser.test.ts: 빈 목록·끝 쉼표(1064), 참조 컬럼 목록, KEY_BLOCK_SIZE·MATCH 거부, NO ACTION 을 남기지 않음, 받는 목록·옵션
use super::*;

/// splitTopLevel 은 끝 쉼표를 조용히 버리고 빈 괄호는 항목 0개로 읽는다. MySQL 은 둘 다 1064
#[test]
fn empty_lists_trailing_commas_and_non_integer_key_block_size_are_1064() {
    for (src, message) in [
        ("INDEX ix ()", "키 파트 목록이 비었습니다 (MySQL 1064)"),
        ("PRIMARY KEY ()", "키 파트 목록이 비었습니다 (MySQL 1064)"),
        ("UNIQUE KEY ux ()", "키 파트 목록이 비었습니다 (MySQL 1064)"),
        (
            "INDEX ix (a,)",
            "키 파트 목록이 쉼표로 끝납니다 (MySQL 1064)",
        ),
        (
            "PRIMARY KEY (id,)",
            "키 파트 목록이 쉼표로 끝납니다 (MySQL 1064)",
        ),
        (
            "UNIQUE KEY (a, b,)",
            "키 파트 목록이 쉼표로 끝납니다 (MySQL 1064)",
        ),
        (
            "KEY ix (a(10) DESC,)",
            "키 파트 목록이 쉼표로 끝납니다 (MySQL 1064)",
        ),
        (
            "INDEX ix (a,,b)",
            "키 파트 목록에 빈 항목이 있습니다 (MySQL 1064)",
        ),
        (
            "INDEX ix (,a)",
            "키 파트 목록에 빈 항목이 있습니다 (MySQL 1064)",
        ),
        (
            "FOREIGN KEY (a,,b) REFERENCES p (x, y)",
            "FOREIGN KEY 컬럼 목록에 빈 항목이 있습니다 (MySQL 1064)",
        ),
        (
            "FOREIGN KEY (a, b) REFERENCES p (,y)",
            "REFERENCES 컬럼 목록에 빈 항목이 있습니다 (MySQL 1064)",
        ),
        (
            "FOREIGN KEY () REFERENCES p (id)",
            "FOREIGN KEY 컬럼 목록이 비었습니다 (MySQL 1064)",
        ),
        (
            "FOREIGN KEY (a) REFERENCES p ()",
            "REFERENCES 컬럼 목록이 비었습니다 (MySQL 1064)",
        ),
        (
            "FOREIGN KEY (a,) REFERENCES p (id)",
            "FOREIGN KEY 컬럼 목록이 쉼표로 끝납니다 (MySQL 1064)",
        ),
        (
            "FOREIGN KEY (a) REFERENCES p (id,)",
            "REFERENCES 컬럼 목록이 쉼표로 끝납니다 (MySQL 1064)",
        ),
        (
            "CONSTRAINT fk FOREIGN KEY ix (a, b,) REFERENCES db.p (x, y)",
            "FOREIGN KEY 컬럼 목록이 쉼표로 끝납니다 (MySQL 1064)",
        ),
        (
            "INDEX ix (a) KEY_BLOCK_SIZE=abc",
            "KEY_BLOCK_SIZE 는 정수여야 합니다 (MySQL 1064)",
        ),
        (
            "INDEX ix (a) KEY_BLOCK_SIZE = 1.5",
            "KEY_BLOCK_SIZE 는 정수여야 합니다 (MySQL 1064)",
        ),
    ] {
        assert_eq!(constraint_err(src).message, message, "{src}");
        let e = read(src, parse_table_item).unwrap_err();
        assert_eq!(
            (e.kind, e.message.as_str()),
            ("ApplyFailure", message),
            "{src}"
        );
    }
}

/// MySQL 8.0.46 실측: 컬럼 안 REFERENCES p () · REFERENCES p (id,) 는 1064, REFERENCES p · REFERENCES p (id, id) 는 받는다 (내용은 버려진다)
#[test]
fn column_references_with_empty_or_trailing_list_are_1064() {
    for (src, message) in [
        (
            "a INT REFERENCES p ()",
            "REFERENCES 컬럼 목록이 비었습니다 (MySQL 1064)",
        ),
        (
            "a INT REFERENCES p (id,)",
            "REFERENCES 컬럼 목록이 쉼표로 끝납니다 (MySQL 1064)",
        ),
    ] {
        let e = spec_err(src);
        assert_eq!((e.kind, e.message.as_str()), ("ApplyFailure", message));
    }
}

#[test]
fn column_references_are_read_and_dropped() {
    for src in [
        "a INT REFERENCES p",
        "a INT REFERENCES db.p (id, id) MATCH FULL ON DELETE SET NULL",
    ] {
        let toks = tokenize(src).unwrap();
        let mut c = Cursor::new(&toks, src);
        let s = parse_column_spec(&mut c).unwrap();
        assert_eq!((s.name.as_str(), s.r#type.as_str()), ("a", "int"));
        assert!(c.done(), "{src}");
    }
}

/// 인덱스의 KEY_BLOCK_SIZE 는 테이블 값에 따라 달라 받지 않는다. FK 의 MATCH 절도 받지 않는다
#[test]
fn key_block_size_and_fk_match_are_refused_with_re_export() {
    for src in [
        "INDEX ix (a) KEY_BLOCK_SIZE=4",
        "UNIQUE KEY ux (a, b) KEY_BLOCK_SIZE = 8 COMMENT 'c'",
        "PRIMARY KEY (id) KEY_BLOCK_SIZE=2",
        "FOREIGN KEY (a) REFERENCES p (id) MATCH FULL",
        "CONSTRAINT fk FOREIGN KEY (a) REFERENCES p (id) match simple ON DELETE CASCADE",
    ] {
        let message = constraint_err(src).message;
        assert!(message.ends_with(RE_EXPORT), "{message}");
    }
}

/// MySQL 8.0.46·8.4.11 실측: SHOW CREATE 는 ON DELETE·ON UPDATE NO ACTION 을 찍지 않는다 (RESTRICT 는 찍는다)
#[test]
fn fk_no_action_is_not_stored_but_restrict_and_cascade_are() {
    let actions = |clause: &str| {
        let fk = fk_of(constraint(&format!(
            "FOREIGN KEY (a) REFERENCES p (id) {clause}"
        )))
        .fk;
        (fk.on_delete, fk.on_update)
    };
    let s = |v: &str| Some(v.to_owned());
    assert_eq!(
        actions("ON DELETE NO ACTION ON UPDATE NO ACTION"),
        (None, None)
    );
    assert_eq!(
        fk_of(constraint(
            "FOREIGN KEY (a) REFERENCES p (id) ON UPDATE no action"
        ))
        .fk,
        fk("", &["a"], "p", &["id"])
    );
    assert_eq!(
        actions("ON DELETE NO ACTION ON UPDATE RESTRICT"),
        (None, s("RESTRICT"))
    );
    assert_eq!(
        actions("ON DELETE RESTRICT ON UPDATE CASCADE"),
        (s("RESTRICT"), s("CASCADE"))
    );
    assert_eq!(actions("ON DELETE SET DEFAULT"), (s("SET DEFAULT"), None));
}

#[test]
fn valid_lists_and_options_are_kept() {
    let ix = index_of(constraint("INDEX ix (a, b(5) DESC) COMMENT 'c'")).index;
    let b5 = IndexPart {
        length: Some(5.0),
        ..part("b", true)
    };
    assert_eq!(
        (ix.parts, ix.comment.as_deref()),
        (vec![part("a", false), b5], Some("c"))
    );
    let f = fk_of(constraint(
        "FOREIGN KEY (a, b) REFERENCES db.p (x, y) ON DELETE CASCADE",
    ))
    .fk;
    assert_eq!(
        f,
        ForeignKey {
            ref_schema: Some("db".into()),
            on_delete: Some("CASCADE".into()),
            ..fk("", &["a", "b"], "p", &["x", "y"])
        }
    );
}
