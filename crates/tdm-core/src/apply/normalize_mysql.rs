//! apply/normalize-mysql.ts: 사람이 쓴 타입·기본값·문자셋을 MySQL SHOW CREATE 모양으로 맞춘다 (8.0/8.4).
//! 규칙마다 test:mysql 의 ALTER 시나리오(test/apply.int.test.ts)가 실제 MySQL 결과와 비교한다
mod bigint;
mod defaults;

use std::collections::HashSet;
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::apply::float_default::assert_float_size;
use crate::apply::limits::MAX_VARCHAR_BYTES;
use crate::apply::lists::split_list;
use crate::apply::types::{ApplyDefaults, ColumnSpec, DefaultSpec, NowSpec, RE_EXPORT, fail};
use crate::convert_keys::{charset_maxlen, part_bytes};
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::js::{SPACE_CLASS, StoredNum, number_to_string, regex, to_number};
use crate::lexer::{Token, TokenType, quote_string, tokenize};
use crate::model::{Column, TableOption};
use crate::normalize::normalize_type;

pub use defaults::normalize_default;

pub const INT_TYPES: [&str; 5] = ["tinyint", "smallint", "mediumint", "int", "bigint"];
const NUMERIC_EXTRA: [&str; 3] = ["decimal", "float", "double"];
/// 문자셋·콜레이션이 붙는 타입
pub const CHARSET_TYPES: [&str; 8] = [
    "char",
    "varchar",
    "tinytext",
    "text",
    "mediumtext",
    "longtext",
    "enum",
    "set",
];
pub const BLOB_TYPES: [&str; 8] = [
    "tinytext",
    "text",
    "mediumtext",
    "longtext",
    "tinyblob",
    "blob",
    "mediumblob",
    "longblob",
];
/// 리터럴 기본값을 쓸 수 없는 타입 (MySQL 1101) 중 BLOB_TYPES 밖의 것. 그중 TEXT·BLOB 계열만 NULL 허용이어도 SHOW CREATE 에 DEFAULT NULL 이 없고, JSON·GEOMETRY 계열은 찍힌다
const NO_LITERAL_EXTRA: [&str; 10] = [
    "json",
    "geometry",
    "point",
    "linestring",
    "polygon",
    "multipoint",
    "multilinestring",
    "multipolygon",
    "geometrycollection",
    "geomcollection",
];
const KNOWN_EXTRA: [&str; 8] = [
    "bit",
    "date",
    "datetime",
    "timestamp",
    "time",
    "year",
    "binary",
    "varbinary",
];
const TWO_ARGS: [&str; 3] = ["decimal", "float", "double"];
/// AUTO_INCREMENT 를 쓸 수 있는 타입은 정수뿐이다. FLOAT·DOUBLE 은 8.0.46 이 받고 8.4.11 은 1063 이라 8.4 규칙을 따른다 (스펙 4장)
const FLOAT_TYPES: [&str; 2] = ["float", "double"];
const ALIASES: [(&str, &str); 12] = [
    ("integer", "int"),
    ("int1", "tinyint"),
    ("int2", "smallint"),
    ("int3", "mediumint"),
    ("int4", "int"),
    ("int8", "bigint"),
    ("middleint", "mediumint"),
    ("dec", "decimal"),
    ("numeric", "decimal"),
    ("fixed", "decimal"),
    ("real", "double"),
    ("character", "char"),
];

pub fn is_int_type(base: &str) -> bool {
    INT_TYPES.contains(&base)
}

fn is_numeric(base: &str) -> bool {
    is_int_type(base) || NUMERIC_EXTRA.contains(&base)
}

pub fn is_charset_type(base: &str) -> bool {
    CHARSET_TYPES.contains(&base)
}

pub fn is_blob_type(base: &str) -> bool {
    BLOB_TYPES.contains(&base)
}

/// TS `NO_LITERAL_DEFAULT.has(base)`
pub fn is_no_literal_default(base: &str) -> bool {
    is_blob_type(base) || NO_LITERAL_EXTRA.contains(&base)
}

