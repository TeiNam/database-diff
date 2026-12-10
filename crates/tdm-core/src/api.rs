//! WASM 경계: 함수 이름과 인자 배열 JSON 을 받아 결과 봉투 JSON 을 돌려준다
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::apply::types::MYSQL_DEFAULTS;
use crate::canonical;
use crate::comment_text;
use crate::completeness::UNVERIFIED_PREFIX;
use crate::diff;
use crate::dms_mapping::MAX_DMS_RULES;
use crate::error::CoreError;
use crate::model::UNIDENTIFIED_NAME;
use crate::rename_check::MAPPING_CONFLICT;
use crate::suggest;

/// 영역(모듈) 하나의 공개 함수 분기: 아는 이름이면 `Some(결과)`, 모르면 `None`
type Dispatch = fn(&str, &[Value]) -> Option<Result<Value, CoreError>>;

/// 영역 목록. 공개 함수를 더하면 그 모듈의 `dispatch` 를 한 줄 더하고, TS 래퍼는 packages/core/src/rust/<주석의 이름> 에 둔다
const AREAS: &[Dispatch] = &[
    crate::apply::dispatch,          // apply.ts
    crate::apply::session::dispatch, // session.ts
    canonical::dispatch,             // canonical.ts
    comment_text::dispatch,          // comment-text.ts
    crate::ddl::dispatch,            // ddl.ts
    crate::ddl_guard::dispatch,      // ddl-guard.ts
    diff::dispatch,                  // diff.ts
    crate::dms_mapping::dispatch,    // dms-mapping.ts
    crate::migration_flow::dispatch, // migration-flow.ts
    crate::parse_dump::dispatch,     // parse-dump.ts
    crate::parse_md::dispatch,       // parse-md.ts
    crate::pg::dispatch,             // pg.ts
    crate::print::dispatch,          // print.ts
    suggest::dispatch,               // suggest.ts
    test_hooks,                      // 테스트 전용
];

/// 인자 값을 TS 타입에 대응하는 Rust 타입으로 읽는다. 타입에 맞지 않으면 경계 오류다 (판정 2)
pub(crate) fn read_arg<T: DeserializeOwned>(name: &str, value: &Value) -> Result<T, CoreError> {
    T::deserialize(value)
        .map_err(|e| CoreError::error(format!("core 인자 JSON 을 읽을 수 없습니다: {name}: {e}")))
}

/// 결과를 경계 JSON 값으로 쓴다
pub(crate) fn to_json<T: Serialize>(name: &str, value: &T) -> Result<Value, CoreError> {
    serde_json::to_value(value)
        .map_err(|e| CoreError::error(format!("core 결과를 JSON 으로 쓸 수 없습니다: {name}: {e}")))
}

/// 테스트 전용 이름 (`@tdm/core` 에서 내보내지 않는다, packages/core/test/runtime.test.ts·test/oracle.ts)
fn test_hooks(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "__error_for_test" => Some(Err(error_for_test(args))),
        #[cfg(test)]
        "__roundtrip_for_test" => Some(roundtrip_for_test(name, args)),
        "__constants_for_test" => Some(Ok(constants_for_test())),
        "__split_statements_for_test" => Some(split_statements_for_test(name, args)),
        "__tokenize_for_test" => Some(tokenize_for_test(name, args)),
        "__is_single_statement_for_test" => Some(is_single_statement_for_test(name, args)),
        _ => None,
    }
}

// 아래 셋은 TS 시험의 판정 도구다 (TS 구현을 지운 뒤, Task 14): 생성 DDL 을 문장으로 나눠 실 MySQL 에 보내고, 주석 부분에 토큰이 없는지·실행 문장이 한 문장인지 본다

/// `__split_statements_for_test(text)`: TS `splitStatements` 와 같은 `{ddl, line}[]`
fn split_statements_for_test(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let text: String = read_arg(name, args.first().unwrap_or(&Value::Null))?;
    let statements = crate::parse_dump::split_statements(&text)?;
    Ok(Value::Array(
        statements
            .into_iter()
            .map(|s| json!({ "ddl": s.ddl, "line": s.line }))
            .collect(),
    ))
}

