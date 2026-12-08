//! 시각 (판정 S10): DB 에 저장하는 ISO 문자열(`Date#toISOString`)과 HTTP 날짜(`Date#toUTCString`).
//! 모두 UTC 이고, 시각 값은 1970-01-01 부터의 밀리초(JS 시각 값)다
use std::time::{SystemTime, UNIX_EPOCH};

const MS_PER_SECOND: i64 = 1000;
const MS_PER_MINUTE: i64 = 60 * MS_PER_SECOND;
const MS_PER_HOUR: i64 = 60 * MS_PER_MINUTE;
const MS_PER_DAY: i64 = 24 * MS_PER_HOUR;
/// 1970-01-01 은 목요일이다
const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// `YYYY-MM-DDTHH:mm:ss.sssZ`
const ISO_LEN: usize = 24;
/// `Thu, 01 Jan 2026 00:00:00 GMT`
const HTTP_DATE_LEN: usize = 29;

/// `Date.now()`
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `new Date(ms).toISOString()` (0–9999 년)
pub fn iso_from_ms(ms: i64) -> String {
    let (year, month, day) = civil_from_days(ms.div_euclid(MS_PER_DAY));
    let rest = ms.rem_euclid(MS_PER_DAY);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / MS_PER_HOUR,
        rest / MS_PER_MINUTE % 60,
        rest / MS_PER_SECOND % 60,
        rest % MS_PER_SECOND
    )
}

/// toISOString 형식만 읽는다. 날짜·시각이 맞지 않거나 다른 형식이면 None 이다
pub fn ms_from_iso(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let separators = [
        (4, b'-'),
        (7, b'-'),
        (10, b'T'),
        (13, b':'),
        (16, b':'),
        (19, b'.'),
        (23, b'Z'),
    ];
    if b.len() != ISO_LEN || separators.iter().any(|&(i, c)| b.get(i) != Some(&c)) {
        return None;
    }
    let (year, month, day) = (
        digits(text, 0, 4)?,
        digits(text, 5, 7)?,
        digits(text, 8, 10)?,
    );
    let days = days_from_valid_civil(year, month, day)?;
    let time = clock_ms(
        digits(text, 11, 13)?,
        digits(text, 14, 16)?,
        digits(text, 17, 19)?,
    )?;
    Some(days * MS_PER_DAY + time + digits(text, 20, 23)?)
}

/// `new Date(ms).toUTCString()` (IMF-fixdate)
pub fn http_date(ms: i64) -> String {
    let days = ms.div_euclid(MS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let rest = ms.rem_euclid(MS_PER_DAY);
    format!(
        "{}, {day:02} {} {year:04} {:02}:{:02}:{:02} GMT",
        WEEKDAYS[days.rem_euclid(7) as usize],
        MONTHS[(month - 1) as usize],
        rest / MS_PER_HOUR,
        rest / MS_PER_MINUTE % 60,
        rest / MS_PER_SECOND % 60
    )
}

/// HTTP 날짜를 읽는다 (조건부 요청의 `Date.parse`).
/// shortcut: IMF-fixdate 만 읽고 V8 이 받는 그 밖의 형식은 NaN 으로 본다(조건이 성립하지 않아 200 이나 412 를 건너뛴다), 다른 형식을 보내는 클라이언트가 생기면 넓힌다
pub fn ms_from_http_date(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let separators = [
        (3, b','),
        (4, b' '),
        (7, b' '),
        (11, b' '),
        (16, b' '),
        (19, b':'),
        (22, b':'),
        (25, b' '),
    ];
    if b.len() != HTTP_DATE_LEN || separators.iter().any(|&(i, c)| b.get(i) != Some(&c)) {
        return None;
    }
    if !WEEKDAYS.contains(&text.get(0..3)?) || text.get(26..29)? != "GMT" {
        return None;
    }
    let month = MONTHS.iter().position(|&m| Some(m) == text.get(8..11))? as i64 + 1;
    let days = days_from_valid_civil(digits(text, 12, 16)?, month, digits(text, 5, 7)?)?;
    let time = clock_ms(
        digits(text, 17, 19)?,
        digits(text, 20, 22)?,
        digits(text, 23, 25)?,
    )?;
    Some(days * MS_PER_DAY + time)
}

/// `text[start..end]` 가 모두 ASCII 숫자일 때 그 값
fn digits(text: &str, start: usize, end: usize) -> Option<i64> {
    let part = text.get(start..end)?;
    if !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

fn clock_ms(hour: i64, minute: i64, second: i64) -> Option<i64> {
    (hour < 24 && minute < 60 && second < 60)
        .then_some(hour * MS_PER_HOUR + minute * MS_PER_MINUTE + second * MS_PER_SECOND)
}

fn days_from_valid_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 날짜 → 1970-01-01 부터의 날 수 (Howard Hinnant, days_from_civil)
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 1970-01-01 부터의 날 수 → (연, 월, 일) (Howard Hinnant, civil_from_days)
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-01-01T00:00:00Z (골든 WEB_DIST 의 mtime)
    const GOLDEN_MTIME: i64 = 1_767_225_600_000;

    #[test]
    fn iso_round_trips_like_to_iso_string() {
        assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            iso_from_ms(GOLDEN_MTIME + 43_200_123),
            "2026-01-01T12:00:00.123Z"
        );
        assert_eq!(iso_from_ms(951_782_400_000), "2000-02-29T00:00:00.000Z");
        for ms in [0, 1, GOLDEN_MTIME, 951_782_400_000, 253_402_300_799_999] {
            assert_eq!(ms_from_iso(&iso_from_ms(ms)), Some(ms));
        }
    }

    #[test]
    fn iso_rejects_other_shapes() {
        for text in [
            "",
            "garbage",
            "2026-01-01T00:00:00Z",
            "2026-01-01 00:00:00.000Z",
            "2026-02-30T00:00:00.000Z",
            "2026-13-01T00:00:00.000Z",
            "2026-01-01T24:00:00.000Z",
            "+026-01-01T00:00:00.000Z",
            "2026-01-01T00:00:00.000z",
        ] {
            assert_eq!(ms_from_iso(text), None, "{text}");
        }
    }

    #[test]
    fn http_date_is_to_utc_string() {
        assert_eq!(http_date(GOLDEN_MTIME), "Thu, 01 Jan 2026 00:00:00 GMT");
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(
            http_date(1_796_774_400_999),
            "Wed, 09 Dec 2026 00:00:00 GMT"
        );
        assert_eq!(
            ms_from_http_date("Thu, 01 Jan 2026 00:00:00 GMT"),
            Some(GOLDEN_MTIME)
        );
        assert_eq!(ms_from_http_date("Thu, 01 Jan 2026 00:00:00"), None);
        assert_eq!(ms_from_http_date("Thu, 32 Jan 2026 00:00:00 GMT"), None);
    }
}