fn is_known(name: &str) -> bool {
    is_numeric(name)
        || is_charset_type(name)
        || is_no_literal_default(name)
        || KNOWN_EXTRA.contains(&name)
}

fn rejected(word: &str) -> Option<String> {
    let national = || {
        format!("NATIONAL·NCHAR 타입은 문자셋이 따로 붙어 1차 지원 범위가 아닙니다 — {RE_EXPORT}")
    };
    match word {
        "serial" => Some(format!(
            "SERIAL 은 UNIQUE 인덱스가 따로 생겨 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        )),
        "national" | "nchar" | "nvarchar" => Some(national()),
        "long" => Some(format!(
            "LONG·LONG VARCHAR 는 1차 지원 범위가 아닙니다 (MEDIUMTEXT 로 쓰면 됩니다) — {RE_EXPORT}"
        )),
        _ => None,
    }
}

/// TS `/^\w+/` (ASCII 단어 글자)
pub fn base_type(t: &str) -> &str {
    let end = t
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    &t[..end]
}

/// 'INT(11) UNSIGNED' → 'int unsigned', 'DECIMAL' → 'decimal(10,0)', "ENUM('a' , \"b\")" → "enum('a','b')"
pub fn normalize_user_type(src: &str) -> Result<String, CoreError> {
    let toks = tokenize(src)?;
    let mut c = Cursor::new(&toks, src);
    let first = c.next()?;
    if first.t != TokenType::Word {
        return fail(format!("타입이 필요합니다: {src}"));
    }
    let word = first.v.to_lowercase();
    if let Some(reason) = rejected(&word) {
        return fail(reason);
    }
    if word == "bool" || word == "boolean" {
        return if c.done() {
            Ok("tinyint(1)".into())
        } else {
            fail(format!("BOOLEAN 뒤에는 수식어를 쓸 수 없습니다: {src}"))
        };
    }
    if word == "double" {
        c.accept_word(&["PRECISION"]);
    }
    // CHARACTER VARYING(n)·CHAR VARYING(n) = VARCHAR(n)
    let varying = (word == "char" || word == "character") && c.accept_word(&["VARYING"]);
    let name = if varying {
        "varchar"
    } else {
        ALIASES
            .iter()
            .find(|(from, _)| *from == word)
            .map_or(word.as_str(), |(_, to)| to)
    };
    if !is_known(name) {
        return fail(format!("지원하지 않는 타입입니다: {}", first.v));
    }
    let inner = if c.is_op("(") {
        Some(c.paren_tokens()?)
    } else {
        None
    };
    let mut unsigned = false;
    while let Some(t) = c.peek(0) {
        if c.accept_word(&["UNSIGNED"]) {
            unsigned = true;
        } else if c.accept_word(&["SIGNED"]) {
            unsigned = false;
        } else if c.is_word(&["ZEROFILL"]) {
            return fail(format!(
                "ZEROFILL 은 1차 지원 범위가 아닙니다 (MySQL 8.0.17 부터 폐기 예정) — {RE_EXPORT}"
            ));
        } else {
            return fail(format!("알 수 없는 타입 수식어: {}", t.v));
        }
    }
    if unsigned && !is_numeric(name) {
        return fail(format!("UNSIGNED 는 숫자 타입에만 쓸 수 있습니다: {src}"));
    }
    let typed = with_args(name, inner, src)?;
    Ok(if unsigned {
        format!("{typed} unsigned")
    } else {
        typed
    })
}

/// 타입 인자 하나: 10진 숫자 토큰을 JS 수 표기로 (TS `String(Number(d))` — 앞 0 을 떼고 아주 큰 수는 지수 표기다)
fn type_arg(part: &[Token], src: &str) -> Result<String, CoreError> {
    match part {
        [t] if t.t == TokenType::Number
            && !t.v.is_empty()
            && t.v.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Ok(number_to_string(to_number(&t.v)))
        }
        _ => fail(format!("타입 인자가 올바르지 않습니다: {src}")),
    }
}

fn with_args(name: &str, inner: Option<&[Token]>, src: &str) -> Result<String, CoreError> {
    if name == "enum" || name == "set" {
        let values: Vec<String> = enum_values(inner, src)?
            .iter()
            .map(|v| quote_string(v))
            .collect();
        return Ok(format!("{name}({})", values.join(",")));
    }
    // 빈 괄호는 split_list 보다 먼저 봐서 어느 타입인지 메시지에 남긴다
    if inner.is_some_and(<[Token]>::is_empty) {
        return fail(format!("타입 인자가 비었습니다: {src} (MySQL 1064)"));
    }
    let args = match inner {
        None => None,
        Some(toks) => Some(
            split_list(toks, "타입 인자")?
                .into_iter()
                .map(|part| type_arg(part, src))
                .collect::<Result<Vec<_>, _>>()?,
        ),
    };
    let max_args = if TWO_ARGS.contains(&name) { 2 } else { 1 };
    if args.as_ref().is_some_and(|a| a.len() > max_args) {
        return fail(format!("타입 인자가 너무 많습니다: {src}"));
    }
    if let (true, Some([p, s])) = (FLOAT_TYPES.contains(&name), args.as_deref()) {
        assert_float_size(&name.to_uppercase(), to_number(p), to_number(s))?;
    }
    let first = args.as_ref().and_then(|a| a.first()).map(String::as_str);
    let joined = || args.as_ref().map(|a| a.join(","));
    match name {
        "decimal" => Ok(format!(
            "decimal({},{})",
            first.unwrap_or("10"),
            args.as_ref()
                .and_then(|a| a.get(1))
                .map_or("0", String::as_str)
        )),
        "char" | "binary" | "bit" => Ok(format!("{name}({})", first.unwrap_or("1"))),
        "varchar" | "varbinary" => match first {
            Some(n) => Ok(format!("{name}({n})")),
            None => fail(format!(
                "{} 는 길이가 필요합니다 (MySQL 1064)",
                name.to_uppercase()
            )),
        },
        "float" => Ok(match args.as_deref() {
            None => "float".into(),
            Some([n]) => if to_number(n) <= 24.0 {
                "float"
            } else {
                "double"
            }
            .into(),
            Some(_) => format!("float({})", joined().unwrap_or_default()),
        }),
        "double" => Ok(joined().map_or_else(|| "double".into(), |a| format!("double({a})"))),
        "year" => match first {
            None | Some("4") => Ok("year".into()),
            Some(_) => fail("YEAR(2) 는 MySQL 8.0 에서 지원하지 않습니다"),
        },
        "datetime" | "timestamp" | "time" => {
            if first.is_some_and(|n| to_number(n) > 6.0) {
                return fail(format!(
                    "소수 초 자릿수는 0~6 이어야 합니다: {src} (MySQL 1426)"
                ));
            }
            Ok(match first {
                Some(n) if n != "0" => format!("{name}({n})"),
                _ => name.to_owned(),
            })
        }
        // int(11) → int, tinyint(1) 유지
        _ if is_int_type(name) => Ok(normalize_type(
            &first.map_or_else(|| name.to_owned(), |n| format!("{name}({n})")),
        )),
        _ if first.is_some() => fail(format!(
            "{}(n) 은 1차 지원 범위가 아닙니다 (MySQL 이 길이로 타입을 고릅니다) — {RE_EXPORT}",
            name.to_uppercase()
        )),
        _ => Ok(name.to_owned()),
    }
}

/// 끝의 공백(U+0020)만 지운다 — MySQL 이 ENUM·SET 값에 하는 일이라 탭·줄바꿈·NBSP 는 남는다 (뒤에서부터 세어 선형이다)
pub fn trim_trailing_spaces(text: &str) -> &str {
    text.trim_end_matches(' ')
}

/// MySQL 은 ENUM·SET 값 끝 공백을 지운다. 대소문자만 다른 같은 값이면 1291
fn enum_values(inner: Option<&[Token]>, src: &str) -> Result<Vec<String>, CoreError> {
    let parts = match inner {
        Some(toks) => split_list(toks, "ENUM·SET 값")?,
        None => Vec::new(),
    };
    let mut values = Vec::with_capacity(parts.len());
    for part in parts {
        match part {
            [t] if t.t == TokenType::String => values.push(trim_trailing_spaces(&t.v).to_owned()),
            _ => return fail(format!("ENUM·SET 값은 문자열이어야 합니다: {src}")),
        }
    }
    if values.is_empty() {
        return fail(format!("ENUM·SET 값이 없습니다: {src}"));
    }
    let mut seen = HashSet::with_capacity(values.len());
    for v in &values {
        if !seen.insert(v.to_lowercase()) {
            return fail(format!("ENUM·SET 값 '{v}' 이 두 번 있습니다 (MySQL 1291)"));
        }
    }
    Ok(values)
}

pub fn enum_members(t: &str) -> Result<Vec<String>, CoreError> {
    Ok(tokenize(t)?
        .into_iter()
        .filter(|t| t.t == TokenType::String)
        .map(|t| t.v)
        .collect())
}

/// 문자셋의 기본(primary) 콜레이션 — MySQL 8.0/8.4 SHOW CHARACTER SET 의 Default collation
const PRIMARY_COLLATION: [(&str, &str); 28] = [
    ("utf8mb4", "utf8mb4_0900_ai_ci"),
    ("utf8mb3", "utf8mb3_general_ci"),
    ("latin1", "latin1_swedish_ci"),
    ("latin2", "latin2_general_ci"),
    ("ascii", "ascii_general_ci"),
    ("binary", "binary"),
    ("ucs2", "ucs2_general_ci"),
    ("utf16", "utf16_general_ci"),
    ("utf16le", "utf16le_general_ci"),
    ("utf32", "utf32_general_ci"),
    ("euckr", "euckr_korean_ci"),
    ("gbk", "gbk_chinese_ci"),
    ("gb2312", "gb2312_chinese_ci"),
    ("gb18030", "gb18030_chinese_ci"),
    ("big5", "big5_chinese_ci"),
    ("sjis", "sjis_japanese_ci"),
    ("ujis", "ujis_japanese_ci"),
    ("cp932", "cp932_japanese_ci"),
    ("eucjpms", "eucjpms_japanese_ci"),
    ("cp1250", "cp1250_general_ci"),
    ("cp1251", "cp1251_general_ci"),
    ("cp1256", "cp1256_general_ci"),
    ("cp1257", "cp1257_general_ci"),
    ("greek", "greek_general_ci"),
    ("hebrew", "hebrew_general_ci"),
    ("tis620", "tis620_thai_ci"),
    ("koi8r", "koi8r_general_ci"),
    ("koi8u", "koi8u_general_ci"),
];

fn known_charset(cs: &str) -> Option<&'static str> {
    PRIMARY_COLLATION
        .iter()
        .find(|(name, _)| *name == cs)
        .map(|(name, _)| *name)
}

