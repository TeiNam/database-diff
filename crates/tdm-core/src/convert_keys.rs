//! convert-keys.ts: CONVERT TO CHARACTER SET 직후 인덱스 키 길이 판정 (InnoDB 키 한도, error 1071).
//! 8.4 실측: 키 파트 하나는 DYNAMIC/COMPRESSED 3072바이트·COMPACT/REDUNDANT 767바이트, 인덱스 전체는 3072바이트까지.
//! ROW_FORMAT 변경은 CONVERT 와 같은 ALTER 에 들어가므로 한도는 TARGET 행 저장 형식으로 정한다 (DYNAMIC→COMPACT + CONVERT 도 767)

use std::collections::HashMap;
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::js::to_number;
use crate::model::{Column, Index, IndexKind, Table};

const TOTAL_LIMIT: f64 = 3072.0;
const PART_LIMIT: f64 = 3072.0;
/// COMPACT·REDUNDANT
const SMALL_PART_LIMIT: f64 = 767.0;
const SMALL_ROW_FORMATS: &[&str] = &["COMPACT", "REDUNDANT"];

/// 문자 하나의 최대 바이트 (MySQL 8.4 SHOW CHARACTER SET 의 Maxlen). 모르는 문자셋은 가장 큰 값 4 로 본다 (안전 쪽)
const MULTI_BYTE: &[(&str, f64)] = &[
    ("utf8mb4", 4.0),
    ("utf8mb3", 3.0),
    ("utf8", 3.0),
    ("ucs2", 2.0),
    ("utf16", 4.0),
    ("utf16le", 4.0),
    ("utf32", 4.0),
    ("big5", 2.0),
    ("cp932", 2.0),
    ("euckr", 2.0),
    ("gb2312", 2.0),
    ("gbk", 2.0),
    ("sjis", 2.0),
    ("ujis", 3.0),
    ("eucjpms", 3.0),
    ("gb18030", 4.0),
];
const SINGLE_BYTE: &[&str] = &[
    "ascii", "binary", "latin1", "latin2", "latin5", "latin7", "cp1250", "cp1251", "cp1256",
    "cp1257", "cp850", "cp852", "cp866", "koi8r", "koi8u", "greek", "hebrew", "armscii8", "dec8",
    "swe7", "hp8", "keybcs2", "macce", "macroman", "geostd8", "tis620",
];
const UNKNOWN_MAXLEN: f64 = 4.0;

/// 이름은 toLowerCase 로 찾는다. TS 는 `MULTI_BYTE[c]` 라 'constructor'·'__proto__' 가 프로토타입 값을 찾지만 여기서는 모르는 문자셋(4)이다
pub fn charset_maxlen(charset: &str) -> f64 {
    let c = charset.to_lowercase();
    if SINGLE_BYTE.contains(&c.as_str()) {
        return 1.0;
    }
    MULTI_BYTE
        .iter()
        .find(|(name, _)| *name == c)
        .map_or(UNKNOWN_MAXLEN, |&(_, maxlen)| maxlen)
}

fn type_regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("상수 정규식")
}

static CHAR_TYPE: LazyLock<Regex> = LazyLock::new(|| type_regex(r"(?i)^(?:var)?char\((\d+)\)"));
static BINARY_TYPE: LazyLock<Regex> = LazyLock::new(|| type_regex(r"(?i)^(?:var)?binary\((\d+)\)"));
static TEXT_TYPE: LazyLock<Regex> =
    LazyLock::new(|| type_regex(r"(?i)^(?:tiny|medium|long)?text\b"));
static BLOB_TYPE: LazyLock<Regex> =
    LazyLock::new(|| type_regex(r"(?i)^(?:tiny|medium|long)?blob\b"));

