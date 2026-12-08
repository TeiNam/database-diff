//! diff.ts: 두 스키마 모델의 차이 타입. 입력 객체를 그대로 싣는 자리(`from`·`to`·`mapping`)도 같은 타입으로 다시 쓴다 (판정 1·6)
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::api::read_arg;
use crate::error::CoreError;
use crate::manual_review::ManualTable;
use crate::model::{
    Check, Column, ForeignKey, Index, Partitioning, Routine, RoutineKind, SchemaEvidence, Table,
    View,
};
use crate::rename_check::IgnoredRename;

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "routineNameKey" => Some(
            read_arg::<String>(name, args.first().unwrap_or(&Value::Null))
                .map(|n| Value::String(routine_name_key(&n))),
        ),
        _ => None,
    }
}

/// MySQL 루틴 이름은 대소문자를 구분하지 않는다. 저장소·화면도 이 키로 같은 루틴을 찾는다 (JS toLowerCase 와 같다)
pub fn routine_name_key(name: &str) -> String {
    name.to_lowercase()
}

/// `ViewDiff.op`·`RoutineDiff.op` 은 TS 에서 `'add'|'drop'|'modify'` 로 좁지만 같은 표기라 이 타입을 쓴다
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Add,
    Drop,
    Modify,
    Rename,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change<T> {
    pub op: Op,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<T>,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionChange {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// `TableDiff.partition`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartitionChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Partitioning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Partitioning>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDiff {
    pub op: Op,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Table>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Table>,
    pub columns: Vec<Change<Column>>,
    /// 위치가 바뀐 컬럼 (TARGET 이름)
    pub moved: Vec<String>,
    pub indexes: Vec<Change<Index>>,
    pub foreign_keys: Vec<Change<ForeignKey>>,
    pub checks: Vec<Change<Check>>,
    pub options: Vec<OptionChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partition: Option<PartitionChange>,
    /// partial 출처라 비교하지 못한 속성 ('column.charset' 등)
    pub skipped: Vec<String>,
    /// 파싱 실패 객체의 원문이 달라졌음
    pub unparsed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewDiff {
    pub op: Op,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<View>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<View>,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutineDiff {
    pub op: Op,
    pub kind: RoutineKind,
    /// TARGET 표기 (drop 은 BASE 표기)
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Routine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Routine>,
    pub fields: Vec<String>,
}

/// `RenameMapping.kind`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenameKind {
    Table,
    Column,
    Index,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameMapping {
    pub kind: RenameKind,
    /// column·index: TARGET 테이블명
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    pub from: String,
    pub to: String,
    /// column 전용: 겹치는 같은 이름 컬럼이 따로 삭제·추가됨이 확인된 rename
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_overlap: Option<bool>,
    /// 판정 6: 모르는 키(서버가 붙이는 `source`·`reversed` 등)를 그대로 지킨다. `ignoredRenames[].mapping` 으로 나간다
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiff {
    pub tables: Vec<TableDiff>,
    pub views: Vec<ViewDiff>,
    pub rename_candidates: Vec<RenameMapping>,
    /// 적용하지 못한 rename 매핑과 이유
    pub ignored_renames: Vec<IgnoredRename>,
    pub partial: bool,
    pub routines: Vec<RoutineDiff>,
    /// 한쪽이라도 MD 출처라 루틴을 비교하지 않음
    pub routines_unknown: bool,
    /// BASE·TARGET 의 모든 테이블·뷰 이름
    pub object_names: Vec<String>,
    pub manual_tables: Vec<ManualTable>,
    /// BASE·TARGET 스키마 이름. 옛 JSON 에는 없다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_names: Option<Vec<String>>,
    /// TARGET 완전성 증거. 옛 JSON 에는 없다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_evidence: Option<SchemaEvidence>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::call;
    use crate::rename_check::IgnoredRename;

    /// 조사 §2: toLowerCase 와 같다 (İ → i̇, 어말 시그마, ẞ → ß)
    #[test]
    fn routine_name_key_lowercases_like_js() {
        assert_eq!(
            ["İSTANBUL", "ΣΑΣ", "ẞ", "AbC", "Σ", "AΣ B", "ΑΣ."].map(routine_name_key),
            ["i̇stanbul", "σας", "ß", "abc", "σ", "aς b", "ας."]
        );
        assert_eq!(call("routineNameKey", r#"["ΣΑΣ"]"#), r#"{"ok":"σας"}"#);
    }

    /// 판정 6: 서버가 붙이는 source·reversed 같은 모르는 키를 지킨다 (ignoredRenames[].mapping 으로 나간다)
    #[test]
    fn rename_mapping_keeps_unknown_keys() {
        let text = r#"{"kind":"column","table":"t","from":"a","to":"b","allowOverlap":true,"source":"dms","reversed":false}"#;
        let mapping: RenameMapping = serde_json::from_str(text).unwrap();
        assert_eq!(serde_json::to_string(&mapping).unwrap(), text);
        // 아는 키는 타입 필드로 읽는다 (extra 로 새면 왕복으로는 철자 오류를 잡지 못한다)
        assert_eq!(mapping.table.as_deref(), Some("t"));
        assert_eq!(mapping.allow_overlap, Some(true));
        assert_eq!(
            mapping.extra.keys().collect::<Vec<_>>(),
            ["source", "reversed"]
        );
        let ignored = format!(r#"{{"mapping":{text},"reason":"매핑 충돌"}}"#);
        let read: IgnoredRename = serde_json::from_str(&ignored).unwrap();
        assert_eq!(serde_json::to_string(&read).unwrap(), ignored);
    }
}
