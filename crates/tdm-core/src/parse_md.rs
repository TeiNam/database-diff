//! parse-md.ts: td-export Markdown 정의서 → SchemaModel (partial: 일부 속성은 알 수 없음).
//! 표 행 나누기·이스케이프 판별은 cells.rs, Columns 행은 columns.rs, Index·Constraint 줄은 keys.rs
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex_lite::Regex;
use serde_json::Value;

use crate::api::{read_arg, to_json};
use crate::completeness::{
    MdEvidence, MdFacts, SectionEnd, TABLE_LIST_HEADING, has_md_structure, has_table, md_evidence,
    section_end,
};
use crate::error::CoreError;
use crate::js::{DOT_CLASS, NOT_SPACE_CLASS, SPACE_CLASS, js_trim, js_trim_start, regex};
use crate::lexer::quote_string;
use crate::model::{
    EvidenceLevel, Fidelity, Index, IndexField, IndexKind, SchemaModel, Table, TableField,
    TableKind, TableOption, View, ViewKind,
};
use crate::parse_dump::{ParseWarning, ParseWarningCode, ParseWarningKind, ParsedDump};
use crate::parse_view::parse_create_view;
use crate::sql_safety::assert_word;

mod cells;
mod columns;
mod keys;
#[cfg(test)]
mod tests;

use cells::{Escapes, detect_markdown_escapes, is_quoted_literal, rows_after, unescape_markdown};
use columns::md_column;
use keys::{column_part, index, md_foreign_key, md_index, merge_foreign_keys};

const VIEW_HEADER: &str = "|Table type|Charset|";
const INFO_HEADER: &str = "|Table type|";
const INFO_CELLS: usize = 5;
const MD_OPTION_KEYS: [&str; 3] = ["ENGINE", "COLLATE", "COMMENT"];
const COLUMN_HEADER: &str = "|Name|Type|";
const COLUMN_CELLS: usize = 9;
const INDEX_MARKER: &str = "**Index**";
const CONSTRAINT_MARKER: &str = "**Constraint**";
const DESC_SUFFIX: &str = " DESC";

// 정규식은 TS 원문을 regex-lite 로 옮긴다 (판정 11): `\s` 는 JS 공백, `\S` 는 그 밖, `.` 은 JS 줄 끝 밖, `/i`·`\b`·`\d` 는 ASCII,
// `$` 는 글 끝이다. lookbehind(cells)·lookahead(EXTRA_TOKEN)와 `[\s\S]` 한 글자씩 보는 정규식은 손으로 푼다

/// '- [이름 (코멘트)](#앵커)'. 이름에 공백이 있을 수 있어 앵커(소문자 이름)와 맞는 위치에서 나눈다
static TABLE_LIST_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (s, dot) = (SPACE_CLASS, DOT_CLASS);
    regex(&format!(r"^{s}*- \[({dot}*)\]\(#({dot}*)\){s}*$"))
});
static HEADING_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (s, dot) = (SPACE_CLASS, DOT_CLASS);
    regex(&format!(r"^## ({dot}+?){s}*$"))
});
static INDEX_RE: LazyLock<Regex> = LazyLock::new(|| {
    let dot = DOT_CLASS;
    regex(&format!(
        r"^- \[(Normal|Unique|Fulltext|Spatial)\]({dot}+?)\(({dot}*)\)(?: WHERE {dot}*)?$"
    ))
});
static FK_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (ns, dot) = (NOT_SPACE_CLASS, DOT_CLASS);
    regex(&format!(
        r"^- ({ns}+) FOREIGN KEY \(({dot}*)\) Reference ({dot}+?) ON DELETE ({dot}+) ON UPDATE ({dot}+)$"
    ))
});
/// 0.1.21+가 반드시 따옴표로 감싸는 타입 (문자열·날짜/시간). 이 타입의 맨몸 Default는 0.1.20 이하의 증거다
static QUOTED_TYPE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:(?:var)?char|(?:tiny|medium|long)?text|enum|set|date|datetime|time|timestamp)\b",
    )
});
/// 0.1.21+도 따옴표 없이 내는 Default: NULL, CURRENT_TIMESTAMP[(n)], 숫자
static BARE_DEFAULT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(?:NULL|current_timestamp(?:\(\d*\))?|-?\d+(?:\.\d+)?)$"));

