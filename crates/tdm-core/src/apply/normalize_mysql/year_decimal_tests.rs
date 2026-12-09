//! year-decimal-default.test.ts 를 옮긴 것과 BigInt·JSON.stringify 위험 테스트 (:290·:321-322)
use super::normalize_default;
use super::test_support::{column, refusal};
use crate::apply::types::{DefaultSpec, MYSQL_DEFAULTS, RE_EXPORT};
use std::time::Instant;

fn num(v: &str) -> DefaultSpec {
    DefaultSpec::Number(v.into())
}

fn str_(v: &str) -> DefaultSpec {
    DefaultSpec::String(v.into())
}

fn norm(spec: &DefaultSpec, t: &str) -> String {
    normalize_default(spec, &column(t, true), &MYSQL_DEFAULTS)
        .unwrap_or_else(|e| panic!("{t} {spec:?}: {}", e.message))
        .unwrap_or_default()
}

#[test]
fn four_digit_years_stay() {
    for (spec, out) in [
        (num("2020"), "'2020'"),
        (str_("2020"), "'2020'"),
        (num("1901"), "'1901'"),
        (num("2155"), "'2155'"),
        (num("0000"), "'0000'"),
        (str_("0000"), "'0000'"),
    ] {
        assert_eq!(norm(&spec, "year"), out, "{spec:?}");
    }
}

#[test]
fn one_or_two_digit_years_are_refused_with_re_export() {
    for v in [
        "0", "1", "20", "69", "70", "99", "00", "01", "0001", "0070", "0099",
    ] {
        for spec in [num(v), str_(v)] {
            let message = refusal(&spec, "year");
            assert!(message.ends_with(RE_EXPORT), "{message}");
            assert!(message.contains("YEAR"), "{message}");
        }
    }
    // JSON.stringify 로 감싼다
    assert_eq!(
        refusal(&num("20"), "year"),
        format!(
            "컬럼 `c` 의 기본값 \"20\" 은(는) MySQL 이 세기를 붙여 바꿔 저장합니다 (YEAR 는 네 자리 연도로 쓰세요) — {RE_EXPORT}"
        )
    );
}

#[test]
fn years_out_of_range_are_1067() {
    for v in ["1900", "2156", "9999", "100", "123", "0100", "12345"] {
        assert!(refusal(&num(v), "year").contains("(MySQL 1067)"), "{v}");
        assert!(refusal(&str_(v), "year").contains("(MySQL 1067)"), "{v}");
    }
    assert_eq!(
        refusal(&num("1900"), "year"),
        "컬럼 `c` 의 기본값이 올바르지 않습니다: YEAR 는 1901~2155 와 0000 만 받습니다 (MySQL 1067)"
    );
}

#[test]
fn numeric_shapes_mysql_rewrites_are_refused() {
    for v in ["+2020", " 2020", "2020.5", "-1"] {
        let message = refusal(&str_(v), "year");
        assert!(message.ends_with(RE_EXPORT), "{message}");
    }
    // 위험(JSON.stringify :290): JS \s 와 같은 공백을 떼고 보며, 따옴표·제어 문자·U+2028 은 JSON 표기 그대로 남는다
    assert_eq!(
        refusal(&str_("\u{3000}2020\t"), "year"),
        format!(
            "컬럼 `c` 의 기본값 \"\u{3000}2020\\t\" 은(는) MySQL 이 값을 다시 써서 저장합니다 (YEAR 는 네 자리 연도로 쓰세요) — {RE_EXPORT}"
        )
    );
    assert!(refusal(&str_("\u{FEFF}2020"), "year").ends_with(RE_EXPORT));
    // U+0085 는 JS 공백이 아니다
    assert!(refusal(&str_("\u{85}2020"), "year").contains("(MySQL 1067)"));
    assert_eq!(
        refusal(&str_("1\"\u{2028}"), "year"),
        "컬럼 `c` 의 기본값이 올바르지 않습니다: '1\"\u{2028}' 은 YEAR 값이 아닙니다 (MySQL 1067)"
    );
}

#[test]
fn non_numbers_are_1067() {
    for v in ["abc", "", "2020x", "２０２０"] {
        assert!(refusal(&str_(v), "year").contains("(MySQL 1067)"), "{v:?}");
    }
    // TRUE 는 한 자리 숫자 1 이다
    assert!(refusal(&num("1"), "year").ends_with(RE_EXPORT));
}

#[test]
fn decimals_are_exact() {
    for (spec, t, out) in [
        (num("0"), "decimal(12,4)", "'0.0000'"),
        (num("1.5"), "decimal(10,2)", "'1.50'"),
        (
            num("12345678901234567.89"),
            "decimal(20,2)",
            "'12345678901234567.89'",
        ),
        (
            num("12345678901234567890.1234567890"),
            "decimal(30,10)",
            "'12345678901234567890.1234567890'",
        ),
        (
            num("12345678901234567890123456789012345.123456789012345678901234567890"),
            "decimal(65,30)",
            "'12345678901234567890123456789012345.123456789012345678901234567890'",
        ),
        (
            num("99999999999999999999"),
            "decimal(20,0)",
            "'99999999999999999999'",
        ),
        (num("0"), "decimal(38,18)", "'0.000000000000000000'"),
        (num("0.1"), "decimal(38,18)", "'0.100000000000000000'"),
        (num(".5"), "decimal(10,2)", "'0.50'"),
        (num("1."), "decimal(10,2)", "'1.00'"),
        (num("007.50"), "decimal(10,2)", "'7.50'"),
        (num("+5"), "decimal(10,2)", "'5.00'"),
        (num("-3.5"), "decimal(10,1)", "'-3.5'"),
        (str_("12"), "decimal(10,2)", "'12.00'"),
        (str_(" 7 "), "decimal(10,2)", "'7.00'"),
        (num("5"), "decimal(10,2) unsigned", "'5.00'"),
        (num("0.000"), "decimal(10,2)", "'0.00'"),
    ] {
        assert_eq!(norm(&spec, t), out, "{spec:?} {t}");
    }
}

