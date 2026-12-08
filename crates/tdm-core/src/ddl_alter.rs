//! ddl-alter.ts: 변경 테이블 하나의 ALTER TABLE 문장들
use serde::{Deserialize, Serialize};

/// 문장 본문: sql 은 ';' 없음(delimited 제외). comment 면 '-- ' 주석 줄로만 이루어진다
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatementBody {
    pub sql: String,
    pub comment: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<String>>,
    /// sql 이 스스로 문장 끝(DELIMITER … ;;)을 갖고 있어 ';' 를 덧붙이지 않는다 (루틴 CREATE)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delimited: Option<bool>,
}
