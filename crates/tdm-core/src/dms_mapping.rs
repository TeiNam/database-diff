//! dms-mapping.ts: AWS DMS table-mapping JSON → 전환 매핑. 모든 object-locator 는 As-Is 이름 기준이고, 이름 비교는 대소문자를 무시한다
use std::cmp::Ordering;
use std::collections::HashSet;

use indexmap::IndexMap;
use indexmap::map::Entry;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::read_arg;
use crate::error::CoreError;
use crate::js::{cmp_utf16, number_to_string, to_number, utf16_len, utf16_slice};

/// 올릴 수 있는 룰 수의 상한
pub const MAX_DMS_RULES: usize = 20_000;

/// 룰의 이름·값 하나의 최대 길이 (UTF-16 단위)
pub const MAX_PATTERN_LENGTH: usize = 256;

/// 경고 메시지에 넣는 사용자 값은 이 길이(UTF-16 단위)로 자른다 (경고 응답이 커지지 않도록)
const MAX_SHOWN_LENGTH: usize = 64;

/// conflict: 서로 다른 원본이 같은 목적지로 가는 rename
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DmsWarningCode {
    Unsupported,
    Duplicate,
    Invalid,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsWarning {
    pub rule_id: String,
    pub code: DmsWarningCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsTableRename {
    pub rule_id: String,
    /// As-Is 테이블 (locator 원문)
    pub from: String,
    /// To-Be 테이블
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsColumnRename {
    pub rule_id: String,
    /// As-Is 테이블
    pub table: String,
    /// As-Is 컬럼
    pub from: String,
    /// To-Be 컬럼
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsRemovedColumn {
    pub rule_id: String,
    /// As-Is 테이블
    pub table: String,
    /// As-Is 컬럼
    pub column: String,
}

/// `DmsMapping.selection`: table-name 패턴 (% 와일드카드)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DmsSelection {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsMapping {
    pub from_schema: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_schema: Option<String>,
    pub selection: DmsSelection,
    pub tables: Vec<DmsTableRename>,
    pub columns: Vec<DmsColumnRename>,
    pub removed_columns: Vec<DmsRemovedColumn>,
    pub rule_count: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseDmsOptions {
    /// As-Is 스키마 이름(BASE Schema). 주면 그 스키마(대소문자 무시)의 룰만 쓴다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_schema: Option<String>,
}

/// `parseDmsMapping` 의 결과 `{ mapping, warnings }`
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParsedDmsMapping {
    pub mapping: DmsMapping,
    pub warnings: Vec<DmsWarning>,
}

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "parseDmsMapping" => Some(parse_dms_mapping_call(name, args)),
        _ => None,
    }
}

fn parse_dms_mapping_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let text: String = read_arg(name, args.first().unwrap_or(&Value::Null))?;
    // 선택 인자: 없거나 null 이면 TS 기본값 {}
    let opts: Option<ParseDmsOptions> = read_arg(name, args.get(1).unwrap_or(&Value::Null))?;
    to_json(name, &parse_dms_mapping(&text, &opts.unwrap_or_default())?)
}

/// 결과를 경계 JSON 값으로 쓴다 (migration_flow 도 쓴다)
pub(crate) fn to_json<T: Serialize>(name: &str, value: &T) -> Result<Value, CoreError> {
    serde_json::to_value(value)
        .map_err(|e| CoreError::error(format!("core 결과를 JSON 으로 쓸 수 없습니다: {name}: {e}")))
}

/// 읽은 룰 하나. 문자열은 읽은 JSON 값을 빌린다
struct Rule<'a> {
    id: String,
    rule_type: &'a str,
    target: Option<&'a str>,
    action: &'a str,
    schema: &'a str,
    table: Option<&'a str>,
    column: Option<&'a str>,
    value: Option<&'a str>,
}

