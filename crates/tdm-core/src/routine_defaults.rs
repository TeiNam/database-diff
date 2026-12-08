//! routine-defaults.ts: 루틴 특성의 기본값. SHOW CREATE 가 찍지 않는 값을 정하는 유일한 곳이다 (printRoutine·diff·ALTER 적용이 모두 여기를 따른다).
//! 내부 모듈: 경계(api)로 내보내지 않는다. 값은 TS 처럼 JSON 값으로 다룬다 (`RoutineCharacteristics` 의 키·표기)
use std::sync::LazyLock;

use serde_json::{Map, Value};

/// 기본값과 같은 명시 특성은 생략한 것과 같다 (NOT DETERMINISTIC·CONTAINS SQL·SQL SECURITY DEFINER·LANGUAGE SQL). comment 에는 기본값 항목이 없다
pub static ROUTINE_DEFAULTS: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    Map::from_iter([
        ("deterministic".to_owned(), Value::Bool(false)),
        ("dataAccess".to_owned(), "CONTAINS SQL".into()),
        ("security".to_owned(), "DEFINER".into()),
        ("language".to_owned(), "SQL".into()),
    ])
});

/// SHOW CREATE 가 찍지 않는 값인가: 없거나(null) 거짓(NOT DETERMINISTIC·빈 COMMENT)이거나 기본값과 같다
pub fn is_default_characteristic(name: &str, value: &Value) -> bool {
    !is_truthy(value) || ROUTINE_DEFAULTS.get(name) == Some(value)
}

/// JS 참·거짓 판정
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// TS: 루틴 특성 기본값 › 기본값 표: NOT DETERMINISTIC · CONTAINS SQL · SQL SECURITY DEFINER · LANGUAGE SQL
    #[test]
    fn default_table_lists_four_characteristics() {
        assert_eq!(
            Value::Object(ROUTINE_DEFAULTS.clone()),
            json!({ "deterministic": false, "dataAccess": "CONTAINS SQL", "security": "DEFINER", "language": "SQL" })
        );
    }

    /// TS: 루틴 특성 기본값 › isDefaultCharacteristic(%s, %j) → %s. 없는 값(undefined)은 null 로 온다
    #[test]
    fn is_default_characteristic_matches_ts_table() {
        let cases = [
            ("deterministic", Value::Null, true),
            ("deterministic", json!(false), true),
            ("deterministic", json!(true), false),
            ("dataAccess", Value::Null, true),
            ("dataAccess", json!("CONTAINS SQL"), true),
            ("dataAccess", json!("NO SQL"), false),
            ("dataAccess", json!("READS SQL DATA"), false),
            ("dataAccess", json!("MODIFIES SQL DATA"), false),
            ("security", Value::Null, true),
            ("security", json!("DEFINER"), true),
            ("security", json!("INVOKER"), false),
            ("language", Value::Null, true),
            ("language", json!("SQL"), true),
            ("comment", Value::Null, true),
            ("comment", json!(""), true),
            ("comment", json!("c"), false),
        ];
        for (name, value, expected) in cases {
            assert_eq!(
                is_default_characteristic(name, &value),
                expected,
                "{name} {value}"
            );
        }
        // 기본값 표에 없는 이름(프로토타입 이름 포함)은 참인 값이면 기본값이 아니다
        assert!(!is_default_characteristic("constructor", &json!("x")));
    }
}
