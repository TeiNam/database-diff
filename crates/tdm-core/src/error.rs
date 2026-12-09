//! core 오류. JS 래퍼(packages/core/src/rust/runtime.ts)가 `kind` 와 같은 이름의 TS 오류 클래스로 다시 만들어 던진다
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct CoreError {
    /// TS 오류 클래스 이름
    pub kind: &'static str,
    pub message: String,
    /// 오류 객체에 함께 붙는 필드
    pub extra: Map<String, Value>,
}

impl CoreError {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            extra: Map::new(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self::new("Error", message)
    }

    pub fn parse_error(message: impl Into<String>) -> Self {
        Self::new("ParseError", message)
    }

    /// ParseError 의 하위 클래스 (cursor.ts: 숫자로 시작하는 이름)
    pub fn digit_leading_name_error(message: impl Into<String>) -> Self {
        Self::new("DigitLeadingNameError", message)
    }

    pub fn lex_error(message: impl Into<String>) -> Self {
        Self::new("LexError", message)
    }

    pub fn unsafe_value_error(message: impl Into<String>) -> Self {
        Self::new("UnsafeValueError", message)
    }

    pub fn dms_parse_error(message: impl Into<String>) -> Self {
        Self::new("DmsParseError", message)
    }

    pub fn apply_failure(message: impl Into<String>) -> Self {
        Self::new("ApplyFailure", message)
    }
}
