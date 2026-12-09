//! TS 탐침 값과 조사 §5.2 위험 (sticky 지수 표기, Number 4곳)
use super::*;

/// TS 탐침 값: 빈 COMMENT 는 남기지 않고, 앞뒤 USING 이 다 있으면 뒤의 것이 이기며, 숫자로 시작하는 FK 컬럼은 백틱 안내다
#[test]
fn empty_comment_back_using_and_digit_leading_fk_columns() {
    assert_eq!(
        index_of(constraint("INDEX ix (a) COMMENT ''"))
            .index
            .comment,
        None
    );
    assert_eq!(
        index_of(constraint("KEY USING BTREE (a) USING HASH"))
            .index
            .using
            .as_deref(),
        Some("HASH")
    );
    let e = constraint_err("FOREIGN KEY (6ref) REFERENCES p (id)");
    assert_eq!(
        (e.kind, e.message.as_str()),
        (
            "DigitLeadingNameError",
            "식별자 필요 — 숫자로 시작하는 이름(6ref)은 백틱(`)으로 감싸 주세요 (줄 1)"
        )
    );
    assert_eq!(
        constraint_err("CONSTRAINT c KEY (a)").message,
        "CONSTRAINT 이름은 PRIMARY KEY·UNIQUE·FOREIGN KEY 에만 붙일 수 있습니다"
    );
    assert_eq!(
        constraint_err("CONSTRAINT c").message,
        "알 수 없는 정의입니다: (끝)"
    );
    // 백틱 이름의 match 는 MATCH 절이 아니다
    assert_eq!(
        fk_of(constraint("FOREIGN KEY (a) REFERENCES `match` (id)"))
            .fk
            .ref_table,
        "match"
    );
}

/// 인덱스 COMMENT 1024자 검사: PRIMARY KEY 는 이름 PRIMARY 로 알린다
#[test]
fn long_index_comments_are_long_comment_failures() {
    let e = constraint_err(&format!("PRIMARY KEY (id) COMMENT '{}'", "b".repeat(1025)));
    assert_eq!(
        (e.kind, e.message.as_str()),
        (
            LONG_COMMENT_KIND,
            "인덱스 `PRIMARY` 의 COMMENT 가 1024자를 넘습니다 — td-export 로 다시 뽑아 올려 주세요"
        )
    );
    let column = spec_err(&format!("x INT COMMENT '{}'", "a".repeat(1025)));
    assert_eq!(
        (column.kind, column.message.as_str()),
        (
            LONG_COMMENT_KIND,
            "컬럼 `x` 의 COMMENT 가 1024자를 넘습니다 — td-export 로 다시 뽑아 올려 주세요"
        )
    );
}

/// §5.2 sticky EXPONENT_LITERAL: lastIndex 는 UTF-16 자리지만 원문은 바이트(n.bs)로 자른다 — 앞에 비 ASCII 글자가 있어도 숫자 자리에서 읽는다
#[test]
fn exponent_check_reads_the_number_after_non_ascii_text() {
    for (src, written) in [
        ("d DOUBLE COMMENT '가😀' DEFAULT 1e3", "1e3"),
        ("d DOUBLE COMMENT '가😀' DEFAULT -1.5E+3x", "-1.5E+3"),
        ("d DOUBLE COMMENT '😀😀' DEFAULT 1.e5", "1.e5"),
    ] {
        assert_eq!(
            spec_err(src).message,
            format!("기본값의 지수 표기 숫자({written}){EXPONENT_HINT}"),
            "{src}"
        );
    }
}

/// §5.2 Number 4곳: SRID 의 Number(digits), NOW(n) 의 Number(raw) 두 번, KEY_BLOCK_SIZE 의 Number.isSafeInteger
#[test]
fn number_sites_follow_js_number() {
    assert_eq!(spec("g GEOMETRY SRID 0004326").srid, Some(4326.0));
    assert_eq!(
        spec(&format!("g GEOMETRY SRID {}", "9".repeat(400))).srid,
        Some(f64::INFINITY)
    );
    for (src, message) in [
        (
            "NOW(07)",
            "소수 초 자릿수는 0~6 이어야 합니다: 07 (MySQL 1067)",
        ),
        ("NOW(06)", "소수 초 자릿수는 0~6 이어야 합니다: 06"),
        ("NOW(00)", "소수 초 자릿수는 0~6 이어야 합니다: 00"),
        (
            "NOW(99999999999999999999)",
            "소수 초 자릿수는 0~6 이어야 합니다: 99999999999999999999 (MySQL 1067)",
        ),
        ("NOW(-1)", "소수 초 자릿수는 0~6 이어야 합니다: -1"),
        ("now(６)", "소수 초 자릿수는 0~6 이어야 합니다: ６"),
    ] {
        assert_eq!(default_err(src), message, "{src}");
    }
    assert_eq!(read("NOW( 3 )", parse_default).unwrap(), now(Some(3)));
    assert_eq!(read("NOW(0)", parse_default).unwrap(), now(None));
    let not_integer = "KEY_BLOCK_SIZE 는 정수여야 합니다 (MySQL 1064)";
    for (size, integer) in [
        ("9007199254740991", true),
        ("9007199254740993", false),
        ("0x10", true),
    ] {
        let message = constraint_err(&format!("INDEX ix (a) KEY_BLOCK_SIZE={size}")).message;
        assert_eq!(message == not_integer, !integer, "{size}: {message}");
    }
}
