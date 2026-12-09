//! zod 4.6.6 호환 검증 (판정 S5, 정찰 H1–H5·H10–H12·§8.1)
//!
//! 지금 서버가 쓰는 기능만 옮겼다. 일반 zod 가 아니다.
//! - 타입: string, number, coerce.number, boolean, enum, literal, array, object(모르는 키는 버린다), record, discriminatedUnion
//! - 검사: trim, min, max, regex, int, positive, nonnegative, refine. 감싸기: optional, nullable. 객체: extend
//!
//! 문구는 en 로캘과 같고, 이슈 순서와 이슈 뒤에 검사를 이어 가는 규칙(`continue`·`when`)도 같다.
//! 입력은 [`Json`](JSON.parse 결과, undefined 는 None)이고, 통과한 값은 zod 출력을 `serde_json::Value` 로 준다
use axum::http::StatusCode;
use serde_json::{Map, Number, Value, json};
use tdm_core::js::{js_trim, number_to_string, to_number};

use crate::errors::AppError;
use crate::json_body::Json;

/// zod 오류로 실패한 라우트의 400 문구 (app.ts handleError)
pub const INVALID_INPUT_MESSAGE: &str = "입력값이 올바르지 않습니다";

/// `Number([[…]])` 이 들어갈 수 있는 배열 깊이. 넘으면 V8 처럼 던진 것(RangeError)으로 본다.
/// shortcut: V8 은 남은 스택만큼 들어간다(실측 4414–4418). 이 깊이 근처의 coerce 입력만 Node 와 다를 수 있다. 문제가 되면 실제 깊이를 잰다
const MAX_JOIN_DEPTH: usize = 4400;

/// `Number.MAX_SAFE_INTEGER`
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// zod 이슈 하나 (`details[]` 의 한 줄)
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    /// 키와 배열 인덱스. 응답의 `path` 는 `.` 로 잇는다
    pub path: Vec<String>,
    pub message: String,
    flow: Flow,
}

/// 이슈 뒤에 같은 스키마의 남은 검사를 하는지 (zod 이슈의 `continue`)
#[derive(Debug, Clone, Copy, PartialEq)]
enum Flow {
    /// `continue: true`: 길이·범위·정규식·refine
    Continue,
    /// `continue` 없음: 타입·열거값·record 키. 길이 검사(`when`)만 이어 간다
    Abort,
    /// `continue: false`: int 의 타입 오류, 배열 크기 상한. 남은 검사를 모두 건너뛴다
    Stop,
}

/// zod 스키마. [`string`]·[`object`] 같은 함수로 만들고 메서드로 검사를 더한다
#[derive(Debug, Clone)]
pub struct Schema {
    kind: Kind,
    /// `z.string(M)`·`z.object(shape, M)` 의 M: 이 스키마가 낸 이슈 중 문구가 없는 것에 쓴다
    message: Option<String>,
    checks: Vec<Check>,
    optional: bool,
    nullable: bool,
}

