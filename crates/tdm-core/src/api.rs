//! WASM 경계: 함수 이름과 인자 배열 JSON 을 받아 결과 봉투 JSON 을 돌려준다
use serde_json::{Map, Value};

use crate::canonical;
use crate::error::CoreError;

/// 영역(모듈) 하나의 공개 함수 분기: 아는 이름이면 `Some(결과)`, 모르면 `None`
type Dispatch = fn(&str, &[Value]) -> Option<Result<Value, CoreError>>;

/// 영역 목록. 영역을 옮기면 그 모듈의 `dispatch` 를 한 줄 더한다
const AREAS: &[Dispatch] = &[
    canonical::dispatch, // canonical.ts
    test_hooks,          // 테스트 전용
];

/// 테스트 전용 이름 (`@tdm/core` 에서 내보내지 않는다, packages/core/test/shadow.test.ts).
/// `__error_for_test(kind, message, extra?)` 는 그 종류의 오류를 돌려준다. 모르는 종류는 `Error`
fn test_hooks(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    if name != "__error_for_test" {
        return None;
    }
    let text = |i: usize| args.get(i).and_then(Value::as_str).unwrap_or_default();
    let message = text(1);
    let mut error = match text(0) {
        "ParseError" => CoreError::parse_error(message),
        "DigitLeadingNameError" => CoreError::digit_leading_name_error(message),
        "LexError" => CoreError::lex_error(message),
        "UnsafeValueError" => CoreError::unsafe_value_error(message),
        "DmsParseError" => CoreError::dms_parse_error(message),
        "ApplyFailure" => CoreError::apply_failure(message),
        _ => CoreError::error(message),
    };
    if let Some(Value::Object(extra)) = args.get(2) {
        error.extra = extra.clone();
    }
    Some(Err(error))
}

/// `{"ok": 값}` 또는 `{"err": {"kind": TS 오류 클래스 이름, "message": 문구, …추가 필드}}`
pub fn call(name: &str, args_json: &str) -> String {
    let result = match serde_json::from_str::<Vec<Value>>(args_json) {
        Ok(args) => AREAS
            .iter()
            .find_map(|dispatch| dispatch(name, &args))
            .unwrap_or_else(|| Err(CoreError::error(format!("알 수 없는 core 함수: {name}")))),
        Err(e) => Err(CoreError::error(format!(
            "core 인자 JSON 을 읽을 수 없습니다: {name}: {e}"
        ))),
    };
    // 봉투는 직접 만든다 (json! 은 값을 한 번 더 복사한다)
    let (tag, body) = match result {
        Ok(value) => ("ok", value),
        Err(CoreError {
            kind,
            message,
            mut extra,
        }) => {
            extra.insert("kind".into(), kind.into());
            extra.insert("message".into(), message.into());
            ("err", Value::Object(extra))
        }
    };
    Value::Object(Map::from_iter([(tag.to_owned(), body)])).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_wraps_result_in_ok() {
        assert_eq!(
            call("canonicalJson", r#"[{"b":1,"a":2}]"#),
            r#"{"ok":"{\"a\":2,\"b\":1}"}"#
        );
    }

    #[test]
    fn unknown_name_is_error() {
        assert_eq!(
            call("nope", "[]"),
            r#"{"err":{"kind":"Error","message":"알 수 없는 core 함수: nope"}}"#
        );
    }

    #[test]
    fn error_for_test_returns_each_kind() {
        for kind in [
            "Error",
            "ParseError",
            "DigitLeadingNameError",
            "LexError",
            "UnsafeValueError",
            "DmsParseError",
            "ApplyFailure",
        ] {
            assert_eq!(
                call("__error_for_test", &format!(r#"["{kind}","문구"]"#)),
                format!(r#"{{"err":{{"kind":"{kind}","message":"문구"}}}}"#)
            );
        }
    }

    #[test]
    fn objects_keep_insertion_order() {
        // serde_json preserve_order: 추가 필드는 넣은 순서대로, 그 뒤에 kind·message
        assert_eq!(
            call("__error_for_test", r#"["ApplyFailure","m",{"z":1,"a":2}]"#),
            r#"{"err":{"z":1,"a":2,"kind":"ApplyFailure","message":"m"}}"#
        );
    }

    #[test]
    fn unreadable_args_are_error() {
        assert!(call("canonicalJson", "{").starts_with(r#"{"err":{"kind":"Error","message":"core 인자 JSON 을 읽을 수 없습니다: canonicalJson: "#));
    }
}