/// `__tokenize_for_test(text)`: 토큰의 종류와 값 `{t, v}[]` (TS `Token` 의 `t`·`v`)
fn tokenize_for_test(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let text: String = read_arg(name, args.first().unwrap_or(&Value::Null))?;
    let tokens = crate::lexer::tokenize(&text)?;
    Ok(Value::Array(
        tokens
            .into_iter()
            .map(|token| json!({ "t": token_type_name(token.t), "v": token.v }))
            .collect(),
    ))
}

/// TS `TokenType`
fn token_type_name(t: crate::lexer::TokenType) -> &'static str {
    use crate::lexer::TokenType;
    match t {
        TokenType::Ident => "ident",
        TokenType::String => "string",
        TokenType::Number => "number",
        TokenType::Word => "word",
        TokenType::Op => "op",
    }
}

/// `__is_single_statement_for_test(body)`: 문장 본문(StatementBody)이 모든 읽기 모드에서 한 문장인지
fn is_single_statement_for_test(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let body: crate::ddl_alter::StatementBody =
        read_arg(name, args.first().unwrap_or(&Value::Null))?;
    crate::statement_check::is_single_statement(&body).map(Value::Bool)
}

/// `__error_for_test(kind, message, extra?)`: 그 종류의 오류. 모르는 종류는 `Error`
fn error_for_test(args: &[Value]) -> CoreError {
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
    error
}

/// `__roundtrip_for_test(typeName, value)`: TS 타입 이름의 Rust 타입으로 읽고 다시 쓴다.
/// `"Statement[]"` 처럼 `[]` 를 붙이면 배열로 읽어 원소마다 그 타입을 쓴다. Rust 시험 전용이다 — TS 호출이 없고, 릴리스 WASM 에
/// 출력 전용 타입의 읽기 코드를 싣지 않는다 (최종 리뷰 F-1)
#[cfg(test)]
fn roundtrip_for_test(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    use crate::apply::types::{ApplyDefaults, ApplyError, ApplyOptions};
    use crate::ddl::Statement;
    use crate::diff::{RenameMapping, SchemaDiff};
    use crate::dms_mapping::{DmsMapping, DmsWarning};
    use crate::migration_flow::MigrationFlow;
    use crate::model::SchemaModel;
    use crate::parse_dump::ParsedDump;
    use crate::pg::diff::PgSchemaDiff;
    use crate::pg::model::PgSchemaModel;
    use crate::pg::parse::PgParsedDump;
    use crate::suggest::TargetSuggestion;

    let type_name = args.first().and_then(Value::as_str).unwrap_or_default();
    let value = args.get(1).unwrap_or(&Value::Null);
    let (element, is_array) = type_name
        .strip_suffix("[]")
        .map_or((type_name, false), |element| (element, true));
    macro_rules! by_name {
        ($($t:ident),*) => {
            match element {
                $(stringify!($t) if is_array => roundtrip::<Vec<$t>>(name, value),
                  stringify!($t) => roundtrip::<$t>(name, value),)*
                _ => Err(CoreError::error(format!("알 수 없는 core 타입: {type_name}"))),
            }
        };
    }
    // ApplyResult 는 출력 전용이라 읽지 않는다: 그 부분(SchemaModel·RenameMapping·ApplyDefaults·ApplyError)을 왕복한다
    by_name!(
        ParsedDump,
        SchemaModel,
        SchemaDiff,
        PgParsedDump,
        PgSchemaModel,
        PgSchemaDiff,
        Statement,
        DmsMapping,
        DmsWarning,
        MigrationFlow,
        RenameMapping,
        ApplyOptions,
        ApplyDefaults,
        ApplyError,
        TargetSuggestion
    )
}

#[cfg(test)]
fn roundtrip<T: DeserializeOwned + Serialize>(
    name: &str,
    value: &Value,
) -> Result<Value, CoreError> {
    let typed: T = read_arg(name, value)?;
    to_json(name, &typed)
}