/// td-export 버전에 따라 Default 칸 형식이 다르다
/// - Legacy (~0.1.14): NULL·''·기본값 없음을 모두 빈 칸으로 출력한다
/// - V2 (0.1.15~0.1.20): 기본값 없는 nullable → NULL, NOT NULL → 빈 칸, 빈 문자열 → ''. 문자열은 따옴표 없이
/// - Quoted (0.1.21+): 문자열·날짜 리터럴을 SQL처럼 따옴표로 감싼다 ('Y', 'it''s', 'NULL'). 숫자·bit·표현식은 그대로
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefaultFormat {
    Legacy,
    V2,
    Quoted,
}

/// TS `MdFormat`
#[derive(Debug, Clone, Copy)]
struct MdFormat {
    defaults: DefaultFormat,
    /// 0.1.19+: 인덱스 종류(Fulltext/Spatial)와 키 파트의 DESC·prefix 길이·함수식을 출력한다
    index_details: bool,
    /// 0.1.22+: 셀 안의 '|'를 '\|'로 이스케이프한다. 판별 근거가 없어 index_details(0.1.19+)일 때만 이스케이프로 읽는다
    cell_escapes: bool,
    /// 0.1.46+: 셀·인덱스·FK 줄의 '\' '`' '*' '<' 앞과 '](' 의 '(' 앞에 백슬래시를 붙인다 (detect_markdown_escapes)
    markdown_escapes: bool,
    /// 0.1.46+ 인지 아닌지 근거가 없다. 백슬래시가 든 따옴표 Default 는 두 형식에서 값이 달라 미확인으로 둔다
    ambiguous_escapes: bool,
}

/// 판별 전에는 이스케이프를 모르는 상태로 셀을 나눈다
const PLAIN_FORMAT: MdFormat = MdFormat {
    defaults: DefaultFormat::Legacy,
    index_details: false,
    cell_escapes: false,
    markdown_escapes: false,
    ambiguous_escapes: false,
};
const ESCAPED_FORMAT: MdFormat = MdFormat {
    cell_escapes: true,
    ..PLAIN_FORMAT
};

struct Section<'a> {
    heading: &'a str,
    line: usize,
    body: Vec<&'a str>,
}

enum Parsed {
    Table(Table),
    View(View),
}

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "parseMdDump" => Some(parse_md_dump_call(name, args)),
        _ => None,
    }
}

fn parse_md_dump_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let text: String = read_arg(name, args.first().unwrap_or(&Value::Null))?;
    to_json(name, &parse_md_dump(&text))
}