pub fn canonical_charset(name: &str) -> Result<&'static str, CoreError> {
    let lower = name.to_lowercase();
    let cs = if lower == "utf8" {
        "utf8mb3"
    } else {
        lower.as_str()
    };
    known_charset(cs).map_or_else(
        || fail(format!("알 수 없는 문자셋입니다: {name} (MySQL 1115)")),
        Ok,
    )
}

/// 콜레이션 이름은 SHOW CREATE 에 따옴표 없이 찍히므로 이름 전체가 \w+ 여야 한다 (charset_of_collation 은 접두어만 본다)
pub fn canonical_collation(name: &str) -> Result<String, CoreError> {
    let lower = name.to_lowercase();
    let coll = match lower.strip_prefix("utf8_") {
        Some(rest) => format!("utf8mb3_{rest}"),
        None => lower,
    };
    if coll.is_empty() || !coll.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return fail(format!("알 수 없는 콜레이션입니다: {name} (MySQL 1273)"));
    }
    charset_of_collation(&coll)?;
    Ok(coll)
}

pub fn charset_of_collation(coll: &str) -> Result<&'static str, CoreError> {
    let cs = if coll == "binary" {
        "binary"
    } else {
        coll.split('_').next().unwrap_or_default()
    };
    known_charset(cs).map_or_else(
        || fail(format!("알 수 없는 콜레이션입니다: {coll} (MySQL 1273)")),
        Ok,
    )
}

