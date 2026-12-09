//! ALTER 결과를 저장하기 전 안전망 (services/alter-round-trip.ts): 출력한 덤프를 다시 읽은 모델(저장될 모델)이 적용 결과와 같은지 객체마다 본다.
//! - 객체 목록이 같아야 한다 (빠지거나 늘지 않는다)
//! - 스크립트가 바꾼 객체(새 객체 포함)는 적용 결과와 같아야 하고, 다시 읽을 때 경고가 없어야 한다
//! - 스크립트가 건드리지 않은 객체는 기준 버전의 객체와 같아야 한다. 파싱하지 못한 객체(parseError)만은 기준을 그대로 출력·다시 읽은 결과와 비교하고,
//!   그 객체의 경고도 기준을 다시 읽을 때 똑같이 났으면 받는다 — 스크립트와 상관없이 기준에 이미 있던 객체라 다시 뽑아 올려도 같다
//! - 파싱한 객체의 rawDdl(원문)은 보지 않는다: 저장할 버전의 원문은 출력한 덤프라, 기준에서 왕복 불일치로 남은 rawDdl 은 의미가 없다
use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use tdm_core::canonical::canonical_json;
use tdm_core::diff::routine_name_key;
use tdm_core::js::number_to_string;
use tdm_core::model::{SchemaModel, literal};
use tdm_core::parse_dump::{ParseWarning, ParseWarningKind, ParsedDump};

use crate::app::ApiError;

/// 기준을 그대로 출력·다시 읽은 결과를 만든다 (필요할 때만 부른다)
pub type BaseAgain<'a> = &'a dyn Fn() -> Result<ParsedDump, ApiError>;

/// `RoundTripInput`
pub struct RoundTripInput<'a> {
    pub base: &'a SchemaModel,
    pub base_again: BaseAgain<'a>,
    pub applied: &'a SchemaModel,
    pub reparsed: &'a ParsedDump,
}

/// 모델의 객체 하나 (Table·View·Routine 의 JSON)
struct Entry {
    /// 짝짓는 열쇠 (루틴 이름은 대소문자를 구분하지 않는다)
    key: String,
    /// 메시지·로그에 쓰는 이름표
    label: String,
    value: Value,
    /// JS 의 `if (o.parseError)`: 빈 문자열은 없는 것이다
    has_parse_error: bool,
}

impl Entry {
    fn new(kind: String, name: &str, value: Value) -> Self {
        let is_routine = kind == "function" || kind == "procedure";
        let key = if is_routine {
            format!("{kind} {}", routine_name_key(name))
        } else {
            format!("{kind} {name}")
        };
        let parse_error = value.get("parseError").and_then(Value::as_str);
        Self {
            key,
            label: label_of(&kind, name),
            has_parse_error: parse_error.is_some_and(|e| !e.is_empty()),
            value,
        }
    }

    fn canonical(&self) -> String {
        canonical_json(&self.value)
    }

    /// `comparable`: 파싱하지 못한 객체는 그대로, 파싱한 객체는 rawDdl 을 뺀다
    fn comparable(&self) -> String {
        if self.has_parse_error || self.value.get("rawDdl").is_none() {
            return self.canonical();
        }
        let mut rest = self.value.clone();
        if let Some(object) = rest.as_object_mut() {
            object.remove("rawDdl");
        }
        canonical_json(&rest)
    }
}

fn label_of(kind: &str, name: &str) -> String {
    format!("{kind} `{name}`")
}

/// tables·views·routines 차례의 객체
fn entries_of(model: &SchemaModel) -> Result<Vec<Entry>, ApiError> {
    let mut out = Vec::new();
    for t in &model.tables {
        out.push(Entry::new(
            "table".into(),
            &t.name,
            serde_json::to_value(t)?,
        ));
    }
    for v in &model.views {
        out.push(Entry::new("view".into(), &v.name, serde_json::to_value(v)?));
    }
    for r in &model.routines {
        out.push(Entry::new(
            literal(&r.kind),
            &r.name,
            serde_json::to_value(r)?,
        ));
    }
    Ok(out)
}

/// 경고가 가리키는 객체 열쇠 (루틴 경고는 함수·프로시저를 가르지 않는다, 스키마 경고는 객체가 없다). 줄 번호는 출력 위치에 따라 바뀌어 비교하지 않는다
fn warning_keys(w: &ParseWarning) -> Vec<String> {
    match w.kind {
        ParseWarningKind::Table
        | ParseWarningKind::View
        | ParseWarningKind::Sequence
        | ParseWarningKind::Type
        | ParseWarningKind::Extension => {
            vec![format!("{} {}", literal(&w.kind), w.object)]
        }
        ParseWarningKind::Routine => {
            let name = routine_name_key(&w.object);
            vec![format!("function {name}"), format!("procedure {name}")]
        }
        ParseWarningKind::Schema => Vec::new(),
    }
}

/// `JSON.stringify([w.code, w.kind, w.object, w.message])`
fn warning_text(w: &ParseWarning) -> String {
    json!([literal(&w.code), literal(&w.kind), w.object, w.message]).to_string()
}

/// 기준을 그대로 출력·다시 읽은 결과: 열쇠 → comparable, 경고 문구 집합 (경고마다 기준의 경고를 훑으면 경고 수의 제곱이다)
struct Memo {
    objects: HashMap<String, String>,
    warnings: HashSet<String>,
}

