//! ALTER 적용의 기본값 짐작 (services/alter-defaults.ts) — 기준 버전에서 가장 많이 쓴 값을 가장 그럴듯한 값으로 본다.
//! - 스키마 기본 문자셋·콜레이션 (대화상자 제안): td-export 덤프에는 DB 기본값이 없지만, 테이블을 문자셋 없이 만들었다면 대부분 DB 기본값을
//!   물려받았을 것이므로 기준 버전 테이블의 DEFAULT CHARSET·COLLATE 최빈값
//! - 처음 세션 SQL_MODE (서버가 apply_script 에 바로 준다): SET SQL_MODE 없이 만든 루틴은 스크립트를 실행한 서버의 sql_mode 를 기억하는데 스크립트만 봐서는
//!   알 수 없으므로, 같은 서버에서 만들었을 기준 버전 루틴의 SQL_MODE 최빈값 (리뷰 5회차 M-1)
use std::collections::HashMap;

use tdm_core::apply::resolve_defaults;
use tdm_core::apply::session::resolve_sql_mode;
use tdm_core::apply::types::{ApplyDefaults, PartialApplyDefaults, is_apply_failure};
use tdm_core::error::CoreError;
use tdm_core::model::{Routine, Table};

/// 테이블 옵션 키 (core apply/normalize_mysql 의 table_charset 과 같다)
const CHARSET_KEYS: [&str; 4] = [
    "DEFAULT CHARSET",
    "CHARSET",
    "DEFAULT CHARACTER SET",
    "CHARACTER SET",
];
const COLLATE_KEYS: [&str; 2] = ["COLLATE", "DEFAULT COLLATE"];

/// 키 가운데 하나인 첫 옵션의 값
fn option_value(table: &Table, keys: &[&str]) -> Option<String> {
    let option = table
        .options
        .iter()
        .find(|o| keys.contains(&o.key.as_str()));
    option.map(|o| o.value.clone())
}

/// core 가 받지 않는 값(ApplyFailure)이면 None. 그 밖의 오류는 그대로 낸다
fn unless_rejected<T>(resolved: Result<T, CoreError>) -> Result<Option<T>, CoreError> {
    match resolved {
        Ok(value) => Ok(Some(value)),
        Err(e) if is_apply_failure(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// 가장 많이 나온 값 (같은 키는 같은 값이다). 개수가 같으면 먼저 나온 값이고, 값이 없으면 None
fn most_common<T>(values: Vec<T>, key_of: impl Fn(&T) -> String) -> Option<T> {
    // (값, 개수) 를 키가 처음 나온 차례로 (JS Map)
    let mut counts: Vec<(T, usize)> = Vec::new();
    let mut slot_of: HashMap<String, usize> = HashMap::new();
    for value in values {
        let key = key_of(&value);
        match slot_of.get(&key).and_then(|&at| counts.get_mut(at)) {
            Some((_, count)) => *count += 1,
            None => {
                slot_of.insert(key, counts.len());
                counts.push((value, 1));
            }
        }
    }
    let mut best: Option<(T, usize)> = None;
    for (value, count) in counts {
        if best.as_ref().is_none_or(|(_, top)| count > *top) {
            best = Some((value, count));
        }
    }
    best.map(|(value, _)| value)
}

/// 테이블 하나의 기본 문자셋·콜레이션을 MySQL 표기로 맞춘다. 옵션이 없거나, 알 수 없는 이름·맞지 않는 쌍이거나,
/// 스키마 기본값으로 쓸 수 없는 binary 이면 None
fn table_defaults(table: &Table) -> Result<Option<ApplyDefaults>, CoreError> {
    let given = PartialApplyDefaults {
        charset: option_value(table, &CHARSET_KEYS),
        collation: option_value(table, &COLLATE_KEYS),
    };
    if given.charset.is_none() && given.collation.is_none() {
        return Ok(None);
    }
    let resolved = unless_rejected(resolve_defaults(&given))?;
    Ok(resolved.filter(|d| d.charset != "binary"))
}

/// `suggestAlterDefaults`: 가장 많은 테이블이 쓰는 문자셋·콜레이션 쌍. 개수가 같으면 먼저 나온 쌍(tables 는 이름순)이고, 알 수 있는 테이블이 없으면 None
pub fn suggest_alter_defaults(tables: &[Table]) -> Result<Option<ApplyDefaults>, CoreError> {
    let mut known = Vec::new();
    for table in tables {
        known.extend(table_defaults(table)?);
    }
    // 이름은 \w+ 만 쓰므로 '/' 가 섞이지 않는다
    Ok(most_common(known, |d| {
        format!("{}/{}", d.charset, d.collation)
    }))
}

/// 루틴 하나의 SQL_MODE 를 MySQL 표기로 맞춘다. 기록이 없거나(td-export 0.1.52 전), 처음 세션 SQL_MODE 로 쓸 수 없는 값
/// (묶음 모드·ANSI_QUOTES·REAL_AS_FLOAT·알 수 없는 이름 — SET SQL_MODE 처럼 거부한다)이면 None
fn routine_sql_mode(routine: &Routine) -> Result<Option<String>, CoreError> {
    match &routine.sql_mode {
        None => Ok(None),
        Some(mode) => unless_rejected(resolve_sql_mode(mode)),
    }
}

/// `suggestSqlMode`: 가장 많은 루틴이 쓰는 SQL_MODE. 개수가 같으면 먼저 나온 값(routines 는 종류·이름순)이고, 셀 수 있는 루틴이 없으면 None
/// (apply_script 가 MySQL 기본 모드를 쓴다)
pub fn suggest_sql_mode(routines: &[Routine]) -> Result<Option<String>, CoreError> {
    let mut modes = Vec::new();
    for routine in routines {
        modes.extend(routine_sql_mode(routine)?);
    }
    Ok(most_common(modes, String::clone))
}
