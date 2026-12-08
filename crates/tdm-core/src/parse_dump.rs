//! parse-dump.ts: td-export SQL 덤프 파싱 결과 타입
use serde::{Deserialize, Serialize};

use crate::model::SchemaModel;

/// parse-error: 파싱 실패(rawDdl 만 보존), round-trip: 재출력이 원문과 다름, empty-schema: 객체 0개 (업로드 때 서버가 붙인다),
/// non-schema: 스키마 정의가 아닌 문장·구조, incomplete: 불완전하다는 증거, unverified: 완전·불완전 어느 증거도 없음 (서버가 붙인다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ParseWarningCode {
    ParseError,
    RoundTrip,
    EmptySchema,
    NonSchema,
    Incomplete,
    Unverified,
}

/// `ParseWarning.kind`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParseWarningKind {
    Table,
    View,
    Routine,
    Schema,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParseWarning {
    pub code: ParseWarningCode,
    pub kind: ParseWarningKind,
    pub object: String,
    pub line: f64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedDump {
    pub model: SchemaModel,
    pub warnings: Vec<ParseWarning>,
}
