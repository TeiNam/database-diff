//! apply/index.ts: ALTER 스크립트 적용. 지금은 resolveDefaults 와 printSqlDump(print-dump.ts 를 다시 내보낸다)만 Rust 로 부른다 — applyScript 는 TS 에 남는다
pub mod auto_index;
pub mod client_charset;
pub mod client_comment;
pub mod comment_length;
pub mod def_parser;
pub mod delimiter_command;
pub mod enum_member;
pub mod float_default;
pub mod keys;
pub mod limits;
pub mod lists;
pub mod native_functions;
pub mod normalize_mysql;
pub mod object_stmt;
pub mod options;
pub mod print_dump;
pub mod session;
pub mod state;
pub mod stored_call;
pub mod temporal_default;
pub mod types;
pub mod unicode_space;
pub mod unknown_session;
pub mod version_comment;

use serde_json::Value;

use crate::api::{read_arg, to_json};
use crate::apply::normalize_mysql::{
    canonical_charset, canonical_collation, charset_of_collation, primary_collation,
};
use crate::apply::print_dump::print_sql_dump;
use crate::apply::types::{ApplyDefaults, MYSQL_DEFAULTS, PartialApplyDefaults, fail};
use crate::error::CoreError;
use crate::model::SchemaModel;

/// 스키마 기본 문자셋·콜레이션: 이름을 MySQL 표기로 맞춘다. 안 준 값은 MySQL 기본값으로 채우되,
/// 문자셋만 주면 그 문자셋의 기본 콜레이션을, 콜레이션만 주면 그 콜레이션의 문자셋을 쓴다. 둘 다 주면 서로 맞는지 본다
pub fn resolve_defaults(given: &PartialApplyDefaults) -> Result<ApplyDefaults, CoreError> {
    let collation = given
        .collation
        .as_deref()
        .map(canonical_collation)
        .transpose()?;
    let Some(charset) = &given.charset else {
        return match collation {
            None => Ok(MYSQL_DEFAULTS.clone()),
            Some(collation) => Ok(ApplyDefaults {
                charset: charset_of_collation(&collation)?.to_owned(),
                collation,
            }),
        };
    };
    let charset = canonical_charset(charset)?;
    let collation = match collation {
        None => primary_collation(charset)?.to_owned(),
        Some(c) if charset_of_collation(&c)? != charset => {
            return fail(format!(
                "스키마 기본 콜레이션 {c} 은 문자셋 {charset} 의 콜레이션이 아닙니다 (MySQL 1253)"
            ));
        }
        Some(c) => c,
    };
    Ok(ApplyDefaults {
        charset: charset.to_owned(),
        collation,
    })
}