pub fn primary_collation(cs: &str) -> Result<&'static str, CoreError> {
    known_primary_collation(cs).map_or_else(
        || fail(format!("알 수 없는 문자셋입니다: {cs} (MySQL 1115)")),
        Ok,
    )
}

/// primary_collation 과 같되 표에 없는 문자셋이면 None (세션 문자셋은 이름을 검사하지 않고 따라간다 — client-charset.ts)
pub fn known_primary_collation(cs: &str) -> Option<&'static str> {
    PRIMARY_COLLATION
        .iter()
        .find(|(name, _)| *name == cs)
        .map(|(_, coll)| *coll)
}

/// TS `TableCharset { charset, collation }` — ApplyDefaults 와 같은 모양이라 같은 타입을 쓴다
pub type TableCharset = ApplyDefaults;

/// TS `Pick<Column, 'charset' | 'collation'>` (쓴 값이면 ColumnSpec 의 것, 결과면 SHOW CREATE 표기)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnCharset {
    pub charset: Option<String>,
    pub collation: Option<String>,
}

/// TS 참거짓: 빈 문자열은 쓰지 않은 것이다
fn written(v: &Option<String>) -> Option<&str> {
    v.as_deref().filter(|s| !s.is_empty())
}

/// 테이블 기본 문자셋 (SHOW CREATE 의 DEFAULT CHARSET=·COLLATE= 옵션). 없으면 스키마 기본값
pub fn table_charset(
    options: &[TableOption],
    defaults: &TableCharset,
) -> Result<TableCharset, CoreError> {
    let value = |keys: &[&str]| {
        options
            .iter()
            .find(|o| keys.contains(&o.key.as_str()))
            .map(|o| o.value.as_str())
            .filter(|v| !v.is_empty())
    };
    let charset_raw = value(&[
        "DEFAULT CHARSET",
        "CHARSET",
        "DEFAULT CHARACTER SET",
        "CHARACTER SET",
    ]);
    let collation = match (value(&["COLLATE", "DEFAULT COLLATE"]), charset_raw) {
        (Some(raw), _) => canonical_collation(raw)?,
        (None, Some(raw)) => primary_collation(canonical_charset(raw)?)?.to_owned(),
        (None, None) => defaults.collation.clone(),
    };
    Ok(TableCharset {
        charset: charset_of_collation(&collation)?.to_owned(),
        collation,
    })
}