pub fn parse_dms_mapping(
    text: &str,
    opts: &ParseDmsOptions,
) -> Result<ParsedDmsMapping, CoreError> {
    let json = read_json(text)?;
    let rules = read_rules(&json)?;
    let mut warnings = Vec::new();
    // 길이 검사를 통과한 룰만 남긴다. 그래야 거대한 schema-name 이 fromSchema 로 뽑혀 매 룰 비교에 쓰이지 않는다
    let parsed: Vec<Rule> = rules
        .iter()
        .enumerate()
        .filter_map(|(i, raw)| to_rule(raw, i, &mut warnings))
        .collect();
    let from_schema = resolve_from_schema(&parsed, opts.from_schema.as_deref())?;
    let mut builder = MappingBuilder::new(from_schema, warnings);
    for rule in &parsed {
        if like_match(rule.schema, &builder.from_schema) {
            builder.add(rule);
        } else {
            let message = format!(
                "다른 스키마({})의 룰은 반영하지 않습니다",
                clip(rule.schema)
            );
            builder.invalid(rule, &message);
        }
    }
    Ok(builder.build(rules.len()))
}

/// `JSON.parse(text.replace(/^﻿/, ''))`. serde_json 이 거부하는 것(외짝 서로게이트 이스케이프, 깊이 128 초과,
/// f64 범위 밖 수)도 형식 오류다 (판정 7). 수는 f64 로 읽은 값만 쓴다 (`as_f64`, JS 와 같은 반올림)
fn read_json(text: &str) -> Result<Value, CoreError> {
    serde_json::from_str(text.strip_prefix('\u{FEFF}').unwrap_or(text))
        .map_err(|_| CoreError::dms_parse_error("JSON 형식이 아닙니다"))
}

fn read_rules(json: &Value) -> Result<&[Value], CoreError> {
    let Some(Value::Array(rules)) = json.as_object().and_then(|o| o.get("rules")) else {
        return Err(CoreError::dms_parse_error("rules 배열이 없습니다"));
    };
    if rules.len() > MAX_DMS_RULES {
        return Err(CoreError::dms_parse_error(format!(
            "룰은 최대 {}개까지 올릴 수 있습니다 (현재 {}개)",
            with_commas(MAX_DMS_RULES),
            with_commas(rules.len())
        )));
    }
    Ok(rules)
}

/// `n.toLocaleString('en-US')` (음이 아닌 정수): 세 자리마다 쉼표
fn with_commas(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// rule-id: 수는 JS 수 표기(String(n)), 문자열은 그대로, 그 밖은 `#순번`. 객체가 아니면 빈 객체로 본다 (Value::get 은 객체가 아니면 None)
fn rule_id_of(raw: &Value, index: usize) -> String {
    match raw.get("rule-id") {
        Some(Value::Number(n)) => n.as_f64().map_or_else(|| n.to_string(), number_to_string),
        Some(Value::String(s)) => s.clone(),
        _ => format!("#{}", index + 1),
    }
}

/// TS tooLong: 이름·값 하나라도 UTF-16 256 단위를 넘는다
fn is_too_long(rule: &Rule) -> bool {
    let values = [
        Some(rule.id.as_str()),
        Some(rule.rule_type),
        Some(rule.action),
        rule.target,
        Some(rule.schema),
        rule.table,
        rule.column,
        rule.value,
    ];
    values
        .into_iter()
        .flatten()
        .any(|v| utf16_len(v) > MAX_PATTERN_LENGTH)
}

/// 룰 읽기 단계의 invalid 경고 (ruleId 는 64 단위로 자른 것)
fn invalid_rule(rule_id: String, message: String) -> DmsWarning {
    DmsWarning {
        rule_id,
        code: DmsWarningCode::Invalid,
        message,
    }
}

fn to_rule<'a>(raw: &'a Value, index: usize, warnings: &mut Vec<DmsWarning>) -> Option<Rule<'a>> {
    let id = rule_id_of(raw, index);
    let locator = raw.get("object-locator").filter(|v| v.is_object());
    let text = |v: Option<&'a Value>| v.and_then(Value::as_str);
    let in_locator = |key: &str| text(locator.and_then(|l| l.get(key)));
    // TS 의 참·거짓 판정: 빈 문자열은 없는 것이다
    let present = |v: Option<&'a str>| v.filter(|s| !s.is_empty());
    let rule_id = clip(&id);
    let (Some(rule_type), Some(action), Some(schema)) = (
        present(text(raw.get("rule-type"))),
        present(text(raw.get("rule-action"))),
        present(in_locator("schema-name")),
    ) else {
        let message = "rule-type·rule-action·object-locator.schema-name 이 필요합니다";
        warnings.push(invalid_rule(rule_id, message.into()));
        return None;
    };
    let rule = Rule {
        id,
        rule_type,
        target: text(raw.get("rule-target")),
        action,
        schema,
        table: in_locator("table-name"),
        column: in_locator("column-name"),
        value: text(raw.get("value")),
    };
    if is_too_long(&rule) {
        let message = format!("이름·값은 {MAX_PATTERN_LENGTH}자까지만 지원합니다");
        warnings.push(invalid_rule(rule_id, message));
        return None;
    }
    Some(rule)
}