/// TS `parseMdDump`: 섹션마다 테이블·뷰를 읽고, 실패하면 parse-error 경고와 원문만 든 실패 객체를 남긴다 (throw 하지 않는다)
pub fn parse_md_dump(text: &str) -> ParsedDump {
    let text = text
        .strip_prefix('\u{FEFF}')
        .unwrap_or(text)
        .replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut real_names: HashMap<&str, String> = HashMap::new(); // 앵커(소문자) → 원래 이름
    let mut anchors: Vec<&str> = Vec::new(); // Table List 의 모든 앵커 (섹션 누락 판정)
    for (listed, anchor) in lines.iter().filter_map(|l| table_list_item(l)) {
        anchors.push(anchor);
        if let Some(name) = listed_name(listed, anchor) {
            real_names.insert(anchor, name);
        }
    }
    let secs = sections(&lines);
    let format = detect_format(&secs);
    let (mut tables, mut views, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
    for sec in secs.iter().filter(|s| s.heading != TABLE_LIST_HEADING) {
        let name = name_of(&real_names, sec.heading);
        let e = match parse_section(&name, &sec.body, format) {
            Ok(Parsed::Table(t)) => {
                tables.push(t);
                continue;
            }
            Ok(Parsed::View(v)) => {
                views.push(v);
                continue;
            }
            Err(e) => e,
        };
        let is_view = sec.body.iter().any(|l| l.starts_with(VIEW_HEADER));
        let kind = if is_view {
            ParseWarningKind::View
        } else {
            ParseWarningKind::Table
        };
        warnings.push(warning(
            ParseWarningCode::ParseError,
            kind,
            &name,
            sec.line,
            &e.message,
        ));
        let (parse_error, raw_ddl) = (Some(e.message), Some(sec.body.join("\n")));
        if is_view {
            views.push(View {
                kind: ViewKind::View,
                name,
                algorithm: None,
                security: None,
                check_option: None,
                column_list: None,
                body: String::new(),
                fidelity: Fidelity::Partial,
                parse_error,
                raw_ddl,
            });
        } else {
            tables.push(Table {
                kind: TableKind::Table,
                name,
                columns: Vec::new(),
                indexes: Vec::new(),
                foreign_keys: Vec::new(),
                checks: Vec::new(),
                options: Vec::new(),
                partition: None,
                fidelity: Fidelity::Partial,
                unknown: None,
                comparable_options: None,
                parse_error,
                raw_ddl,
            });
        }
    }
    let name = js_trim(lines.first().copied().unwrap_or_default()).to_owned();
    let MdEvidence {
        evidence,
        non_schema,
    } = md_completeness(&lines, &secs, &anchors, &real_names);
    if evidence.level != EvidenceLevel::Complete {
        let code = if non_schema {
            ParseWarningCode::NonSchema
        } else {
            ParseWarningCode::Incomplete
        };
        let reason = evidence.reason.as_deref().unwrap_or_default();
        // 판정 8: line 은 split('\n') 의 줄 수다 (TS 그대로)
        warnings.push(warning(
            code,
            ParseWarningKind::Schema,
            &name,
            lines.len(),
            reason,
        ));
    }
    let model = SchemaModel {
        name,
        tables,
        views,
        routines: Vec::new(),
        routines_unknown: Some(true),
        evidence: Some(evidence),
    };
    ParsedDump { model, warnings }
}

/// TS 경고 객체 { code, kind, object, line, message }. parse_dump 의 같은 도우미는 다른 Task 의 모듈이라 공개하지 않고 따로 둔다
fn warning(
    code: ParseWarningCode,
    kind: ParseWarningKind,
    object: &str,
    line: usize,
    message: &str,
) -> ParseWarning {
    ParseWarning {
        code,
        kind,
        object: object.to_owned(),
        line: line as f64,
        message: message.to_owned(),
    }
}

fn name_of(real_names: &HashMap<&str, String>, heading: &str) -> String {
    real_names
        .get(heading)
        .cloned()
        .unwrap_or_else(|| heading.to_owned())
}

/// TABLE_LIST_RE 의 (이름 칸, 앵커). `^\s*- \[` 를 먼저 보고 맞는 줄에만 정규식을 돌린다
fn table_list_item(line: &str) -> Option<(&str, &str)> {
    if !js_trim_start(line).starts_with("- [") {
        return None;
    }
    let m = TABLE_LIST_RE.captures(line)?;
    Some((m.get(1)?.as_str(), m.get(2)?.as_str()))
}

/// 스키마 표: 테이블은 Columns 표, 뷰는 Information 표 (머리글 + 구분 줄 + 1행 이상)
fn has_schema_table(body: &[&str]) -> bool {
    has_table(body, COLUMN_HEADER) || has_table(body, VIEW_HEADER)
}

/// 완결된 목록 항목: Index·FK 줄 전체가 형식에 맞는다 (끝 줄 ' ' 이 없는 마지막 섹션을 open·unmarked 로 가른다)
fn is_complete_item(line: &str) -> bool {
    INDEX_RE.is_match(line) || FK_RE.is_match(line)
}

/// 구조 사실을 모아 completeness 가 증거 수준을 정한다 (TS mdCompleteness)
fn md_completeness(
    lines: &[&str],
    secs: &[Section],
    anchors: &[&str],
    real_names: &HashMap<&str, String>,
) -> MdEvidence {
    let objects: Vec<&Section> = secs
        .iter()
        .filter(|s| s.heading != TABLE_LIST_HEADING)
        .collect();
    let headings: Vec<&str> = secs.iter().map(|s| s.heading).collect();
    let heading_set: HashSet<&str> = headings.iter().copied().collect();
    let last = secs.last().filter(|s| s.heading != TABLE_LIST_HEADING);
    let end = last.map_or(SectionEnd::Closed, |s| {
        section_end(&s.body, is_complete_item)
    });
    let last_if = |want: SectionEnd| {
        last.filter(|_| end == want)
            .map(|s| name_of(real_names, s.heading))
    };
    md_evidence(&MdFacts {
        structured: has_md_structure(lines, &headings),
        listed: anchors.len(),
        schema_sections: objects.iter().filter(|s| has_schema_table(&s.body)).count(),
        missing: anchors
            .iter()
            .filter(|a| !heading_set.contains(**a))
            .map(|a| name_of(real_names, a))
            .collect(),
        tableless: objects
            .iter()
            .filter(|s| !has_schema_table(&s.body))
            .map(|s| name_of(real_names, s.heading))
            .collect(),
        open_last: last_if(SectionEnd::Open),
        unmarked_last: last_if(SectionEnd::Unmarked),
    })
}

/// '이름 (코멘트)' 에서 이름: 소문자로 바꾸면 앵커와 같아지는 ' (' 앞부분. 맞는 곳이 없으면 첫 ' (' 앞
fn listed_name(text: &str, anchor: &str) -> Option<String> {
    if !text.ends_with(')') {
        return None;
    }
    let cuts: Vec<usize> = text.match_indices(" (").map(|(i, _)| i).collect();
    let first = *cuts.first()?;
    let hit = cuts.iter().copied().find(|&i| {
        text.get(..i)
            .is_some_and(|head| head.to_lowercase() == anchor)
    });
    text.get(..hit.unwrap_or(first)).map(str::to_owned)
}

fn sections<'a>(lines: &[&'a str]) -> Vec<Section<'a>> {
    let mut out: Vec<Section<'a>> = Vec::new();
    for (i, &l) in lines.iter().enumerate() {
        if let Some(heading) = heading_of(l) {
            out.push(Section {
                heading,
                line: i + 1,
                body: Vec::new(),
            });
        } else if let Some(last) = out.last_mut() {
            last.body.push(l);
        }
    }
    out
}

