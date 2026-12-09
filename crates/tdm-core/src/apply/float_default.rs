//! apply/float-default.ts: FLOAT·DOUBLE 기본값을 SHOW CREATE 표기로 다시 쓴다 (MySQL 8.0.46·8.4.11 실측, 두 버전이 같다).
//! MySQL 은 값을 이진 부동소수점으로 저장했다가 다시 찍는다 (sql/field.cc val_str, strings/dtoa.cc my_gcvt·my_fcvt):
//! - (M,D) 없음: FLOAT 는 유효숫자 6자리로 반올림하고 DOUBLE 은 가장 짧은 표기로 찍는다. 'f' 표기가 FLOAT 12자·DOUBLE 24자(음수는 한 자 적게)를 넘거나
//!   DOUBLE 의 소수점 위치가 범위 밖이면 지수 표기로 찍는다
//! - (M,D): 소수 D 자리로 0 을 채워 찍는다. 정수부가 M-D 자리를 넘으면 1067 이다. D 자리 밖 숫자는 이진 값의 소수부를 rint 로 반올림해 십진 반올림과 다르다
//!
//! 그대로 다시 쓸 수 있는 꼴만 받고, 나머지는 RE_EXPORT 로 거부한다

use std::sync::LazyLock;

use regex_lite::Regex;

use crate::apply::types::{Refusal, fail};
use crate::error::CoreError;
use crate::js::{number_to_string, regex, to_number};

pub const MAX_SCALE: usize = 30;
const MAX_PRECISION: f64 = 255.0;
/// JS `10 ** -s` (s = 0..=MAX_SCALE). 판정 10 의 예외: wasm32 의 powf 는 s = 5·11·17·20·21·24·29 에서 V8 과 다르다 — V8 은 이 범위에서 리터럴 1e-s 와 같다 (node 로 확인)
const NEG_POW10: [f64; MAX_SCALE + 1] = [
    1e0, 1e-1, 1e-2, 1e-3, 1e-4, 1e-5, 1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11, 1e-12, 1e-13, 1e-14,
    1e-15, 1e-16, 1e-17, 1e-18, 1e-19, 1e-20, 1e-21, 1e-22, 1e-23, 1e-24, 1e-25, 1e-26, 1e-27,
    1e-28, 1e-29, 1e-30,
];

static FIXED: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:float|double)\((\d+),(\d+)\)"));

/// FLOAT·DOUBLE(M,D) 의 크기 한도 (MySQL 8.0.46·8.4.11 실측, 검사 순서도 같다): D 는 30 이하(1425), D 는 M 이하(1427), M 은 1~255(1439).
/// 기본값을 찍기 전에 본다 — (M,D) 기본값은 소수 D 자리로 0 을 채우므로, D 를 묶지 않으면 56자 스크립트가 1,000만 자 기본값을 만든다 (리뷰 1회차 F4)
pub fn assert_float_size(name: &str, precision: f64, scale: f64) -> Result<(), CoreError> {
    let t = format!(
        "{name}({},{})",
        number_to_string(precision),
        number_to_string(scale)
    );
    if scale > MAX_SCALE as f64 {
        return fail(format!(
            "{t} 의 소수 자릿수는 {MAX_SCALE} 이하여야 합니다 (MySQL 1425)"
        ));
    }
    if scale > precision {
        return fail(format!(
            "{t} 은 전체 자릿수가 소수 자릿수 이상이어야 합니다 (MySQL 1427)"
        ));
    }
    if !(1.0..=MAX_PRECISION).contains(&precision) {
        return fail(format!(
            "{t} 의 전체 자릿수는 1~{MAX_PRECISION} 이어야 합니다 (MySQL 1439)"
        ));
    }
    Ok(())
}

/// TS `/^([+-]?)(\d*)(?:\.(\d*))?(?:e([+-]?\d+))?$/i` 의 묶음 (float-default·normalize-mysql 의 DECIMAL_TEXT·DECIMAL_LITERAL). 손으로 읽어 선형이다
pub(crate) struct DecimalParts<'t> {
    pub negative: bool,
    pub int: &'t str,
    pub frac: &'t str,
    /// 지수 (부호 포함, 없으면 None)
    pub exp: Option<&'t str>,
}

