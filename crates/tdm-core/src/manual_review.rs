//! manual-review.ts: 생성 DDL 을 그대로 실행할 수 없어 문장을 수동 확인으로 돌릴 테이블
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManualTable {
    /// 문장을 막을 테이블 (TARGET 이름, 삭제 테이블은 BASE 이름)
    pub table: String,
    pub reason: String,
    pub note: String,
}
