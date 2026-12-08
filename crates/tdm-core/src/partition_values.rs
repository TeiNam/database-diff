//! partition-values.ts: 파티션 정의의 값 목록 읽기와 RANGE 상한 비교 (VALUES IN (…) / VALUES LESS THAN (…))

use std::cmp::Ordering;
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::js::{SPACE_CLASS, cmp_utf16, is_js_space};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("상수 정규식")
}

/// opener 로 시작하는 괄호 안 값 목록 (따옴표 밖 공백 제거, 안쪽 괄호 유지). 읽을 수 없으면 None.
/// opener 는 `^` 로 맨 앞에 붙는 패턴이다 (TS 는 `m[0].length` 부터 읽는다)
pub fn paren_values(def: &str, opener: &Regex) -> Option<Vec<String>> {
    let m = opener.find(def)?;
    let mut out = Vec::new();
    let mut depth = 1;
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = def.get(m.end()..).unwrap_or_default().chars();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            cur.push(ch);
            if ch == '\\' {
                cur.extend(chars.next());
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    out.push(cur);
                    return Some(out);
                }
            }
            ',' if depth == 1 => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        if !is_js_space(ch) {
            cur.push(ch);
        }
    }
    None
}

/// 상한 원소: MAXVALUE, 정수, 따옴표 문자열, 단조 함수('리터럴')
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundValue {
    Max,
    /// TS 의 bigint: 부호와 앞자리 0 을 뗀 10진 자리 (0 은 "0" 이고 음수가 아니다)
    Int {
        negative: bool,
        digits: String,
    },
    /// kind 는 'str' 또는 'fn:TO_DAYS' 같은 단조 함수 이름
    Str {
        kind: String,
        s: String,
    },
}

static LESS_THAN_MAX_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)^{s}*VALUES{s}+LESS{s}+THAN{s}+MAXVALUE\b"))
});
static LESS_THAN_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)^{s}*VALUES{s}+LESS{s}+THAN{s}*\("))
});
/// 날짜를 단조 증가하는 정수로 바꾸는 함수. 같은 함수끼리는 인자(날짜 문자열)로 비교한다
static MONOTONIC_FN_RE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(TO_DAYS|TO_SECONDS|UNIX_TIMESTAMP)\('((?:[^'\\]|'')*)'\)$"));
static QUOTED_RE: LazyLock<Regex> = LazyLock::new(|| regex(r"^'((?:[^'\\]|'')*)'$"));
/// 바이트 순서와 콜레이션 순서가 같다고 볼 수 있는 문자열: 같은 꼴의 날짜·시각, 소문자+숫자, 대문자+숫자
static STRING_SHAPES: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
        r"^\d{4}-\d{2}-\d{2}(?: \d{2}:\d{2}:\d{2}(?:\.\d+)?)?$",
        r"^[0-9a-z]*$",
        r"^[0-9A-Z]*$",
    ]
    .map(regex)
});

fn parse_value(raw: &str) -> Option<BoundValue> {
    if raw.eq_ignore_ascii_case("MAXVALUE") {
        return Some(BoundValue::Max);
    }
    let unsigned = raw.strip_prefix('-').unwrap_or(raw);
    if !unsigned.is_empty() && unsigned.bytes().all(|b| b.is_ascii_digit()) {
        let digits = match unsigned.trim_start_matches('0') {
            "" => "0",
            digits => digits,
        };
        return Some(BoundValue::Int {
            negative: raw.starts_with('-') && digits != "0",
            digits: digits.to_owned(),
        });
    }
    if let Some(call) = MONOTONIC_FN_RE.captures(raw) {
        return Some(BoundValue::Str {
            kind: format!("fn:{}", call[1].to_ascii_uppercase()),
            s: call[2].replace("''", "'"),
        });
    }
    let quoted = QUOTED_RE.captures(raw)?;
    Some(BoundValue::Str {
        kind: "str".into(),
        s: quoted[1].replace("''", "'"),
    })
}

/// RANGE 상한 튜플 ('VALUES LESS THAN MAXVALUE' 는 [Max]). 원소 하나라도 읽을 수 없으면 None
pub fn upper_bound(def: &str) -> Option<Vec<BoundValue>> {
    if LESS_THAN_MAX_RE.is_match(def) {
        return Some(vec![BoundValue::Max]);
    }
    paren_values(def, &LESS_THAN_RE)?
        .iter()
        .map(|v| parse_value(v))
        .collect()
}

pub fn is_all_max(b: &[BoundValue]) -> bool {
    b.iter().all(|v| matches!(v, BoundValue::Max))
}

/// 앞자리 0 을 뗀 10진 자리의 크기 비교 (BigInt 비교와 같다)
fn cmp_magnitude(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn compare_value(a: &BoundValue, b: &BoundValue) -> Option<Ordering> {
    use BoundValue::{Int, Max, Str};
    match (a, b) {
        (Max, Max) => Some(Ordering::Equal),
        (Max, _) => Some(Ordering::Greater),
        (_, Max) => Some(Ordering::Less),
        (
            Int {
                negative: an,
                digits: ad,
            },
            Int {
                negative: bn,
                digits: bd,
            },
        ) => Some(match (an, bn) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => cmp_magnitude(ad, bd),
            (true, true) => cmp_magnitude(bd, ad),
        }),
        (Str { kind: ak, s: a }, Str { kind: bk, s: b }) if ak == bk => STRING_SHAPES
            .iter()
            .any(|re| re.is_match(a) && re.is_match(b))
            .then(|| cmp_utf16(a, b)),
        _ => None,
    }
}