pub(crate) fn decimal_parts(text: &str) -> Option<DecimalParts<'_>> {
    let b = text.as_bytes();
    let digits_end = |start: usize| {
        start
            + b.get(start..)
                .unwrap_or_default()
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count()
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let int_end = digits_end(start);
    let mut end = int_end;
    let mut frac = "";
    if b.get(end) == Some(&b'.') {
        let frac_end = digits_end(end + 1);
        frac = text.get(end + 1..frac_end)?;
        end = frac_end;
    }
    let mut exp = None;
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        let exp_end = digits_end(end + 1 + sign);
        if exp_end == end + 1 + sign {
            return None;
        }
        exp = Some(text.get(end + 1..exp_end)?);
        end = exp_end;
    }
    (end == b.len()).then(|| DecimalParts {
        negative: b.first() == Some(&b'-'),
        int: text.get(start..int_end).unwrap_or_default(),
        frac,
        exp,
    })
}

/// 값 = 0.digits × 10^point. digits 는 앞뒤 0 이 없다 ('' 이면 0). point 는 JS 수다 (지수가 크면 ±Infinity)
struct Decimal {
    negative: bool,
    digits: String,
    point: f64,
}

#[derive(PartialEq)]
struct FloatKind {
    name: &'static str,
    /// 그대로 찍히는 유효숫자 자릿수 (FLT_DIG·DBL_DIG)
    digits: usize,
    /// 'f' 표기로 찍는 최대 길이 (my_gcvt 의 폭)
    width: usize,
}

const FLOAT: FloatKind = FloatKind {
    name: "FLOAT",
    digits: 6,
    width: 12,
};
const DOUBLE: FloatKind = FloatKind {
    name: "DOUBLE",
    digits: 15,
    width: 24,
};
/// DOUBLE 은 소수점 위치가 이 범위 밖이면 폭이 남아도 지수 표기다 (my_gcvt 의 MAX_DECPT_FOR_F_FORMAT)
const MIN_POINT: f64 = -14.0;
const MAX_POINT: f64 = 15.0;

/// 숫자 모양은 부른 쪽(numeric_default)이 이미 확인했다 — 맞지 않으면 코드 오류 (TS 는 exec()! 로 던진다)
fn read_decimal(text: &str) -> Result<Decimal, CoreError> {
    let p = decimal_parts(text).ok_or_else(|| {
        CoreError::error(format!(
            "FLOAT·DOUBLE 기본값의 숫자 모양이 아닙니다: {text}"
        ))
    })?;
    let raw = format!("{}{}", p.int, p.frac);
    let digits = raw.trim_start_matches('0').trim_end_matches('0');
    let lead = raw.len() - raw.trim_start_matches('0').len();
    let point = if digits.is_empty() {
        0.0
    } else {
        p.int.len() as f64 + p.exp.map_or(0.0, to_number) - lead as f64
    };
    Ok(Decimal {
        negative: p.negative,
        digits: digits.to_owned(),
        point,
    })
}

/// 'f' 표기 (my_gcvt): '0.000ddd', 'ddd.ddd', 'ddd000'. scale: 소수 자리를 이만큼 0 으로 채운다. 부른 쪽이 point 를 폭 안으로 묶었다
fn plain_text(x: &Decimal, scale: usize) -> String {
    let point = x.point as i64; // 묶인 값이라 그대로다 (as 는 넘치면 끝값으로 맞춘다)
    let len = x.digits.len() as i64;
    let whole = if point <= 0 {
        "0".to_owned()
    } else {
        let kept = x.digits.get(..point.min(len) as usize).unwrap_or_default();
        format!("{kept:0<width$}", width = point as usize)
    };
    let frac = if point < 0 {
        format!("{}{}", "0".repeat(point.unsigned_abs() as usize), x.digits)
    } else {
        x.digits
            .get(point.min(len) as usize..)
            .unwrap_or_default()
            .to_owned()
    };
    let frac = format!("{frac:0<scale$}");
    let sign = if x.negative && !x.digits.is_empty() {
        "-"
    } else {
        ""
    };
    let dot = if frac.is_empty() { "" } else { "." };
    format!("{sign}{whole}{dot}{frac}")
}

