//! parse-md.ts 의 Columns 행(mdColumn)과 Default 칸 해석 (legacy·v2·quoted)
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::error::CoreError;
use crate::js::{NOT_SPACE_CLASS, StoredNum, is_js_space, js_trim_start, regex};
use crate::lexer::{TokenType, quote_string, tokenize};
use crate::model::{Column, ColumnField, Generated};
use crate::normalize::normalize_type;
use crate::sql_safety::{assert_data_type, assert_expression, assert_on_update};

use super::cells::is_quoted_literal;
use super::{DefaultFormat, MdFormat, cell};

/// 판정 3: 타입 칸이 없는 Columns 행에서 TS 가 내는 V8 TypeError 문구 (assertDataType(undefined))
const MISSING_TYPE_CELL: &str = "Cannot read properties of undefined (reading 'length')";
/// Extra 칸의 속성 단어 (EXTRA_TOKEN 의 'on update \S+' 밖의 것). 첫 글자가 모두 달라 순서는 결과를 바꾸지 않는다
const EXTRA_WORDS: [&str; 5] = [
    "auto_increment",
    "default_generated",
    "virtual generated",
    "stored generated",
    "invisible",
];
const ON_UPDATE_WORD: &str = "on update ";

/// 기본값이 없는 타입: nullable이어도 SHOW CREATE에 DEFAULT NULL이 붙지 않는다 (json은 붙는다)
static NO_DEFAULT_TYPES: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:(?:tiny|medium|long)?(?:blob|text)|geometry|point|linestring|polygon|multipoint|multilinestring|multipolygon|geomcollection|geometrycollection)\b",
    )
});
/// binary 기본값: information_schema는 16진수(0x6162), SHOW CREATE는 문자열('ab')로 준다 → MD로는 알 수 없다
static BINARY_TYPE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:var)?binary\b"));
static HEX_DEFAULT: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^'?0x[0-9a-f]*'?$"));
static INVISIBLE_RE: LazyLock<Regex> = LazyLock::new(|| regex(r"\binvisible\b"));
static ON_UPDATE_RE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?i:on update )({NOT_SPACE_CLASS}+)")));
static CURRENT_TIMESTAMP_RE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^current_timestamp(?:\(\d*\))?$"));
static BIT_LITERAL_RE: LazyLock<Regex> = LazyLock::new(|| regex(r"^b'[01]*'$"));

pub(super) fn md_column(c: &[String], format: MdFormat) -> Result<(Column, bool), CoreError> {
    let raw_type = c
        .get(1)
        .ok_or_else(|| CoreError::error(MISSING_TYPE_CELL))?;
    let (name, nullable, def, key) = (cell(c, 0), cell(c, 2), cell(c, 3), cell(c, 6));
    let (raw_extra, comment) = (cell(c, 7), cell(c, 8));
    // Extra 칸 = information_schema EXTRA 속성 + ' ' + 생성식. 속성 토큰만 보고 판단한다 (생성식 안의 'invisible' 등 오인 방지)
    let extra = extra_attributes(raw_extra);
    let ex = extra.to_lowercase();
    let ty = normalize_type(assert_data_type(raw_type)?);
    let auto_increment = ex.contains("auto_increment");
    let on_update = match ON_UPDATE_RE.captures(&extra).and_then(|m| m.get(1)) {
        Some(g) => Some(assert_on_update(g.as_str())?.to_owned()),
        None => None,
    };
    let has_no_default = NO_DEFAULT_TYPES.is_match(&ty) || auto_increment;
    let is_expression = ex.contains("default_generated");
    let mut unknown = vec![
        ColumnField::Charset,
        ColumnField::Collation,
        ColumnField::Srid,
    ];
    let (mut generated, mut default) = (None, None);
    if ex.contains("virtual generated") || ex.contains("stored generated") {
        let stored = ex.contains("stored generated");
        generated = Some(Generated {
            expr: String::new(),
            stored,
        });
        unknown.push(ColumnField::Generated);
    } else if BINARY_TYPE.is_match(&ty) && HEX_DEFAULT.is_match(def) {
        unknown.push(ColumnField::Default);
    } else if format.ambiguous_escapes && is_quoted_literal(def) && def.contains('\\') {
        // 0.1.46+ 이스케이프인지 알 수 없어 백슬래시의 뜻이 두 가지다
        unknown.push(ColumnField::Default);
    } else {
        match format.defaults {
            DefaultFormat::Quoted => default = quoted_default(has_no_default, def, is_expression)?,
            DefaultFormat::V2 => default = v2_default(has_no_default, def, is_expression)?,
            // legacy td-export는 NULL과 ''를 모두 빈 칸으로 출력해 구분할 수 없다
            DefaultFormat::Legacy if def.is_empty() && !has_no_default => {
                unknown.push(ColumnField::Default)
            }
            DefaultFormat::Legacy => default = md_default(def, is_expression)?,
        }
    }
    let column = Column {
        name: name.to_owned(),
        r#type: ty,
        charset: None,
        collation: None,
        generated,
        nullable: nullable == "YES",
        srid: StoredNum::Absent,
        storage: None,
        column_format: None,
        invisible: INVISIBLE_RE.is_match(&ex),
        default,
        on_update,
        auto_increment,
        comment: (!comment.is_empty()).then(|| comment.to_owned()),
        unknown: Some(unknown),
    };
    Ok((column, key == "PRI"))
}