/// `/^## (.+?)\s*$/` 의 제목. '## ' 로 시작하는 줄에만 정규식을 돌린다
fn heading_of(line: &str) -> Option<&str> {
    if !line.starts_with("## ") {
        return None;
    }
    Some(HEADING_RE.captures(line)?.get(1)?.as_str())
}

fn cell(c: &[String], i: usize) -> &str {
    c.get(i).map_or("", String::as_str)
}

/// 파일 단위로 판별한다. 이전 버전이 낼 수 없는 표기가 하나라도 있으면 그 버전 이상으로 본다
/// - quoted: 문자열·날짜 컬럼에 따옴표 없는 리터럴 Default(ready)가 하나도 없고, 따옴표로 감싼 비어 있지 않은 Default('Y')가 있다
/// - v2: Default 칸이 정확히 NULL 또는 ''
/// - index_details: [Fulltext]/[Spatial], 키 파트의 ' DESC'나 괄호(prefix·함수식). quoted(0.1.21+)면 당연히 포함
fn detect_format(secs: &[Section]) -> MdFormat {
    let column_rows = |format: MdFormat| -> Vec<Vec<String>> {
        secs.iter()
            .flat_map(|sec| {
                let at = sec.body.iter().position(|l| l.starts_with(COLUMN_HEADER));
                at.map_or_else(Vec::new, |at| {
                    rows_after(&sec.body, at, COLUMN_CELLS, format)
                })
            })
            .collect()
    };
    let rows = column_rows(PLAIN_FORMAT);
    // 이스케이프 여부를 아직 모르므로 두 방식으로 나눈 결과가 모두 맨몸 리터럴일 때만 증거로 쓴다
    let escaped_rows = column_rows(ESCAPED_FORMAT);
    let defaults: Vec<&str> = rows.iter().map(|c| cell(c, 3)).collect();
    let has_bare_literal = rows
        .iter()
        .zip(&escaped_rows)
        .any(|(c, e)| is_bare_literal_default(c) && is_bare_literal_default(e));
    let has_quoted_default = defaults.iter().any(|d| d.len() > 2 && is_quoted_literal(d));
    let has_detailed_index = secs.iter().any(|sec| {
        list_after(&sec.body, INDEX_MARKER)
            .iter()
            .any(|l| is_detailed_index_line(l))
    });
    let is_quoted = !has_bare_literal && has_quoted_default;
    let is_v2 = is_quoted || defaults.iter().any(|d| *d == "NULL" || *d == "''");
    // 맨몸 리터럴 Default 는 0.1.20 이하라 0.1.46+ 이스케이프일 수 없다. 이스케이프 판별은 인덱스 판별과 따로 한다
    let escapes = if has_bare_literal {
        Escapes::Old
    } else {
        detect_markdown_escapes(
            &rows,
            secs.iter().flat_map(|sec| {
                list_after(&sec.body, INDEX_MARKER)
                    .into_iter()
                    .chain(list_after(&sec.body, CONSTRAINT_MARKER))
            }),
        )
    };
    let markdown_escapes = escapes == Escapes::New;
    let index_details = is_quoted || has_detailed_index || markdown_escapes;
    let defaults = if is_quoted {
        DefaultFormat::Quoted
    } else if is_v2 {
        DefaultFormat::V2
    } else {
        DefaultFormat::Legacy
    };
    MdFormat {
        defaults,
        index_details,
        cell_escapes: index_details,
        markdown_escapes,
        ambiguous_escapes: escapes == Escapes::Unknown,
    }
}