/// 컬럼 문자셋 표기 (SHOW CREATE 규칙, MySQL 8.0.46·8.4.11 실측): CHARACTER SET·COLLATE 를 하나라도 쓴 컬럼은 테이블 기본과 같아도 둘 다 남긴다.
/// 쓰지 않은 컬럼은 테이블 기본을 물려받고, 그 콜레이션이 문자셋의 기본(primary)이 아닐 때만 COLLATE 하나가 남는다. MODIFY·CHANGE 도 옛 컬럼의 문자셋을 물려받지 않는다
pub fn column_charset(
    t: &str,
    given: &ColumnCharset,
    table: &TableCharset,
) -> Result<ColumnCharset, CoreError> {
    let base = base_type(t);
    let (charset_raw, collation_raw) = (written(&given.charset), written(&given.collation));
    if !is_charset_type(base) {
        if charset_raw.is_some() || collation_raw.is_some() {
            return fail(format!(
                "문자열이 아닌 타입에는 CHARACTER SET·COLLATE 를 쓸 수 없습니다: {t}"
            ));
        }
        return Ok(ColumnCharset::default());
    }
    if charset_raw.is_none() && collation_raw.is_none() {
        // 기본 문자셋이 binary 인 테이블: MySQL 은 CHAR·VARCHAR·TEXT 를 BINARY·VARBINARY·BLOB 으로 바꾼다 (ENUM·SET 은 그대로)
        if table.charset == "binary" && base != "enum" && base != "set" {
            return fail(format!(
                "기본 문자셋이 binary 인 테이블의 {t} 은 MySQL 이 BINARY·VARBINARY·BLOB 으로 바꿔 1차 지원 범위가 아닙니다 (이진 타입을 직접 쓰세요) — {RE_EXPORT}"
            ));
        }
        let inherited = (table.collation != primary_collation(&table.charset)?)
            .then(|| table.collation.clone());
        return Ok(ColumnCharset {
            charset: None,
            collation: inherited,
        });
    }
    let charset = match charset_raw {
        Some(cs) => canonical_charset(cs)?,
        // 둘 다 없는 경우는 위에서 돌려보냈다
        None => charset_of_collation(&canonical_collation(collation_raw.unwrap_or_default())?)?,
    };
    let collation = match collation_raw {
        Some(coll) => canonical_collation(coll)?,
        None => primary_collation(charset)?.to_owned(),
    };
    if charset_of_collation(&collation)? != charset {
        return fail(format!(
            "COLLATE {collation} 은 문자셋 {charset} 의 콜레이션이 아닙니다 (MySQL 1253)"
        ));
    }
    if charset == "binary" {
        return fail(format!(
            "CHARACTER SET binary 는 MySQL 이 컬럼 타입을 VARBINARY·BLOB 으로 바꿔 1차 지원 범위가 아닙니다 (VARBINARY·BLOB 타입을 직접 쓰세요) — {RE_EXPORT}"
        ));
    }
    Ok(ColumnCharset {
        charset: Some(charset.to_owned()),
        collation: Some(collation),
    })
}

