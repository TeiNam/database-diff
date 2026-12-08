//! parse-md.ts 의 Index·Constraint 줄 (mdIndex·mdForeignKey)과 FK 합치기
use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex_lite::Regex;

use crate::error::CoreError;
use crate::js::{
    DOT_CLASS, StoredNum, is_js_space, js_trim, quote_json_string, regex, to_number, utf16_len,
    utf16_slice,
};
use crate::model::{ForeignKey, Index, IndexField, IndexKind, IndexPart};
use crate::parse_table::REF_ACTIONS;
use crate::sql_safety::assert_expression;

use super::{DESC_SUFFIX, FK_RE, INDEX_RE, MdFormat};

static PREFIX_PART: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^({DOT_CLASS}+)\((\d+)\)$")));
static MULTI_REFERENCE_RE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^({DOT_CLASS}+)\(({DOT_CLASS}*)\)$")));

pub(super) fn index(
    name: &str,
    kind: IndexKind,
    parts: Vec<IndexPart>,
    unknown: Vec<IndexField>,
) -> Index {
    Index {
        name: name.to_owned(),
        kind,
        parts,
        using: None,
        key_block_size: StoredNum::Absent,
        parser: None,
        comment: None,
        invisible: false,
        unknown: Some(unknown),
    }
}

pub(super) fn column_part(column: String, length: Option<f64>, desc: bool) -> IndexPart {
    IndexPart {
        column: Some(column),
        expr: None,
        length,
        desc,
    }
}

pub(super) fn md_index(
    line: &str,
    format: MdFormat,
    column_names: &HashSet<&str>,
) -> Result<Index, CoreError> {
    let m = INDEX_RE
        .captures(line)
        .ok_or_else(|| CoreError::error(format!("인덱스 형식 오류: {line}")))?;
    let group = |i: usize| m.get(i).map_or("", |g| g.as_str());
    let (kind, name, list) = (group(1), group(2), group(3));
    let mut unknown = if format.index_details {
        Vec::new()
    } else {
        vec![IndexField::PartDetails]
    };
    unknown.extend([
        IndexField::Using,
        IndexField::Parser,
        IndexField::Comment,
        IndexField::Invisible,
    ]);
    // td-export는 non_unique 조회 실패 시 UNIQUE도 Normal로 출력한다 → Normal은 종류를 확신할 수 없다
    let kind = match kind {
        "Unique" => IndexKind::Unique,
        "Fulltext" => IndexKind::Fulltext,
        "Spatial" => IndexKind::Spatial,
        _ => {
            unknown.push(IndexField::Kind);
            IndexKind::Index
        }
    };
    let parts = if format.index_details {
        split_index_parts(list)
            .iter()
            .map(|p| index_part(p, column_names))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        list.split(',')
            .filter(|c| !c.is_empty())
            .map(|c| column_part(c.to_owned(), None, false))
            .collect()
    };
    Ok(index(name, kind, parts, unknown))
}

/// 0.1.19+ 키 파트: 'col', 'col(10)', 'col DESC', 함수식 'lower(`c`)'(바깥 괄호 없음). 테이블 컬럼명이 아니면 함수식으로 본다.
/// 컬럼 식별자는 원문으로, 함수식은 디코드한 값으로 읽는다
fn index_part(part: &KeyPart, column_names: &HashSet<&str>) -> Result<IndexPart, CoreError> {
    let desc = part.raw.ends_with(DESC_SUFFIX);
    // JS slice(0, -5): UTF-16 단위로 끝 다섯 개를 뗀다 (디코드한 값은 ' DESC' 로 끝나지 않을 수 있다)
    let strip = |s: &str| {
        if desc {
            utf16_slice(s, 0, utf16_len(s).saturating_sub(DESC_SUFFIX.len()))
        } else {
            s.to_owned()
        }
    };
    let text = strip(&part.raw);
    if column_names.contains(text.as_str()) {
        return Ok(column_part(text, None, desc));
    }
    if let Some(m) = PREFIX_PART.captures(&text)
        && let (Some(column), Some(length)) = (m.get(1), m.get(2))
        && column_names.contains(column.as_str())
    {
        let length = Some(to_number(length.as_str()));
        return Ok(column_part(column.as_str().to_owned(), length, desc));
    }
    let expr = assert_expression(&strip(&part.decoded), "인덱스 식", false)?.to_owned();
    Ok(IndexPart {
        column: None,
        expr: Some(expr),
        length: None,
        desc,
    })
}

struct KeyPart {
    raw: String,
    decoded: String,
}

/// 괄호·따옴표 밖의 쉼표로 나눈다 (함수식 인자의 쉼표를 보존). 판단은 디코드한 글자로 하고 파트마다 원문도 함께 돌려준다
fn split_index_parts(raw: &str) -> Vec<KeyPart> {
    let decoded = unescape_one_level(raw);
    let raw_at = |k: usize| decoded.get(k).map_or(raw.len(), |&(at, _)| at);
    let part = |s: usize, e: usize| KeyPart {
        raw: js_trim(raw.get(raw_at(s)..raw_at(e)).unwrap_or_default()).to_owned(),
        decoded: js_trim(
            &decoded
                .get(s..e)
                .unwrap_or_default()
                .iter()
                .map(|&(_, c)| c)
                .collect::<String>(),
        )
        .to_owned(),
    };
    let mut out = Vec::new();
    let (mut depth, mut quote, mut start) = (0i64, None, 0);
    let mut k = 0;
    while let Some(&(_, ch)) = decoded.get(k) {
        match quote {
            Some(q) if ch == '\\' && q != '`' => k += 1,
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None => match ch {
                '\'' | '"' | '`' => quote = Some(ch),
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    out.push(part(start, k));
                    start = k + 1;
                }
                _ => {}
            },
        }
        k += 1;
    }
    out.push(part(start, decoded.len()));
    out.retain(|p| !p.decoded.is_empty());
    out
}