/// EXTRA 속성 토큰(auto_increment, DEFAULT_GENERATED, on update …, VIRTUAL/STORED GENERATED, INVISIBLE)만 앞에서부터 떼어 낸다.
/// 알 수 없는 형식(토큰 없이 시작)은 예전처럼 칸 전체로 판단한다
fn extra_attributes(extra: &str) -> String {
    let mut tokens = Vec::new();
    let mut rest = extra;
    while let Some((token, after)) = extra_token(rest) {
        tokens.push(token);
        rest = after;
    }
    if tokens.is_empty() {
        extra.to_owned()
    } else {
        tokens.join(" ")
    }
}

/// `/^\s*(auto_increment|default_generated|on update \S+|(?:virtual|stored) generated|invisible)(?=\s|$)/i` 의 (토큰, 나머지).
/// lookahead: 토큰 뒤는 JS 공백이나 끝이다. `\S+` 는 공백 앞까지 다 먹으므로 'on update' 토큰은 늘 lookahead 를 지난다
fn extra_token(rest: &str) -> Option<(&str, &str)> {
    let s = js_trim_start(rest);
    let starts = |word: &str| {
        s.get(..word.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(word))
    };
    let len = if starts(ON_UPDATE_WORD) {
        let value = s.get(ON_UPDATE_WORD.len()..).unwrap_or_default();
        let run = value.find(is_js_space).unwrap_or(value.len());
        (run > 0).then_some(ON_UPDATE_WORD.len() + run)?
    } else {
        EXTRA_WORDS.iter().find(|w| starts(w))?.len()
    };
    let (token, after) = s.split_at_checked(len)?;
    after
        .chars()
        .next()
        .is_none_or(is_js_space)
        .then_some((token, after))
}

/// v2: NULL은 기본값 없는 nullable(DEFAULT NULL), 빈 칸은 기본값 없는 NOT NULL이다
fn v2_default(
    has_no_default: bool,
    value: &str,
    is_expression: bool,
) -> Result<Option<String>, CoreError> {
    if value == "NULL" {
        return Ok((!has_no_default).then(|| value.to_owned()));
    }
    md_default(value, is_expression)
}

/// quoted: 따옴표 리터럴은 SHOW CREATE 인용 규칙으로 다시 쓴다
fn quoted_default(
    has_no_default: bool,
    value: &str,
    is_expression: bool,
) -> Result<Option<String>, CoreError> {
    if !is_expression && is_quoted_literal(value) {
        return requote(value).map(Some);
    }
    v2_default(has_no_default, value, is_expression)
}

/// 한 문자열 토큰이 아니면 원문 그대로 비교하되, 원문이 그대로 실행 DDL 에 들어가므로 식 규칙을 통과해야 한다.
/// 렉서 오류(닫히지 않은 따옴표)는 TS catch 처럼 버리고 식 규칙이 거부하게 둔다
fn requote(literal: &str) -> Result<String, CoreError> {
    if let Ok(toks) = tokenize(literal)
        && let [tok] = toks.as_slice()
        && tok.t == TokenType::String
        && tok.be == literal.len()
    {
        return Ok(quote_string(&tok.v));
    }
    assert_expression(literal, "Default", false).map(str::to_owned)
}

fn md_default(value: &str, is_expression: bool) -> Result<Option<String>, CoreError> {
    if value.is_empty() {
        return Ok(None); // 기본값 없음 (legacy는 기본값 없는 컬럼만 여기로 온다)
    }
    if value == "''" || CURRENT_TIMESTAMP_RE.is_match(value) {
        return Ok(Some(value.to_owned()));
    }
    if is_expression {
        let expr = assert_expression(value, "Default 식", false)?;
        return Ok(Some(format!("({expr})")));
    }
    if BIT_LITERAL_RE.is_match(value) {
        return Ok(Some(value.to_owned()));
    }
    Ok(Some(quote_string(value)))
}