/// `__constants_for_test()`: 공개 상수 5개 (TS 상수와 같은지 본다)
fn constants_for_test() -> Value {
    json!({
        "MAPPING_CONFLICT": MAPPING_CONFLICT,
        "MAX_DMS_RULES": MAX_DMS_RULES,
        "MYSQL_DEFAULTS": *MYSQL_DEFAULTS,
        "UNIDENTIFIED_NAME": UNIDENTIFIED_NAME,
        "UNVERIFIED_PREFIX": UNVERIFIED_PREFIX,
    })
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

    #[test]
    fn roundtrip_for_test_reads_and_writes_the_type() {
        // 모르는 키는 버리고 struct 순서로 쓴다
        assert_eq!(
            call(
                "__roundtrip_for_test",
                r#"["TargetSuggestion",{"schemaName":"db1","x":1,"format":"sql"}]"#
            ),
            r#"{"ok":{"format":"sql","schemaName":"db1"}}"#
        );
        // `[]` 를 붙이면 배열로 읽는다. RenameMapping 은 모르는 키를 지킨다
        assert_eq!(
            call(
                "__roundtrip_for_test",
                r#"["RenameMapping[]",[{"kind":"table","from":"a","to":"b","source":"dms"}]]"#
            ),
            r#"{"ok":[{"kind":"table","from":"a","to":"b","source":"dms"}]}"#
        );
    }

    #[test]
    fn roundtrip_for_test_rejects_unknown_type_and_bad_value() {
        assert_eq!(
            call("__roundtrip_for_test", r#"["Nope",{}]"#),
            r#"{"err":{"kind":"Error","message":"알 수 없는 core 타입: Nope"}}"#
        );
        assert_eq!(
            call(
                "__roundtrip_for_test",
                r#"["DmsWarning",{"ruleId":"1","code":"weird","message":"m"}]"#
            ),
            r#"{"err":{"kind":"Error","message":"core 인자 JSON 을 읽을 수 없습니다: __roundtrip_for_test: unknown variant `weird`, expected one of `unsupported`, `duplicate`, `invalid`, `conflict`"}}"#
        );
    }

    #[test]
    fn split_statements_for_test_returns_ddl_and_line() {
        // 문자열 안의 ';' 는 문장 끝이 아니다. 줄은 1부터
        assert_eq!(
            call(
                "__split_statements_for_test",
                r#"["CREATE TABLE `a` (`x` int COMMENT 'a;b');\n\nDROP TABLE `b`;\n"]"#
            ),
            r#"{"ok":[{"ddl":"CREATE TABLE `a` (`x` int COMMENT 'a;b')","line":1},{"ddl":"DROP TABLE `b`","line":3}]}"#
        );
    }

    #[test]
    fn tokenize_for_test_returns_type_and_value() {
        // 주석은 토큰이 아니고, 값은 따옴표·이스케이프를 푼 것이다
        assert_eq!(
            call(
                "__tokenize_for_test",
                r#"["-- x\nSELECT `a``b`, 'c' /* y */ 1"]"#
            ),
            r#"{"ok":[{"t":"word","v":"SELECT"},{"t":"ident","v":"a`b"},{"t":"op","v":","},{"t":"string","v":"c"},{"t":"number","v":"1"}]}"#
        );
        assert!(
            call("__tokenize_for_test", r#"["'a"]"#).starts_with(r#"{"err":{"kind":"LexError","#)
        );
    }

    #[test]
    fn is_single_statement_for_test_judges_statement_body() {
        let judge = |body: &str| call("__is_single_statement_for_test", &format!("[{body}]"));
        assert_eq!(
            judge(r#"{"sql":"DROP TABLE `a`","comment":false}"#),
            r#"{"ok":true}"#
        );
        assert_eq!(
            judge(r#"{"sql":"DROP TABLE `a`; DROP TABLE `b`","comment":false}"#),
            r#"{"ok":false}"#
        );
        // 주석 문장은 실행하지 않으므로 늘 한 문장이다
        assert_eq!(
            judge(r#"{"sql":"-- a; b","comment":true}"#),
            r#"{"ok":true}"#
        );
    }

    #[test]
    fn constants_for_test_returns_public_constants() {
        assert_eq!(
            call("__constants_for_test", "[]"),
            r#"{"ok":{"MAPPING_CONFLICT":"매핑 충돌","MAX_DMS_RULES":20000,"MYSQL_DEFAULTS":{"charset":"utf8mb4","collation":"utf8mb4_0900_ai_ci"},"UNIDENTIFIED_NAME":"(unknown)","UNVERIFIED_PREFIX":"TARGET 이 완전한 덤프인지 확인할 수 없음"}}"#
        );
    }
}