/// 사용자 값을 64 단위(UTF-16)로 자르고 … 를 붙인다. 대리 쌍을 가르면 남은 반쪽은 U+FFFD 다 (판정 5)
fn clip(v: &str) -> String {
    if utf16_len(v) > MAX_SHOWN_LENGTH {
        format!("{}…", utf16_slice(v, 0, MAX_SHOWN_LENGTH))
    } else {
        v.to_owned()
    }
}

/// 지정 이름이 없으면 첫 non-wildcard schema-name(모두 와일드카드면 %).
/// 지정 이름이 있으면 그 스키마에 맞는 룰의 표기를 쓰고, 맞는 룰이 없을 때 파일의 스키마가 하나뿐이면 그 스키마로 본다(Schema 이름을 바꿔 올리는 경우)
fn resolve_from_schema(rules: &[Rule], wanted: Option<&str>) -> Result<String, CoreError> {
    let named: Vec<&str> = rules
        .iter()
        .map(|r| r.schema)
        .filter(|s| !s.contains('%'))
        .collect();
    let Some(wanted) = wanted else {
        return Ok(named.first().copied().unwrap_or("%").to_owned());
    };
    let wanted_lower = wanted.to_lowercase();
    if let Some(exact) = named.iter().find(|s| s.to_lowercase() == wanted_lower) {
        return Ok((*exact).to_owned());
    }
    if rules.iter().any(|r| like_match(r.schema, wanted)) {
        return Ok(wanted.to_owned());
    }
    let distinct: HashSet<String> = named.iter().map(|s| s.to_lowercase()).collect();
    match named.first() {
        Some(first) if distinct.len() == 1 => Ok((*first).to_owned()),
        _ => Err(CoreError::dms_parse_error(format!(
            "매핑에 '{}' 스키마 룰이 없습니다",
            clip(wanted)
        ))),
    }
}

/// '%' 만 와일드카드로 본다 (DMS 와 같다). '_' 는 테이블명에 흔해서 글자 그대로 비교한다. 연속된 % 는 빈 세그먼트로 건너뛴다.
/// 정규식 없이 선형으로 비교한다 (사용자 패턴이라 역추적 폭주를 피한다). 세그먼트는 소문자로 한 번만 만든다.
/// 위치는 바이트로 센다: 패턴·이름이 모두 올바른 문자열이라 글자 경계에서만 맞고, UTF-16 으로 센 판정과 같다
struct LikePattern {
    first: String,
    last: String,
    middle: Vec<String>,
    /// % 가 없으면 이름 전체가 first 와 같아야 한다
    is_exact: bool,
}

impl LikePattern {
    fn new(pattern: &str) -> Self {
        let lower = pattern.to_lowercase();
        let parts: Vec<&str> = lower.split('%').collect();
        let (first, last) = (
            parts.first().copied().unwrap_or(""),
            parts.last().copied().unwrap_or(""),
        );
        let inner = parts.get(1..parts.len().saturating_sub(1)).unwrap_or(&[]);
        Self {
            first: first.to_owned(),
            last: last.to_owned(),
            middle: inner
                .iter()
                .filter(|p| !p.is_empty())
                .map(|p| (*p).to_owned())
                .collect(),
            is_exact: parts.len() == 1,
        }
    }

