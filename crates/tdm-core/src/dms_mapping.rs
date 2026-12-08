//! dms-mapping.ts: AWS DMS table-mapping JSON → 전환 매핑 타입
use serde::{Deserialize, Serialize};

/// 올릴 수 있는 룰 수의 상한
pub const MAX_DMS_RULES: usize = 20_000;

/// conflict: 서로 다른 원본이 같은 목적지로 가는 rename
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DmsWarningCode {
    Unsupported,
    Duplicate,
    Invalid,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsWarning {
    pub rule_id: String,
    pub code: DmsWarningCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsTableRename {
    pub rule_id: String,
    /// As-Is 테이블 (locator 원문)
    pub from: String,
    /// To-Be 테이블
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsColumnRename {
    pub rule_id: String,
    /// As-Is 테이블
    pub table: String,
    /// As-Is 컬럼
    pub from: String,
    /// To-Be 컬럼
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsRemovedColumn {
    pub rule_id: String,
    /// As-Is 테이블
    pub table: String,
    /// As-Is 컬럼
    pub column: String,
}

/// `DmsMapping.selection`: table-name 패턴 (% 와일드카드)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DmsSelection {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmsMapping {
    pub from_schema: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_schema: Option<String>,
    pub selection: DmsSelection,
    pub tables: Vec<DmsTableRename>,
    pub columns: Vec<DmsColumnRename>,
    pub removed_columns: Vec<DmsRemovedColumn>,
    pub rule_count: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseDmsOptions {
    /// As-Is 스키마 이름(BASE Schema). 주면 그 스키마(대소문자 무시)의 룰만 쓴다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_schema: Option<String>,
}