/// 0.1.21+라면 따옴표로 감쌌을 Default (표현식 Default·생성 컬럼은 따옴표 없이 나오므로 제외)
fn is_bare_literal_default(c: &[String]) -> bool {
    let (ty, def, extra) = (cell(c, 1), cell(c, 3), cell(c, 7));
    if def.is_empty() || def.starts_with('\'') || !QUOTED_TYPE.is_match(js_trim(ty)) {
        return false;
    }
    // `/default_generated|generated/i`: ASCII 대소문자만 접는다
    !BARE_DEFAULT.is_match(def) && !extra.to_ascii_lowercase().contains("generated")
}

fn is_detailed_index_line(line: &str) -> bool {
    INDEX_RE.captures(line).is_some_and(|m| {
        let kind = m.get(1).map_or("", |g| g.as_str());
        let parts = m.get(3).map_or("", |g| g.as_str());
        kind == "Fulltext"
            || kind == "Spatial"
            || parts.contains(DESC_SUFFIX)
            || parts.contains('(')
    })
}

fn parse_section(name: &str, body: &[&str], format: MdFormat) -> Result<Parsed, CoreError> {
    let info_at = body
        .iter()
        .position(|l| l.starts_with(INFO_HEADER))
        .ok_or_else(|| CoreError::error("Information 표 없음"))?;
    if body
        .get(info_at)
        .is_some_and(|l| l.starts_with(VIEW_HEADER))
    {
        return parse_view_section(name, body).map(Parsed::View);
    }
    let info = rows_after(body, info_at, INFO_CELLS, format)
        .into_iter()
        .next()
        .ok_or_else(|| CoreError::error("Information 행 없음"))?;
    let column_at = body
        .iter()
        .position(|l| l.starts_with(COLUMN_HEADER))
        .ok_or_else(|| CoreError::error("Columns 표 없음"))?;
    let mut columns = Vec::new();
    let mut pk = Vec::new();
    for cells in rows_after(body, column_at, COLUMN_CELLS, format) {
        let (column, is_pk) = md_column(&cells, format)?;
        if is_pk {
            pk.push(column.name.clone());
        }
        columns.push(column);
    }
    let mut indexes: Vec<Index> = Vec::new();
    if !pk.is_empty() {
        let parts = pk
            .into_iter()
            .map(|c| column_part(c, None, false))
            .collect();
        let unknown = vec![
            IndexField::PartOrder,
            IndexField::PartDetails,
            IndexField::Using,
            IndexField::Comment,
            IndexField::Invisible,
        ];
        indexes.push(index("PRIMARY", IndexKind::Primary, parts, unknown));
    }
    let column_names: HashSet<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    let list_lines = |marker: &str| -> Vec<String> {
        list_after(body, marker)
            .into_iter()
            .map(|l| {
                if format.markdown_escapes {
                    unescape_markdown(l)
                } else {
                    l.to_owned()
                }
            })
            .collect()
    };
    for line in list_lines(INDEX_MARKER) {
        indexes.push(md_index(&line, format, &column_names)?);
    }
    let foreign_keys = list_lines(CONSTRAINT_MARKER)
        .iter()
        .map(|l| md_foreign_key(l))
        .collect::<Result<Vec<_>, _>>()?;
    let options = md_options(&info)?;
    Ok(Parsed::Table(Table {
        kind: TableKind::Table,
        name: name.to_owned(),
        columns,
        indexes,
        foreign_keys: merge_foreign_keys(foreign_keys),
        checks: Vec::new(),
        options,
        partition: None,
        fidelity: Fidelity::Partial,
        unknown: Some(vec![TableField::Checks, TableField::Partition]),
        comparable_options: Some(MD_OPTION_KEYS.iter().map(|k| (*k).to_owned()).collect()),
        parse_error: None,
        raw_ddl: None,
    }))
}