/// 컬럼의 실제 콜레이션 (문자열 타입이 아니면 '')
pub fn effective_collation(col: &Column, table: &TableCharset) -> Result<String, CoreError> {
    if !is_charset_type(base_type(&col.r#type)) {
        return Ok(String::new());
    }
    match (&col.collation, written(&col.charset)) {
        (Some(coll), _) => Ok(coll.clone()),
        (None, Some(cs)) => Ok(primary_collation(canonical_charset(cs)?)?.to_owned()),
        (None, None) => Ok(table.collation.clone()),
    }
}

/// 컬럼의 글자당 최대 바이트 (SHOW CHARACTER SET 의 Maxlen): 문자열 타입은 실제 문자셋의 값이고, 이진 타입은 바이트가 글자라 1 이다.
/// 콜레이션 이름의 앞부분으로 문자셋을 읽어 기준 덤프의 옛 이름(utf8_general_ci)에도 던지지 않는다
pub fn column_maxlen(col: &Column, table: &TableCharset) -> f64 {
    if !is_charset_type(base_type(&col.r#type)) {
        return 1.0;
    }
    let charset = match (&col.collation, &col.charset) {
        (Some(coll), _) => coll.split('_').next().unwrap_or_default(),
        (None, Some(cs)) => cs.as_str(),
        (None, None) => table.charset.as_str(),
    };
    charset_maxlen(charset)
}

/// VARCHAR·VARBINARY 바이트 한도: 엄격하지 않은 세션은 넘는 컬럼을 TEXT·BLOB 계열로 바꿔 받는다. 행 크기 한도(1118)는 보지 않는다
fn assert_varchar_bytes(col: &Column, table: &TableCharset) -> Result<(), CoreError> {
    let base = base_type(&col.r#type);
    if base != "varchar" && base != "varbinary" {
        return Ok(());
    }
    let bytes = part_bytes(Some(&col.r#type), None, column_maxlen(col, table));
    if bytes <= f64::from(MAX_VARCHAR_BYTES) {
        return Ok(());
    }
    fail(format!(
        "컬럼 `{}` 의 {} 은 {} 바이트로 {MAX_VARCHAR_BYTES} 바이트를 넘습니다 — 엄격 SQL_MODE 의 MySQL 은 1074 로 거부하고, 엄격하지 않은 세션은 TEXT·BLOB 계열로 바꿔 받습니다 — {RE_EXPORT}",
        col.name,
        col.r#type,
        number_to_string(bytes)
    ))
}

static FSP: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:datetime|timestamp|time)\((\d)\)"));

fn fsp_of(t: &str) -> usize {
    FSP.captures(t)
        .and_then(|m| m.get(1))
        .and_then(|g| g.as_str().parse().ok())
        .unwrap_or(0)
}

pub const ER_INVALID_DEFAULT: u32 = 1067;
pub const ER_INVALID_ON_UPDATE: u32 = 1294;

/// CURRENT_TIMESTAMP 기본값·ON UPDATE: DATETIME·TIMESTAMP 에만, 소수 초 자릿수는 컬럼과 같아야 한다. errno: 기본값이 잘못되면 1067, ON UPDATE 가 잘못되면 1294
pub fn now_text(t: &str, now: &NowSpec, what: &str, errno: u32) -> Result<String, CoreError> {
    let base = base_type(t);
    if base != "datetime" && base != "timestamp" {
        return fail(format!(
            "{what} CURRENT_TIMESTAMP 은 DATETIME·TIMESTAMP 에만 쓸 수 있습니다 (MySQL {errno})"
        ));
    }
    if now.fsp.unwrap_or(0) != fsp_of(t) {
        return fail(format!(
            "{what} CURRENT_TIMESTAMP 의 소수 초 자릿수가 컬럼({t})과 다릅니다 (MySQL {errno})"
        ));
    }
    Ok(match now.fsp {
        Some(fsp) if fsp > 0 => format!("CURRENT_TIMESTAMP({fsp})"),
        _ => "CURRENT_TIMESTAMP".into(),
    })
}

/// 4바이트 문자(이모지 등, U+10000 이상): SHOW CREATE 는 COMMENT·ENUM·SET 값의 그 문자를 '?' 로, 문자열 DEFAULT 는 통째로 16진수로 바꿔 찍는다.
/// 그대로 저장하면 재추출한 덤프와 달라 1차에서는 거부한다 (TS `/[\u{10000}-\u{10FFFF}]/u`)
pub fn assert_bmp_text(text: &str, place: &str) -> Result<(), CoreError> {
    if text.chars().any(|c| u32::from(c) >= 0x10000) {
        return fail(format!(
            "{place}에 4바이트 문자(이모지 등)가 있습니다 — MySQL 이 SHOW CREATE 에서 '?' 나 16진수로 바꿔 찍어 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        ));
    }
    Ok(())
}

/// 사람이 쓴 컬럼 정의 → SHOW CREATE 모양 Column (table: 이 컬럼이 들어갈 테이블의 기본 문자셋)
pub fn finalize_column(spec: &ColumnSpec, table: &TableCharset) -> Result<Column, CoreError> {
    let base = base_type(&spec.r#type);
    let name = &spec.name;
    if spec.primary_key && spec.nullable == Some(true) {
        return fail(format!(
            "PRIMARY KEY 컬럼 `{name}` 은 NULL 일 수 없습니다 (MySQL 1171)"
        ));
    }
    if spec.auto_increment && FLOAT_TYPES.contains(&base) {
        return fail(format!(
            "AUTO_INCREMENT 는 FLOAT·DOUBLE 컬럼에 쓸 수 없습니다: `{name}` (MySQL 8.4 1063 — 8.0 은 받지만 1차에서는 8.4 규칙을 따릅니다)"
        ));
    }
    if spec.auto_increment && !is_int_type(base) {
        return fail(format!(
            "AUTO_INCREMENT 는 정수 컬럼에만 쓸 수 있습니다: `{name}` (MySQL 1063)"
        ));
    }
    // AUTO_INCREMENT 컬럼은 NULL 을 써도 NOT NULL 이 되고, DEFAULT NULL 은 조용히 없어진다 (MySQL 8.0.46·8.4.11 실측). 다른 기본값은 1067.
    // PRIMARY KEY 에 든 컬럼의 NULL·DEFAULT NULL(1171)은 키가 다 정해진 문장 끝에서 본다
    if spec.auto_increment
        && spec
            .default
            .as_ref()
            .is_some_and(|d| *d != DefaultSpec::Null)
    {
        return fail(format!(
            "AUTO_INCREMENT 컬럼 `{name}` 에는 기본값을 쓸 수 없습니다 (MySQL 1067)"
        ));
    }
    let nullable = !(spec.primary_key || spec.auto_increment) && spec.nullable.unwrap_or(true);
    let given = ColumnCharset {
        charset: spec.charset.clone(),
        collation: spec.collation.clone(),
    };
    let charset = column_charset(&spec.r#type, &given, table)?;
    let mut col = Column {
        name: name.clone(),
        r#type: spec.r#type.clone(),
        charset: charset.charset,
        collation: charset.collation,
        generated: None,
        nullable,
        srid: spec.srid.map_or(StoredNum::Absent, StoredNum::Num),
        storage: spec.storage,
        column_format: spec.column_format,
        invisible: spec.invisible,
        default: None,
        on_update: None,
        auto_increment: spec.auto_increment,
        comment: None,
        unknown: None,
    };
    assert_varchar_bytes(&col, table)?;
    match &spec.default {
        Some(default) if !spec.auto_increment => {
            col.default = normalize_default(default, &col, table)?
        }
        _ if nullable && !is_blob_type(base) => col.default = Some("NULL".into()),
        _ => {}
    }
    if let Some(on_update) = &spec.on_update {
        col.on_update = Some(now_text(
            &spec.r#type,
            on_update,
            &format!("컬럼 `{name}` 의 ON UPDATE"),
            ER_INVALID_ON_UPDATE,
        )?);
    }
    col.comment = written(&spec.comment).map(str::to_owned);
    Ok(col)
}

static RETURNS_CHARSET: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)\b(?:CHARSET|CHARACTER{SPACE_CLASS}+SET|COLLATE)\b"
    ))
});

/// 함수 RETURNS 타입: 타입 규칙으로 맞추고 문자열 타입이면 MySQL 처럼 ' CHARSET <스키마 기본 문자셋>' 을 붙인다. 스키마 기본 콜레이션이 그 문자셋의 기본(primary)이
/// 아니면 ' COLLATE <콜레이션>' 도 붙는다. collation 을 안 주면 문자셋의 기본 콜레이션이다
pub fn routine_returns(
    raw: &str,
    charset: &str,
    collation: Option<&str>,
) -> Result<String, CoreError> {
    if RETURNS_CHARSET.is_match(raw) {
        return fail(format!(
            "RETURNS 안의 CHARSET·COLLATE 는 1차 지원 범위가 아닙니다: {raw} — {RE_EXPORT}"
        ));
    }
    let t = normalize_user_type(raw)?;
    if !is_charset_type(base_type(&t)) {
        return Ok(t);
    }
    let cs = canonical_charset(charset)?;
    let primary = primary_collation(cs)?;
    let coll = match collation {
        None => primary.to_owned(),
        Some(c) => canonical_collation(c)?,
    };
    Ok(if coll == primary {
        format!("{t} CHARSET {cs}")
    } else {
        format!("{t} CHARSET {cs} COLLATE {coll}")
    })
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::apply::types::MYSQL_DEFAULTS;

    /// 이름 c 의 컬럼 (문자셋·기본값 없음)
    pub fn column(t: &str, nullable: bool) -> Column {
        Column {
            name: "c".into(),
            r#type: t.into(),
            charset: None,
            collation: None,
            generated: None,
            nullable,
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

    /// NULL 허용 컬럼 t 에 spec 을 거부한 ApplyFailure 의 메시지 (테이블 기본은 MySQL 기본값)
    pub fn refusal(spec: &DefaultSpec, t: &str) -> String {
        match normalize_default(spec, &column(t, true), &MYSQL_DEFAULTS) {
            Ok(v) => panic!("거부해야 한다: {spec:?} on {t} → {v:?}"),
            Err(e) => {
                assert_eq!(e.kind, "ApplyFailure", "{}", e.message);
                e.message
            }
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod year_decimal_tests;
