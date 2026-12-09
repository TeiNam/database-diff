//! apply/enum-member.ts: ENUM·SET 기본값의 멤버 찾기 (리뷰 2회차 R2-02·3회차 R3-02·M-3). MySQL 은 컬럼의 실제 콜레이션으로 멤버를 하나씩 견주어 처음 같은 멤버를 쓴다.
//! 그 비교를 재현할 수 있을 때만 판정한다: binary·_bin 은 글자가 같은 멤버만, 표준 _ci 는 ASCII 끼리 대소문자만 무시, 표준 _cs 는 ASCII 끼리 글자가 같아야 한다.
//! 언어별 콜레이션과 ASCII 가 아닌 글자는 비교를 재현하지 않는다 — 글자까지 같은 멤버는 그 멤버이고, 그 밖의 값은 RE_EXPORT 로 거부한다

use crate::apply::types::Refusal;
use crate::error::CoreError;

/// 비교를 잰 ASCII 글자: 탭~CR(0x09~0x0D)과 0x20~0x7E. 그 밖의 제어 문자는 UCA 콜레이션이 무시하는 글자라 뺀다 (TS `/^[\t\n\v\f\r -~]*$/`)
fn is_measured_ascii(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, 0x09..=0x0D | 0x20..=0x7E))
}

/// ASCII 를 대소문자만 무시하고 견주는 콜레이션. 문자셋의 기본 콜레이션이어도 big5_chinese_ci·gbk_chinese_ci·gb2312_chinese_ci('Y' = '~')·koi8u_general_ci('`' 를 무시)는 아니다
const ASCII_CI: [&str; 36] = [
    "utf8mb4_general_ci",
    "utf8mb4_unicode_ci",
    "utf8mb4_unicode_520_ci",
    "utf8mb4_0900_ai_ci",
    "utf8mb4_0900_as_ci",
    "utf8mb3_general_ci",
    "utf8mb3_unicode_ci",
    "utf8mb3_unicode_520_ci",
    "ucs2_general_ci",
    "ucs2_unicode_ci",
    "ucs2_unicode_520_ci",
    "utf16_general_ci",
    "utf16_unicode_ci",
    "utf16_unicode_520_ci",
    "utf16le_general_ci",
    "utf32_general_ci",
    "utf32_unicode_ci",
    "utf32_unicode_520_ci",
    "latin1_swedish_ci",
    "latin1_general_ci",
    "latin2_general_ci",
    "ascii_general_ci",
    "cp1250_general_ci",
    "cp1251_general_ci",
    "cp1256_general_ci",
    "cp1257_general_ci",
    "greek_general_ci",
    "hebrew_general_ci",
    "koi8r_general_ci",
    "euckr_korean_ci",
    "sjis_japanese_ci",
    "ujis_japanese_ci",
    "cp932_japanese_ci",
    "eucjpms_japanese_ci",
    "gb18030_chinese_ci",
    "tis620_thai_ci",
];
/// ASCII 를 글자가 같아야 맞게 견주는 _cs 콜레이션 (_bin 은 늘 글자가 같아야 한다)
const ASCII_CS: [&str; 3] = [
    "utf8mb4_0900_as_cs",
    "latin1_general_cs",
    "cp1251_general_cs",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    Bytes,
    AsciiCi,
    AsciiCs,
    Unknown,
}

fn rule_of(collation: &str) -> Rule {
    let name = match collation.strip_prefix("utf8_") {
        Some(rest) => format!("utf8mb3_{rest}"), // 옛 덤프의 utf8 이름
        None => collation.to_owned(),
    };
    if name == "binary" || name.ends_with("_bin") {
        Rule::Bytes
    } else if ASCII_CI.contains(&name.as_str()) {
        Rule::AsciiCi
    } else if ASCII_CS.contains(&name.as_str()) {
        Rule::AsciiCs
    } else {
        Rule::Unknown
    }
}

