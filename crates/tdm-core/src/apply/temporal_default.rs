//! apply/temporal-default.ts: DATE·DATETIME·TIMESTAMP·TIME 기본값 문자열을 SHOW CREATE 표기로 다시 쓴다 (MySQL 8.0.46·8.4.11 실측, 두 버전이 같다).
//! MySQL 은 값을 다시 써서 저장한다: DATETIME DEFAULT '2020-01-01' → '2020-01-01 00:00:00', TIME DEFAULT '12:34' → '12:34:00'.
//! 1차에서는 표준 꼴(0 으로 채운 YYYY-MM-DD[ HH:MM[:SS[.f]]], [-]H:MM[:SS[.f]])만 다시 쓰고, 그 밖의 꼴은 Unsupported 로 돌려 다시 추출하게 한다.
//! TIMESTAMP 의 표현 범위는 서버 시간대에 따라 달라 보지 않는다

use std::sync::LazyLock;

use regex_lite::Regex;

use crate::js::regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemporalType {
    Date,
    Datetime,
    Timestamp,
    Time,
}

impl TemporalType {
    /// 타입 이름 (소문자, TS 의 리터럴 값)
    pub const fn name(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Datetime => "datetime",
            Self::Timestamp => "timestamp",
            Self::Time => "time",
        }
    }
}

/// TS `TEMPORAL_TYPES.has(base)` 와 그 타입
pub fn temporal_type(base: &str) -> Option<TemporalType> {
    [
        TemporalType::Date,
        TemporalType::Datetime,
        TemporalType::Timestamp,
        TemporalType::Time,
    ]
    .into_iter()
    .find(|t| t.name() == base)
}

/// Value: 다시 쓴 기본값, Invalid: MySQL 이 거부하는 값(1067)의 이유, Unsupported: 1차에서 다시 쓰지 못하는 꼴
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemporalResult {
    Value(String),
    Invalid(String),
    Unsupported,
}

// regex-lite 의 \d 는 JS(u 없음)처럼 ASCII 숫자이고, $ 는 (?m) 없이 글 끝에서만 맞는다 (끝 줄바꿈 앞에서 맞지 않는다)
static DATE_RE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(\d{4})-(\d{2})-(\d{2})$"));
static DATETIME_RE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^(\d{4})-(\d{2})-(\d{2})(?: (\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,6}))?)?)?$")
});
static TIME_RE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(-?)(\d{1,3}):(\d{2})(?::(\d{2})(?:\.(\d{1,6}))?)?$"));
const MAX_TIME_SECONDS: u32 = 838 * 3600 + 59 * 60 + 59;