/// 튜플 사전식 비교. 길이·종류가 달라 비교할 수 없으면 None
pub fn compare_bounds(a: &[BoundValue], b: &[BoundValue]) -> Option<Ordering> {
    if a.len() != b.len() {
        return None;
    }
    for (x, y) in a.iter().zip(b) {
        match compare_value(x, y) {
            Some(Ordering::Equal) => {}
            other => return other,
        }
    }
    Some(Ordering::Equal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::{Equal, Greater, Less};

    fn int(v: &str) -> BoundValue {
        let (negative, digits) = v.strip_prefix('-').map_or((false, v), |d| (true, d));
        BoundValue::Int {
            negative,
            digits: digits.into(),
        }
    }

    fn text(kind: &str, s: &str) -> BoundValue {
        BoundValue::Str {
            kind: kind.into(),
            s: s.into(),
        }
    }

    fn cmp(a: &str, b: &str) -> Option<std::cmp::Ordering> {
        let bound = |v: &str| upper_bound(&format!("VALUES LESS THAN ({v})")).unwrap();
        compare_bounds(&bound(a), &bound(b))
    }

    /// 상한 원소: MAXVALUE·정수·따옴표 문자열·단조 함수. `/i` 는 ASCII 만 접고 `\s` 는 JS 공백이다
    #[test]
    fn upper_bound_reads_values_less_than() {
        let max = || vec![BoundValue::Max];
        let cases = [
            ("VALUES LESS THAN MAXVALUE", Some(max())),
            ("values less than maxvalue", Some(max())),
            ("VALUES LESS THAN MAXVALUES", None),
            (
                "VALUES LESS THAN (10, MAXVALUE)",
                Some(vec![int("10"), BoundValue::Max]),
            ),
            (
                "VALUES LESS THAN (TO_DAYS('2024-01-01'))",
                Some(vec![text("fn:TO_DAYS", "2024-01-01")]),
            ),
            (
                "VALUES LESS THAN (to_days('2024-01-01'))",
                Some(vec![text("fn:TO_DAYS", "2024-01-01")]),
            ),
            ("VALUES LESS THAN ('a''b')", Some(vec![text("str", "a'b")])),
            ("VALUES LESS THAN (a + 1)", None),
            ("VALUES LESS THAN (1", None),
            (
                "\u{A0}VALUES\u{3000}LESS THAN\u{FEFF}(1)",
                Some(vec![int("1")]),
            ),
            ("VALUES\u{85}LESS THAN (1)", None),
        ];
        for (def, expected) in cases {
            assert_eq!(upper_bound(def), expected, "{def:?}");
        }
    }

    /// 따옴표 밖 공백(JS `\s`)을 빼고 안쪽 괄호·따옴표 안 백슬래시 이스케이프는 그대로 둔다
    #[test]
    fn paren_values_keep_quotes_and_inner_parens() {
        let opener = Regex::new(&format!(
            r"(?i)^{SPACE_CLASS}*VALUES{SPACE_CLASS}+IN{SPACE_CLASS}*\("
        ))
        .unwrap();
        assert_eq!(
            paren_values("VALUES IN (1, 'a b', (2, 3), '\\'')", &opener),
            Some(vec![
                "1".into(),
                "'a b'".into(),
                "(2,3)".into(),
                "'\\''".into()
            ])
        );
        assert_eq!(
            paren_values("VALUES IN (\u{85}1)", &opener),
            Some(vec!["\u{85}1".into()])
        );
        assert_eq!(paren_values("VALUES IN (1", &opener), None);
        assert_eq!(paren_values("VALUES (1)", &opener), None);
    }

    /// 조사 §5.2: BigInt 비교 — 64 비트를 넘는 정수, -0 = 0, 앞자리 0
    #[test]
    fn integers_compare_like_bigint() {
        assert_eq!(
            cmp(
                "99999999999999999999999999999999999999999",
                "99999999999999999999999999999999999999998"
            ),
            Some(Greater)
        );
        assert_eq!(cmp("-0", "0"), Some(Equal));
        assert_eq!(cmp("007", "7"), Some(Equal));
        assert_eq!(cmp("-5", "3"), Some(Less));
        assert_eq!(cmp("-10", "-9"), Some(Less));
        assert_eq!(cmp("10", "9"), Some(Greater));
    }

    /// 문자열은 같은 꼴(날짜·소문자+숫자·대문자+숫자)일 때만 UTF-16 순서로 비교하고, 길이·종류가 다르면 비교하지 않는다
    #[test]
    fn strings_compare_only_with_same_shape() {
        let cases = [
            ("'abc'", "'abd'", Some(Less)),
            ("'2024-01-01'", "'2023-12-31 23:59:59.5'", Some(Greater)),
            ("'abc'", "'ABC'", None),
            ("'é'", "'e'", None),
            ("TO_DAYS('2024-01-01')", "TO_SECONDS('2024-01-01')", None),
            ("MAXVALUE", "1", Some(Greater)),
            ("1", "MAXVALUE", Some(Less)),
            ("MAXVALUE", "MAXVALUE", Some(Equal)),
            ("1, 2", "1", None),
            ("1", "'1'", None),
            ("'２０２４-01-01'", "'2024-01-01'", None),
            ("1, 2", "1, 3", Some(Less)),
            ("1, 'A'", "2, 'a'", Some(Less)),
        ];
        for (a, b, expected) in cases {
            assert_eq!(cmp(a, b), expected, "{a} {b}");
        }
    }

    #[test]
    fn is_all_max_checks_every_value() {
        assert!(is_all_max(&[BoundValue::Max, BoundValue::Max]));
        assert!(!is_all_max(&[BoundValue::Max, int("1")]));
        assert!(is_all_max(&[]));
    }
}
