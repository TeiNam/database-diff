//! rename-check.ts: 적용하지 못한 rename 매핑과 그 이유
use serde::{Deserialize, Serialize};

use crate::diff::RenameMapping;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IgnoredRename {
    pub mapping: RenameMapping,
    pub reason: String,
}

/// 같은 범위에서 다대일·일대다인 매핑의 `IgnoredRename.reason` (서버가 이 문구로 거른다)
pub const MAPPING_CONFLICT: &str = "매핑 충돌";