#[test]
fn decimals_round_half_away_from_zero() {
    for (spec, t, out) in [
        (num("1.236"), "decimal(10,2)", "'1.24'"),
        (num("1.234"), "decimal(10,2)", "'1.23'"),
        (num("1.005"), "decimal(10,2)", "'1.01'"),
        (num("-0.005"), "decimal(10,2)", "'-0.01'"),
        (num("-0.001"), "decimal(10,2)", "'0.00'"),
        (num("2.5"), "decimal(10,0)", "'3'"),
        (num("-2.5"), "decimal(10,0)", "'-3'"),
        (num("999.4"), "decimal(3,0)", "'999'"),
        (str_("1.236"), "decimal(10,2)", "'1.24'"),
        // 위험(BigInt :321): 올림이 자릿수를 늘려도 정확하다
        (num("9.995"), "decimal(4,2)", "'10.00'"),
        (num("0.995"), "decimal(3,2)", "'1.00'"),
        (num("-9.5"), "decimal(2,0)", "'-10'"),
    ] {
        assert_eq!(norm(&spec, t), out, "{spec:?} {t}");
    }
    // 올림으로 65자리를 넘으면 반올림한 뒤에 1067 이다 (:322)
    let nines = format!("{}.{}5", "9".repeat(35), "9".repeat(30));
    assert!(refusal(&num(&nines), "decimal(65,30)").contains("(MySQL 1067)"));
    let fits = format!("{}.{}4", "9".repeat(35), "9".repeat(30));
    assert_eq!(
        norm(&num(&fits), "decimal(65,30)"),
        format!("'{}.{}'", "9".repeat(35), "9".repeat(30))
    );
}

#[test]
fn exponent_notation() {
    for (spec, t, out) in [
        (num("1e2"), "decimal(10,2)", "'100.00'"),
        (num("1.5e0"), "decimal(10,2)", "'1.50'"),
        (num("0e0"), "decimal(10,2)", "'0.00'"),
        (num("1e21"), "decimal(25,2)", "'1000000000000000000000.00'"),
        (str_("1e2"), "decimal(10,2)", "'100.00'"),
        (num("25e-1"), "decimal(10,1)", "'2.5'"),
        (num("1E-2"), "decimal(10,2)", "'0.01'"),
        (num("-5e-3"), "decimal(10,2)", "'-0.01'"),
    ] {
        assert_eq!(norm(&spec, t), out, "{spec:?} {t}");
    }
}

#[test]
fn overflow_is_1067() {
    for (spec, t) in [
        (num("1234.5"), "decimal(5,2)"),
        (num("1000"), "decimal(3,0)"),
        (num("999.5"), "decimal(3,0)"),
        (num("99999999.995"), "decimal(10,2)"),
        (num("1e18"), "decimal(20,2)"),
    ] {
        assert!(refusal(&spec, t).contains("(MySQL 1067)"), "{spec:?} {t}");
    }
    assert_eq!(
        refusal(&num("1000"), "decimal(3,0)"),
        "컬럼 `c` 의 기본값이 올바르지 않습니다: DECIMAL(3,0) 의 범위를 넘습니다 (MySQL 1067)"
    );
}

#[test]
fn long_mantissas_and_huge_exponents_go_through_double_in_mysql() {
    let message = refusal(&num("1.23456789012345678e5"), "decimal(20,2)");
    assert!(message.ends_with(RE_EXPORT), "{message}");
    assert_eq!(
        message,
        format!(
            "컬럼 `c` 의 기본값 1.23456789012345678e5 의 지수 표기는 MySQL 이 DOUBLE 을 거쳐 바꿔 가수 15자리·지수 70 이하만 받습니다 — {RE_EXPORT}"
        )
    );
    assert!(refusal(&num("1e200"), "decimal(20,2)").ends_with(RE_EXPORT));
    assert!(refusal(&num("1e-200"), "decimal(20,2)").ends_with(RE_EXPORT));
    // 가수의 앞 0 은 세지 않는다
    assert_eq!(
        norm(&num("0000000000000000001e2"), "decimal(10,2)"),
        "'100.00'"
    );
}

#[test]
fn unsupported_precisions_are_refused() {
    assert!(refusal(&num("1"), "decimal(70,2)").contains("(MySQL 1426)"));
    assert!(refusal(&num("1"), "decimal(10,31)").contains("(MySQL 1425)"));
    assert!(refusal(&num("1"), "decimal(5,10)").contains("(MySQL 1427)"));
    assert_eq!(
        refusal(&num("1"), "decimal(070,2)"),
        "DECIMAL 의 전체 자릿수는 65 이하여야 합니다: 70 (MySQL 1426)"
    );
}

#[test]
fn long_numbers_stay_linear() {
    let started = Instant::now();
    assert!(refusal(&num(&"9".repeat(200_000)), "decimal(10,2)").contains("(MySQL 1067)"));
    assert_eq!(
        norm(&num(&format!("0.{}", "1".repeat(200_000))), "decimal(10,2)"),
        "'0.11'"
    );
    assert!(started.elapsed().as_millis() < 1000);
}

#[test]
fn float_and_double_stay() {
    assert_eq!(norm(&num("1.5"), "double"), "'1.5'");
    assert_eq!(norm(&str_("1e2"), "double"), "'100'");
}
