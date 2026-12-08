//! def-parser.test.ts 의 경우와 조사 §5.2 위험 (sticky 지수 표기, Number 4곳). 문구는 TS 탐침 값이다
use super::*;
use crate::apply::comment_length::LONG_COMMENT_KIND;
use crate::apply::types::is_apply_failure;
use crate::lexer::tokenize;
use crate::model::IndexPart;

/// TS `cur(src)` 로 만든 Cursor 에 f 를 부른다
fn read<T>(src: &str, f: impl FnOnce(&mut Cursor) -> Result<T, CoreError>) -> Result<T, CoreError> {
    let toks = tokenize(src)?;
    f(&mut Cursor::new(&toks, src))
}

fn spec(src: &str) -> ColumnSpec {
    read(src, parse_column_spec).unwrap()
}

fn spec_err(src: &str) -> CoreError {
    read(src, parse_column_spec).unwrap_err()
}

fn constraint(src: &str) -> ConstraintItem {
    read(src, parse_constraint).unwrap()
}

fn constraint_err(src: &str) -> CoreError {
    read(src, parse_constraint).unwrap_err()
}

fn default_err(src: &str) -> String {
    read(src, parse_default).unwrap_err().message
}

fn number(v: &str) -> DefaultSpec {
    DefaultSpec::Number(v.to_owned())
}

fn now(fsp: Option<usize>) -> DefaultSpec {
    DefaultSpec::Now(NowSpec { fsp })
}