/// Information 행 `[, engine, , collate, comment]` 의 테이블 옵션 (빈 칸은 옵션을 만들지 않는다)
fn md_options(info: &[String]) -> Result<Vec<TableOption>, CoreError> {
    let option = |key: &str, value: String| TableOption {
        key: key.to_owned(),
        value,
    };
    let (engine, collate, comment) = (cell(info, 1), cell(info, 3), cell(info, 4));
    let mut options = Vec::new();
    if !engine.is_empty() {
        options.push(option("ENGINE", assert_word(engine, "Engine")?.to_owned()));
    }
    if !collate.is_empty() {
        options.push(option(
            "COLLATE",
            assert_word(collate, "Collate")?.to_owned(),
        ));
    }
    if !comment.is_empty() {
        options.push(option("COMMENT", quote_string(comment)));
    }
    Ok(options)
}

fn list_after<'a>(body: &[&'a str], marker: &str) -> Vec<&'a str> {
    let Some(start) = body.iter().position(|l| *l == marker) else {
        return Vec::new();
    };
    body.iter()
        .skip(start + 1)
        .take_while(|l| l.starts_with("- "))
        .copied()
        .collect()
}

/// '```sql' 같은 울타리 (백틱 3개 이상 + 'sql')
fn is_sql_fence(line: &str) -> bool {
    line.strip_suffix("sql")
        .is_some_and(|ticks| ticks.len() >= 3 && ticks.bytes().all(|b| b == b'`'))
}

fn parse_view_section(name: &str, body: &[&str]) -> Result<View, CoreError> {
    let open = body
        .iter()
        .position(|l| is_sql_fence(l))
        .ok_or_else(|| CoreError::error("View Create SQL 블록 없음"))?;
    // 닫는 줄은 여는 줄에서 'sql' 을 뗀 백틱 줄이다
    let fence = body
        .get(open)
        .and_then(|l| l.strip_suffix("sql"))
        .unwrap_or_default();
    let close = body
        .iter()
        .skip(open + 1)
        .position(|l| *l == fence)
        .map_or(body.len(), |i| open + 1 + i);
    let ddl = body.get(open + 1..close).unwrap_or_default().join("\n");
    let view = parse_create_view(&ddl, true)?;
    Ok(View {
        name: name.to_owned(),
        ..view
    })
}