#[derive(Debug, Clone)]
enum Kind {
    String,
    Number {
        coerce: bool,
    },
    Boolean,
    Enum(Vec<&'static str>),
    Array(Box<Schema>),
    Object(Vec<(&'static str, Schema)>),
    Record {
        key: Box<Schema>,
        value: Box<Schema>,
    },
    Union {
        key: &'static str,
        options: Vec<Schema>,
    },
}

#[derive(Debug, Clone)]
struct Check {
    rule: Rule,
    message: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum Rule {
    Trim,
    MinLength(usize),
    MaxLength(usize),
    /// 정규식과 같은 뜻의 함수. `pattern` 은 기본 문구에 쓰는 JS 표기다
    Regex {
        test: fn(&str) -> bool,
        pattern: &'static str,
    },
    Int,
    Positive,
    Nonnegative,
    /// 통과한 값(zod 출력)을 받는다
    Refine(fn(&Value) -> bool),
}

fn schema(kind: Kind) -> Schema {
    Schema {
        kind,
        message: None,
        checks: Vec::new(),
        optional: false,
        nullable: false,
    }
}

pub fn string() -> Schema {
    schema(Kind::String)
}

pub fn number() -> Schema {
    schema(Kind::Number { coerce: false })
}

/// `z.coerce.number()`: JS `Number(x)` 로 바꾼 뒤 검사한다. 던지면 원래 값으로 검사한다
pub fn coerce_number() -> Schema {
    schema(Kind::Number { coerce: true })
}

pub fn boolean() -> Schema {
    schema(Kind::Boolean)
}

/// `z.enum([...])`
pub fn enumeration(values: &[&'static str]) -> Schema {
    schema(Kind::Enum(values.to_vec()))
}

/// `z.literal(값)`: 값이 하나인 enum 과 같다
pub fn literal(value: &'static str) -> Schema {
    enumeration(&[value])
}

pub fn array(element: Schema) -> Schema {
    schema(Kind::Array(Box::new(element)))
}

/// `z.object(shape)`: 모르는 키는 버린다
pub fn object(shape: impl IntoIterator<Item = (&'static str, Schema)>) -> Schema {
    schema(Kind::Object(shape.into_iter().collect()))
}

pub fn record(key: Schema, value: Schema) -> Schema {
    schema(Kind::Record {
        key: Box::new(key),
        value: Box::new(value),
    })
}

/// `z.discriminatedUnion(key, options)`: 옵션은 `key` 에 [`literal`] 을 둔 객체다
pub fn discriminated_union(key: &'static str, options: impl IntoIterator<Item = Schema>) -> Schema {
    schema(Kind::Union {
        key,
        options: options.into_iter().collect(),
    })
}

impl Schema {
    /// 바로 앞에 더한 검사의 문구다. 검사가 없으면 스키마의 문구다 (`.min(1, M)`, `z.string(M)`)
    pub fn msg(mut self, message: impl Into<String>) -> Self {
        let message = Some(message.into());
        match self.checks.last_mut() {
            Some(check) => check.message = message,
            None => self.message = message,
        }
        self
    }

    /// JS `trim()` 으로 값을 바꾼다
    pub fn trim(self) -> Self {
        self.check(Rule::Trim)
    }

    /// 문자열(코드 포인트, H4)·배열의 최소 길이. 수 스키마에서는 값의 하한이다 (zod gte)
    pub fn min(self, length: usize) -> Self {
        self.check(Rule::MinLength(length))
    }

    pub fn max(self, length: usize) -> Self {
        self.check(Rule::MaxLength(length))
    }

    pub fn regex(self, test: fn(&str) -> bool, pattern: &'static str) -> Self {
        self.check(Rule::Regex { test, pattern })
    }

    pub fn int(self) -> Self {
        self.check(Rule::Int)
    }

    pub fn positive(self) -> Self {
        self.check(Rule::Positive)
    }

    pub fn nonnegative(self) -> Self {
        self.check(Rule::Nonnegative)
    }

    pub fn refine(self, test: fn(&Value) -> bool) -> Self {
        self.check(Rule::Refine(test))
    }

    /// undefined(없는 키)를 받는다
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    /// null 을 받는다
    pub fn nullable(mut self) -> Self {
        self.nullable = true;
        self
    }

    /// 객체의 `.extend(shape)`: 있는 키는 그 자리에서 바꾸고 새 키는 뒤에 붙인다. 검사(refine)가 있는 객체에는 쓰지 않는다 (zod 도 막는다)
    pub fn extend(mut self, shape: impl IntoIterator<Item = (&'static str, Schema)>) -> Self {
        if let Kind::Object(fields) = &mut self.kind {
            for (key, field) in shape {
                match fields.iter_mut().find(|(k, _)| *k == key) {
                    Some(slot) => slot.1 = field,
                    None => fields.push((key, field)),
                }
            }
        }
        self
    }

    fn check(mut self, rule: Rule) -> Self {
        self.checks.push(Check {
            rule,
            message: None,
        });
        self
    }
}

/// `schema.safeParse(input)`: input 이 None 이면 undefined 다. 통과하면 zod 의 출력이다(undefined 출력은 Null)
pub fn safe_parse(schema: &Schema, input: Option<&Json>) -> Result<Value, Vec<Issue>> {
    let (value, issues) = run(schema, input);
    if issues.is_empty() {
        Ok(value.unwrap_or(Value::Null))
    } else {
        Err(issues)
    }
}

/// 라우트의 `schema.parse(input)`: 실패하면 400 `{error, details:[{path, message}]}` 이다 (app.ts handleError)
pub fn parse(schema: &Schema, input: Option<&Json>) -> Result<Value, AppError> {
    safe_parse(schema, input).map_err(|issues| {
        let details = issues
            .iter()
            .map(|i| json!({"path": i.path.join("."), "message": i.message}))
            .collect();
        AppError::new(StatusCode::BAD_REQUEST, INVALID_INPUT_MESSAGE)
            .with_details(Value::Array(details))
    })
}

/// 출력(None 은 undefined)과 이슈
type Outcome = (Option<Value>, Vec<Issue>);

fn run(schema: &Schema, input: Option<&Json>) -> Outcome {
    match input {
        None if schema.optional => return (None, Vec::new()),
        Some(Json::Null) if schema.nullable => return (Some(Value::Null), Vec::new()),
        _ => {}
    }
    if let Some(issue) = size_cap(schema, input) {
        return (None, vec![issue]);
    }
    let (mut value, mut issues) = parse_kind(schema, input);
    for check in &schema.checks {
        // zod runChecks: 길이 검사(`when`)는 멈춤 이슈에서만, 다른 검사는 이어 가지 않는 이슈마다 건너뛴다
        let is_length = matches!(check.rule, Rule::MinLength(_) | Rule::MaxLength(_));
        let skip = if is_length {
            issues.iter().any(|i| i.flow == Flow::Stop)
        } else {
            issues.iter().any(|i| i.flow != Flow::Continue)
        };
        if !skip {
            issues.extend(apply(schema, check, input, &mut value));
        }
    }
    (value, issues)
}

/// zod capSize: 배열이 앞쪽 길이 검사의 상한을 넘으면 원소를 보지 않고 그 이슈 하나로 멈춘다
fn size_cap(schema: &Schema, input: Option<&Json>) -> Option<Issue> {
    let (Kind::Array(_), Some(Json::Array(items))) = (&schema.kind, input) else {
        return None;
    };
    let (check, max) = schema
        .checks
        .iter()
        .take_while(|c| matches!(c.rule, Rule::MinLength(_) | Rule::MaxLength(_)))
        .find_map(|c| match c.rule {
            Rule::MaxLength(max) if items.len() > max => Some((c, max)),
            _ => None,
        })?;
    Some(issue(schema, Some(check), Flow::Stop, || {
        bound_message(true, "array", "<=", max as f64)
    }))
}

fn parse_kind(schema: &Schema, input: Option<&Json>) -> Outcome {
    match (&schema.kind, input) {
        (Kind::String, Some(Json::String(s))) => (Some(Value::String(s.clone())), Vec::new()),
        (Kind::String, _) => type_error(schema, "string", received(input)),
        (Kind::Number { coerce }, _) => parse_number(schema, *coerce, input),
        (Kind::Boolean, Some(Json::Bool(b))) => (Some(Value::Bool(*b)), Vec::new()),
        (Kind::Boolean, _) => type_error(schema, "boolean", received(input)),
        (Kind::Enum(values), Some(Json::String(s))) if values.iter().any(|v| v == s) => {
            (Some(Value::String(s.clone())), Vec::new())
        }
        (Kind::Enum(values), _) => (
            None,
            vec![issue(schema, None, Flow::Abort, || enum_message(values))],
        ),
        (Kind::Array(element), Some(Json::Array(items))) => parse_array(element, items),
        (Kind::Array(_), _) => type_error(schema, "array", received(input)),
        (Kind::Object(shape), Some(object @ Json::Object(_))) => parse_object(shape, object),
        (Kind::Object(_), _) => type_error(schema, "object", received(input)),
        (Kind::Record { key, value }, Some(Json::Object(entries))) => {
            parse_record(schema, key, value, entries)
        }
        (Kind::Record { .. }, _) => type_error(schema, "record", received(input)),
        (Kind::Union { key, options }, Some(object @ Json::Object(_))) => {
            parse_union(schema, key, options, object)
        }
        (Kind::Union { .. }, _) => type_error(schema, "object", received(input)),
    }
}

fn type_error(schema: &Schema, expected: &str, received: &str) -> Outcome {
    let message = || format!("Invalid input: expected {expected}, received {received}");
    (None, vec![issue(schema, None, Flow::Abort, message)])
}

fn parse_number(schema: &Schema, coerce: bool, input: Option<&Json>) -> Outcome {
    let number = match input {
        _ if coerce => js_number(input),
        Some(Json::Number(n)) => Some(*n),
        _ => None,
    };
    match number {
        Some(n) if n.is_finite() => (Some(number_value(n)), Vec::new()),
        // 바꾼 값이 NaN·Infinity 면 그 이름을, 수가 아니거나 Number() 가 던졌으면 원래 값의 종류를 적는다
        _ => type_error(
            schema,
            "number",
            number.map_or_else(|| received(input), number_name),
        ),
    }
}

fn parse_array(element: &Schema, items: &[Json]) -> Outcome {
    let mut values = Vec::with_capacity(items.len());
    let mut issues = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let (value, item_issues) = run(element, Some(item));
        issues.extend(prefixed(&index.to_string(), item_issues));
        // 실패한 원소도 자리는 남는다 (배열의 길이 검사가 본다)
        values.push(value.unwrap_or(Value::Null));
    }
    (Some(Value::Array(values)), issues)
}

fn parse_object(shape: &[(&'static str, Schema)], input: &Json) -> Outcome {
    let mut out = Map::new();
    let mut issues = Vec::new();
    for (key, field) in shape {
        let (value, field_issues) = run(field, input.get(key));
        issues.extend(prefixed(key, field_issues));
        // 이슈가 있어도 값은 남긴다: 이어 가는 이슈 뒤의 refine 이 본다
        if let Some(value) = value {
            out.insert((*key).to_owned(), value);
        }
    }
    (Some(Value::Object(out)), issues)
}

/// 키는 JS 순서([`Json::Object`])로 돈다. `__proto__` 는 건너뛰고, 키가 틀리면 그 키를 경로로 `Invalid key in record` 다.
/// 틀린 수 키를 `Number(key)` 로 다시 검사하는 단계는 문자열 키 스키마에서 결과가 같아 옮기지 않았다
fn parse_record(
    schema: &Schema,
    key_schema: &Schema,
    value_schema: &Schema,
    entries: &[(String, Json)],
) -> Outcome {
    let mut out = Map::new();
    let mut issues = Vec::new();
    for (key, child) in entries {
        if key == "__proto__" {
            continue;
        }
        let (key_out, key_issues) = run(key_schema, Some(&Json::String(key.clone())));
        if !key_issues.is_empty() {
            issues.push(Issue {
                path: vec![key.clone()],
                ..issue(schema, None, Flow::Abort, || "Invalid key in record".into())
            });
            continue;
        }
        let (value, value_issues) = run(value_schema, Some(child));
        issues.extend(prefixed(key, value_issues));
        let out_key = match key_out {
            Some(Value::String(k)) => k,
            _ => key.clone(),
        };
        out.insert(out_key, value.unwrap_or(Value::Null));
    }
    (Some(Value::Object(out)), issues)
}

/// 고르는 키의 값으로 옵션 하나를 골라 그 스키마로 검사한다. 맞는 옵션이 없으면 그 키를 경로로 이슈를 낸다
fn parse_union(schema: &Schema, key: &'static str, options: &[Schema], input: &Json) -> Outcome {
    let tag = match input.get(key) {
        Some(Json::String(tag)) => Some(tag.as_str()),
        _ => None,
    };
    let chosen = tag.and_then(|tag| options.iter().find(|o| tag_values(o, key).contains(&tag)));
    if let Some(option) = chosen {
        return run(option, Some(input));
    }
    let expected: Vec<String> = options
        .iter()
        .flat_map(|o| tag_values(o, key))
        .map(|v| format!("'{v}'"))
        .collect();
    let message = || {
        format!(
            "Invalid discriminator value. Expected {}",
            expected.join(" | ")
        )
    };
    (
        None,
        vec![Issue {
            path: vec![key.to_owned()],
            ..issue(schema, None, Flow::Abort, message)
        }],
    )
}

/// discriminatedUnion 옵션이 고르는 키에 둔 literal 값
fn tag_values<'a>(option: &'a Schema, key: &str) -> &'a [&'static str] {
    let Kind::Object(shape) = &option.kind else {
        return &[];
    };
    match shape.iter().find(|(k, _)| *k == key) {
        Some((
            _,
            Schema {
                kind: Kind::Enum(values),
                ..
            },
        )) => values,
        _ => &[],
    }
}

/// 검사 하나. 실패하면 이슈를 준다. trim 은 값을 바꾼다
fn apply(
    schema: &Schema,
    check: &Check,
    input: Option<&Json>,
    value: &mut Option<Value>,
) -> Option<Issue> {
    let (flow, locale) = match check.rule {
        Rule::Trim => {
            if let Some(Value::String(s)) = value {
                *s = js_trim(s).to_owned();
            }
            return None;
        }
        Rule::MinLength(bound) | Rule::MaxLength(bound)
            if matches!(schema.kind, Kind::Number { .. }) =>
        {
            let is_max = matches!(check.rule, Rule::MaxLength(_));
            value_fault(is_max, bound, value.as_ref().and_then(Value::as_f64)?)?
        }
        Rule::MinLength(min) => length_fault(length_of(value.as_ref(), input)?, false, min)?,
        Rule::MaxLength(max) => length_fault(length_of(value.as_ref(), input)?, true, max)?,
        Rule::Regex { test, pattern } => match value.as_ref() {
            Some(Value::String(s)) if !test(s) => (
                Flow::Continue,
                format!("Invalid string: must match pattern {pattern}"),
            ),
            _ => return None,
        },
        Rule::Int | Rule::Positive | Rule::Nonnegative => {
            number_fault(check.rule, value.as_ref().and_then(Value::as_f64)?)?
        }
        Rule::Refine(test) => match value.as_ref() {
            Some(v) if !test(v) => (Flow::Continue, "Invalid input".to_owned()),
            _ => return None,
        },
    };
    Some(issue(schema, Some(check), flow, || locale))
}

/// 최소(`is_max` 가 거짓)·최대 길이를 어겼을 때의 이슈. NaN 길이는 JS 비교처럼 어느 쪽이든 어긴다
fn length_fault(length: Length, is_max: bool, bound: usize) -> Option<(Flow, String)> {
    let bound = bound as f64;
    let is_out = length.size.is_nan()
        || if is_max {
            length.size > bound
        } else {
            length.size < bound
        };
    let adj = if is_max { "<=" } else { ">=" };
    is_out.then(|| {
        (
            Flow::Continue,
            bound_message(is_max, length.origin, adj, bound),
        )
    })
}

/// 수의 하한(`is_max` 가 거짓)·상한을 어겼을 때의 이슈 (zod gte·lte: origin 은 number 이고 이어 간다)
fn value_fault(is_max: bool, bound: usize, n: f64) -> Option<(Flow, String)> {
    let bound = bound as f64;
    let is_out = if is_max { n > bound } else { n < bound };
    let adj = if is_max { "<=" } else { ">=" };
    is_out.then(|| (Flow::Continue, bound_message(is_max, "number", adj, bound)))
}

/// int·positive·nonnegative 를 어겼을 때의 이슈
fn number_fault(rule: Rule, n: f64) -> Option<(Flow, String)> {
    let range = |is_big: bool, bound: f64| {
        let adj = if is_big { "<=" } else { ">=" };
        Some((Flow::Continue, bound_message(is_big, "int", adj, bound)))
    };
    match rule {
        Rule::Int if n.fract() != 0.0 => Some((
            Flow::Stop,
            "Invalid input: expected int, received number".to_owned(),
        )),
        Rule::Int if n > MAX_SAFE_INTEGER => range(true, MAX_SAFE_INTEGER),
        Rule::Int if n < -MAX_SAFE_INTEGER => range(false, -MAX_SAFE_INTEGER),
        Rule::Positive if n <= 0.0 => {
            Some((Flow::Continue, bound_message(false, "number", ">", 0.0)))
        }
        Rule::Nonnegative if n < 0.0 => {
            Some((Flow::Continue, bound_message(false, "number", ">=", 0.0)))
        }
        _ => None,
    }
}

/// 문구는 검사의 문구 → 스키마의 문구 → en 로캘 순서로 고른다 (zod finalizeIssue)
fn issue(
    schema: &Schema,
    check: Option<&Check>,
    flow: Flow,
    locale: impl FnOnce() -> String,
) -> Issue {
    let message = check
        .and_then(|c| c.message.clone())
        .or_else(|| schema.message.clone())
        .unwrap_or_else(locale);
    Issue {
        path: Vec::new(),
        message,
        flow,
    }
}

/// 자식 이슈의 경로 앞에 키·인덱스를 붙인다
fn prefixed(key: &str, issues: Vec<Issue>) -> impl Iterator<Item = Issue> {
    issues.into_iter().map(move |mut issue| {
        issue.path.insert(0, key.to_owned());
        issue
    })
}

/// en 로캘의 too_small·too_big: 문자열·배열은 `to have`, 그 밖은 `to be`
fn bound_message(is_big: bool, origin: &str, adj: &str, bound: f64) -> String {
    let head = if is_big { "Too big" } else { "Too small" };
    let bound = number_to_string(bound);
    match origin {
        "string" => format!("{head}: expected string to have {adj}{bound} characters"),
        "array" => format!("{head}: expected array to have {adj}{bound} items"),
        _ => format!("{head}: expected {origin} to be {adj}{bound}"),
    }
}

/// en 로캘의 invalid_value: 값이 하나면 literal 문구다
fn enum_message(values: &[&str]) -> String {
    match values {
        [one] => format!(r#"Invalid input: expected "{one}""#),
        _ => {
            let quoted: Vec<String> = values.iter().map(|v| format!(r#""{v}""#)).collect();
            format!("Invalid option: expected one of {}", quoted.join("|"))
        }
    }
}

/// 타입 오류 문구의 `received` (zod parsedType)
fn received(input: Option<&Json>) -> &'static str {
    match input {
        None => "undefined",
        Some(Json::Null) => "null",
        Some(Json::Bool(_)) => "boolean",
        Some(Json::Number(n)) => number_name(*n),
        Some(Json::String(_)) => "string",
        Some(Json::Array(_)) => "array",
        Some(Json::Object(_)) => "object",
    }
}

fn number_name(n: f64) -> &'static str {
    if n.is_nan() {
        "NaN"
    } else if n == f64::INFINITY {
        "Infinity"
    } else if n == f64::NEG_INFINITY {
        "-Infinity"
    } else {
        "number"
    }
}

/// zod 출력의 수: 정수는 정수로 적는다 (-0 은 0, JSON.stringify 와 같다)
fn number_value(n: f64) -> Value {
    if n.fract() == 0.0 && (i64::MIN as f64..i64::MAX as f64).contains(&n) {
        Value::from(n as i64)
    } else {
        Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}

/// 길이 검사가 보는 `.length` 와 문구의 origin (zod `_whenHasLength`, getLengthableOrigin)
struct Length {
    size: f64,
    origin: &'static str,
}

/// 검사 중인 값(통과했으면 출력, 타입이 틀렸으면 원래 값)의 길이. 길이가 없으면 None 이라 검사하지 않는다
fn length_of(value: Option<&Value>, input: Option<&Json>) -> Option<Length> {
    let of = |size: usize, origin: &'static str| {
        Some(Length {
            size: size as f64,
            origin,
        })
    };
    match (value, input) {
        (Some(Value::String(s)), _) | (None, Some(Json::String(s))) => {
            of(s.chars().count(), "string")
        }
        (Some(Value::Array(items)), _) => of(items.len(), "array"),
        (None, Some(Json::Array(items))) => of(items.len(), "array"),
        // 객체의 `length` 키는 JS 비교(ToNumber)로 잰다.
        // shortcut: JS 가 던지는 값(호출할 수 없는 own toString)이면 Node 는 500 이고 여기서는 NaN 으로 보아 400 이슈를 낸다. 이런 본문이 문제 되면 따로 맞춘다
        (None, Some(object @ Json::Object(_))) => object.get("length").map(|length| Length {
            size: js_number(Some(length)).unwrap_or(f64::NAN),
            origin: "unknown",
        }),
        _ => None,
    }
}

/// JS `Number(x)`. 던지면 None 이다 (호출할 수 없는 own `toString` 이 있는 객체, 너무 깊은 배열)
fn js_number(input: Option<&Json>) -> Option<f64> {
    match input {
        None => Some(f64::NAN),
        Some(Json::Null) => Some(0.0),
        Some(Json::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        Some(Json::Number(n)) => Some(*n),
        Some(Json::String(s)) => Some(to_number(s)),
        Some(Json::Array(items)) => js_join(items).map(|s| to_number(&s)),
        Some(object @ Json::Object(_)) => object_to_string(object).map(to_number),
    }
}

/// JS `String(x)`. 던지면 None 이다 (호출할 수 없는 own `toString` 이 있는 객체, 너무 깊은 배열)
pub(crate) fn js_string(input: &Json) -> Option<String> {
    match input {
        Json::Null => Some("null".to_owned()),
        Json::Bool(b) => Some(b.to_string()),
        Json::Number(n) => Some(number_to_string(*n)),
        Json::String(s) => Some(s.clone()),
        Json::Array(items) => js_join(items),
        Json::Object(_) => object_to_string(input).map(str::to_owned),
    }
}

/// 객체의 ToPrimitive. 부를 수 있는 것은 상속한 `Object.prototype.toString` 뿐이다. JSON 의 own `toString` 은 부를 수 없어 TypeError 다
fn object_to_string(object: &Json) -> Option<&'static str> {
    object
        .get("toString")
        .is_none()
        .then_some("[object Object]")
}

/// `Array.prototype.join(",")` (배열의 ToPrimitive). null 원소는 빈 문자열이고 배열 원소는 같은 규칙으로 잇는다. 스택을 쓰지 않는다
fn js_join(items: &[Json]) -> Option<String> {
    let mut out = String::new();
    // 깊이마다 남은 원소와, 아직 첫 원소인지
    let mut levels = vec![(items.iter(), true)];
    while let Some((rest, is_first)) = levels.last_mut() {
        let Some(item) = rest.next() else {
            levels.pop();
            continue;
        };
        if !std::mem::replace(is_first, false) {
            out.push(',');
        }
        match item {
            Json::Null => {}
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Number(n) => out.push_str(&number_to_string(*n)),
            Json::String(s) => out.push_str(s),
            Json::Object(_) => out.push_str(object_to_string(item)?),
            Json::Array(inner) => {
                if levels.len() >= MAX_JOIN_DEPTH {
                    return None;
                }
                levels.push((inner.iter(), true));
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
