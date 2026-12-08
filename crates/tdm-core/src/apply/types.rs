//! apply/types.ts: ALTER 스크립트 적용 공용 타입
use std::sync::LazyLock;

use serde::{Deserialize, Serialize, Serializer};

use crate::diff::RenameMapping;
use crate::error::CoreError;
use crate::model::{ColumnFormat, ColumnStorage, ForeignKey, Index, SchemaModel};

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

/// 문장을 적용할 수 없을 때 (MySQL 이 거부하거나 1차 지원 범위 밖) 던지는 `ApplyFailure`. 메시지는 화면에 그대로 보인다
pub fn fail<T>(reason: impl Into<String>) -> Result<T, CoreError> {
    Err(CoreError::apply_failure(reason))
}

/// TS `e instanceof ApplyFailure`: LongComment(comment_length.rs)는 ApplyFailure 의 하위 종류다
pub fn is_apply_failure(e: &CoreError) -> bool {
    matches!(
        e.kind,
        "ApplyFailure" | crate::apply::comment_length::LONG_COMMENT_KIND
    )
}

/// TS 의 `(why: string) => never` 거부 함수 (기본값 안내의 bad·reExport): 이유를 받아 던질 오류를 만든다
pub type Refusal<'a> = &'a dyn Fn(&str) -> CoreError;

/// 1차 지원 범위 밖이라 거부하는 메시지의 끝에 ' — ' 로 붙이는 안내 (화면에 그대로 보인다)
pub const RE_EXPORT: &str = "td-export 로 다시 뽑아 올려 주세요";

/// MySQL 8.0·8.4 의 기본 문자셋·콜레이션
pub static MYSQL_DEFAULTS: LazyLock<ApplyDefaults> = LazyLock::new(|| ApplyDefaults {
    charset: "utf8mb4".into(),
    collation: "utf8mb4_0900_ai_ci".into(),
});

/// 처음 세션의 문자셋·콜레이션: mysql 클라이언트 8.0·8.4 의 기본 연결 (스크립트는 UTF-8 이다)
pub static CLIENT_DEFAULTS: LazyLock<ApplyDefaults> = LazyLock::new(|| ApplyDefaults {
    charset: "utf8mb4".into(),
    collation: "utf8mb4_0900_ai_ci".into(),
});

/// 스크립트에 SET SQL_MODE 가 없고 ApplyOptions.sqlMode 도 주지 않았을 때 루틴에 붙는 SQL_MODE (MySQL 8.0/8.4 기본값)
pub const DEFAULT_SQL_MODE: &str = "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";

/// CURRENT_TIMESTAMP(n) 의 n (없거나 0 이면 None — 정의 파서는 1~6 만 넣는다)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NowSpec {
    pub fsp: Option<usize>,
}

/// 사람이 쓴 기본값 (정규화 전)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultSpec {
    Null,
    String(String),
    /// 부호 포함 원문 ('-1', '0.5'). TRUE/FALSE 는 '1'/'0'
    Number(String),
    /// b'101' 원문
    Bit(String),
    Now(NowSpec),
}

/// 사람이 쓴 컬럼 정의 (정규화 전). type 은 normalize_user_type 을 거친 값
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColumnSpec {
    pub name: String,
    pub r#type: String,
    /// 쓴 그대로 (utf8 → utf8mb3 는 정규화 때)
    pub charset: Option<String>,
    pub collation: Option<String>,
    /// None: NULL/NOT NULL 을 쓰지 않음 (NULL 허용)
    pub nullable: Option<bool>,
    pub default: Option<DefaultSpec>,
    pub on_update: Option<NowSpec>,
    pub auto_increment: bool,
    pub comment: Option<String>,
    pub invisible: bool,
    pub srid: Option<f64>,
    pub storage: Option<ColumnStorage>,
    pub column_format: Option<ColumnFormat>,
    /// 컬럼 안 PRIMARY KEY (또는 KEY)
    pub primary_key: bool,
    /// 컬럼 안 UNIQUE [KEY]
    pub unique: bool,
}

/// FIRST·AFTER (TS `Position` 의 undefined 는 `Option<Position>` 의 None)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Position {
    First,
    After(String),
}

/// 인덱스 정의. named=false 면 이름은 '' 이고 적용할 때 MySQL 규칙으로 짓는다
#[derive(Debug, Clone, PartialEq)]
pub struct IndexItem {
    pub index: Index,
    pub named: bool,
}

/// FK 정의. named=false 면 fk.name 은 '' 이고 '<테이블>_ibfk_N' 으로 짓는다. index_name: FOREIGN KEY 뒤에 쓴 인덱스 이름
#[derive(Debug, Clone, PartialEq)]
pub struct FkItem {
    pub fk: ForeignKey,
    pub index_name: Option<String>,
    pub named: bool,
}

/// TS `IndexItem | FkItem` (kind 'index'·'fk')
#[derive(Debug, Clone, PartialEq)]
pub enum ConstraintItem {
    Index(IndexItem),
    Fk(FkItem),
}

/// TS `{ kind: 'column'; spec } | ConstraintItem`
#[derive(Debug, Clone, PartialEq)]
pub enum TableItem {
    Column(ColumnSpec),
    Constraint(ConstraintItem),
}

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