/// information_schema.STATISTICS.EXPRESSION 은 백슬래시 이스케이프가 한 겹 더 씌워져 있다 (\' → ', \\ → \).
/// 디코드한 글자마다 원문 바이트 위치를 함께 둔다 (TS rawAt: 끝 위치는 원문 길이)
fn unescape_one_level(s: &str) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    let mut chars = s.char_indices();
    while let Some((at, ch)) = chars.next() {
        let c = match ch {
            '\\' => chars.next().map_or(ch, |(_, next)| next),
            _ => ch,
        };
        out.push((at, c));
    }
    out
}

pub(super) fn md_foreign_key(line: &str) -> Result<ForeignKey, CoreError> {
    let m = FK_RE
        .captures(line)
        .ok_or_else(|| CoreError::error(format!("FK 형식 오류: {line}")))?;
    let group = |i: usize| m.get(i).map_or("", |g| g.as_str());
    let (ref_schema, ref_table, ref_columns) = md_reference(group(3));
    Ok(ForeignKey {
        name: group(1).to_owned(),
        columns: split_names(group(2)),
        ref_schema,
        ref_table,
        ref_columns,
        on_delete: Some(ref_action(group(4))?),
        on_update: Some(ref_action(group(5))?),
    })
}

/// FK 참조 동작: SQL 파서와 같은 목록(RESTRICT, CASCADE, SET NULL, SET DEFAULT, NO ACTION)만 허용한다
fn ref_action(text: &str) -> Result<String, CoreError> {
    let trimmed = js_trim(text);
    let words: Vec<String> = trimmed
        .split(is_js_space)
        .filter(|w| !w.is_empty())
        .map(str::to_uppercase)
        .collect();
    let words = words.join(" ");
    REF_ACTIONS
        .iter()
        .map(|a| a.join(" "))
        .find(|a| *a == words)
        .ok_or_else(|| {
            CoreError::error(format!(
                "FK 참조 동작이 허용 형식이 아닙니다: {}",
                quote_json_string(trimmed)
            ))
        })
}

/// 참조 대상: 'table.col' 또는 (0.1.29+ 다중 컬럼) 'table(c1, c2)'. 다른 스키마면 앞에 'schema.'가 붙는다 (0.1.29+).
/// 점이 없으면 TS 처럼 slice(0, -1) 이 마지막 UTF-16 단위를 뗀다 (대리 쌍을 가르면 U+FFFD, 판정 5)
fn md_reference(r: &str) -> (Option<String>, String, Vec<String>) {
    let multi = MULTI_REFERENCE_RE
        .captures(r)
        .and_then(|m| Some((m.get(1)?.as_str(), m.get(2)?.as_str())));
    let (table, ref_columns) = match (multi, r.rfind('.')) {
        (Some((table, list)), _) => (table.to_owned(), split_names(list)),
        (None, Some(dot)) => (
            r.get(..dot).unwrap_or_default().to_owned(),
            vec![r.get(dot + 1..).unwrap_or_default().to_owned()],
        ),
        (None, None) => (
            utf16_slice(r, 0, utf16_len(r).saturating_sub(1)),
            vec![r.to_owned()],
        ),
    };
    match table.find('.') {
        Some(at) if at > 0 => {
            let schema = table.get(..at).unwrap_or_default().to_owned();
            let name = table.get(at + 1..).unwrap_or_default().to_owned();
            (Some(schema), name, ref_columns)
        }
        _ => (None, table, ref_columns),
    }
}

fn split_names(list: &str) -> Vec<String> {
    list.split(',').map(|x| js_trim(x).to_owned()).collect()
}

/// td-export는 복합 FK를 참조 컬럼별로 여러 줄 출력한다 → 이름으로 합친다 (Map 삽입 순서).
/// 컬럼은 합집합, 참조 컬럼은 앞 줄에 없는 것만 이어 붙인다
pub(super) fn merge_foreign_keys(fks: Vec<ForeignKey>) -> Vec<ForeignKey> {
    let mut by_name: IndexMap<String, ForeignKey> = IndexMap::new();
    for fk in fks {
        let Some(prev) = by_name.get_mut(&fk.name) else {
            by_name.insert(fk.name.clone(), fk);
            continue;
        };
        let columns: IndexSet<String> = prev.columns.iter().chain(&fk.columns).cloned().collect();
        let added: Vec<String> = fk
            .ref_columns
            .into_iter()
            .filter(|r| !prev.ref_columns.contains(r))
            .collect();
        prev.columns = columns.into_iter().collect();
        prev.ref_columns.extend(added);
    }
    by_name.into_values().collect()
}
