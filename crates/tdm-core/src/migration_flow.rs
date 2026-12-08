//! migration-flow.ts: DMS 전환 매핑 + As-Is/To-Be 모델 → 전환 표 타입
use serde::{Deserialize, Serialize};

/// conflict: 서로 다른 As-Is 원본이 같은 To-Be 목적지로 간다 (검증 완료가 아니다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TableFlowStatus {
    Ok,
    Conflict,
    MissingTarget,
    MissingSource,
    Excluded,
    UnmappedTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColumnFlowStatus {
    Renamed,
    Same,
    Conflict,
    Removed,
    Added,
    Dropped,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnFlow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_be: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_is_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_be_type: Option<String>,
    pub status: ColumnFlowStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableFlow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_is: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_be: Option<String>,
    pub status: TableFlowStatus,
    /// 테이블 rename 룰이 적용됨
    pub renamed: bool,
    pub columns: Vec<ColumnFlow>,
}

/// `Record<TableFlowStatus, number>`: 상태마다 테이블 수
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct TableFlowCounts {
    pub ok: f64,
    pub conflict: f64,
    pub missing_target: f64,
    pub missing_source: f64,
    pub excluded: f64,
    pub unmapped_target: f64,
}

/// `Record<ColumnFlowStatus, number>`: 상태마다 컬럼 수
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnFlowCounts {
    pub renamed: f64,
    pub same: f64,
    pub conflict: f64,
    pub removed: f64,
    pub added: f64,
    pub dropped: f64,
    pub missing: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationFlowTotals {
    pub tables: TableFlowCounts,
    pub columns: ColumnFlowCounts,
    /// 전환 대상 테이블 (ok + conflict + missing-target + missing-source)
    pub in_scope: f64,
    /// ok 이면서 컬럼 missing·conflict 가 없는 테이블
    pub verified: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationFlow {
    pub from_schema: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_schema: Option<String>,
    pub tables: Vec<TableFlow>,
    pub totals: MigrationFlowTotals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenameDirection {
    Forward,
    Reverse,
}
