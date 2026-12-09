//! 여러 라우트가 함께 쓰는 입력 검증 스키마 (schemas.ts). 라우트에만 있는 스키마는 그 라우트를 옮기는 Task 가 옮긴다
use serde_json::Value;

use crate::errors::AppError;
use crate::json_body::Json;
use crate::validate::{Schema, coerce_number, enumeration, object, parse, string};

/// 비밀번호 최소 길이 (auth/password.ts)
pub const MIN_PASSWORD_LENGTH: usize = 10;

/// 역할 (repos/users.ts)
pub const ROLES: [&str; 3] = ["admin", "dba", "viewer"];

/// Database 의 SQL 방언 (`databases.dialect`, 011)
pub const DIALECTS: [&str; 2] = ["mysql", "postgresql"];

/// 사용자명 규칙 (repos/users.ts USERNAME_PATTERN `/^[A-Za-z0-9_.-]{3,32}$/`)
pub fn is_username(s: &str) -> bool {
    (3..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// 경로의 `:id` (IdParams)
pub fn id_params() -> Schema {
    object([("id", coerce_number().int().positive())])
}

/// `IdParams.parse(req.params).id`: 안전한 양의 정수만 통과하고, 아니면 400 이다
pub fn parse_id(params: &Json) -> Result<i64, AppError> {
    let parsed = parse(&id_params(), Some(params))?;
    Ok(parsed["id"].as_i64().unwrap_or_default())
}

pub fn role_schema() -> Schema {
    enumeration(&ROLES)
}

pub fn dialect_schema() -> Schema {
    enumeration(&DIALECTS)
}

pub fn username_schema() -> Schema {
    string()
        .regex(is_username, "/^[A-Za-z0-9_.-]{3,32}$/")
        .msg("사용자명은 영문·숫자·_.- 3~32자여야 합니다")
}

pub fn password_schema() -> Schema {
    string()
        .min(MIN_PASSWORD_LENGTH)
        .msg(format!(
            "비밀번호는 {MIN_PASSWORD_LENGTH}자 이상이어야 합니다"
        ))
        .max(256)
}

pub fn safe_filename() -> Schema {
    string()
        .min(1)
        .max(255)
        .refine(|v| v.as_str().is_some_and(|s| !s.contains(['/', '\\'])))
        .msg("파일명에 경로 구분자를 쓸 수 없습니다")
}

pub fn note_schema() -> Schema {
    string().trim().max(500)
}

pub fn name_schema() -> Schema {
    string().trim().min(1).msg("이름이 비어 있습니다").max(128)
}

/// table 매핑에는 table 이 없고, column·index 매핑에는 있어야 한다
pub fn rename_mapping_schema() -> Schema {
    object([
        ("kind", enumeration(&["table", "column", "index"])),
        ("table", name_schema().optional()),
        ("from", name_schema()),
        ("to", name_schema()),
    ])
    .refine(|r| {
        (r.get("kind").and_then(Value::as_str) == Some("table")) == r.get("table").is_none()
    })
    .msg("column·index 매핑에는 table이 필요하고, table 매핑에는 없어야 합니다")
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::json_body::parse_json;
    use crate::validate::{Schema, safe_parse};

    fn check(schema: &Schema, input: &str) -> Result<Value, Vec<(String, String)>> {
        let parsed = parse_json(input).expect("올바른 JSON");
        safe_parse(schema, Some(&parsed.value)).map_err(|issues| {
            issues
                .into_iter()
                .map(|i| (i.path.join("."), i.message))
                .collect()
        })
    }

    /// 이슈 하나의 문구
    fn message(schema: &Schema, input: &str) -> Vec<String> {
        check(schema, input)
            .expect_err(input)
            .into_iter()
            .map(|(_, m)| m)
            .collect()
    }

    fn quoted(s: &str) -> String {
        format!(r#""{s}""#)
    }

    /// 경로의 `:id` 는 Number() 로 읽은 양의 정수다
    #[test]
    fn id_params_coerce_to_positive_integers() {
        assert_eq!(
            check(&id_params(), r#"{"id":"0x10"}"#),
            Ok(json!({"id": 16}))
        );
        assert_eq!(
            check(&id_params(), r#"{"id":""}"#),
            Err(vec![(
                "id".into(),
                "Too small: expected number to be >0".into()
            )])
        );
        assert_eq!(
            check(&id_params(), "{}"),
            Err(vec![(
                "id".into(),
                "Invalid input: expected number, received NaN".into()
            )])
        );
    }

    #[test]
    fn role_is_one_of_the_three_roles() {
        assert_eq!(
            message(&role_schema(), r#""root""#),
            [r#"Invalid option: expected one of "admin"|"dba"|"viewer""#]
        );
        for role in ROLES {
            assert_eq!(check(&role_schema(), &quoted(role)), Ok(json!(role)));
        }
    }

    /// `/^[A-Za-z0-9_.-]{3,32}$/`. JS 의 `$` 는 끝의 줄바꿈 앞에서 맞지 않는다
    #[test]
    fn username_pattern() {
        const BAD: &str = "사용자명은 영문·숫자·_.- 3~32자여야 합니다";
        let (longest, too_long) = ("x".repeat(32), "x".repeat(33));
        for ok in ["abc", "a.b-c_9", longest.as_str()] {
            assert_eq!(check(&username_schema(), &quoted(ok)), Ok(json!(ok)));
        }
        for bad in [
            "ab",
            too_long.as_str(),
            "abc\\n",
            "ab c",
            "한글이름",
            "abc!",
        ] {
            assert_eq!(message(&username_schema(), &quoted(bad)), [BAD], "{bad}");
        }
        // 정규식은 타입 오류 뒤에 돌지 않는다
        assert_eq!(
            message(&username_schema(), "[]"),
            ["Invalid input: expected string, received array"]
        );
    }

    #[test]
    fn password_length() {
        assert_eq!(
            message(&password_schema(), r#""short""#),
            ["비밀번호는 10자 이상이어야 합니다"]
        );
        assert_eq!(
            message(&password_schema(), &quoted(&"x".repeat(257))),
            ["Too big: expected string to have <=256 characters"]
        );
        let min = "x".repeat(MIN_PASSWORD_LENGTH);
        assert_eq!(check(&password_schema(), &quoted(&min)), Ok(json!(min)));
    }

    /// 길이 이슈는 이어 가므로 경로 구분자 refine 도 돈다 (H2, 실측)
    #[test]
    fn safe_filename_rejects_path_separators() {
        const SEPARATOR: &str = "파일명에 경로 구분자를 쓸 수 없습니다";
        assert_eq!(
            message(&safe_filename(), &quoted(&"a/".repeat(200))),
            [
                "Too big: expected string to have <=255 characters",
                SEPARATOR
            ]
        );
        assert_eq!(message(&safe_filename(), r#""a\\b""#), [SEPARATOR]);
        assert_eq!(
            message(&safe_filename(), r#""""#),
            ["Too small: expected string to have >=1 characters"]
        );
        assert_eq!(
            message(&safe_filename(), "5"),
            ["Invalid input: expected string, received number"]
        );
        assert_eq!(
            message(&safe_filename(), "[]"),
            [
                "Invalid input: expected string, received array",
                "Too small: expected array to have >=1 items"
            ]
        );
        assert_eq!(check(&safe_filename(), r#""a.sql""#), Ok(json!("a.sql")));
    }

    #[test]
    fn note_is_trimmed_to_500() {
        assert_eq!(check(&note_schema(), r#""  n  ""#), Ok(json!("n")));
        assert_eq!(
            message(&note_schema(), &quoted(&"x".repeat(501))),
            ["Too big: expected string to have <=500 characters"]
        );
    }

    /// trim 뒤에 1~128 코드 포인트 (H4·H5)
    #[test]
    fn name_is_trimmed_and_counted_in_code_points() {
        const EMPTY: &str = "이름이 비어 있습니다";
        assert_eq!(message(&name_schema(), r#"" \ufeff ""#), [EMPTY]);
        assert_eq!(
            message(&name_schema(), "[]"),
            ["Invalid input: expected string, received array", EMPTY]
        );
        assert_eq!(check(&name_schema(), r#""\u0085""#), Ok(json!("\u{85}")));
        assert_eq!(
            check(&name_schema(), &quoted(&"😀".repeat(128))),
            Ok(json!("😀".repeat(128)))
        );
        assert_eq!(
            message(&name_schema(), &quoted(&"😀".repeat(129))),
            ["Too big: expected string to have <=128 characters"]
        );
    }

    /// table 매핑에는 table 이 없고, column·index 매핑에는 있어야 한다. from 의 길이 이슈 뒤에도 refine 이 돈다 (H2)
    #[test]
    fn rename_mapping() {
        const RULE: &str = "column·index 매핑에는 table이 필요하고, table 매핑에는 없어야 합니다";
        let long = "a".repeat(129);
        assert_eq!(
            check(
                &rename_mapping_schema(),
                &format!(r#"{{"kind":"column","from":"{long}","to":"b"}}"#)
            ),
            Err(vec![
                (
                    "from".into(),
                    "Too big: expected string to have <=128 characters".into()
                ),
                ("".into(), RULE.into()),
            ])
        );
        for bad in [
            r#"{"kind":"table","table":"t","from":"a","to":"b"}"#,
            r#"{"kind":"index","from":"a","to":"b"}"#,
        ] {
            assert_eq!(message(&rename_mapping_schema(), bad), [RULE], "{bad}");
        }
        assert_eq!(
            message(
                &rename_mapping_schema(),
                r#"{"kind":"view","from":"a","to":"b"}"#
            ),
            [r#"Invalid option: expected one of "table"|"column"|"index""#]
        );
        assert_eq!(
            check(
                &rename_mapping_schema(),
                r#"{"kind":"table","from":" a ","to":"b","extra":1}"#
            ),
            Ok(json!({"kind": "table", "from": "a", "to": "b"}))
        );
        assert_eq!(
            check(
                &rename_mapping_schema(),
                r#"{"kind":"column","table":" t ","from":"a","to":"b"}"#
            ),
            Ok(json!({"kind": "column", "table": "t", "from": "a", "to": "b"}))
        );
    }
}