/// 처음 쓸 때 한 번만 만든다
struct LazyBase<'a> {
    make: BaseAgain<'a>,
    memo: Option<Memo>,
}

impl LazyBase<'_> {
    fn get(&mut self) -> Result<&Memo, ApiError> {
        let memo = match self.memo.take() {
            Some(memo) => memo,
            None => {
                let parsed = (self.make)()?;
                let objects = entries_of(&parsed.model)?
                    .into_iter()
                    .map(|o| {
                        let comparable = o.comparable();
                        (o.key, comparable)
                    })
                    .collect();
                let warnings = parsed.warnings.iter().map(warning_text).collect();
                Memo { objects, warnings }
            }
        };
        Ok(self.memo.insert(memo))
    }
}

/// 어긋난 열쇠 → 이름표. JS Map 처럼 같은 열쇠는 처음 자리에서 이름표만 바뀐다
#[derive(Default)]
struct Bad {
    slot_of: HashMap<String, usize>,
    labels: Vec<String>,
}

impl Bad {
    fn set(&mut self, key: String, label: String) {
        match self
            .slot_of
            .get(&key)
            .and_then(|&at| self.labels.get_mut(at))
        {
            Some(slot) => *slot = label,
            None => {
                self.slot_of.insert(key, self.labels.len());
                self.labels.push(label);
            }
        }
    }

    /// `[...new Set(bad.values())]`
    fn into_labels(self) -> Vec<String> {
        let mut seen = HashSet::new();
        let labels = self.labels.into_iter();
        labels.filter(|label| seen.insert(label.clone())).collect()
    }
}

/// `roundTripMismatches`: 어긋난 객체의 이름표 (없으면 빈 목록). 경고만 어긋나면 그 경고가 가리키는 객체(스키마 경고면 경고 종류와 줄)를 적는다
pub fn round_trip_mismatches(input: &RoundTripInput<'_>) -> Result<Vec<String>, ApiError> {
    let applied = entries_of(input.applied)?;
    let read = entries_of(&input.reparsed.model)?;
    let mut base_again = LazyBase {
        make: input.base_again,
        memo: None,
    };
    let mut bad = Bad::default();
    let base = entries_of(input.base)?;
    let untouched = check_applied(&base, &applied, &read, &mut base_again, &mut bad)?;
    check_extra(&applied, &read, &mut bad);
    let warnings = &input.reparsed.warnings;
    check_warnings(warnings, &untouched, &mut base_again, &mut bad)?;
    Ok(bad.into_labels())
}

/// 적용 결과의 객체마다 다시 읽은 객체가 기대한 객체와 같은지 본다. 스크립트가 건드리지 않은 객체의 열쇠를 돌려준다
fn check_applied(
    base: &[Entry],
    applied: &[Entry],
    read: &[Entry],
    base_again: &mut LazyBase<'_>,
    bad: &mut Bad,
) -> Result<HashSet<String>, ApiError> {
    // 같은 열쇠가 둘이면 뒤의 것이 남는다 (JS Map)
    let base_of: HashMap<&str, String> = base
        .iter()
        .map(|b| (b.key.as_str(), b.canonical()))
        .collect();
    let read_of: HashMap<&str, String> = read
        .iter()
        .map(|r| (r.key.as_str(), r.comparable()))
        .collect();
    let mut untouched = HashSet::new();
    for a in applied {
        let is_untouched = base_of.get(a.key.as_str()) == Some(&a.canonical());
        if is_untouched {
            untouched.insert(a.key.clone());
        }
        let read = read_of.get(a.key.as_str());
        let same = if is_untouched && a.has_parse_error {
            let expected = base_again.get()?.objects.get(&a.key);
            read.is_some() && read == expected
        } else {
            read == Some(&a.comparable())
        };
        if !same {
            bad.set(a.key.clone(), a.label.clone());
        }
    }
    Ok(untouched)
}

/// 다시 읽은 모델에만 있는 객체, 그리고 객체 수
fn check_extra(applied: &[Entry], read: &[Entry], bad: &mut Bad) {
    let applied_keys: HashSet<&str> = applied.iter().map(|a| a.key.as_str()).collect();
    for r in read {
        if !applied_keys.contains(r.key.as_str()) {
            bad.set(r.key.clone(), r.label.clone());
        }
    }
    if applied.len() != read.len() && bad.labels.is_empty() {
        bad.set("count".into(), "객체 수".into());
    }
}

/// 다시 읽을 때 난 경고: 건드리지 않은 객체의 경고가 기준을 다시 읽을 때도 똑같이 났으면 받는다
fn check_warnings(
    warnings: &[ParseWarning],
    untouched: &HashSet<String>,
    base_again: &mut LazyBase<'_>,
    bad: &mut Bad,
) -> Result<(), ApiError> {
    for w in warnings {
        let keys = warning_keys(w);
        let text = warning_text(w);
        if keys.iter().any(|k| untouched.contains(k)) && base_again.get()?.warnings.contains(&text)
        {
            continue;
        }
        let label = if keys.is_empty() {
            let line = number_to_string(w.line);
            format!("{} 경고 (줄 {line})", literal(&w.code))
        } else {
            label_of(&literal(&w.kind), &w.object)
        };
        bad.set(format!("warning {text}"), label);
    }
    Ok(())
}
