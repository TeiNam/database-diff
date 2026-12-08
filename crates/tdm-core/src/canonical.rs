//! canonical.ts: 키를 정렬하고 undefined 를 뺀 JSON. 내용 비교와 해시 입력에 쓴다
use serde_json::Value;

use crate::error::CoreError;
use crate::js::{cmp_utf16, number_to_string, quote_json_string};

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        // 인자가 없으면 JS 의 canonicalJson(undefined) 처럼 'null'
        "canonicalJson" => Some(Ok(Value::String(canonical_json(
            args.first().unwrap_or(&Value::Null),
        )))),
        _ => None,
    }
}

/// undefined 는 JSON 경계(JSON.stringify)에서 이미 빠졌다: 객체 속성은 사라지고 배열 항목은 null 이다
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        // serde_json 의 수는 늘 f64 로 읽힌다 (JS 가 같은 숫자 문자열을 읽은 값과 같다)
        Value::Number(n) => match n.as_f64() {
            Some(x) => out.push_str(&number_to_string(x)),
            None => out.push_str("null"),
        },
        Value::String(s) => out.push_str(&quote_json_string(s)),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| cmp_utf16(a, b));
            out.push('{');
            for (i, (key, item)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&quote_json_string(key));
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parse(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn keys_sort_by_utf16_code_units() {
        let value = parse(r#"{"b":1,"a":2,"é":3,"😀":4,"\uffff":5,"10":6,"9":7}"#);
        assert_eq!(
            canonical_json(&value),
            "{\"10\":6,\"9\":7,\"a\":2,\"b\":1,\"é\":3,\"😀\":4,\"\u{ffff}\":5}"
        );
    }

    #[test]
    fn null_stays_null() {
        // undefined 는 JSON 경계(JSON.stringify)에서 이미 빠진다: 속성은 사라지고 배열 항목은 null
        assert_eq!(
            canonical_json(&json!({"a": null, "b": [null, true, false], "c": {}})),
            r#"{"a":null,"b":[null,true,false],"c":{}}"#
        );
    }

    #[test]
    fn strings_escape_like_json_stringify() {
        assert_eq!(
            canonical_json(&json!("\u{0}\u{1f}\"\\\n\t\u{2028}/é😀")),
            "\"\\u0000\\u001f\\\"\\\\\\n\\t\u{2028}/é😀\""
        );
    }

    #[test]
    fn numbers_follow_ecmascript() {
        let value = parse("[0,-0,1e21,1.5e-7,0.000001,1e-7,123.456,9007199254740993,100]");
        assert_eq!(
            canonical_json(&value),
            "[0,0,1e+21,1.5e-7,0.000001,1e-7,123.456,9007199254740992,100]"
        );
    }

    #[test]
    fn dispatch_knows_canonical_json_only() {
        assert_eq!(
            dispatch("canonicalJson", &[json!({"b": 1, "a": 2})]),
            Some(Ok(json!("{\"a\":2,\"b\":1}")))
        );
        // 인자가 없으면 JS 의 canonicalJson(undefined) 처럼 'null'
        assert_eq!(dispatch("canonicalJson", &[]), Some(Ok(json!("null"))));
        assert_eq!(dispatch("other", &[]), None);
    }
}
