//! normalize-mysql.test.ts 를 옮긴 것과 TS 동작 위험 테스트 (BigInt·String(Number)·NON_BMP·^0+(?=\d)·\w·trim)
use super::test_support::column as col;
use super::*;
use crate::apply::types::{DefaultSpec, NowSpec};
use crate::model::Column;
use std::time::Instant;

fn table(charset: &str, collation: &str) -> TableCharset {
    TableCharset {
        charset: charset.into(),
        collation: collation.into(),
    }
}

fn t() -> TableCharset {
    table("utf8mb4", "utf8mb4_general_ci")
}

fn spec(over: impl FnOnce(&mut ColumnSpec)) -> ColumnSpec {
    let mut s = ColumnSpec {
        name: "c".into(),
        r#type: "int".into(),
        ..ColumnSpec::default()
    };
    over(&mut s);
    s
}

fn written(charset: Option<&str>, collation: Option<&str>) -> ColumnCharset {
    ColumnCharset {
        charset: charset.map(str::to_owned),
        collation: collation.map(str::to_owned),
    }
}

fn norm(spec: &DefaultSpec, c: &Column, table: &TableCharset) -> Option<String> {
    normalize_default(spec, c, table)
        .unwrap_or_else(|e| panic!("{spec:?} {}: {}", c.r#type, e.message))
}

fn refused(spec: &DefaultSpec, c: &Column, table: &TableCharset) -> CoreError {
    match normalize_default(spec, c, table) {
        Ok(v) => panic!("거부해야 한다: {spec:?} on {} → {v:?}", c.r#type),
        Err(e) => e,
    }
}

fn number(v: &str) -> DefaultSpec {
    DefaultSpec::Number(v.into())
}

fn string(v: &str) -> DefaultSpec {
    DefaultSpec::String(v.into())
}

fn bit(v: &str) -> DefaultSpec {
    DefaultSpec::Bit(v.into())
}

fn now(fsp: Option<usize>) -> DefaultSpec {
    DefaultSpec::Now(NowSpec { fsp })
}

const PROTOTYPE_KEYS: [&str; 5] = [
    "constructor",
    "toString",
    "__proto__",
    "hasOwnProperty",
    "valueOf",
];

#[test]
fn normalize_user_type_examples() {
    for (src, out) in [
        ("INT(11)", "int"),
        ("INTEGER UNSIGNED", "int unsigned"),
        ("tinyint(1)", "tinyint(1)"),
        ("BOOLEAN", "tinyint(1)"),
        ("DECIMAL", "decimal(10,0)"),
        ("NUMERIC(8)", "decimal(8,0)"),
        ("DEC(12, 4)", "decimal(12,4)"),
        ("CHAR", "char(1)"),
        ("VARCHAR (20)", "varchar(20)"),
        ("DOUBLE PRECISION", "double"),
        ("REAL", "double"),
        ("FLOAT(30)", "double"),
        ("FLOAT(7,4)", "float(7,4)"),
        ("DATETIME(0)", "datetime"),
        ("TIMESTAMP(3)", "timestamp(3)"),
        ("YEAR(4)", "year"),
        ("BIT", "bit(1)"),
        ("BIGINT SIGNED", "bigint"),
        ("ENUM('a' , \"b\", 'c  ')", "enum('a','b','c')"),
        ("SET('x','it''s')", "set('x','it''s')"),
        ("JSON", "json"),
        ("LONGTEXT", "longtext"),
        ("CHARACTER VARYING(20)", "varchar(20)"),
        ("char varying (10)", "varchar(10)"),
        ("CHARACTER(3)", "char(3)"),
    ] {
        assert_eq!(normalize_user_type(src).unwrap(), out, "{src}");
    }
}

#[test]
fn normalize_user_type_refusals() {
    for src in [
        "VARCHAR",
        "SERIAL",
        "INT ZEROFILL",
        "TEXT(100)",
        "NCHAR(2)",
        "FOO",
        "ENUM('a','A')",
        "VARCHAR(10) UNSIGNED",
        "YEAR(2)",
        "CHAR(1,2)",
    ] {
        assert_eq!(
            normalize_user_type(src).unwrap_err().kind,
            "ApplyFailure",
            "{src}"
        );
    }
    for (src, errno) in [
        ("DOUBLE(255,10000000)", "1425"),
        ("DOUBLE(256,300)", "1425"),
        ("FLOAT(10,31)", "1425"),
        ("DOUBLE(5,10)", "1427"),
        ("DOUBLE(0,5)", "1427"),
        ("DOUBLE(0,0)", "1439"),
        ("DOUBLE(256,2)", "1439"),
        ("FLOAT(256,1)", "1439"),
        ("REAL(99999999999,1)", "1439"),
    ] {
        let message = normalize_user_type(src).unwrap_err().message;
        assert!(
            message.contains(&format!("(MySQL {errno})")),
            "{src}: {message}"
        );
    }
    for (src, out) in [
        ("DOUBLE(255,30)", "double(255,30)"),
        ("FLOAT(255,30)", "float(255,30)"),
        ("DOUBLE(1,1)", "double(1,1)"),
    ] {
        assert_eq!(normalize_user_type(src).unwrap(), out);
    }
    for src in [
        "VARCHAR()",
        "INT()",
        "DATETIME()",
        "DECIMAL()",
        "CHAR VARYING()",
    ] {
        let message = normalize_user_type(src).unwrap_err().message;
        assert_eq!(
            message,
            format!("타입 인자가 비었습니다: {src} (MySQL 1064)")
        );
    }
    // 쉼표 목록은 split_list 로 나눈다: 끝 쉼표·빈 항목·빈 목록은 1064
    for src in [
        "ENUM('a','b',)",
        "SET('a',)",
        "ENUM(,'a')",
        "ENUM('a',,'b')",
        "ENUM()",
        "SET()",
        "DECIMAL(10,)",
        "DECIMAL(,2)",
        "DECIMAL(10,,2)",
        "VARCHAR(20,)",
        "FLOAT(7,)",
        "DATETIME(3,)",
    ] {
        let e = normalize_user_type(src).unwrap_err();
        assert_eq!(e.kind, "ApplyFailure", "{src}");
        assert!(e.message.contains("(MySQL 1064)"), "{src}: {}", e.message);
    }
    for src in [
        "CHARACTER VARYING",
        "CHAR VARYING",
        "CHAR VARYING(5) UNSIGNED",
    ] {
        assert_eq!(
            normalize_user_type(src).unwrap_err().kind,
            "ApplyFailure",
            "{src}"
        );
    }
    for src in PROTOTYPE_KEYS {
        assert!(
            normalize_user_type(src)
                .unwrap_err()
                .message
                .contains("지원하지 않는 타입입니다")
        );
    }
}

/// 위험(String(Number(d)) :70): 타입 인자는 JS 수 표기로 다시 쓴다 — 앞 0 은 떼고 큰 수는 지수 표기다
#[test]
fn type_arguments_are_written_like_js_numbers() {
    assert_eq!(normalize_user_type("VARCHAR(0020)").unwrap(), "varchar(20)");
    assert_eq!(
        normalize_user_type("DECIMAL(010,02)").unwrap(),
        "decimal(10,2)"
    );
    assert_eq!(
        normalize_user_type("CHAR(1000000000000000000000)").unwrap(),
        "char(1e+21)"
    );
    assert_eq!(normalize_user_type("FLOAT(0024)").unwrap(), "float");
    assert_eq!(normalize_user_type("FLOAT(25)").unwrap(), "double");
    assert_eq!(normalize_user_type("DATETIME(00)").unwrap(), "datetime");
    assert_eq!(normalize_user_type("TIME(06)").unwrap(), "time(6)");
    assert_eq!(
        normalize_user_type("TIME(7)").unwrap_err().message,
        "소수 초 자릿수는 0~6 이어야 합니다: TIME(7) (MySQL 1426)"
    );
    assert_eq!(normalize_user_type("YEAR(04)").unwrap(), "year");
    assert_eq!(
        normalize_user_type("INT(011) UNSIGNED").unwrap(),
        "int unsigned"
    );
    assert_eq!(normalize_user_type("TINYINT(01)").unwrap(), "tinyint(1)");
    assert_eq!(normalize_user_type("BIT(08)").unwrap(), "bit(8)");
    assert_eq!(
        normalize_user_type("INT SIGNED UNSIGNED").unwrap(),
        "int unsigned"
    );
    assert_eq!(normalize_user_type("INT UNSIGNED SIGNED").unwrap(), "int");
    assert_eq!(
        normalize_user_type("VARCHAR(1.5)").unwrap_err().message,
        "타입 인자가 올바르지 않습니다: VARCHAR(1.5)"
    );
    assert_eq!(
        normalize_user_type("DECIMAL(1,2,3)").unwrap_err().message,
        "타입 인자가 너무 많습니다: DECIMAL(1,2,3)"
    );
    assert_eq!(
        normalize_user_type("INT FOO").unwrap_err().message,
        "알 수 없는 타입 수식어: FOO"
    );
    assert_eq!(
        normalize_user_type("BOOL UNSIGNED").unwrap_err().message,
        "BOOLEAN 뒤에는 수식어를 쓸 수 없습니다: BOOL UNSIGNED"
    );
    assert_eq!(
        normalize_user_type("'x'").unwrap_err().message,
        "타입이 필요합니다: 'x'"
    );
    assert_eq!(normalize_user_type("").unwrap_err().kind, "ParseError");
    assert_eq!(
        normalize_user_type("VARCHAR(").unwrap_err().kind,
        "ParseError"
    );
    assert_eq!(
        normalize_user_type("ENUM('a', 1)").unwrap_err().message,
        "ENUM·SET 값은 문자열이어야 합니다: ENUM('a', 1)"
    );
    assert_eq!(
        normalize_user_type("ENUM").unwrap_err().message,
        "ENUM·SET 값이 없습니다: ENUM"
    );
    assert_eq!(
        normalize_user_type("ENUM('ǅ','ǆ')").unwrap_err().message,
        "ENUM·SET 값 'ǆ' 이 두 번 있습니다 (MySQL 1291)"
    );
}

#[test]
fn out_of_scope_messages_end_with_re_export() {
    assert_eq!(RE_EXPORT, "td-export 로 다시 뽑아 올려 주세요");
    for src in [
        "NCHAR(2)",
        "NATIONAL VARCHAR(10)",
        "SERIAL",
        "INT ZEROFILL",
        "TEXT(100)",
        "LONG",
    ] {
        let message = normalize_user_type(src).unwrap_err().message;
        assert!(message.contains("1차 지원 범위가 아닙니다"), "{message}");
        assert!(message.ends_with(&format!(" — {RE_EXPORT}")), "{message}");
    }
    for raw in [
        "VARCHAR(20) CHARSET latin1",
        "TEXT COLLATE utf8mb4_bin",
        "CHAR(3) CHARACTER SET ascii",
        "CHAR(3) character\u{3000}set ascii",
    ] {
        let message = routine_returns(raw, "utf8mb4", None).unwrap_err().message;
        assert!(message.ends_with(&format!(" — {RE_EXPORT}")), "{message}");
    }
    // \b 는 ASCII 단어 경계다: 이름 속 CHARSET 은 걸리지 않는다
    assert_eq!(
        routine_returns("ENUM('xcharset')", "utf8mb4", None).unwrap(),
        "enum('xcharset') CHARSET utf8mb4"
    );
}

#[test]
fn normalize_default_examples() {
    for (s, ty, out) in [
        (number("0"), "int", Some("'0'")),
        (number("-1"), "int", Some("'-1'")),
        (number("0"), "decimal(12,4)", Some("'0.0000'")),
        (number("1.5"), "double", Some("'1.5'")),
        (string("5"), "int", Some("'5'")),
        (number("5"), "varchar(10)", Some("'5'")),
        (string("it's"), "varchar(10)", Some("'it''s'")),
        (now(None), "datetime", Some("CURRENT_TIMESTAMP")),
        (now(Some(3)), "timestamp(3)", Some("CURRENT_TIMESTAMP(3)")),
        (string("B"), "enum('a','b')", Some("'b'")),
        (string("y,x"), "set('x','y')", Some("'x,y'")),
        (number("1"), "bit(1)", Some("b'1'")),
        (string("ab  "), "char(5)", Some("'ab'")),
        (string(" "), "char(1)", Some("''")),
        (string("  ab"), "char(5)", Some("'  ab'")),
        (string("a\tb\t "), "char(5)", Some("'a\tb\t'")),
        (string("ab  "), "varchar(5)", Some("'ab  '")),
        (bit("b'00000101'"), "bit(8)", Some("b'101'")),
        (bit("b'00000000'"), "bit(8)", Some("b'0'")),
        (bit("b'0'"), "bit(8)", Some("b'0'")),
        (number("0"), "bit(8)", Some("b'0'")),
        (DefaultSpec::Null, "int", Some("NULL")),
        (DefaultSpec::Null, "json", Some("NULL")),
        (DefaultSpec::Null, "point", Some("NULL")),
    ] {
        assert_eq!(
            norm(&s, &col(ty, true), &t()).as_deref(),
            out,
            "{s:?} on {ty}"
        );
    }
    for (s, c) in [
        (DefaultSpec::Null, col("int", false)),
        (string("x"), col("text", true)),
        (now(None), col("date", true)),
        (now(None), col("datetime(3)", true)),
        (number("1.5"), col("int", true)),
        (string("z"), col("enum('a')", true)),
        (number("-1"), col("int unsigned", true)),
        (string("abc"), col("int", true)),
    ] {
        assert_eq!(
            refused(&s, &c, &t()).kind,
            "ApplyFailure",
            "{s:?} on {}",
            c.r#type
        );
    }
    for ty in [
        "text",
        "tinytext",
        "mediumtext",
        "longtext",
        "blob",
        "tinyblob",
        "mediumblob",
        "longblob",
    ] {
        assert_eq!(norm(&DefaultSpec::Null, &col(ty, true), &t()), None, "{ty}");
    }
    assert!(
        refused(&DefaultSpec::Null, &col("text", false), &t())
            .message
            .contains("1067")
    );
    for (s, c) in [
        (string("x"), col("text", true)),
        (string("x"), col("blob", true)),
        (string("x"), col("json", true)),
        (number("1"), col("point", true)),
        (string("x"), col("geometry", true)),
        (now(None), col("json", true)),
    ] {
        assert!(
            refused(&s, &c, &t()).message.contains("1101"),
            "{s:?} on {}",
            c.r#type
        );
    }
    assert_eq!(
        refused(&string("x"), &col("json", true), &t()).message,
        "JSON 컬럼에는 리터럴 기본값을 쓸 수 없습니다 (MySQL 1101)"
    );
}

/// 숫자 판정은 선형이어야 한다 (20만 자 ≈ 30 초였던 정규식)
#[test]
fn numeric_check_is_linear() {
    let started = Instant::now();
    assert!(
        normalize_default(
            &string(&format!("{}x", "1".repeat(200_000))),
            &col("int", true),
            &t()
        )
        .is_err()
    );
    assert!(
        normalize_default(
            &string(&format!("{}.{}x", "1".repeat(100_000), "1".repeat(100_000))),
            &col("double", true),
            &t()
        )
        .is_err()
    );
    assert!(started.elapsed().as_millis() < 500);
}

#[test]
fn numeric_strings() {
    for (value, ty, out) in [
        ("5", "int", "'5'"),
        ("+5", "int", "'5'"),
        ("-0", "int unsigned", "'0'"),
        ("1.", "double", "'1'"),
        (".5", "double", "'0.5'"),
        ("1e2", "double", "'100'"),
        ("1.5E+1", "double", "'15'"),
        (" 7 ", "int", "'7'"),
        // 위험(trim): JS trim 은 U+FEFF·U+3000 을 떼고 U+0085 는 두지 않는다
        ("\u{FEFF}7\u{3000}", "int", "'7'"),
        // 위험(BigInt :282): 정수 컬럼은 BigInt 표기 — 앞 0·+ 를 떼고 -0 은 0
        ("007", "int", "'7'"),
        ("-007", "bigint", "'-7'"),
        ("-0", "int", "'0'"),
        ("+000", "int", "'0'"),
        (
            "123456789012345678901234567890",
            "bigint",
            "'123456789012345678901234567890'",
        ),
    ] {
        assert_eq!(
            norm(&string(value), &col(ty, true), &t()).as_deref(),
            Some(out),
            "{value:?} {ty}"
        );
    }
    // 위험: -1e-400 은 JS 수로 -0 이라 UNSIGNED 음수 검사(1067)를 지나가고, DOUBLE 의 지수 표기라 RE_EXPORT 로 거부한다
    let message = refused(&string("-1e-400"), &col("double unsigned", true), &t()).message;
    assert!(message.ends_with(RE_EXPORT), "{message}");
    assert!(
        refused(&string("\u{85}7"), &col("int", true), &t())
            .message
            .contains("(MySQL 1067)")
    );
    for value in [
        "", ".", "+", "e5", "1e", "1e+", "1..2", "1.2.3", "0x10", "1 2", "١",
    ] {
        assert!(
            refused(&string(value), &col("double", true), &t())
                .message
                .contains("(MySQL 1067)"),
            "{value:?}"
        );
    }
    assert_eq!(
        refused(&string("1.5"), &col("int", true), &t()).message,
        "컬럼 `c` 의 기본값이 올바르지 않습니다: 정수 컬럼에 '1.5' (MySQL 1067)"
    );
    assert_eq!(
        refused(&string(" x "), &col("int", true), &t()).message,
        "컬럼 `c` 의 기본값이 올바르지 않습니다: ' x ' 은 숫자가 아닙니다 (MySQL 1067)"
    );
    assert_eq!(
        refused(&number("-1"), &col("int unsigned", true), &t()).message,
        "컬럼 `c` 의 기본값이 올바르지 않습니다: UNSIGNED 컬럼에 음수 (MySQL 1067)"
    );
}

/// 문자열 컬럼에 쓴 숫자 리터럴은 MySQL 이 수로 읽은 뒤 글자로 바꿔 저장한다 (리뷰 1회차 F3)
#[test]
fn number_literals_in_string_columns() {
    for (value, ty, out) in [
        ("001", "varchar(10)", "'1'"),
        ("-0", "varchar(10)", "'0'"),
        ("-001", "varchar(10)", "'-1'"),
        ("1.50", "varchar(10)", "'1.50'"),
        ("001.50", "varchar(10)", "'1.50'"),
        ("1.", "varchar(10)", "'1'"),
        ("-0.0", "varchar(10)", "'0.0'"),
        ("-0.5", "varchar(10)", "'-0.5'"),
        ("00.00", "varchar(10)", "'0.00'"),
        ("0001.000100", "varchar(20)", "'1.000100'"),
        ("007", "char(10)", "'7'"),
        ("1.0", "char(10)", "'1.0'"),
        ("007", "varbinary(10)", "'7'"),
        (
            "123456789012345678901234567890",
            "varchar(40)",
            "'123456789012345678901234567890'",
        ),
        // 위험(^0+(?=\d) :247): 0 만으로 된 정수부는 마지막 0 하나를 남긴다
        ("000", "varchar(10)", "'0'"),
        ("-000.10", "varchar(10)", "'-0.10'"),
    ] {
        assert_eq!(
            norm(&number(value), &col(ty, true), &t()).as_deref(),
            Some(out),
            "{value} {ty}"
        );
    }
    assert_eq!(
        refused(&number("1e5"), &col("varchar(10)", true), &t()).message,
        format!(
            "컬럼 `c` 의 기본값 1e5 은(는) 문자열 컬럼에 쓸 수 있는 숫자 꼴이 아닙니다 — {RE_EXPORT}"
        )
    );
}

#[test]
fn numbers_for_enum_and_set_are_positions() {
    for (value, ty) in [
        ("1", "enum('2','1')"),
        ("2", "set('2','a')"),
        ("0", "enum('a')"),
        ("1.5", "set('a')"),
    ] {
        let message = refused(&number(value), &col(ty, true), &t()).message;
        assert!(
            message.contains("순번") && message.ends_with(RE_EXPORT),
            "{message}"
        );
    }
}

fn with_collation(ty: &str, collation: &str) -> Column {
    Column {
        charset: collation.split('_').next().map(str::to_owned),
        collation: Some(collation.into()),
        ..col(ty, true)
    }
}

#[test]
fn enum_and_set_members_follow_the_column_collation() {
    for (ty, collation, value, out) in [
        ("enum('a','A')", "utf8mb4_bin", "A", "'A'"),
        ("enum('a','A')", "utf8mb4_bin", "a", "'a'"),
        ("set('a','A')", "utf8mb4_bin", "A", "'A'"),
        ("set('a','A')", "utf8mb4_bin", "A,a", "'a,A'"),
        ("set('a','b')", "utf8mb4_0900_as_cs", "b,a", "'a,b'"),
        ("enum('a','b')", "utf8mb4_bin", "b  ", "'b'"),
        ("enum('a','b')", "utf8mb4_0900_as_ci", "B", "'b'"),
        ("enum('a','b')", "latin1_general_ci", "B  ", "'b'"),
        ("set('x','y')", "utf8mb4_general_ci", "Y,X", "'x,y'"),
        ("enum('i','ı')", "utf8mb4_turkish_ci", "ı", "'ı'"),
        ("enum('i','ı')", "utf8mb4_turkish_ci", "i", "'i'"),
        ("set('i','ı')", "utf8mb4_tr_0900_ai_ci", "ı,i", "'i,ı'"),
        ("enum('남','여')", "utf8mb4_0900_ai_ci", "여", "'여'"),
        ("enum('aa','b')", "utf8mb4_danish_ci", "aa", "'aa'"),
        ("enum('a','A')", "utf8mb4_general_ci", "A", "'a'"),
        ("enum('a','b')", "utf8_general_ci", "B", "'b'"),
        ("enum('x','y')", "euckr_korean_ci", "Y", "'y'"),
        ("enum('x','y')", "latin1_swedish_ci", "Y", "'y'"),
    ] {
        let c = with_collation(ty, collation);
        assert_eq!(
            norm(&string(value), &c, &t()).as_deref(),
            Some(out),
            "{ty} {collation} {value:?}"
        );
    }
    for (ty, collation, value) in [
        ("enum('a','b')", "utf8mb4_bin", "A"),
        ("enum('a','b')", "utf8mb4_0900_as_cs", "B"),
        ("set('a','b')", "latin1_general_cs", "A"),
        ("set('a','b')", "utf8mb4_bin", "a,B"),
    ] {
        let message = refused(&string(value), &with_collation(ty, collation), &t()).message;
        assert!(message.contains("(MySQL 1067)"), "{message}");
    }
    for (ty, collation, value) in [
        ("enum('i','ı')", "utf8mb4_turkish_ci", "I"),
        ("set('i','ı')", "utf8mb4_turkish_ci", "I"),
        ("enum('i','ı')", "utf8mb4_tr_0900_ai_ci", "I"),
        ("enum('i','x')", "utf8mb4_roman_ci", "J"),
        ("enum('aa','b')", "utf8mb4_danish_ci", "AA"),
        ("enum('E','x')", "big5_chinese_ci", "`"),
        ("enum('café','b')", "utf8mb4_0900_ai_ci", "cafe"),
        ("enum('Ä','b')", "utf8mb4_general_ci", "ä"),
        ("enum('é','b')", "utf8mb4_0900_as_cs", "É"),
        ("enum('a','b')", "utf8mb4_0900_ai_ci", "a\u{1}"),
    ] {
        let message = refused(&string(value), &with_collation(ty, collation), &t()).message;
        assert!(
            message.contains(&format!("콜레이션 {collation}")) && message.ends_with(RE_EXPORT),
            "{message}"
        );
    }
    let binary = table("binary", "binary");
    assert_eq!(
        norm(&string("A"), &col("enum('a','A')", true), &binary).as_deref(),
        Some("'A'")
    );
    assert_eq!(
        norm(&string("A,a"), &col("set('a','A')", true), &binary).as_deref(),
        Some("'a,A'")
    );
    assert!(
        refused(&string("A"), &col("enum('a','b')", true), &binary)
            .message
            .contains("(MySQL 1067)")
    );
    assert!(
        refused(
            &string("É"),
            &with_collation("enum('é','b')", "utf8mb4_bin"),
            &t()
        )
        .message
        .contains("(MySQL 1067)")
    );
    assert_eq!(
        norm(&string(""), &col("set('a','b')", true), &t()).as_deref(),
        Some("''")
    );
    assert_eq!(
        refused(&string("a,"), &col("set('a','b')", true), &t()).message,
        "컬럼 `c` 의 기본값이 올바르지 않습니다: '' 은 SET 값이 아닙니다 (MySQL 1067)"
    );
    assert_eq!(
        refused(&string("z  "), &col("enum('a')", true), &t()).message,
        "컬럼 `c` 의 기본값이 올바르지 않습니다: 'z  ' 은 ENUM 값이 아닙니다 (MySQL 1067)"
    );
}

#[test]
fn bit_defaults() {
    for (value, ty) in [
        ("1", "bit(8)"),
        ("0", "bit(1)"),
        ("ab", "bit(16)"),
        ("", "bit(8)"),
        ("b'1'", "bit(8)"),
    ] {
        let message = refused(&string(value), &col(ty, true), &t()).message;
        assert!(
            message.contains("문자열") && message.ends_with(RE_EXPORT),
            "{message}"
        );
    }
    assert_eq!(
        norm(&number("5"), &col("bit(8)", true), &t()).as_deref(),
        Some("b'101'")
    );
    assert_eq!(
        norm(&bit("b'110001'"), &col("bit(8)", true), &t()).as_deref(),
        Some("b'110001'")
    );
    // 위험(BigInt :259): 10진 → 2진은 정확하다 (2^64 를 넘어도)
    assert_eq!(
        norm(&number("18446744073709551617"), &col("bit(64)", true), &t()).as_deref(),
        Some(&*format!("b'1{}1'", "0".repeat(63)))
    );
    assert_eq!(
        norm(&number("0000"), &col("bit(8)", true), &t()).as_deref(),
        Some("b'0'")
    );
    assert_eq!(
        refused(&number("1.5"), &col("bit(8)", true), &t()).message,
        "컬럼 `c` 의 기본값이 올바르지 않습니다: 1.5 (MySQL 1067)"
    );
    assert_eq!(
        refused(&bit("b'1'"), &col("int", true), &t()).message,
        "컬럼 `c` 의 기본값이 올바르지 않습니다: b'1' (MySQL 1067)"
    );
    // b'' 안이 비었거나 짧아도 던지지 않는다 (slice(2, -1))
    assert_eq!(
        norm(&bit("b''"), &col("bit(8)", true), &t()).as_deref(),
        Some("b'0'")
    );
    assert_eq!(
        norm(&bit("b'"), &col("bit(8)", true), &t()).as_deref(),
        Some("b'0'")
    );
}

#[test]
fn current_timestamp_defaults() {
    assert!(
        refused(&now(None), &col("date", true), &t())
            .message
            .contains("1067")
    );
    assert_eq!(
        refused(&now(None), &col("datetime(3)", true), &t()).message,
        "컬럼 `c` 의 기본값 CURRENT_TIMESTAMP 의 소수 초 자릿수가 컬럼(datetime(3))과 다릅니다 (MySQL 1067)"
    );
    assert_eq!(
        norm(&now(Some(0)), &col("datetime", true), &t()).as_deref(),
        Some("CURRENT_TIMESTAMP")
    );
}

mod column;
mod finalize;