/// 경계 분기: resolveDefaults(given = {}) 와 printSqlDump(model). 인자가 없거나 null 이면 TS 기본값 {} 로 읽는다
pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    let arg = args.first().unwrap_or(&Value::Null);
    match name {
        "resolveDefaults" => Some(
            read_arg::<Option<PartialApplyDefaults>>(name, arg)
                .and_then(|given| resolve_defaults(&given.unwrap_or_default()))
                .and_then(|defaults| to_json(name, &defaults)),
        ),
        "printSqlDump" => Some(
            read_arg::<SchemaModel>(name, arg)
                .and_then(|model| print_sql_dump(&model))
                .map(Value::String),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::types::{ApplyDefaults, MYSQL_DEFAULTS, PartialApplyDefaults};
    use serde_json::{Value, json};

    fn given(charset: Option<&str>, collation: Option<&str>) -> PartialApplyDefaults {
        PartialApplyDefaults {
            charset: charset.map(str::to_owned),
            collation: collation.map(str::to_owned),
        }
    }

    fn resolved(charset: Option<&str>, collation: Option<&str>) -> (String, String) {
        let d = resolve_defaults(&given(charset, collation)).unwrap();
        (d.charset, d.collation)
    }

    fn pair(charset: &str, collation: &str) -> (String, String) {
        (charset.into(), collation.into())
    }

    fn refused(charset: Option<&str>, collation: Option<&str>) -> (&'static str, String) {
        let e = resolve_defaults(&given(charset, collation)).unwrap_err();
        (e.kind, e.message)
    }

    /// apply-script.test.ts: 안 준 값(undefined 포함)은 MySQL 기본값이다
    #[test]
    fn missing_values_are_the_mysql_defaults() {
        assert_eq!(
            resolve_defaults(&PartialApplyDefaults::default()).unwrap(),
            *MYSQL_DEFAULTS
        );
        assert_eq!(resolved(None, None), pair("utf8mb4", "utf8mb4_0900_ai_ci"));
    }

    #[test]
    fn one_value_decides_the_other() {
        assert_eq!(
            resolved(Some("latin1"), None),
            pair("latin1", "latin1_swedish_ci")
        );
        assert_eq!(
            resolved(Some("UTF8"), None),
            pair("utf8mb3", "utf8mb3_general_ci")
        );
        assert_eq!(
            resolved(Some("utf8mb4"), None),
            pair("utf8mb4", "utf8mb4_0900_ai_ci")
        );
        assert_eq!(
            resolved(None, Some("latin1_bin")),
            pair("latin1", "latin1_bin")
        );
        assert_eq!(
            resolved(None, Some("utf8_general_ci")),
            pair("utf8mb3", "utf8mb3_general_ci")
        );
    }

    #[test]
    fn both_values_are_canonicalized_and_must_match() {
        assert_eq!(
            resolved(Some("LATIN1"), Some("Latin1_Bin")),
            pair("latin1", "latin1_bin")
        );
        assert_eq!(
            refused(Some("latin1"), Some("utf8mb4_bin")),
            ("ApplyFailure", "스키마 기본 콜레이션 utf8mb4_bin 은 문자셋 latin1 의 콜레이션이 아닙니다 (MySQL 1253)".into())
        );
        assert_eq!(
            refused(Some("nope"), None),
            (
                "ApplyFailure",
                "알 수 없는 문자셋입니다: nope (MySQL 1115)".into()
            )
        );
        assert_eq!(
            refused(None, Some("nope_ci")),
            (
                "ApplyFailure",
                "알 수 없는 콜레이션입니다: nope_ci (MySQL 1273)".into()
            )
        );
        // 콜레이션을 먼저 본다
        assert_eq!(
            refused(Some("latin1"), Some("nope_ci")).1,
            "알 수 없는 콜레이션입니다: nope_ci (MySQL 1273)"
        );
    }

    /// 경계: undefined 는 JSON 에서 null 이 되고 기본값 {} 로 읽는다
    #[test]
    fn dispatch_reads_absent_defaults_and_prints_dumps() {
        let defaults = |args: &[Value]| dispatch("resolveDefaults", args).unwrap().unwrap();
        let mysql = serde_json::to_value(&*MYSQL_DEFAULTS).unwrap();
        assert_eq!(defaults(&[]), mysql);
        assert_eq!(defaults(&[Value::Null]), mysql);
        assert_eq!(defaults(&[json!({})]), mysql);
        let utf8: ApplyDefaults =
            serde_json::from_value(defaults(&[json!({ "charset": "UTF8" })])).unwrap();
        assert_eq!(utf8.collation, "utf8mb3_general_ci");
        assert_eq!(
            dispatch("resolveDefaults", &[json!({ "charset": "nope" })])
                .unwrap()
                .unwrap_err()
                .kind,
            "ApplyFailure"
        );
        let model = json!({ "name": "s", "tables": [], "views": [], "routines": [] });
        let dump = dispatch("printSqlDump", &[model]).unwrap().unwrap();
        assert!(
            dump.as_str()
                .unwrap()
                .starts_with("/* Database : s */\nSET NAMES utf8mb4;")
        );
        assert_eq!(
            dispatch("printSqlDump", &[]).unwrap().unwrap_err().kind,
            "Error"
        );
        assert!(dispatch("applyScript", &[]).is_none());
    }
}