    fn matches(&self, raw: &str) -> bool {
        let name = raw.to_lowercase();
        if self.is_exact {
            return name == self.first;
        }
        if name.len() < self.first.len() + self.last.len()
            || !name.starts_with(&self.first)
            || !name.ends_with(&self.last)
        {
            return false;
        }
        let end = name.len() - self.last.len();
        let mut pos = self.first.len();
        for seg in &self.middle {
            let Some(at) = name.get(pos..).and_then(|rest| rest.find(seg.as_str())) else {
                return false;
            };
            if pos + at + seg.len() > end {
                return false;
            }
            pos += at + seg.len();
        }
        true
    }
}

pub fn like_match(pattern: &str, name: &str) -> bool {
    LikePattern::new(pattern).matches(name)
}

/// 패턴을 한 번만 컴파일해 두는 판정 함수. selection 룰이 없으면 전부 대상, exclude 가 include 보다 우선
pub fn compile_selection(mapping: &DmsMapping) -> impl Fn(&str) -> bool + use<> {
    let compile = |patterns: &[String]| {
        patterns
            .iter()
            .map(|p| LikePattern::new(p))
            .collect::<Vec<_>>()
    };
    let include = compile(&mapping.selection.include);
    let exclude = compile(&mapping.selection.exclude);
    move |table| {
        (include.is_empty() || include.iter().any(|m| m.matches(table)))
            && !exclude.iter().any(|m| m.matches(table))
    }
}

/// AWS DMS 는 같은 객체에 룰이 여럿이면 rule-id 가 낮은 쪽을 적용한다. 둘 다 수(ToNumber)로 유한하면 수로, 아니면 문자열(UTF-16)로 비교한다
fn takes_precedence(a: &str, b: &str) -> bool {
    let (x, y) = (to_number(a), to_number(b));
    if x.is_finite() && y.is_finite() {
        x < y
    } else {
        cmp_utf16(a, b) == Ordering::Less
    }
}

/// 같은 대상끼리 겨루는 룰 (keep·conflicts 가 rule-id 를 읽는다)
trait RuleId {
    fn rule_id(&self) -> &str;
}

/// schema rename (TS `{ ruleId, value }`)
struct SchemaRename {
    rule_id: String,
    value: String,
}

/// 컬럼 대상 transformation (rename·remove-column). AWS DMS 는 같은 컬럼에 여러 transformation 이 있으면 action 과 상관없이
/// rule-id 가 낮은 하나만 적용하므로 한 맵에서 겨룬다
enum ColumnRule {
    Rename(DmsColumnRename),
    Removed(DmsRemovedColumn),
}

impl RuleId for SchemaRename {
    fn rule_id(&self) -> &str {
        &self.rule_id
    }
}

impl RuleId for DmsTableRename {
    fn rule_id(&self) -> &str {
        &self.rule_id
    }
}

impl RuleId for DmsColumnRename {
    fn rule_id(&self) -> &str {
        &self.rule_id
    }
}

impl RuleId for ColumnRule {
    fn rule_id(&self) -> &str {
        match self {
            Self::Rename(r) => &r.rule_id,
            Self::Removed(r) => &r.rule_id,
        }
    }
}

/// 목적지 충돌을 따지는 rename (테이블·컬럼)
trait Renamed: RuleId {
    fn to(&self) -> &str;
    /// 목적지 (대소문자 무시)
    fn target_key(&self) -> String;
    /// 경고에 보이는 원본
    fn source(&self) -> String;
}

impl Renamed for DmsTableRename {
    fn to(&self) -> &str {
        &self.to
    }
    fn target_key(&self) -> String {
        self.to.to_lowercase()
    }
    fn source(&self) -> String {
        self.from.clone()
    }
}

impl Renamed for DmsColumnRename {
    fn to(&self) -> &str {
        &self.to
    }
    fn target_key(&self) -> String {
        format!("{}.{}", self.table.to_lowercase(), self.to.to_lowercase())
    }
    fn source(&self) -> String {
        format!("{}.{}", self.table, self.from)
    }
}

/// TS Map 처럼 키는 처음 들어온 자리를 지키고 값만 바뀐다 (IndexMap)
struct MappingBuilder {
    from_schema: String,
    warnings: Vec<DmsWarning>,
    include: Vec<String>,
    exclude: Vec<String>,
    schema: IndexMap<String, SchemaRename>,
    tables: IndexMap<String, DmsTableRename>,
    columns: IndexMap<String, ColumnRule>,
}

