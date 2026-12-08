//! apply/types.ts: ALTER 스크립트 적용 공용 타입
use std::sync::LazyLock;

use serde::{Deserialize, Serialize, Serializer};

use crate::diff::RenameMapping;
use crate::model::SchemaModel;

/// 스키마 기본 문자셋·콜레이션 (덤프에 DB 기본값이 없어 사용자가 정한다)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplyDefaults {
    pub charset: String,
    pub collation: String,
}

/// `Partial<ApplyDefaults>`: 안 준 값은 MYSQL_DEFAULTS 쪽으로 정한다 (resolveDefaults)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PartialApplyDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub charset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOptions {
    /// 한정한 이름과 USE 는 이 스키마일 때만 받는다
    pub schema_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defaults: Option<PartialApplyDefaults>,
    /// 스크립트가 SET SQL_MODE 를 하기 전의 세션 SQL_MODE. 안 주면 DEFAULT_SQL_MODE
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sql_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplyError {
    /// 1부터 센다 (0: 특정 문장이 아님)
    pub index: f64,
    pub line: f64,
    /// 앞 500 UTF-16 단위
    pub statement: String,
    pub reason: String,
}

/// TS 의 리터럴 불리언 타입(`ok: true`·`ok: false`): 그 값을 쓴다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiteralBool<const B: bool>;

impl<const B: bool> Serialize for LiteralBool<B> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(B)
    }
}

/// `ok` 로 가르는 유니온. Ok 의 defaults 는 MySQL 표기로 맞춘 스키마 기본값이다.
/// 출력 전용이라 읽지 않는다 (untagged 읽기는 SchemaModel 읽기를 한 벌 더 만들어 WASM 이 약 149 KB 커진다)
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ApplyResult {
    Ok {
        ok: LiteralBool<true>,
        model: SchemaModel,
        applied: f64,
        renames: Vec<RenameMapping>,
        defaults: ApplyDefaults,
    },
    Err {
        ok: LiteralBool<false>,
        error: ApplyError,
    },
}

/// MySQL 8.0·8.4 의 기본 문자셋·콜레이션
pub static MYSQL_DEFAULTS: LazyLock<ApplyDefaults> = LazyLock::new(|| ApplyDefaults {
    charset: "utf8mb4".into(),
    collation: "utf8mb4_0900_ai_ci".into(),
});

#[cfg(test)]
mod tests {
    use super::*;

    /// 갈래마다 ok 리터럴과 그 갈래의 필드를 TS 순서로 쓴다 (f64 는 serde_json 표기라 1.0 이다)
    #[test]
    fn apply_result_writes_ok_literal() {
        let failed = ApplyResult::Err {
            ok: LiteralBool,
            error: ApplyError {
                index: 1.0,
                line: 2.0,
                statement: "x".into(),
                reason: "y".into(),
            },
        };
        assert_eq!(
            serde_json::to_string(&failed).unwrap(),
            r#"{"ok":false,"error":{"index":1.0,"line":2.0,"statement":"x","reason":"y"}}"#
        );
        let model = r#"{"name":"s","tables":[],"views":[],"routines":[]}"#;
        let done = ApplyResult::Ok {
            ok: LiteralBool,
            model: serde_json::from_str(model).unwrap(),
            applied: 3.0,
            renames: Vec::new(),
            defaults: MYSQL_DEFAULTS.clone(),
        };
        assert_eq!(
            serde_json::to_string(&done).unwrap(),
            format!(
                r#"{{"ok":true,"model":{model},"applied":3.0,"renames":[],"defaults":{{"charset":"utf8mb4","collation":"utf8mb4_0900_ai_ci"}}}}"#
            )
        );
    }
}