/// 키 파트 하나의 바이트. 문자 컬럼은 (prefix 또는 문자 길이) × maxlen, 이진 컬럼은 바이트 그대로.
/// 식 키 파트·그 밖의 타입(숫자·enum 등)은 문자셋과 무관하거나 알 수 없어 0 으로 센다. column_type 은 컬럼의 `type` (TS 는 `Pick<Column, 'type'>`)
pub fn part_bytes(column_type: Option<&str>, length: Option<f64>, maxlen: f64) -> f64 {
    let Some(t) = column_type else {
        return 0.0;
    };
    if let Some(chars) = CHAR_TYPE.captures(t) {
        return length.unwrap_or_else(|| to_number(&chars[1])) * maxlen;
    }
    if TEXT_TYPE.is_match(t) {
        return length.unwrap_or(0.0) * maxlen;
    }
    if let Some(bytes) = BINARY_TYPE.captures(t) {
        return length.unwrap_or_else(|| to_number(&bytes[1]));
    }
    if BLOB_TYPE.is_match(t) {
        length.unwrap_or(0.0)
    } else {
        0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyLimit {
    pub part: f64,
    pub total: f64,
}

pub fn key_limit(row_format: Option<&str>) -> KeyLimit {
    let small = row_format.is_some_and(|f| SMALL_ROW_FORMATS.contains(&f.to_uppercase().as_str()));
    KeyLimit {
        part: if small { SMALL_PART_LIMIT } else { PART_LIMIT },
        total: TOTAL_LIMIT,
    }
}

pub fn row_format_of(t: &Table) -> Option<&str> {
    t.options
        .iter()
        .find(|o| o.key == "ROW_FORMAT")
        .map(|o| o.value.as_str())
}

/// 모든 문자 컬럼이 maxlen 바이트 문자셋일 때 한도를 넘는 B-tree 인덱스 이름 (FULLTEXT·SPATIAL 은 키 길이 한도가 다르다)
pub fn oversized_indexes(
    indexes: &[Index],
    columns: &[Column],
    maxlen: f64,
    limit: KeyLimit,
) -> Vec<String> {
    // 이름이 겹치면 뒤의 컬럼이 이긴다 (TS 의 new Map)
    let by_name: HashMap<&str, &Column> = columns.iter().map(|c| (c.name.as_str(), c)).collect();
    let column_type = |name: &str| by_name.get(name).map(|c| c.r#type.as_str());
    indexes
        .iter()
        .filter(|i| !matches!(i.kind, IndexKind::Fulltext | IndexKind::Spatial))
        .filter(|i| {
            let parts: Vec<f64> = i
                .parts
                .iter()
                .map(|p| {
                    p.column
                        .as_deref()
                        .map_or(0.0, |c| part_bytes(column_type(c), p.length, maxlen))
                })
                .collect();
            parts.iter().any(|&b| b > limit.part)
                || parts.iter().fold(0.0, |a, b| a + b) > limit.total
        })
        .map(|i| i.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js::StoredNum;
    use crate::model::{IndexKind, IndexPart};

    fn column(name: &str, r#type: &str) -> Column {
        Column {
            name: name.into(),
            r#type: r#type.into(),
            charset: None,
            collation: None,
            generated: None,
            nullable: true,
            srid: StoredNum::Absent,
            storage: None,
            column_format: None,
            invisible: false,
            default: None,
            on_update: None,
            auto_increment: false,
            comment: None,
            unknown: None,
        }
    }

    fn index(parts: &[(&str, Option<f64>)]) -> Index {
        Index {
            name: "ix".into(),
            kind: IndexKind::Index,
            parts: parts
                .iter()
                .map(|&(column, length)| IndexPart {
                    column: Some(column.into()),
                    expr: None,
                    length,
                    desc: false,
                })
                .collect(),
            using: None,
            key_block_size: StoredNum::Absent,
            parser: None,
            comment: None,
            invisible: false,
            unknown: None,
        }
    }

    /// TS: CONVERT 직후 키 길이 일반 판정 › 키 바이트 = 문자 길이(prefix 반영) × 새 문자셋 maxlen, 한도는 TARGET 행 저장 형식 (COMPACT 키 파트 767·전체 3072)
    #[test]
    fn key_bytes_follow_prefix_maxlen_and_row_format() {
        let cols = [column("a", "varchar(250)"), column("b", "varbinary(800)")];
        let over = |parts: &[(&str, Option<f64>)], row_format: Option<&str>| {
            oversized_indexes(&[index(parts)], &cols, 4.0, key_limit(row_format))
        };
        assert_eq!(over(&[("a", None)], Some("COMPACT")), ["ix"]);
        assert!(over(&[("a", None)], None).is_empty());
        assert!(over(&[("a", Some(191.0))], Some("REDUNDANT")).is_empty());
        assert_eq!(over(&[("b", None)], Some("COMPACT")), ["ix"]);
        assert_eq!(
            over(
                &[("a", None), ("a", None), ("a", None), ("b", None)],
                Some("DYNAMIC")
            ),
            ["ix"]
        );
    }

    /// 타입 정규식은 ASCII 대소문자·ASCII 숫자·`\b` 로 본다. 아주 큰 길이는 JS 수(f64)로 곱한다
    #[test]
    fn part_bytes_reads_type_like_ts() {
        let cases = [
            (Some("VARCHAR(10)"), None, 40.0),
            (Some("char(10) CHARACTER SET x"), None, 40.0),
            (Some("varchar(١٠)"), None, 0.0),
            (Some("text"), Some(100.0), 400.0),
            (Some("mediumtext"), None, 0.0),
            (Some("textual"), Some(5.0), 0.0),
            (Some("texté"), Some(2.0), 8.0),
            (Some("varbinary(800)"), None, 800.0),
            (Some("varbinary(800)"), Some(10.0), 10.0),
            (Some("longblob"), Some(5.0), 5.0),
            (Some("blobby"), Some(5.0), 0.0),
            (Some("int"), Some(5.0), 0.0),
            (None, Some(5.0), 0.0),
            (Some("char(99999999999999999999999)"), None, 4e23),
        ];
        for (r#type, length, expected) in cases {
            assert_eq!(part_bytes(r#type, length, 4.0), expected, "{type:?}");
        }
    }

    /// 문자셋 이름은 toLowerCase 로 찾고 모르면 4 다 (전각 ＵＴＦ８ 은 utf8 이 아니다)
    #[test]
    fn charset_maxlen_lowercases_and_defaults_to_four() {
        assert_eq!(
            ["UTF8MB4", "Latin1", "utf8", "ucs2", "nope", "ＵＴＦ８"].map(charset_maxlen),
            [4.0, 1.0, 3.0, 2.0, 4.0, 4.0]
        );
    }

    /// COMPACT·REDUNDANT(대소문자 무시)만 키 파트 767 이다. 없거나 빈 값은 3072
    #[test]
    fn key_limit_depends_on_row_format() {
        let small = KeyLimit {
            part: 767.0,
            total: 3072.0,
        };
        let large = KeyLimit {
            part: 3072.0,
            total: 3072.0,
        };
        assert_eq!(
            [
                Some("compact"),
                Some("Redundant"),
                Some("DYNAMIC"),
                None,
                Some("")
            ]
            .map(key_limit),
            [small, small, large, large, large]
        );
    }
}