impl MappingBuilder {
    fn new(from_schema: String, warnings: Vec<DmsWarning>) -> Self {
        Self {
            from_schema,
            warnings,
            include: Vec::new(),
            exclude: Vec::new(),
            schema: IndexMap::new(),
            tables: IndexMap::new(),
            columns: IndexMap::new(),
        }
    }

    fn add(&mut self, rule: &Rule) {
        if rule.rule_type == "selection" {
            return self.add_selection(rule);
        }
        if rule.rule_type != "transformation" {
            return self.unsupported(rule, &format!("rule-type '{}'", rule.rule_type));
        }
        // TS 는 `${target ?? ''}/${action}` 를 비교한다. 두 값에 / 가 있으면 어느 것과도 같지 않다
        match (rule.target.unwrap_or(""), rule.action) {
            ("schema", "rename") => self.add_schema_rename(rule),
            ("table", "rename") => self.add_table_rename(rule),
            ("column", "rename") => self.add_column_rename(rule),
            ("column", "remove-column") => self.add_removed_column(rule),
            (_, action) => {
                let what = format!("{} / {action}", rule.target.unwrap_or("(target 없음)"));
                self.unsupported(rule, &what);
            }
        }
    }

    fn build(mut self, rule_count: usize) -> ParsedDmsMapping {
        let (mut columns, mut removed_columns) = (Vec::new(), Vec::new());
        for rule in self.columns.into_values() {
            match rule {
                ColumnRule::Rename(r) => columns.push(r),
                ColumnRule::Removed(r) => removed_columns.push(r),
            }
        }
        let tables: Vec<DmsTableRename> = self.tables.into_values().collect();
        conflicts(&mut self.warnings, &tables);
        conflicts(&mut self.warnings, &columns);
        ParsedDmsMapping {
            mapping: DmsMapping {
                from_schema: self.from_schema,
                to_schema: self.schema.swap_remove("").map(|s| s.value),
                selection: DmsSelection {
                    include: self.include,
                    exclude: self.exclude,
                },
                tables,
                columns,
                removed_columns,
                rule_count: rule_count as f64,
            },
            warnings: self.warnings,
        }
    }

    fn add_selection(&mut self, rule: &Rule) {
        let pattern = rule.table.unwrap_or("%").to_owned();
        match rule.action {
            "include" => self.include.push(pattern),
            "exclude" => self.exclude.push(pattern),
            action => self.unsupported(rule, &format!("selection / {action}")),
        }
    }

    fn add_schema_rename(&mut self, rule: &Rule) {
        let Some(value) = new_name(rule) else {
            return self.invalid(rule, "value(새 이름)가 없습니다");
        };
        let next = SchemaRename {
            rule_id: rule.id.clone(),
            value: value.to_owned(),
        };
        keep(&mut self.warnings, &mut self.schema, String::new(), next);
    }

    fn add_table_rename(&mut self, rule: &Rule) {
        let Some(table) = plain_name(rule.table) else {
            return self.wildcard(rule);
        };
        let Some(value) = new_name(rule) else {
            return self.invalid(rule, "value(새 이름)가 없습니다");
        };
        let next = DmsTableRename {
            rule_id: rule.id.clone(),
            from: table.to_owned(),
            to: value.to_owned(),
        };
        keep(
            &mut self.warnings,
            &mut self.tables,
            table.to_lowercase(),
            next,
        );
    }

    fn add_column_rename(&mut self, rule: &Rule) {
        let (Some(table), Some(column)) = (plain_name(rule.table), plain_name(rule.column)) else {
            return self.wildcard(rule);
        };
        let Some(value) = new_name(rule) else {
            return self.invalid(rule, "value(새 이름)가 없습니다");
        };
        let next = ColumnRule::Rename(DmsColumnRename {
            rule_id: rule.id.clone(),
            table: table.to_owned(),
            from: column.to_owned(),
            to: value.to_owned(),
        });
        keep(
            &mut self.warnings,
            &mut self.columns,
            column_key(table, column),
            next,
        );
    }