/// 'f' 표기의 길이 (부호 제외)
fn plain_length(x: &Decimal) -> f64 {
    let len = x.digits.len() as f64;
    if x.point <= 0.0 {
        len - x.point + 2.0
    } else if x.point < len {
        len + 1.0
    } else {
        x.point
    }
}

/// text 는 numeric_default 가 숫자 모양을 확인하고 공백을 뗀 기본값, column_type 은 정규화한 컬럼 타입 (float·double 로 시작)
pub fn float_default(
    text: &str,
    column_type: &str,
    bad: Refusal,
    re_export: Refusal,
) -> Result<String, CoreError> {
    let kind = if column_type.starts_with("float") {
        &FLOAT
    } else {
        &DOUBLE
    };
    let fixed = FIXED.captures(column_type).map(|m| {
        (
            to_number(m.get(1).map_or("", |g| g.as_str())),
            to_number(m.get(2).map_or("", |g| g.as_str())),
        )
    });
    if let Some((precision, scale)) = fixed {
        assert_float_size(kind.name, precision, scale)?; // 기준 덤프의 컬럼 타입도 본다 (ALTER COLUMN … SET DEFAULT)
    }
    let x = read_decimal(text)?;
    match fixed {
        Some((precision, scale)) => fixed_default(&x, text, kind, precision, scale, bad, re_export),
        None => plain_default(&x, text, kind, re_export),
    }
}

fn plain_default(
    x: &Decimal,
    text: &str,
    kind: &FloatKind,
    re_export: Refusal,
) -> Result<String, CoreError> {
    if x.digits.is_empty() && x.negative {
        return Err(re_export(&format!(
            "{text} 은(는) MySQL 이 쓴 꼴에 따라 '-0' 이나 '0' 으로 저장합니다"
        )));
    }
    if x.digits.len() > kind.digits {
        return Err(re_export(&format!(
            "{text} 은(는) 유효숫자가 {}자리를 넘어 MySQL 이 {} 정밀도로 반올림해 저장합니다",
            kind.digits, kind.name
        )));
    }
    let width = (kind.width - usize::from(x.negative)) as f64;
    let len = x.digits.len() as f64;
    let exponent = plain_length(x) > width
        || (*kind == DOUBLE && (x.point < MIN_POINT || (x.point > MAX_POINT && len <= x.point)));
    if exponent {
        return Err(re_export(&format!(
            "{text} 은(는) MySQL 이 지수 표기(1e15 꼴)로 다시 써서 저장합니다"
        )));
    }
    Ok(plain_text(x, 0))
}

