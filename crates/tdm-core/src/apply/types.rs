//! apply/types.ts: ALTER 스크립트 적용 공용 타입
use std::sync::LazyLock;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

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

/// TS 의 리터럴 불리언 타입(`ok: true`·`ok: false`): 그 값만 읽고 쓴다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiteralBool<const B: bool>;

impl<const B: bool> Serialize for LiteralBool<B> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(B)
    }
}

impl<'de, const B: bool> Deserialize<'de> for LiteralBool<B> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if bool::deserialize(deserializer)? == B {
            Ok(Self)
        } else {
            Err(D::Error::custom(format!("expected {B}")))
        }
    }
}

/// `ok` 로 가르는 유니온. Ok 의 defaults 는 MySQL 표기로 맞춘 스키마 기본값이다
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    use serde_json::Value;

    use super::*;
    use crate::canonical::canonical_json;

    /// ok 로 두 갈래를 가른다: ok 와 맞지 않는 필드 묶음은 읽지 않는다
    #[test]
    fn apply_result_branches_on_ok() {
        let failed = r#"{"ok":false,"error":{"index":1,"line":2,"statement":"x","reason":"y"}}"#;
        let read: ApplyResult = serde_json::from_str(failed).unwrap();
        assert!(matches!(read, ApplyResult::Err { .. }));
        let canonical = |v: Value| canonical_json(&v);
        assert_eq!(
            canonical(serde_json::to_value(read).unwrap()),
            canonical(serde_json::from_str(failed).unwrap())
        );
        assert!(serde_json::from_str::<ApplyResult>(&failed.replace("false", "true")).is_err());
        let done = r#"{"ok":true,"model":{"name":"s","tables":[],"views":[],"routines":[]},"applied":1,"renames":[],"defaults":{"charset":"utf8mb4","collation":"utf8mb4_bin"}}"#;
        assert!(matches!(
            serde_json::from_str(done).unwrap(),
            ApplyResult::Ok { .. }
        ));
        assert!(serde_json::from_str::<ApplyResult>(&done.replace("true", "false")).is_err());
    }
}