fn part(column: &str, desc: bool) -> IndexPart {
    IndexPart {
        column: Some(column.to_owned()),
        expr: None,
        length: None,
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

fn fk(name: &str, columns: &[&str], ref_table: &str, ref_columns: &[&str]) -> ForeignKey {
    let owned = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
    ForeignKey {
        name: name.to_owned(),
        columns: owned(columns),
        ref_schema: None,
        ref_table: ref_table.to_owned(),
        ref_columns: owned(ref_columns),
        on_delete: None,
        on_update: None,
    }
}

fn index_of(item: ConstraintItem) -> IndexItem {
    match item {
        ConstraintItem::Index(i) => i,
        ConstraintItem::Fk(f) => panic!("인덱스가 아니다: {f:?}"),
    }
}

fn fk_of(item: ConstraintItem) -> FkItem {
    match item {
        ConstraintItem::Fk(f) => f,
        ConstraintItem::Index(i) => panic!("FK 가 아니다: {i:?}"),
    }
}

const EXPONENT_HINT: &str = "는 읽지 못합니다 — 지수 없는 숫자로 쓰거나(1e3 → 1000) FLOAT·DOUBLE·DECIMAL 컬럼이면 따옴표로 감싸 주세요('1e3')";

#[test]
fn parse_column_spec_reads_unquoted_names_lowercase_keywords_aliases_and_attributes() {
    assert_eq!(
        spec("price dec(12,4) not null default 0 comment '가격'"),
        ColumnSpec {
            name: "price".into(),
            r#type: "decimal(12,4)".into(),
            nullable: Some(false),
            default: Some(number("0")),
            comment: Some("가격".into()),
            ..ColumnSpec::default()
        }
    );
}

#[test]
fn signed_numbers_now_on_update_column_keys_references_and_true() {
    assert_eq!(spec("n INT DEFAULT -1").default, Some(number("-1")));
    assert_eq!(spec("f BOOL DEFAULT TRUE").default, Some(number("1")));
    let ts = spec("ts DATETIME(3) DEFAULT NOW(3) ON UPDATE CURRENT_TIMESTAMP(3)");
    assert_eq!(
        (ts.r#type.as_str(), ts.default, ts.on_update),
        (
            "datetime(3)",
            Some(now(Some(3))),
            Some(NowSpec { fsp: Some(3) })
        )
    );
    let id = spec("id INT AUTO_INCREMENT PRIMARY KEY");
    assert!(id.auto_increment && id.primary_key);
    assert!(spec("code VARCHAR(10) UNIQUE KEY").unique);
    let pid = spec("pid INT REFERENCES parent(id) ON DELETE CASCADE");
    assert_eq!((pid.name.as_str(), pid.r#type.as_str()), ("pid", "int"));
    let s = spec("s VARCHAR(5) CHARACTER SET latin1 COLLATE latin1_bin");
    assert_eq!(
        (s.charset.as_deref(), s.collation.as_deref()),
        (Some("latin1"), Some("latin1_bin"))
    );
}

#[test]
fn stops_before_first_and_after() {
    let src = "a INT NOT NULL AFTER b";
    let toks = tokenize(src).unwrap();
    let mut c = Cursor::new(&toks, src);
    assert_eq!(parse_column_spec(&mut c).unwrap().nullable, Some(false));
    assert_eq!(
        parse_position(&mut c).unwrap(),
        Some(Position::After("b".into()))
    );
    assert_eq!(
        read("FIRST", parse_position).unwrap(),
        Some(Position::First)
    );
    assert_eq!(read("x", parse_position).unwrap(), None);
}

#[test]
fn rejects_generated_check_expression_default_binary_unknown_and_hex() {
    for (src, message) in [
        (
            "g INT AS (a + 1)",
            "생성 컬럼은(는) 1차 지원 범위가 아닙니다 (MySQL 이 식을 다시 써서 저장합니다) — td-export 로 다시 뽑아 올려 주세요",
        ),
        (
            "g INT GENERATED ALWAYS AS (a) STORED",
            "생성 컬럼은(는) 1차 지원 범위가 아닙니다 (MySQL 이 식을 다시 써서 저장합니다) — td-export 로 다시 뽑아 올려 주세요",
        ),
        (
            "c INT CHECK (c > 0)",
            "CHECK 제약은(는) 1차 지원 범위가 아닙니다 (MySQL 이 식을 다시 써서 저장합니다) — td-export 로 다시 뽑아 올려 주세요",
        ),
        (
            "d INT DEFAULT (1 + 1)",
            "식 기본값 DEFAULT (…)은(는) 1차 지원 범위가 아닙니다 (MySQL 이 식을 다시 써서 저장합니다) — td-export 로 다시 뽑아 올려 주세요",
        ),
        (
            "b VARCHAR(1) BINARY",
            "컬럼 속성 BINARY 는 1차 지원 범위가 아닙니다 (COLLATE …_bin 으로 쓰면 됩니다) — td-export 로 다시 뽑아 올려 주세요",
        ),
        ("x INT FOO", "알 수 없는 컬럼 속성 'FOO'"),
        (
            "h BINARY(2) DEFAULT 0x0102",
            "16진수 기본값은 1차 지원 범위가 아닙니다 — td-export 로 다시 뽑아 올려 주세요",
        ),
    ] {
        let e = spec_err(src);
        assert_eq!(
            (e.kind, e.message.as_str()),
            ("ApplyFailure", message),
            "{src}"
        );
    }
}

#[test]
fn parse_constraint_reads_unnamed_index_front_using_constraint_unique_and_ignores_pk_name() {
    assert_eq!(
        constraint("INDEX (a, b DESC)"),
        ConstraintItem::Index(IndexItem {
            named: false,
            index: index(
                "",
                IndexKind::Index,
                vec![part("a", false), part("b", true)]
            ),
        })
    );
    let ix = index_of(constraint("KEY ix USING BTREE (a)"));
    assert_eq!(
        (ix.named, ix.index.name.as_str(), ix.index.using.as_deref()),
        (true, "ix", Some("BTREE"))
    );
    let uq = index_of(constraint("CONSTRAINT uq UNIQUE (code)"));
    assert_eq!(
        (uq.named, uq.index.name.as_str(), uq.index.kind),
        (true, "uq", IndexKind::Unique)
    );
    let pk = index_of(constraint("PRIMARY KEY pk (id)"));
    assert_eq!(
        (pk.named, pk.index.name.as_str(), pk.index.kind),
        (true, "PRIMARY", IndexKind::Primary)
    );
    let ft = index_of(constraint(
        "FULLTEXT KEY ft (title) WITH PARSER ngram COMMENT 'x'",
    ))
    .index;
    assert_eq!(
        (ft.kind, ft.parser.as_deref(), ft.comment.as_deref()),
        (IndexKind::Fulltext, Some("ngram"), Some("x"))
    );
}

#[test]
fn foreign_key_reads_constraint_name_and_index_name() {
    assert_eq!(
        constraint(
            "CONSTRAINT fk_p FOREIGN KEY ix_p (pid) REFERENCES parent (id) ON DELETE CASCADE"
        ),
        ConstraintItem::Fk(FkItem {
            named: true,
            index_name: Some("ix_p".into()),
            fk: ForeignKey {
                on_delete: Some("CASCADE".into()),
                ..fk("fk_p", &["pid"], "parent", &["id"])
            },
        })
    );
    let unnamed = fk_of(constraint("FOREIGN KEY (pid) REFERENCES parent(id)"));
    assert_eq!((unnamed.named, unnamed.fk.name.as_str()), (false, ""));
}

#[test]
fn foreign_key_index_name_without_constraint_is_unnamed() {
    assert_eq!(
        constraint("FOREIGN KEY ix_p (pid) REFERENCES parent (id)"),
        ConstraintItem::Fk(FkItem {
            named: false,
            index_name: Some("ix_p".into()),
            fk: fk("", &["pid"], "parent", &["id"]),
        })
    );
}

#[test]
fn unique_key_name_wins_over_constraint_name() {
    let ux = index_of(constraint("CONSTRAINT uq UNIQUE KEY ux (code)"));
    assert_eq!(
        (ux.named, ux.index.name.as_str(), ux.index.kind),
        (true, "ux", IndexKind::Unique)
    );
}

#[test]
fn using_right_after_primary_key() {
    assert_eq!(
        constraint("PRIMARY KEY USING BTREE (id)"),
        ConstraintItem::Index(IndexItem {
            named: true,
            index: Index {
                using: Some("BTREE".into()),
                ..index("PRIMARY", IndexKind::Primary, vec![part("id", false)])
            },
        })
    );
}

#[test]
fn table_item_separates_columns_and_constraints_and_rejects_functional_check_and_rest() {
    assert!(matches!(
        read("`key` INT", parse_table_item).unwrap(),
        TableItem::Column(s) if s.name == "key"
    ));
    assert!(matches!(
        read("UNIQUE KEY (a)", parse_table_item).unwrap(),
        TableItem::Constraint(ConstraintItem::Index(_))
    ));
    for src in ["INDEX ((a + 1))", "CONSTRAINT c CHECK (a > 0)"] {
        assert!(is_apply_failure(&constraint_err(src)), "{src}");
    }
    let rest = read("a INT FIRST", parse_table_item).unwrap_err();
    assert_eq!(
        (rest.kind, rest.message.as_str()),
        (
            "ApplyFailure",
            "정의 뒤에 알 수 없는 내용이 있습니다: FIRST"
        )
    );
}

#[test]
fn parse_default_reads_literals_null_bits_and_now() {
    for (src, expected) in [
        ("NULL", DefaultSpec::Null),
        ("'a''b'", DefaultSpec::String("a'b".into())),
        ("-1.5", number("-1.5")),
        ("+5", number("5")),
        ("false", number("0")),
        ("b'101'", DefaultSpec::Bit("b'101'".into())),
        ("B'1'", DefaultSpec::Bit("b'1'".into())),
        ("CURRENT_TIMESTAMP", now(None)),
        ("current_timestamp()", now(None)),
        ("NOW(6)", now(Some(6))),
        ("localtimestamp(2)", now(Some(2))),
        ("LOCALTIME", now(None)),
    ] {
        assert_eq!(read(src, parse_default).unwrap(), expected, "{src}");
    }
}

#[test]
fn parse_default_rejects_bare_now_dates_signed_strings_expressions_hex_and_fsp_seven() {
    for (src, message) in [
        ("NOW", "NOW 뒤에 () 가 필요합니다"),
        (
            "CURRENT_DATE",
            "기본값으로 쓸 수 없는 값입니다: CURRENT_DATE (1차 지원 범위: 리터럴, NULL, CURRENT_TIMESTAMP)",
        ),
        ("-'x'", "기본값으로 쓸 수 없는 값입니다: -x"),
        (
            "(1)",
            "식 기본값 DEFAULT (…)은(는) 1차 지원 범위가 아닙니다 (MySQL 이 식을 다시 써서 저장합니다) — td-export 로 다시 뽑아 올려 주세요",
        ),
        (
            "0b101",
            "16진수 기본값은 1차 지원 범위가 아닙니다 — td-export 로 다시 뽑아 올려 주세요",
        ),
        (
            "x'0A'",
            "16진수 기본값은 1차 지원 범위가 아닙니다 — td-export 로 다시 뽑아 올려 주세요",
        ),
        (
            "CURRENT_TIMESTAMP(7)",
            "소수 초 자릿수는 0~6 이어야 합니다: 7 (MySQL 1067)",
        ),
    ] {
        let e = read(src, parse_default).unwrap_err();
        assert_eq!(
            (e.kind, e.message.as_str()),
            ("ApplyFailure", message),
            "{src}"
        );
    }
}

/// MySQL 8.0.46 실측: DEFAULT CURRENT_TIMESTAMP(7) → 1067, ON UPDATE CURRENT_TIMESTAMP(10) → 1294, CURRENT_TIMESTAMP(x) → 1064 (번호 없음)
#[test]
fn fsp_over_six_names_the_mysql_errno_for_default_and_on_update() {
    assert!(default_err("NOW(7)").contains("(MySQL 1067)"));
    assert_eq!(
        spec_err("t DATETIME ON UPDATE CURRENT_TIMESTAMP(10)").message,
        "소수 초 자릿수는 0~6 이어야 합니다: 10 (MySQL 1294)"
    );
    assert_eq!(
        default_err("NOW(x)"),
        "소수 초 자릿수는 0~6 이어야 합니다: x"
    );
}

/// 렉서는 1e3 을 숫자 1 과 단어 e3 으로 나눈다 (리뷰 9회차 Claude 참고 3)
#[test]
fn exponent_defaults_ask_for_plain_or_quoted_numbers() {
    for (src, written) in [
        ("1e3", "1e3"),
        ("1.5E3", "1.5E3"),
        ("-1e3", "-1e3"),
        ("1e-3", "1e-3"),
        ("+2E+10", "+2E+10"),
    ] {
        assert_eq!(
            default_err(src),
            format!("기본값의 지수 표기 숫자({written}){EXPONENT_HINT}"),
            "{src}"
        );
    }
}

#[test]
fn word_after_plain_number_is_the_next_attribute() {
    let d = spec("d DOUBLE DEFAULT 1 COMMENT 'x'");
    assert_eq!(
        (d.default, d.comment.as_deref()),
        (Some(number("1")), Some("x"))
    );
    assert_eq!(
        spec_err("d DOUBLE DEFAULT 1ea").message,
        "알 수 없는 컬럼 속성 'ea'"
    );
    // 지수 꼴이 아니면 숫자만 읽고 남은 단어는 부른 쪽이 본다
    for src in ["1e", "1ea", "1 e3", "1e+"] {
        let toks = tokenize(src).unwrap();
        let mut c = Cursor::new(&toks, src);
        assert_eq!(parse_default(&mut c).unwrap(), number("1"), "{src}");
        assert_eq!(c.i, 1, "{src}");
    }
}

#[test]
fn out_of_scope_column_messages_end_with_re_export() {
    for src in [
        "g INT AS (a + 1)",
        "g INT GENERATED ALWAYS AS (a) STORED",
        "c INT CHECK (c > 0)",
        "d INT DEFAULT (1 + 1)",
        "b VARCHAR(1) BINARY",
        "h BINARY(2) DEFAULT 0x0102",
        "id BIGINT UNSIGNED SERIAL DEFAULT VALUE",
    ] {
        let message = spec_err(src).message;
        assert!(message.contains("1차 지원 범위가 아닙니다"), "{message}");
        assert!(message.ends_with(&format!(" — {RE_EXPORT}")), "{message}");
        assert!(
            !message.contains(" 은(는)"),
            "조사는 앞말에 붙여 쓴다: {message}"
        );
    }
}

#[test]
fn out_of_scope_constraint_messages_end_with_re_export() {
    for src in [
        "CHECK (a > 0)",
        "CONSTRAINT c CHECK (a > 0)",
        "INDEX ((a + 1))",
        "UNIQUE KEY ux (a, (b + 1))",
    ] {
        let message = constraint_err(src).message;
        assert!(message.contains("1차 지원 범위가 아닙니다"), "{message}");
        assert!(message.ends_with(&format!(" — {RE_EXPORT}")), "{message}");
        assert!(
            !message.contains(" 은(는)"),
            "조사는 앞말에 붙여 쓴다: {message}"
        );
    }
}

/// MySQL Workbench 출력: CHARACTER SET·COLLATE 이름을 문자열로 쓴다
#[test]
fn charset_and_collate_names_may_be_strings() {
    let s = spec("s VARCHAR(5) CHARACTER SET 'latin1' COLLATE 'latin1_bin' NULL");
    assert_eq!(
        (s.charset.as_deref(), s.collation.as_deref(), s.nullable),
        (Some("latin1"), Some("latin1_bin"), Some(true))
    );
    assert_eq!(
        spec("s VARCHAR(5) CHARSET 'utf8mb4'").charset.as_deref(),
        Some("utf8mb4")
    );
}

#[test]
fn srid_takes_integers_only() {
    let g = spec("g GEOMETRY SRID 4326 NOT NULL");
    assert_eq!((g.srid, g.nullable), (Some(4326.0), Some(false)));
    for (src, value) in [
        ("g GEOMETRY SRID abc", "abc"),
        ("g GEOMETRY SRID '4326'", "4326"),
        ("g GEOMETRY SRID 4.5", "4.5"),
    ] {
        let e = spec_err(src);
        assert_eq!(
            (e.kind, e.message),
            (
                "ApplyFailure",
                format!("SRID 는 0 이상의 정수여야 합니다: {value}")
            )
        );
    }
    // 값 없이 끝남은 Cursor 의 오류
    let end = spec_err("g GEOMETRY SRID");
    assert_eq!(
        (end.kind, end.message.as_str()),
        ("ParseError", "예상치 못한 끝 (줄 끝)")
    );
}

#[test]
fn dotted_numbers_are_not_defaults() {
    for (src, value) in [
        ("v VARCHAR(5) DEFAULT 1.2.3", "1.2.3"),
        ("v VARCHAR(5) DEFAULT -1.2.3", "-1.2.3"),
        ("v VARCHAR(5) DEFAULT +0x10", "+0x10"),
    ] {
        let e = spec_err(src);
        assert_eq!(
            (e.kind, e.message),
            (
                "ApplyFailure",
                format!("기본값으로 쓸 수 없는 값입니다: {value}")
            )
        );
    }
    assert_eq!(
        spec("d DECIMAL(5,2) DEFAULT -12.50").default,
        Some(number("-12.50"))
    );
}

/// 출력 DDL 에 따옴표 없이 찍는 값(USING·CHARACTER SET·COLLATE)은 \w+ 허용 목록을 입력 경계에서 지킨다
#[test]
fn index_type_must_be_btree_hash_or_rtree() {
    for (src, value) in [
        (
            "KEY ix USING `BTREE, DROP COLUMN b` (a)",
            "BTREE, DROP COLUMN b",
        ),
        ("KEY ix USING FOO (a)", "FOO"),
        (
            "UNIQUE KEY ux USING 'HASH; DROP TABLE t' (a)",
            "HASH; DROP TABLE t",
        ),
        (
            "PRIMARY KEY USING `BTREE, DROP COLUMN b` (id)",
            "BTREE, DROP COLUMN b",
        ),
        ("KEY ix (a) USING FOO", "FOO"),
    ] {
        let e = constraint_err(src);
        assert_eq!(
            (e.kind, e.message),
            (
                "ApplyFailure",
                format!("인덱스 타입은 BTREE·HASH·RTREE 만 쓸 수 있습니다: {value} (MySQL 1064)")
            ),
            "{src}"
        );
    }
}

#[test]
fn trailing_using_with_quotes_is_stopped_by_parse_table() {
    let e = constraint_err("KEY ix (a) USING `BTREE, DROP COLUMN b`");
    assert_eq!(
        (e.kind, e.message.as_str()),
        (
            "UnsafeValueError",
            "USING 값이 허용 형식이 아닙니다: \"BTREE, DROP COLUMN b\""
        )
    );
}

/// CREATE INDEX 의 이름 뒤 USING 도 같은 함수로 읽는다 (Task 4)
#[test]
fn parse_using_consumes_nothing_without_using_and_uppercases_the_type() {
    let src = "(a)";
    let toks = tokenize(src).unwrap();
    let mut none = Cursor::new(&toks, src);
    assert_eq!(parse_using(&mut none).unwrap(), None);
    assert_eq!(none.i, 0);
    let src = "using btree ON t";
    let toks = tokenize(src).unwrap();
    let mut some = Cursor::new(&toks, src);
    assert_eq!(parse_using(&mut some).unwrap().as_deref(), Some("BTREE"));
    assert_eq!(some.i, 2);
    for src in [
        "USING `BTREE`",
        "USING 'BTREE'",
        "USING `BTREE, DROP COLUMN b`",
        "USING BTREE_X",
    ] {
        assert!(
            is_apply_failure(&read(src, parse_using).unwrap_err()),
            "{src}"
        );
    }
    assert_eq!(read("USING", parse_using).unwrap_err().kind, "ParseError");
}

#[test]
fn using_is_uppercased_in_front_or_after_key_parts() {
    for (written, stored) in [
        ("HASH", "HASH"),
        ("RTREE", "RTREE"),
        ("btree", "BTREE"),
        ("Hash", "HASH"),
    ] {
        for src in [
            format!("KEY ix USING {written} (a)"),
            format!("KEY ix (a) USING {written}"),
        ] {
            let ix = index_of(constraint(&src)).index;
            assert_eq!(ix.using.as_deref(), Some(stored), "{src}");
        }
    }
}

#[test]
fn collation_names_must_be_word_characters() {
    for (src, name) in [
        (
            "s VARCHAR(5) COLLATE 'utf8mb4_bin, DROP COLUMN b'",
            "utf8mb4_bin, DROP COLUMN b",
        ),
        (
            "s VARCHAR(5) COLLATE `utf8mb4_bin, DROP COLUMN b`",
            "utf8mb4_bin, DROP COLUMN b",
        ),
        ("s VARCHAR(5) COLLATE 'a b'", "a b"),
        ("s VARCHAR(5) COLLATE ''", ""),
        ("s VARCHAR(5) COLLATE 한글", "한글"),
    ] {
        let e = spec_err(src);
        assert_eq!(
            (e.kind, e.message),
            (
                "ApplyFailure",
                format!("알 수 없는 콜레이션입니다: {name} (MySQL 1273)")
            )
        );
    }
}

#[test]
fn charset_names_must_be_word_characters() {
    for (src, name) in [
        (
            "s VARCHAR(5) CHARACTER SET 'utf8mb4, DROP COLUMN b'",
            "utf8mb4, DROP COLUMN b",
        ),
        (
            "s VARCHAR(5) CHARACTER SET `utf8mb4, DROP COLUMN b`",
            "utf8mb4, DROP COLUMN b",
        ),
        ("s VARCHAR(5) CHARSET `a b`", "a b"),
        ("s VARCHAR(5) CHARSET ''", ""),
    ] {
        let e = spec_err(src);
        assert_eq!(
            (e.kind, e.message),
            (
                "ApplyFailure",
                format!("알 수 없는 문자셋입니다: {name} (MySQL 1115)")
            )
        );
    }
}

/// 정규식 역추적: 긴 숫자 뒤에 점이 이어진 기본값도 선형 시간에 거부한다
#[test]
fn long_digit_runs_before_dots_are_refused_in_linear_time() {
    let src = format!("v VARCHAR(5) DEFAULT {}.1.", "1".repeat(200_000));
    let started = std::time::Instant::now();
    assert!(is_apply_failure(&spec_err(&src)));
    assert!(started.elapsed().as_millis() < 500);
}

mod lists;
mod risks;
