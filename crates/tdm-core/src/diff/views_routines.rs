//! diff.ts 의 뷰·루틴 비교: diffViews·diffRoutines·routineFields
use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use super::fields::{field_diff, object_of, same_json};
use super::matching::match_by_name;
use super::{Op, RoutineDiff, ViewDiff, has_text, routine_name_key};
use crate::model::{Routine, View, literal};
use crate::normalize::{normalize_body, routine_lex_mode};
use crate::print::{print_routine, print_view};
use crate::routine_defaults::ROUTINE_DEFAULTS;

const VIEW_FIELDS: [&str; 5] = ["algorithm", "security", "checkOption", "columnList", "body"];
/// 기본값과 같은 명시 특성은 생략한 것과 같다 (ROUTINE_DEFAULTS: routine_defaults.rs)
const CHARACTERISTICS: [&str; 5] = [
    "deterministic",
    "dataAccess",
    "security",
    "comment",
    "language",
];

/// 파싱 실패 객체는 출력(정규화한 원문)이 다를 때만 본문 변경이다
fn printed_change(differs: bool) -> Vec<String> {
    if differs {
        vec!["body".to_owned()]
    } else {
        vec![]
    }
}

pub(super) fn diff_views(base: &[View], target: &[View]) -> Vec<ViewDiff> {
    let matching = match_by_name(base, target, &HashMap::new(), &HashSet::new(), |a, b| {
        if has_text(&a.parse_error) || has_text(&b.parse_error) {
            return printed_change(print_view(a, false) != print_view(b, false));
        }
        field_diff(a, b, &VIEW_FIELDS, &mut HashSet::new(), "view.", same_json)
    });
    matching
        .into_changes()
        .into_iter()
        .map(|c| ViewDiff {
            op: c.op,
            name: c.name,
            from: c.from,
            to: c.to,
            fields: c.fields,
        })
        .collect()
}

/// MySQL 루틴 이름은 대소문자를 구분하지 않는다: (종류, 소문자 이름)
fn routine_key(r: &Routine) -> String {
    format!("{}:{}", literal(&r.kind), routine_name_key(&r.name))
}

/// (종류, 이름) 으로 짝짓는다. rename 후보는 만들지 않는다. 같은 키의 TARGET 이 여럿이면 TS Map 처럼 마지막 것이 이긴다
pub(super) fn diff_routines(base: &[Routine], target: &[Routine]) -> Vec<RoutineDiff> {
    let target_by_key: HashMap<String, &Routine> =
        target.iter().map(|r| (routine_key(r), r)).collect();
    let base_keys: HashSet<String> = base.iter().map(routine_key).collect();
    let changed = base.iter().filter_map(|b| {
        let Some(t) = target_by_key.get(&routine_key(b)) else {
            return Some(routine_diff(Op::Drop, b, Some(b), None, vec![]));
        };
        let fields = routine_fields(b, t);
        (!fields.is_empty()).then(|| routine_diff(Op::Modify, t, Some(b), Some(t), fields))
    });
    let added = target
        .iter()
        .filter(|t| !base_keys.contains(&routine_key(t)))
        .map(|t| routine_diff(Op::Add, t, None, Some(t), vec![]));
    changed.chain(added).collect()
}

/// named: kind·name 을 가져올 쪽 (drop 은 BASE, 그 밖에는 TARGET)
fn routine_diff(
    op: Op,
    named: &Routine,
    from: Option<&Routine>,
    to: Option<&Routine>,
    fields: Vec<String>,
) -> RoutineDiff {
    RoutineDiff {
        op,
        kind: named.kind,
        name: named.name.clone(),
        from: from.cloned(),
        to: to.cloned(),
        fields,
    }
}

/// 특성 값 (없으면 기본값, TS `r.characteristics[k] ?? ROUTINE_DEFAULTS[k]`)
fn characteristic<'a>(characteristics: &'a Map<String, Value>, k: &str) -> Option<&'a Value> {
    characteristics.get(k).or_else(|| ROUTINE_DEFAULTS.get(k))
}

fn routine_fields(a: &Routine, b: &Routine) -> Vec<String> {
    if has_text(&a.parse_error) || has_text(&b.parse_error) {
        return printed_change(print_routine(a, false) != print_routine(b, false));
    }
    let (ca, cb) = (object_of(&a.characteristics), object_of(&b.characteristics));
    let normalized = |r: &Routine| normalize_body(&r.body, routine_lex_mode(r.sql_mode.as_deref()));
    let signature = [
        (a.params != b.params).then(|| "params".to_owned()),
        (a.returns != b.returns).then(|| "returns".to_owned()),
    ];
    let characteristics = CHARACTERISTICS
        .iter()
        .filter(|k| characteristic(&ca, k) != characteristic(&cb, k))
        .map(|k| format!("characteristics.{k}"));
    let body = (normalized(a) != normalized(b)).then(|| "body".to_owned());
    // 한쪽만 SQL_MODE 를 알면(직접 쓴 덤프 등) 비교하지 않는다
    let sql_mode = matches!((&a.sql_mode, &b.sql_mode), (Some(x), Some(y)) if x != y)
        .then(|| "sqlMode".to_owned());
    signature
        .into_iter()
        .flatten()
        .chain(characteristics)
        .chain(body)
        .chain(sql_mode)
        .collect()
}
