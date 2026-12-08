//! normalize-mysql.ts 의 기본값 규칙 (normalizeDefault 와 그 도우미): 사람이 쓴 DEFAULT 를 SHOW CREATE 가 찍는 원문으로 맞춘다
use std::collections::HashSet;
use std::sync::LazyLock;

use regex_lite::Regex;

use super::{
    ER_INVALID_DEFAULT, TableCharset, base_type, bigint, effective_collation, enum_members, fsp_of,
    is_blob_type, is_int_type, is_no_literal_default, is_numeric, now_text, trim_trailing_spaces,
};
use crate::apply::enum_member::member_finder;
use crate::apply::float_default::{decimal_parts, float_default};
use crate::apply::temporal_default::{
    TemporalResult, TemporalType, temporal_default, temporal_type,
};
use crate::apply::types::{DefaultSpec, RE_EXPORT, fail};
use crate::error::CoreError;
use crate::js::{
    js_trim, number_to_string, quote_json_string, regex, to_number, utf16_len, utf16_slice,
};
use crate::lexer::quote_string;
use crate::model::Column;

/// 기본값 원문 (SHOW CREATE 표기): 숫자도 따옴표로 감싸고 타입 자릿수에 맞춘다. ENUM·SET 멤버는 컬럼의 실제 콜레이션으로 찾는다 (table: 컬럼이 든 테이블의 기본 문자셋).
/// None: 저장되는 기본값이 없다 — TEXT·BLOB 계열에 명시한 DEFAULT NULL 은 SHOW CREATE 에 보이지 않는다 (JSON·GEOMETRY 는 'NULL')
pub fn normalize_default(
    spec: &DefaultSpec,
    col: &Column,
    table: &TableCharset,
) -> Result<Option<String>, CoreError> {
    let base = base_type(&col.r#type);
    let bad = |why: &str| {
        CoreError::apply_failure(format!(
            "컬럼 `{}` 의 기본값이 올바르지 않습니다: {why} (MySQL 1067)",
            col.name
        ))
    };
    let re_export = |why: &str| {
        CoreError::apply_failure(format!("컬럼 `{}` 의 기본값 {why} — {RE_EXPORT}", col.name))
    };
    let value = match spec {
        DefaultSpec::Null if !col.nullable => return Err(bad("NOT NULL 컬럼에 NULL")),
        DefaultSpec::Null => return Ok((!is_blob_type(base)).then(|| "NULL".into())),
        _ if is_no_literal_default(base) => {
            return fail(format!(
                "{} 컬럼에는 리터럴 기본값을 쓸 수 없습니다 (MySQL 1101)",
                base.to_uppercase()
            ));
        }
        DefaultSpec::Now(now) => {
            return now_text(
                &col.r#type,
                now,
                &format!("컬럼 `{}` 의 기본값", col.name),
                ER_INVALID_DEFAULT,
            )
            .map(Some);
        }
        _ if base == "bit" => return bit_default(spec, &bad, &re_export).map(Some),
        DefaultSpec::Bit(v) => return Err(bad(v)),
        DefaultSpec::String(v) | DefaultSpec::Number(v) => v,
    };
    if let Some(t) = temporal_type(base) {
        return temporal_text(spec, col, t, &bad).map(Some);
    }
    if base == "year" {
        return Ok(Some(quote_string(&year_default(value, &bad, &re_export)?)));
    }
    if is_numeric(base) {
        return Ok(Some(quote_string(&numeric_default(
            value,
            &col.r#type,
            &bad,
            &re_export,
        )?)));
    }
    let is_number = matches!(spec, DefaultSpec::Number(_));
    // ENUM·SET 에 쓴 숫자는 값이 아니라 순번·비트다 (8.0.46·8.4.11 실측: ENUM('2','1') DEFAULT 1 → '2', SET('2','a') DEFAULT 2 → 'a')
    if (base == "enum" || base == "set") && is_number {
        return Err(re_export(&format!(
            "{value} 은(는) 숫자라 MySQL 이 값이 아니라 순번·비트로 읽습니다 (값을 따옴표로 감싸 쓰세요)"
        )));
    }
    if base == "enum" {
        let members = enum_members(&col.r#type)?;
        let collation = effective_collation(col, table)?;
        let find = member_finder(&members, &collation, &re_export);
        let member = find(trim_trailing_spaces(value))?
            .ok_or_else(|| bad(&format!("'{value}' 은 ENUM 값이 아닙니다")))?;
        return Ok(Some(quote_string(member)));
    }
    if base == "set" {
        return Ok(Some(quote_string(&set_default(
            value, col, table, &bad, &re_export,
        )?)));
    }
    let text = if is_number {
        number_text(value).ok_or_else(|| {
            re_export(&format!(
                "{value} 은(는) 문자열 컬럼에 쓸 수 있는 숫자 꼴이 아닙니다"
            ))
        })?
    } else {
        value.clone()
    };
    // CHAR 는 끝 공백을 떼고 찍는다 (8.0.46·8.4.11 실측: 'ab  ' → 'ab', ' ' → '')
    Ok(Some(quote_string(if base == "char" {
        trim_trailing_spaces(&text)
    } else {
        &text
    })))
}

/// 문자열 컬럼에 쓴 숫자 리터럴: MySQL 은 수로 읽은 뒤 글자로 바꿔 저장한다 (001 → '1', 001.50 → '1.50', 1. → '1', -0 → '0', -0.0 → '0.0', -001 → '-1').
/// 정수부 앞 0 을 떼되 마지막 0 하나는 남기고 (TS `^0+(?=\d)`), 소수부는 쓴 그대로 두며 (빈 소수부는 점까지 뗀다), 값이 0 이면 부호를 뗀다. [-]정수[.소수] 꼴이 아니면 None
fn number_text(value: &str) -> Option<String> {
    let (negative, rest) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    let (whole, frac) = rest.split_once('.').unwrap_or((rest, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(frac) {
        return None;
    }
    let kept = &whole[whole.len() - whole.trim_start_matches('0').len().max(1)..];
    let text = if frac.is_empty() {
        kept.to_owned()
    } else {
        format!("{kept}.{frac}")
    };
    let nonzero = whole.bytes().chain(frac.bytes()).any(|b| b != b'0');
    Some(if negative && nonzero {
        format!("-{text}")
    } else {
        text
    })
}

/// BIT 기본값: MySQL 은 앞쪽 0 을 떼고 찍는다 (b'00000101' → b'101', b'00000000' → b'0')
fn bit_text(digits: &str) -> String {
    let kept = digits.trim_start_matches('0');
    format!("b'{}'", if kept.is_empty() { "0" } else { kept })
}

/// BIT 기본값은 b'…' 와 0 이상의 정수만 받는다. 문자열은 MySQL 이 글자의 바이트로 저장하므로 재현하지 않고 받지 않는다 (리뷰 2회차 M-5)
fn bit_default(
    spec: &DefaultSpec,
    bad: &dyn Fn(&str) -> CoreError,
    re_export: &dyn Fn(&str) -> CoreError,
) -> Result<String, CoreError> {
    match spec {
        // TS `value.slice(2, -1)`
        DefaultSpec::Bit(v) => Ok(bit_text(&utf16_slice(v, 2, utf16_len(v).saturating_sub(1)))),
        DefaultSpec::String(v) => Err(re_export(&format!(
            "'{v}' 은(는) 문자열이라 MySQL 이 BIT 에 글자의 바이트로 저장합니다 (숫자나 b'…' 로 쓰세요)"
        ))),
        DefaultSpec::Number(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => {
            Ok(bit_text(&bigint::to_binary(v)))
        }
        DefaultSpec::Number(v) => Err(bad(v)),
        DefaultSpec::Null | DefaultSpec::Now(_) => Err(CoreError::error("BIT 기본값이 아닙니다")),
    }
}

/// 날짜·시간 컬럼의 문자열 기본값: MySQL 이 다시 쓰는 꼴로 맞춘다 (temporal-default). 숫자 리터럴(20200101)과 표준이 아닌 꼴은 1차에서 받지 않는다
fn temporal_text(
    spec: &DefaultSpec,
    col: &Column,
    t: TemporalType,
    bad: &dyn Fn(&str) -> CoreError,
) -> Result<String, CoreError> {
    let result = match spec {
        DefaultSpec::String(v) => temporal_default(t, fsp_of(&col.r#type), v),
        _ => TemporalResult::Unsupported,
    };
    let shape = match t {
        TemporalType::Date => "YYYY-MM-DD",
        TemporalType::Datetime | TemporalType::Timestamp => "YYYY-MM-DD HH:MM:SS",
        TemporalType::Time => "HH:MM:SS",
    };
    match result {
        TemporalResult::Value(v) => Ok(quote_string(&v)),
        TemporalResult::Invalid(why) => Err(bad(&why)),
        TemporalResult::Unsupported => fail(format!(
            "컬럼 `{}` 의 {} 기본값은 '{shape}' 꼴의 문자열로만 쓸 수 있습니다 (MySQL 이 값을 다시 써서 저장합니다) — {RE_EXPORT}",
            col.name,
            t.name().to_uppercase()
        )),
    }
}

/// TS NUMERIC_LITERAL `/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i`: 정수부나 소수부에 숫자가 하나는 있다 (손으로 읽어 선형이다)
fn is_numeric_literal(t: &str) -> bool {
    decimal_parts(t).is_some_and(|p| !p.int.is_empty() || !p.frac.is_empty())
}

/// TS `/^[+-]?\d+$/`
fn is_integer_literal(t: &str) -> bool {
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// ponytail: 정수 범위(MySQL 1067)는 검사하지 않는다 — 필요해지면 타입별 범위표를 둔다. FLOAT·DOUBLE 은 MySQL 이 다시 쓰는 꼴을 float_default 가 맞춘다
fn numeric_default(
    text: &str,
    column_type: &str,
    bad: &dyn Fn(&str) -> CoreError,
    re_export: &dyn Fn(&str) -> CoreError,
) -> Result<String, CoreError> {
    let t = js_trim(text);
    if !is_numeric_literal(t) {
        return Err(bad(&format!("'{text}' 은 숫자가 아닙니다")));
    }
    let base = base_type(column_type);
    if column_type.ends_with(" unsigned") && t.starts_with('-') && to_number(t) != 0.0 {
        return Err(bad("UNSIGNED 컬럼에 음수"));
    }
    if is_int_type(base) {
        return if is_integer_literal(t) {
            Ok(bigint::integer_text(t))
        } else {
            Err(bad(&format!("정수 컬럼에 '{text}'")))
        };
    }
    if base == "decimal" {
        return decimal_default(t, column_type, bad, re_export);
    }
    float_default(t, column_type, bad, re_export)
}

/// TS `/^[+-]?\d+(?:\.\d+)?$/`
fn is_year_number_shape(t: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rest = t.strip_prefix(['+', '-']).unwrap_or(t);
    match rest.split_once('.') {
        Some((whole, frac)) => digits(whole) && digits(frac),
        None => digits(rest),
    }
}

/// YEAR 기본값 (MySQL 8.0.46·8.4.11 실측): 네 자리 연도(1901~2155)와 0000 만 그대로 저장한다. 한두 자리는 MySQL 이 세기를 붙여 바꾸고,
/// '+2020'·'2020.5'·' 2020' 같은 숫자 꼴도 값을 다시 써서 저장하므로 재현하지 않는다
fn year_default(
    text: &str,
    bad: &dyn Fn(&str) -> CoreError,
    re_export: &dyn Fn(&str) -> CoreError,
) -> Result<String, CoreError> {
    let rewritten = |why: &str| {
        re_export(&format!(
            "{} 은(는) {why} (YEAR 는 네 자리 연도로 쓰세요)",
            quote_json_string(text)
        ))
    };
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        if text == "0000" {
            return Ok(text.to_owned());
        }
        let year = text.trim_start_matches('0'); // 0 으로 채운 꼴(0001)도 숫자 1 과 같다
        if year.len() <= 2 {
            return Err(rewritten("MySQL 이 세기를 붙여 바꿔 저장합니다"));
        }
        return if year.len() == 4 && ("1901"..="2155").contains(&year) {
            Ok(year.to_owned())
        } else {
            Err(bad("YEAR 는 1901~2155 와 0000 만 받습니다"))
        };
    }
    // TS `/^\s*[+-]?\d+(?:\.\d+)?\s*$/`: 가운데 꼴에 공백이 없으므로 JS 공백을 떼고 본다
    if is_year_number_shape(js_trim(text)) {
        return Err(rewritten("MySQL 이 값을 다시 써서 저장합니다"));
    }
    Err(bad(&format!("'{text}' 은 YEAR 값이 아닙니다")))
}

/// DECIMAL 기본값 (MySQL 8.0.46·8.4.11 실측): 정확한 십진수로 scale 자리에 맞춘다. 반올림은 0 에서 먼 쪽이고 (2.5 → 3, -2.5 → -3, -0.001 → '0.00'),
/// 정밀도를 넘으면 반올림한 뒤에 1067 이다. 지수 표기(1e2)는 MySQL 이 DOUBLE 을 거쳐 바꾸므로 가수 15자리 이하·지수 70 이하만 받는다.
/// TS 는 BigInt 로 더하고 비교하는데 여기서는 10진 문자열로 한다 (올림 한 번과 자릿수 비교뿐이다)
const MAX_EXPONENT: f64 = 70.0;
const MAX_EXPONENT_DIGITS: usize = 15;

fn decimal_default(
    t: &str,
    column_type: &str,
    bad: &dyn Fn(&str) -> CoreError,
    re_export: &dyn Fn(&str) -> CoreError,
) -> Result<String, CoreError> {
    let (precision, scale) = decimal_size(column_type)?;
    // numeric_default 가 숫자 모양을 이미 확인했다 (TS 는 exec()! 로 던진다)
    let p = decimal_parts(t)
        .ok_or_else(|| CoreError::error(format!("DECIMAL 기본값의 숫자 모양이 아닙니다: {t}")))?;
    let digits = format!("{}{}", p.int, p.frac);
    let exponent = p.exp.map_or(0.0, to_number);
    if p.exp.is_some()
        && (exponent.abs() > MAX_EXPONENT
            || digits.trim_start_matches('0').len() > MAX_EXPONENT_DIGITS)
    {
        return Err(re_export(&format!(
            "{t} 의 지수 표기는 MySQL 이 DOUBLE 을 거쳐 바꿔 가수 {MAX_EXPONENT_DIGITS}자리·지수 {MAX_EXPONENT} 이하만 받습니다"
        )));
    }
    // digits 안에서 소수점이 놓이는 자리 (지수는 ±70 안이다)
    let point = p.int.len() as i64 + exponent as i64;
    let len = digits.len() as i64;
    // 폭 지정 서식({:0<n$})은 폭이 u16 을 넘으면 멈추므로 0 을 따로 붙인다
    let whole = match usize::try_from(point) {
        Ok(n) if n > 0 => {
            let head = digits.get(..n.min(digits.len())).unwrap_or_default();
            format!("{head}{}", "0".repeat(n - head.len()))
        }
        _ => String::new(),
    };
    let whole = whole.trim_start_matches('0');
    let frac = if point >= len {
        String::new()
    } else if point <= 0 {
        format!("{}{digits}", "0".repeat(point.unsigned_abs() as usize))
    } else {
        digits.get(point as usize..).unwrap_or_default().to_owned()
    };
    let overflow = || bad(&format!("DECIMAL({precision},{scale}) 의 범위를 넘습니다"));
    if whole.len() > precision - scale {
        return Err(overflow()); // 긴 숫자를 읽기 전에 거른다
    }
    let kept = frac.get(..scale.min(frac.len())).unwrap_or_default();
    let rounds_up = frac.as_bytes().get(scale).is_some_and(|d| *d >= b'5');
    let unscaled = format!(
        "{}{kept:0<scale$}",
        if whole.is_empty() { "0" } else { whole }
    );
    let scaled = if rounds_up {
        add_one(&unscaled)
    } else {
        unscaled
    };
    let scaled = match scaled.trim_start_matches('0') {
        "" => "0",
        s => s,
    };
    let is_zero = scaled == "0";
    if !is_zero && scaled.len() > precision {
        return Err(overflow());
    }
    let body = format!("{scaled:0>width$}", width = scale + 1);
    let text = if scale == 0 {
        body
    } else {
        format!(
            "{}.{}",
            &body[..body.len() - scale],
            &body[body.len() - scale..]
        )
    };
    Ok(if p.negative && !is_zero {
        format!("-{text}")
    } else {
        text
    })
}

/// 10진 숫자 문자열에 1 을 더한다 (끝에서부터 올림)
fn add_one(digits: &str) -> String {
    let mut out = digits.as_bytes().to_vec();
    for d in out.iter_mut().rev() {
        if *d == b'9' {
            *d = b'0';
        } else {
            *d += 1;
            return String::from_utf8(out).unwrap_or_default();
        }
    }
    format!("1{}", String::from_utf8(out).unwrap_or_default())
}

static DECIMAL_SIZE: LazyLock<Regex> = LazyLock::new(|| regex(r"^decimal\((\d+),(\d+)\)"));

/// decimal(M,D) 의 M·D. MySQL 이 받지 않는 크기는 거부한다
fn decimal_size(column_type: &str) -> Result<(usize, usize), CoreError> {
    let m = DECIMAL_SIZE.captures(column_type).ok_or_else(|| {
        CoreError::error(format!("DECIMAL 크기를 읽을 수 없습니다: {column_type}"))
    })?;
    let number = |k: usize| to_number(m.get(k).map_or("", |g| g.as_str()));
    let (precision, scale) = (number(1), number(2));
    let (p, s) = (number_to_string(precision), number_to_string(scale));
    if precision > 65.0 {
        return fail(format!(
            "DECIMAL 의 전체 자릿수는 65 이하여야 합니다: {p} (MySQL 1426)"
        ));
    }
    if scale > 30.0 {
        return fail(format!(
            "DECIMAL 의 소수 자릿수는 30 이하여야 합니다: {s} (MySQL 1425)"
        ));
    }
    if scale > precision {
        return fail(format!(
            "DECIMAL({p},{s}) 은 전체 자릿수가 소수 자릿수 이상이어야 합니다 (MySQL 1427)"
        ));
    }
    Ok((precision as usize, scale as usize))
}

/// SET 기본값: 값마다 멤버여야 하고 (member_finder), 정의 순서로 다시 쓴다
fn set_default(
    text: &str,
    col: &Column,
    table: &TableCharset,
    bad: &dyn Fn(&str) -> CoreError,
    re_export: &dyn Fn(&str) -> CoreError,
) -> Result<String, CoreError> {
    let members = enum_members(&col.r#type)?;
    let collation = effective_collation(col, table)?;
    let find = member_finder(&members, &collation, re_export);
    let mut picked = HashSet::new();
    if !text.is_empty() {
        for v in text.split(',') {
            picked.insert(find(v)?.ok_or_else(|| bad(&format!("'{v}' 은 SET 값이 아닙니다")))?);
        }
    }
    let kept: Vec<&str> = members
        .iter()
        .map(String::as_str)
        .filter(|m| picked.contains(m))
        .collect();
    Ok(kept.join(","))
}