/// members 에서 기본값 value 에 맞는 멤버를 찾는 함수 (None: 맞는 멤버가 없다 — MySQL 1067). collation: 컬럼의 실제 콜레이션.
/// 재현하지 않는 비교가 필요하면 re_export 로 거부한다
pub fn member_finder<'m>(
    members: &'m [String],
    collation: &str,
    re_export: Refusal,
) -> impl Fn(&str) -> Result<Option<&'m str>, CoreError> {
    let rule = rule_of(collation);
    let ascii_members = members.iter().all(|m| is_measured_ascii(m));
    // 멤버가 모두 잰 ASCII 라 ASCII 소문자가 TS toLowerCase 와 같다
    let lowered: Vec<String> = if rule == Rule::AsciiCi && ascii_members {
        members.iter().map(|m| m.to_ascii_lowercase()).collect()
    } else {
        Vec::new()
    };
    move |value| {
        let ascii = ascii_members && is_measured_ascii(value);
        if rule == Rule::AsciiCi && ascii {
            let lower = value.to_ascii_lowercase();
            return Ok(lowered
                .iter()
                .position(|m| *m == lower)
                .map(|at| members[at].as_str()));
        }
        let exact = members.iter().find(|m| *m == value).map(String::as_str);
        if exact.is_some() || rule == Rule::Bytes || (rule == Rule::AsciiCs && ascii) {
            return Ok(exact);
        }
        Err(re_export(&format!(
            "'{value}' 와 글자까지 같은 멤버가 없는데, 콜레이션 {collation} 이 대소문자·악센트·언어별 글자를 견주는 규칙은 재현하지 않습니다 (멤버와 같은 글자로 쓰세요)"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members(list: &[&str]) -> Vec<String> {
        list.iter().map(|m| (*m).to_owned()).collect()
    }

    fn refuse(why: &str) -> CoreError {
        CoreError::apply_failure(format!("거부: {why}"))
    }

    fn find(list: &[&str], collation: &str, value: &str) -> Result<Option<String>, CoreError> {
        let members = members(list);
        let finder = member_finder(&members, collation, &refuse);
        finder(value).map(|m| m.map(str::to_owned))
    }

    #[test]
    fn ascii_ci_ignores_case_and_takes_the_first_member() {
        assert_eq!(
            find(&["a", "A"], "utf8mb4_general_ci", "A")
                .unwrap()
                .as_deref(),
            Some("a")
        );
        assert_eq!(
            find(&["x", "y"], "latin1_swedish_ci", "Y")
                .unwrap()
                .as_deref(),
            Some("y")
        );
        assert_eq!(
            find(&["a", "b"], "utf8_general_ci", "B")
                .unwrap()
                .as_deref(),
            Some("b")
        ); // 옛 utf8 이름
        assert_eq!(find(&["a", "b"], "utf8mb4_0900_ai_ci", "c").unwrap(), None);
    }

    #[test]
    fn bytes_and_ascii_cs_need_the_same_characters() {
        assert_eq!(
            find(&["a", "A"], "utf8mb4_bin", "A").unwrap().as_deref(),
            Some("A")
        );
        assert_eq!(find(&["a", "b"], "binary", "A").unwrap(), None);
        assert_eq!(find(&["é", "b"], "utf8mb4_bin", "É").unwrap(), None);
        assert_eq!(find(&["a", "b"], "utf8mb4_0900_as_cs", "B").unwrap(), None);
        assert_eq!(
            find(&["a", "b"], "latin1_general_cs", "a")
                .unwrap()
                .as_deref(),
            Some("a")
        );
    }

    #[test]
    fn rules_not_reproduced_refuse_unless_the_characters_match() {
        assert_eq!(
            find(&["i", "ı"], "utf8mb4_turkish_ci", "ı")
                .unwrap()
                .as_deref(),
            Some("ı")
        );
        let e = find(&["i", "ı"], "utf8mb4_turkish_ci", "I").unwrap_err();
        assert_eq!(
            e.message,
            "거부: 'I' 와 글자까지 같은 멤버가 없는데, 콜레이션 utf8mb4_turkish_ci 이 대소문자·악센트·언어별 글자를 견주는 규칙은 재현하지 않습니다 (멤버와 같은 글자로 쓰세요)"
        );
        // ASCII 가 아닌 글자는 표준 _ci 여도 재현하지 않는다
        assert!(find(&["Ä", "b"], "utf8mb4_general_ci", "ä").is_err());
        assert!(find(&["é", "b"], "utf8mb4_0900_as_cs", "É").is_err());
        // 잰 ASCII 밖의 제어 문자 (UCA 가 무시하는 글자)
        assert!(find(&["a", "b"], "utf8mb4_0900_ai_ci", "a\u{1}").is_err());
        // 멤버에 ASCII 밖 글자가 있으면 ASCII 값도 대소문자를 무시해 견주지 않는다
        assert!(find(&["café", "b"], "utf8mb4_0900_ai_ci", "B").is_err());
        assert_eq!(
            find(&["café", "b"], "utf8mb4_0900_ai_ci", "b")
                .unwrap()
                .as_deref(),
            Some("b")
        );
        // 탭~CR 과 공백~물결은 잰 글자다
        assert_eq!(
            find(&["a\tb", "c"], "utf8mb4_general_ci", "A\tB")
                .unwrap()
                .as_deref(),
            Some("a\tb")
        );
    }
}