    fn add_removed_column(&mut self, rule: &Rule) {
        let (Some(table), Some(column)) = (plain_name(rule.table), plain_name(rule.column)) else {
            return self.wildcard(rule);
        };
        let next = ColumnRule::Removed(DmsRemovedColumn {
            rule_id: rule.id.clone(),
            table: table.to_owned(),
            column: column.to_owned(),
        });
        keep(
            &mut self.warnings,
            &mut self.columns,
            column_key(table, column),
            next,
        );
    }

    fn unsupported(&mut self, rule: &Rule, what: &str) {
        self.push(
            rule,
            DmsWarningCode::Unsupported,
            format!("{what} 룰은 반영하지 않습니다"),
        );
    }

    fn wildcard(&mut self, rule: &Rule) {
        let message = "transformation 의 와일드카드(%)나 빈 이름은 반영하지 않습니다";
        self.push(rule, DmsWarningCode::Unsupported, message.into());
    }

    fn invalid(&mut self, rule: &Rule, message: &str) {
        self.push(rule, DmsWarningCode::Invalid, message.into());
    }

    /// 룰 단계의 경고는 rule.id 원문을 쓴다 (길이 검사를 통과해 256 단위 이하다)
    fn push(&mut self, rule: &Rule, code: DmsWarningCode, message: String) {
        self.warnings.push(DmsWarning {
            rule_id: rule.id.clone(),
            code,
            message,
        });
    }
}

/// value(새 이름): 비어 있으면 없는 것이다
fn new_name<'a>(rule: &Rule<'a>) -> Option<&'a str> {
    rule.value.filter(|v| !v.is_empty())
}

/// 와일드카드(%)가 없고 비어 있지 않은 이름
fn plain_name(name: Option<&str>) -> Option<&str> {
    name.filter(|n| !n.is_empty() && !n.contains('%'))
}

fn column_key(table: &str, column: &str) -> String {
    format!("{}.{}", table.to_lowercase(), column.to_lowercase())
}

/// 같은 대상의 룰이 또 나오면 rule-id 가 낮은 쪽을 남기고(자리는 처음 것), 진 쪽을 경고로 남긴다
fn keep<T: RuleId>(
    warnings: &mut Vec<DmsWarning>,
    map: &mut IndexMap<String, T>,
    key: String,
    next: T,
) {
    match map.entry(key) {
        Entry::Vacant(slot) => {
            slot.insert(next);
        }
        Entry::Occupied(mut slot) => {
            let loser = if takes_precedence(next.rule_id(), slot.get().rule_id()) {
                slot.insert(next)
            } else {
                next
            };
            warnings.push(DmsWarning {
                rule_id: loser.rule_id().to_owned(),
                code: DmsWarningCode::Duplicate,
                message: format!(
                    "같은 대상의 룰이 겹쳐 rule-id 가 낮은 rule {} 만 적용합니다",
                    slot.get().rule_id()
                ),
            });
        }
    }
}

/// 서로 다른 원본이 같은 목적지(대소문자 무시)로 가는 rename 은 rule-id 로 하나를 고를 수 없다 — DMS 는 두 원본을 모두 그 대상으로
/// 옮겨 데이터가 합쳐진다. 룰마다 경고를 남기고(전환 표 '충돌'), diff 는 어느 것도 적용하지 않고 관련 문장을 수동 확인으로 돌린다.
/// 무리는 목적지가 처음 나온 순서, 무리 안은 룰 순서다
fn conflicts<T: Renamed>(warnings: &mut Vec<DmsWarning>, renames: &[T]) {
    let mut by_target: IndexMap<String, Vec<&T>> = IndexMap::new();
    for r in renames {
        by_target.entry(r.target_key()).or_default().push(r);
    }
    for group in by_target.values().filter(|group| group.len() >= 2) {
        let sources = group
            .iter()
            .map(|r| clip(&r.source()))
            .collect::<Vec<_>>()
            .join(", ");
        for r in group {
            warnings.push(DmsWarning {
                rule_id: r.rule_id().to_owned(),
                code: DmsWarningCode::Conflict,
                message: format!(
                    "서로 다른 원본({sources})이 같은 이름({})으로 갑니다 — 두 원본의 데이터가 한 대상에 합쳐지므로 관련 문장을 수동 확인으로 돌립니다",
                    clip(r.to())
                ),
            });
        }
    }
}

#[cfg(test)]
mod tests;