fn days_in_month(year: u32, month: u32) -> u32 {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 소수 초: 컬럼 정밀도(fsp)만큼 0 으로 채운다. 정밀도를 넘는 자리에 0 이 아닌 숫자가 있으면 MySQL 이 반올림하므로 받지 않는다 (None). digits 는 ASCII 숫자다
fn fraction(digits: Option<&str>, fsp: usize) -> Option<String> {
    let given = digits.unwrap_or("");
    if given
        .get(fsp..)
        .is_some_and(|rest| rest.bytes().any(|b| b != b'0'))
    {
        return None;
    }
    if fsp == 0 {
        return Some(String::new());
    }
    let kept = given.get(..fsp).unwrap_or(given);
    Some(format!(".{kept:0<fsp$}"))
}

pub fn temporal_default(t: TemporalType, fsp: usize, text: &str) -> TemporalResult {
    match t {
        TemporalType::Time => time_default(fsp, text),
        _ => date_default(t, fsp, text),
    }
}

/// 정규식이 고른 ASCII 숫자 묶음의 값 (없으면 0)
fn number(group: Option<regex_lite::Match>) -> u32 {
    group.and_then(|g| g.as_str().parse().ok()).unwrap_or(0)
}

fn date_default(t: TemporalType, fsp: usize, text: &str) -> TemporalResult {
    let re = if t == TemporalType::Date {
        &DATE_RE
    } else {
        &DATETIME_RE
    };
    let Some(m) = re.captures(text) else {
        return TemporalResult::Unsupported;
    };
    let group = |k: usize| m.get(k).map(|g| g.as_str());
    let (year, month, day) = (number(m.get(1)), number(m.get(2)), number(m.get(3)));
    if month == 0 || day == 0 {
        return TemporalResult::Invalid(format!(
            "'{text}' 은 달이나 일이 0 인 날짜입니다 — 기본 SQL_MODE(NO_ZERO_DATE·NO_ZERO_IN_DATE)는 거부하고, 그 모드를 끈 세션은 1차에서 받지 않습니다"
        ));
    }
    if month > 12 || day > days_in_month(year, month) {
        return TemporalResult::Invalid(format!("'{text}' 은 올바른 날짜가 아닙니다"));
    }
    let date = format!(
        "{}-{}-{}",
        group(1).unwrap_or(""),
        group(2).unwrap_or(""),
        group(3).unwrap_or("")
    );
    if t == TemporalType::Date {
        return TemporalResult::Value(date);
    }
    let (hour, minute, second) = (number(m.get(4)), number(m.get(5)), number(m.get(6)));
    if hour > 23 || minute > 59 || second > 59 {
        return TemporalResult::Invalid(format!("'{text}' 은 올바른 시각이 아닙니다"));
    }
    match fraction(group(7), fsp) {
        None => TemporalResult::Unsupported,
        Some(frac) => TemporalResult::Value(format!(
            "{date} {}:{}:{}{frac}",
            group(4).unwrap_or("00"),
            group(5).unwrap_or("00"),
            group(6).unwrap_or("00")
        )),
    }
}

fn time_default(fsp: usize, text: &str) -> TemporalResult {
    let Some(m) = TIME_RE.captures(text) else {
        return TemporalResult::Unsupported;
    };
    let group = |k: usize| m.get(k).map(|g| g.as_str());
    let (hours, minutes, seconds) = (number(m.get(2)), number(m.get(3)), number(m.get(4)));
    if minutes > 59 || seconds > 59 || hours * 3600 + minutes * 60 + seconds > MAX_TIME_SECONDS {
        return TemporalResult::Invalid(format!("'{text}' 은 올바른 시간이 아닙니다"));
    }
    let Some(frac) = fraction(group(5), fsp) else {
        return TemporalResult::Unsupported;
    };
    // 소수 초만 0 이 아니어도 부호가 남는다 ('-00:00:00.123', 8.0.46·8.4.11 실측)
    let is_zero = hours == 0
        && minutes == 0
        && seconds == 0
        && !frac.bytes().any(|b| matches!(b, b'1'..=b'9'));
    let sign = if group(1) == Some("-") && !is_zero {
        "-"
    } else {
        ""
    };
    // 시는 값으로 찍는다: '001' 은 '01', '1' 은 '01', '100' 은 그대로 (8.0.46·8.4.11 실측)
    TemporalResult::Value(format!(
        "{sign}{hours:02}:{}:{}{frac}",
        group(3).unwrap_or(""),
        group(4).unwrap_or("00")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::normalize_mysql::normalize_default;
    use crate::apply::normalize_mysql::test_support::{column, refusal};
    use crate::apply::types::{DefaultSpec, MYSQL_DEFAULTS, NowSpec, RE_EXPORT};

    fn kind(name: &str) -> TemporalType {
        temporal_type(name).expect("날짜·시간 타입")
    }

    /// 기대값은 MySQL 8.0.46·8.4.11 에 CREATE TABLE 로 만든 뒤 SHOW CREATE TABLE 이 찍은 DEFAULT 다
    #[test]
    fn rewrites_like_mysql() {
        for (t, fsp, text, out) in [
            ("date", 0, "2020-01-01", "2020-01-01"),
            ("date", 0, "9999-12-31", "9999-12-31"),
            ("date", 0, "2020-02-29", "2020-02-29"),
            ("datetime", 0, "2020-01-01", "2020-01-01 00:00:00"),
            ("datetime", 0, "2020-01-01 10:20:30", "2020-01-01 10:20:30"),
            ("datetime", 0, "2020-01-01 10:20", "2020-01-01 10:20:00"),
            (
                "datetime",
                0,
                "2020-01-01 10:20:30.0",
                "2020-01-01 10:20:30",
            ),
            (
                "datetime",
                3,
                "2020-01-01 10:20:30",
                "2020-01-01 10:20:30.000",
            ),
            ("datetime", 3, "2020-01-01", "2020-01-01 00:00:00.000"),
            (
                "datetime",
                3,
                "2020-01-01 10:20:30.5",
                "2020-01-01 10:20:30.500",
            ),
            (
                "datetime",
                6,
                "2020-01-01 10:20:30.12",
                "2020-01-01 10:20:30.120000",
            ),
            ("timestamp", 0, "2030-01-01", "2030-01-01 00:00:00"),
            (
                "timestamp",
                6,
                "2020-01-01 10:20:30",
                "2020-01-01 10:20:30.000000",
            ),
            ("time", 0, "12:34", "12:34:00"),
            ("time", 0, "12:34:56", "12:34:56"),
            ("time", 0, "1:02:03", "01:02:03"),
            ("time", 0, "001:02:03", "01:02:03"),
            ("time", 0, "-001:02:03", "-01:02:03"),
            ("time", 0, "000:00:01", "00:00:01"),
            ("time", 0, "100:00:00", "100:00:00"),
            ("time", 2, "009:59:59.5", "09:59:59.50"),
            ("time", 0, "838:59:59", "838:59:59"),
            ("time", 0, "-838:59:59", "-838:59:59"),
            ("time", 3, "12:34:56.7", "12:34:56.700"),
            ("time", 2, "12:00:00", "12:00:00.00"),
            ("time", 3, "-00:00:00.123", "-00:00:00.123"),
            ("time", 1, "-0:00:00.1", "-00:00:00.1"),
            ("time", 6, "-00:00:00.000001", "-00:00:00.000001"),
            ("time", 3, "-00:00:00.000", "00:00:00.000"),
            ("time", 0, "-00:00:00", "00:00:00"),
        ] {
            assert_eq!(
                temporal_default(kind(t), fsp, text),
                TemporalResult::Value(out.into()),
                "{t}({fsp}) {text:?}"
            );
        }
    }

    #[test]
    fn values_mysql_refuses_are_invalid() {
        for (t, text) in [
            ("date", "2020-02-30"),
            ("date", "2021-02-29"),
            ("date", "2020-00-01"),
            ("date", "2020-01-00"),
            ("date", "0000-00-00"),
            ("date", "2020-13-01"),
            ("datetime", "2020-01-01 24:00:00"),
            ("datetime", "2020-01-01 10:60:00"),
            ("datetime", "2020-01-01 10:20:61"),
            ("datetime", "0000-00-00 00:00:00"),
            ("time", "839:00:00"),
            ("time", "00:60:00"),
            ("time", "00:00:60"),
        ] {
            match temporal_default(kind(t), 0, text) {
                TemporalResult::Invalid(why) => assert!(why.contains(text), "{t} {text}: {why}"),
                other => panic!("{t} {text}: {other:?}"),
            }
        }
        assert_eq!(
            temporal_default(TemporalType::Date, 0, "2020-00-01"),
            TemporalResult::Invalid("'2020-00-01' 은 달이나 일이 0 인 날짜입니다 — 기본 SQL_MODE(NO_ZERO_DATE·NO_ZERO_IN_DATE)는 거부하고, 그 모드를 끈 세션은 1차에서 받지 않습니다".into())
        );
        assert_eq!(
            temporal_default(TemporalType::Date, 0, "1900-02-29"),
            TemporalResult::Invalid("'1900-02-29' 은 올바른 날짜가 아닙니다".into())
        );
        assert_eq!(
            temporal_default(TemporalType::Datetime, 0, "2000-02-29 24:00"),
            TemporalResult::Invalid("'2000-02-29 24:00' 은 올바른 시각이 아닙니다".into())
        );
        assert_eq!(
            temporal_default(TemporalType::Time, 0, "839:00:00"),
            TemporalResult::Invalid("'839:00:00' 은 올바른 시간이 아닙니다".into())
        );
    }

    /// 1차에서는 표준 꼴만 다시 쓴다
    #[test]
    fn other_shapes_are_unsupported() {
        for (t, text) in [
            ("date", "20200101"),
            ("date", "2020-1-1"),
            ("date", "2020/01/01"),
            ("date", "2020-01-01 10:20:30"),
            ("date", " 2020-01-01"),
            ("datetime", "2020-01-01T10:20:30"),
            ("datetime", "20200101102030"),
            ("datetime", "2020-1-1 1:2:3"),
            ("datetime", "2020-01-01 10:20:30.5"),
            ("datetime", ""),
            ("time", "12"),
            ("time", "120000"),
            ("time", "1 12:00:00"),
            ("time", "12:34:56.789"),
            // 위험: JS \d 는 ASCII 숫자뿐이고 $ 는 끝의 줄바꿈 앞에서 맞지 않는다
            ("date", "２０２０-01-01"),
            ("date", "2020-01-01\n"),
            ("time", "12:34\n"),
        ] {
            assert_eq!(
                temporal_default(kind(t), 0, text),
                TemporalResult::Unsupported,
                "{t} {text:?}"
            );
        }
        assert_eq!(temporal_type("year"), None);
    }

    #[test]
    fn normalize_default_rewrites_temporal_columns() {
        for (t, value, out) in [
            ("date", "2020-01-01", "'2020-01-01'"),
            ("datetime", "2020-01-01", "'2020-01-01 00:00:00'"),
            (
                "datetime(3)",
                "2020-01-01 10:20:30",
                "'2020-01-01 10:20:30.000'",
            ),
            ("timestamp", "2030-01-01", "'2030-01-01 00:00:00'"),
            (
                "timestamp(6)",
                "2030-01-01 01:02:03",
                "'2030-01-01 01:02:03.000000'",
            ),
            ("time", "12:34", "'12:34:00'"),
            ("time(2)", "1:02:03", "'01:02:03.00'"),
        ] {
            let spec = DefaultSpec::String(value.into());
            assert_eq!(
                normalize_default(&spec, &column(t, true), &MYSQL_DEFAULTS)
                    .unwrap()
                    .as_deref(),
                Some(out),
                "{t} {value}"
            );
        }
    }

    #[test]
    fn refused_values_are_1067_and_unsupported_shapes_end_with_re_export() {
        let str_ = |v: &str| DefaultSpec::String(v.into());
        assert!(refusal(&str_("2020-02-30"), "date").contains("(MySQL 1067)"));
        assert!(refusal(&str_("0000-00-00 00:00:00"), "datetime").contains("(MySQL 1067)"));
        for (spec, t) in [
            (str_("20200101"), "date"),
            (str_("2020-1-1"), "datetime"),
            (DefaultSpec::Number("0".into()), "date"),
            (DefaultSpec::Number("123456".into()), "time"),
        ] {
            let message = refusal(&spec, t);
            assert!(message.ends_with(RE_EXPORT), "{t} {spec:?}: {message}");
        }
        assert_eq!(
            refusal(&DefaultSpec::Number("0".into()), "date"),
            format!(
                "컬럼 `c` 의 DATE 기본값은 'YYYY-MM-DD' 꼴의 문자열로만 쓸 수 있습니다 (MySQL 이 값을 다시 써서 저장합니다) — {RE_EXPORT}"
            )
        );
    }

    #[test]
    fn null_and_current_timestamp_stay() {
        let norm = |spec: DefaultSpec, t: &str| {
            normalize_default(&spec, &column(t, true), &MYSQL_DEFAULTS).unwrap()
        };
        assert_eq!(norm(DefaultSpec::Null, "datetime").as_deref(), Some("NULL"));
        assert_eq!(
            norm(DefaultSpec::Now(NowSpec::default()), "datetime").as_deref(),
            Some("CURRENT_TIMESTAMP")
        );
        assert_eq!(
            norm(DefaultSpec::Now(NowSpec { fsp: Some(3) }), "timestamp(3)").as_deref(),
            Some("CURRENT_TIMESTAMP(3)")
        );
    }
}