fn fixed_default(
    x: &Decimal,
    text: &str,
    kind: &FloatKind,
    precision: f64,
    scale: f64,
    bad: Refusal,
    re_export: Refusal,
) -> Result<String, CoreError> {
    let name = format!(
        "{}({},{})",
        kind.name,
        number_to_string(precision),
        number_to_string(scale)
    );
    let digits = scale as usize; // assert_float_size 가 0..=MAX_SCALE 로 묶었다
    if x.digits.is_empty() {
        return Ok(plain_text(x, digits));
    }
    if x.point.max(0.0) > precision - scale {
        return Err(bad(&format!("{name} 의 범위를 넘습니다")));
    }
    if x.digits.len() as f64 - x.point > scale {
        return Err(re_export(&format!(
            "{text} 은(는) 소수 {}자리 밖 숫자를 MySQL 이 이진 값으로 반올림해 저장합니다",
            number_to_string(scale)
        )));
    }
    // FLOAT 는 float 로 바꾼 값의 오차가 마지막 자리 단위의 1/4 이하일 때만 소수 D 자리로 찍은 값이 그대로다. DOUBLE 은 찍는 자릿수가 15 이하면 된다
    let value = to_number(text);
    let exact = if *kind == FLOAT {
        let unit = NEG_POW10.get(digits).copied().unwrap_or(0.0);
        (f64::from(value as f32) - value).abs() <= 0.25 * unit // TS Math.fround (f64 → f32 는 가장 가까운 값, 넘치면 Infinity)
    } else {
        x.point + scale <= DOUBLE.digits as f64
    };
    if exact {
        Ok(plain_text(x, digits))
    } else {
        Err(re_export(&format!(
            "{text} 은(는) MySQL 이 {name} 정밀도로 반올림해 저장합니다"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::normalize_mysql::normalize_default;
    use crate::apply::normalize_mysql::test_support::{column, refusal};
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

    /// 판정 10 의 예외: wasm32 의 powf 는 s = 5·11·17·20·21·24·29 에서 JS `10 ** -s` 와 다르다. 표는 리터럴 1e-s 와 같아야 한다
    #[test]
    fn negative_powers_of_ten_are_the_correctly_rounded_literals() {
        for (s, value) in NEG_POW10.iter().enumerate() {
            assert_eq!(*value, format!("1e-{s}").parse::<f64>().unwrap(), "1e-{s}");
        }
        assert_eq!(NEG_POW10.len(), MAX_SCALE + 1);
    }

    #[test]
    fn plain_float_and_double() {
        for (t, spec, out) in [
            ("float", num("0"), "0"),
            ("float", num("1.5"), "1.5"),
            ("float", str_("1.50"), "1.5"),
            ("float", num("1.0"), "1"),
            ("float", num("123456"), "123456"),
            ("float", num("1000000"), "1000000"),
            ("float", num("0.000001"), "0.000001"),
            ("float", num("-2.5"), "-2.5"),
            ("float", num("99999.9"), "99999.9"),
            ("float", num("100000000000"), "100000000000"),
            ("float", num("-10000000000"), "-10000000000"),
            ("float", num("0.0000000001"), "0.0000000001"),
            ("float", num("0.000123456"), "0.000123456"),
            ("float", num("1234560000"), "1234560000"),
            ("float", str_("1e2"), "100"),
            ("float unsigned", num("1.5"), "1.5"),
            ("double", num("0"), "0"),
            ("double", num("3.14159265"), "3.14159265"),
            ("double", num("1234567"), "1234567"),
            ("double", num("1e14"), "100000000000000"),
            ("double", num("999999999999999"), "999999999999999"),
            ("double", num("0.00001"), "0.00001"),
            ("double", num("1e-15"), "0.000000000000001"),
            (
                "double",
                num("0.0000000000001234567891"),
                "0.0000000000001234567891",
            ),
            (
                "double",
                num("-0.000000000000123456789"),
                "-0.000000000000123456789",
            ),
            ("double", num("1234567890.12345"), "1234567890.12345"),
            ("double", num("-123456789012345"), "-123456789012345"),
            ("double", str_("1.50"), "1.5"),
            ("double", num("0.1e1"), "1"),
        ] {
            assert_eq!(norm(&spec, t), format!("'{out}'"), "{t} {spec:?}");
        }
    }

    /// 주석은 MySQL 이 찍는 값
    #[test]
    fn plain_values_mysql_rewrites_end_with_re_export() {
        for (t, value) in [
            ("float", "3.14159265"),                  // '3.14159'
            ("float", "1234567"),                     // '1234570'
            ("float", "16777217"),                    // '16777200'
            ("float", "1e15"),                        // '1e15'
            ("float", "1e17"),                        // '1e17'
            ("float", "1000000000000"),               // '1e12'
            ("float", "-100000000000"),               // '-1e11'
            ("float", "-0.0000000001"),               // '-1e-10'
            ("float", "0.000000000000001"),           // '1e-15'
            ("double", "1e15"),                       // '1e15'
            ("double", "1500000000000000"),           // '1.5e15'
            ("double", "1e17"),                       // '1e17'
            ("double", "1e20"),                       // '1e20'
            ("double", "0.0000000000000001"),         // '1e-16'
            ("double", "0.00000000000012345678912"),  // '1.2345678912e-13'
            ("double", "-0.0000000000001234567891"),  // '-1.234567891e-13'
            ("double", "0.000000000012345678901234"), // '1.2345678901234e-11'
            ("double", "3.1415926535897932"),         // '3.141592653589793'
        ] {
            let message = refusal(&num(value), t);
            assert!(message.ends_with(RE_EXPORT), "{t} {value}: {message}");
        }
    }

    #[test]
    fn negative_zero_shapes_are_refused() {
        for spec in [str_("-0"), str_("-0.0"), num("-0.0")] {
            for t in ["float", "double"] {
                assert!(refusal(&spec, t).ends_with(RE_EXPORT), "{t} {spec:?}");
            }
        }
        assert_eq!(
            refusal(&str_("-0"), "float"),
            format!(
                "컬럼 `c` 의 기본값 -0 은(는) MySQL 이 쓴 꼴에 따라 '-0' 이나 '0' 으로 저장합니다 — {RE_EXPORT}"
            )
        );
    }

    #[test]
    fn fixed_float_and_double() {
        for (t, spec, out) in [
            ("float(7,3)", num("0"), "0.000"),
            ("float(7,3)", num("1.5"), "1.500"),
            ("float(7,3)", num("-1.5"), "-1.500"),
            ("float(7,3)", num("1234.5"), "1234.500"),
            ("float(7,0)", num("12"), "12"),
            ("float(10,2)", num("10000"), "10000.00"),
            ("float(10,2)", num("12345.67"), "12345.67"),
            ("float(10,2)", num("123456.78"), "123456.78"),
            ("float(12,4)", num("0.0001"), "0.0001"),
            (
                "float(255,30)",
                num("1.5"),
                "1.500000000000000000000000000000",
            ),
            ("float(7,3) unsigned", num("1.5"), "1.500"),
            ("double(10,2)", num("0"), "0.00"),
            ("double(10,2)", num("1.5"), "1.50"),
            ("double(10,2)", num("1234567"), "1234567.00"),
            ("double(10,2)", num("12345678.9"), "12345678.90"),
            ("double(10,2)", num("99999999.99"), "99999999.99"),
            ("double(10,2)", num("-99999999.99"), "-99999999.99"),
            ("double(10,2)", str_("0.00"), "0.00"),
            ("double(10,2)", num("-0.0"), "0.00"),
            ("double(10,2)", str_("-0"), "0.00"),
            ("double(10,2)", num("1e2"), "100.00"),
            ("double(10,2)", str_("1e2"), "100.00"),
            ("double(20,10)", num("0.1"), "0.1000000000"),
            ("double(20,4)", num("12345678901.2345"), "12345678901.2345"),
            ("double(5,5)", num("0.5"), "0.50000"),
            ("double(10,0)", num("12"), "12"),
            ("double(10,2) unsigned", num("1.5"), "1.50"),
        ] {
            assert_eq!(norm(&spec, t), format!("'{out}'"), "{t} {spec:?}");
        }
    }

    #[test]
    fn fixed_integer_part_over_m_minus_d_is_1067() {
        for (t, value) in [
            ("float(7,3)", "1234567"),
            ("double(10,2)", "123456789"),
            ("double(10,2)", "100000000"),
            ("double(10,2)", "-100000000"),
            ("double(10,2)", "1e15"),
            ("double(5,5)", "1"),
        ] {
            assert!(
                refusal(&num(value), t).contains("(MySQL 1067)"),
                "{t} {value}"
            );
        }
        assert_eq!(
            refusal(&num("1"), "double(5,5)"),
            "컬럼 `c` 의 기본값이 올바르지 않습니다: DOUBLE(5,5) 의 범위를 넘습니다 (MySQL 1067)"
        );
    }

    /// 주석은 MySQL 이 찍는 값 (이진 값의 소수부를 rint 로 반올림한다)
    #[test]
    fn fixed_values_mysql_rounds_end_with_re_export() {
        for (t, value) in [
            ("float(7,3)", "3.14159265"),           // '3.142'
            ("float(7,3)", "1.2345"),               // '1.234'
            ("double(10,2)", "3.14159265"),         // '3.14'
            ("double(10,2)", "1.005"),              // '1.00'
            ("double(10,2)", "2.675"),              // '2.67'
            ("double(10,0)", "1.5"),                // '1'
            ("double(10,2)", "-0.001"),             // '0.00'
            ("double(10,2)", "99999999.991"),       // '99999999.99'
            ("float(10,2)", "1234567.89"),          // '1234567.88' — FLOAT 정밀도 (fround)
            ("float(12,4)", "1234.5678"),           // '1234.5677'
            ("double(20,4)", "1234567890123.4567"), // '1234567890123.4568'
        ] {
            let message = refusal(&num(value), t);
            assert!(message.ends_with(RE_EXPORT), "{t} {value}: {message}");
        }
        assert_eq!(
            refusal(&num("1234567.89"), "float(10,2)"),
            format!(
                "컬럼 `c` 의 기본값 1234567.89 은(는) MySQL 이 FLOAT(10,2) 정밀도로 반올림해 저장합니다 — {RE_EXPORT}"
            )
        );
    }

    /// (M,D) 기본값은 소수 D 자리로 0 을 채우므로 한도를 먼저 본다 (리뷰 1회차 F4)
    #[test]
    fn size_limits_are_checked_before_printing() {
        for (t, errno) in [
            ("double(255,10000000)", "1425"),
            ("double(10,31)", "1425"),
            ("float(5,10)", "1427"),
            ("double(0,0)", "1439"),
            ("double(256,2)", "1439"),
        ] {
            let started = Instant::now();
            assert!(
                refusal(&num("0"), t).contains(&format!("(MySQL {errno})")),
                "{t}"
            );
            assert!(started.elapsed().as_millis() < 50, "{t}");
        }
        let size = |p: f64, s: f64| assert_float_size("DOUBLE", p, s).err().map(|e| e.message);
        assert_eq!(size(255.0, 30.0), None);
        assert_eq!(
            size(10.0, 31.0).as_deref(),
            Some("DOUBLE(10,31) 의 소수 자릿수는 30 이하여야 합니다 (MySQL 1425)")
        );
        assert_eq!(
            size(5.0, 10.0).as_deref(),
            Some("DOUBLE(5,10) 은 전체 자릿수가 소수 자릿수 이상이어야 합니다 (MySQL 1427)")
        );
        assert_eq!(
            size(0.0, 0.0).as_deref(),
            Some("DOUBLE(0,0) 의 전체 자릿수는 1~255 이어야 합니다 (MySQL 1439)")
        );
        assert_eq!(
            size(1e25, 1.0).as_deref(),
            Some("DOUBLE(1e+25,1) 의 전체 자릿수는 1~255 이어야 합니다 (MySQL 1439)")
        );
    }

    #[test]
    fn long_numbers_are_linear() {
        let started = Instant::now();
        let zeros = "0".repeat(200_000);
        assert!(refusal(&num(&format!("1{zeros}1{zeros}1")), "double").ends_with(RE_EXPORT));
        assert!(refusal(&num(&format!("0.{zeros}1{zeros}1")), "double(10,2)").ends_with(RE_EXPORT));
        assert_eq!(norm(&num(&format!("1.{zeros}")), "double(10,2)"), "'1.00'");
        assert!(refusal(&num("1e999999999999"), "float").contains(RE_EXPORT));
        // 위험: 지수가 f64 를 넘어도 (Number 는 Infinity) 지수 표기로 거부한다
        assert!(refusal(&num(&format!("1e{}", "9".repeat(400))), "double").ends_with(RE_EXPORT));
        assert!(refusal(&num(&format!("1e-{}", "9".repeat(400))), "double").ends_with(RE_EXPORT));
        assert!(started.elapsed().as_millis() < 1000);
    }
}
