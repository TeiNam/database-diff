//! model.ts: 스키마 모델 타입. `unknown` 목록의 속성은 출처(MD)에서 알 수 없어 diff 가 건너뛴다.
//! 선택 필드(`?:`)는 `Option` 이고 없으면 키를 쓰지 않는다 (present-but-undefined 도 키 없음). 모르는 키는 버린다
use serde::{Deserialize, Serialize};

use crate::js::StoredNum;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fidelity {
    Full,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColumnField {
    Charset,
    Collation,
    Default,
    OnUpdate,
    Generated,
    Invisible,
    Srid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ColumnStorage {
    Disk,
    Memory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ColumnFormat {
    Fixed,
    Dynamic,
    Default,
}

/// `Column.generated`: expr 는 바깥 괄호 안쪽 원문
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Generated {
    pub expr: String,
    pub stored: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    /// 정규화된 타입 원문
    pub r#type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub charset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated: Option<Generated>,
    pub nullable: bool,
    #[serde(default, skip_serializing_if = "StoredNum::is_absent")]
    pub srid: StoredNum,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage: Option<ColumnStorage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_format: Option<ColumnFormat>,
    pub invisible: bool,
    /// SQL 원문. 없으면 DEFAULT 절이 없다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_update: Option<String>,
    pub auto_increment: bool,
    /// 디코딩된 값
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unknown: Option<Vec<ColumnField>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum IndexKind {
    Primary,
    Unique,
    Index,
    Fulltext,
    Spatial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IndexField {
    Kind,
    PartDetails,
    PartOrder,
    Using,
    Parser,
    Comment,
    Invisible,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexPart {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// 함수형 키 파트 `((expr))` 의 안쪽
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expr: Option<String>,
    /// prefix 길이
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    pub desc: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    /// PK 는 'PRIMARY'
    pub name: String,
    pub kind: IndexKind,
    pub parts: Vec<IndexPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub using: Option<String>,
    #[serde(default, skip_serializing_if = "StoredNum::is_absent")]
    pub key_block_size: StoredNum,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parser: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub invisible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unknown: Option<Vec<IndexField>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ref_schema: Option<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    /// 없으면 기본(RESTRICT/NO ACTION)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_delete: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_update: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    /// CHECK (...) 의 안쪽
    pub expr: String,
    pub enforced: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableOption {
    pub key: String,
    /// SQL 원문 ('InnoDB', "'주문'")
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartitionDef {
    pub name: String,
    /// 이름 뒤 원문
    pub def: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Partitioning {
    /// /*!50100 의 숫자
    pub version: String,
    /// 'PARTITION BY …' 전체 원문
    pub clause: String,
    /// 'RANGE', 'LINEAR KEY' … (대문자)
    pub method: String,
    pub expr: String,
    #[serde(default, skip_serializing_if = "StoredNum::is_absent")]
    pub count: StoredNum,
    pub partitions: Vec<PartitionDef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TableField {
    Checks,
    Partition,
}

/// `Table.kind` 의 리터럴 타입 `'table'`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TableKind {
    Table,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub kind: TableKind,
    pub name: String,
    pub columns: Vec<Column>,
    pub indexes: Vec<Index>,
    pub foreign_keys: Vec<ForeignKey>,
    pub checks: Vec<Check>,
    pub options: Vec<TableOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partition: Option<Partitioning>,
    pub fidelity: Fidelity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unknown: Option<Vec<TableField>>,
    /// partial 출처에서 비교할 수 있는 옵션 키. 없으면 전부 비교한다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparable_options: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    /// 파싱 실패 또는 왕복 불일치 때의 정규화된 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_ddl: Option<String>,
}

/// `View.kind` 의 리터럴 타입 `'view'`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewKind {
    View,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub kind: ViewKind,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security: Option<String>,
    /// 'CASCADED' | 'LOCAL'
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_option: Option<String>,
    /// VIEW `v` (…) 의 안쪽 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_list: Option<String>,
    /// AS 뒤 SELECT 원문
    pub body: String,
    pub fidelity: Fidelity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_ddl: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoutineKind {
    Function,
    Procedure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RoutineDataAccess {
    #[serde(rename = "CONTAINS SQL")]
    ContainsSql,
    #[serde(rename = "NO SQL")]
    NoSql,
    #[serde(rename = "READS SQL DATA")]
    ReadsSqlData,
    #[serde(rename = "MODIFIES SQL DATA")]
    ModifiesSqlData,
}

/// `RoutineCharacteristics.security`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RoutineSecurity {
    Definer,
    Invoker,
}

/// `RoutineCharacteristics.language` 의 리터럴 타입 `'SQL'`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RoutineLanguage {
    Sql,
}

/// 루틴 특성. 없는 값은 기본값(NOT DETERMINISTIC, CONTAINS SQL, SQL SECURITY DEFINER, LANGUAGE SQL, 주석 없음)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineCharacteristics {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deterministic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_access: Option<RoutineDataAccess>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security: Option<RoutineSecurity>,
    /// 디코딩된 값
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<RoutineLanguage>,
}

/// 저장 함수·프로시저
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Routine {
    pub kind: RoutineKind,
    pub name: String,
    /// 괄호 안 원문 (앞뒤 공백 제거)
    pub params: String,
    /// function 전용: RETURNS 뒤 타입 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<String>,
    pub characteristics: RoutineCharacteristics,
    /// 특성 뒤 본문 원문
    pub body: String,
    /// 루틴을 만들 때의 SQL_MODE
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sql_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_ddl: Option<String>,
}

/// 이름을 알아낼 수 없는 파싱 실패 문장에 붙이는 객체 이름
pub const UNIDENTIFIED_NAME: &str = "(unknown)";

/// 이름을 알아낼 수 없는 파싱 실패 객체(테이블·뷰)인가: parseError 가 있고(빈 문자열도) 이름이 UNIDENTIFIED_NAME 이다
pub fn is_unidentified(name: &str, parse_error: Option<&str>) -> bool {
    parse_error.is_some() && name == UNIDENTIFIED_NAME
}

/// 문자열 리터럴 유니온(enum) 값의 TS 표기 — serde 이름이다 (`ColumnField::OnUpdate` → "onUpdate")
pub fn literal<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(text)) => text,
        _ => String::new(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaModel {
    pub name: String,
    pub tables: Vec<Table>,
    pub views: Vec<View>,
    /// 옛 JSON 에는 키가 없다. diffSchemas·targetEvidence 는 TS 처럼 빈 목록으로 본다 (`routines ?? []`)
    #[serde(default)]
    pub routines: Vec<Routine>,
    /// 출처(MD)에 루틴 정보가 없어 루틴을 알 수 없음
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routines_unknown: Option<bool>,
    /// 원문이 완전한 td-export 스키마 출력이라는 증거. 없으면 unknown 으로 본다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<SchemaEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EvidenceLevel {
    Complete,
    Incomplete,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaEvidence {
    pub level: EvidenceLevel,
    /// complete 가 아닌 이유
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 정의가 끊겼을 수 있는 객체
    pub objects: Vec<String>,
}

#[cfg(test)]
mod tests {
    use serde::{Serialize, de::DeserializeOwned};
    use serde_json::Value;

    use super::*;
    use crate::canonical::canonical_json;

    /// JSON → 타입 → JSON. 키 순서와 수 표기(5·5.0)는 canonical_json 으로 맞춰 비교한다
    fn roundtrip<T: DeserializeOwned + Serialize>(text: &str) -> String {
        let typed: T = serde_json::from_str(text).unwrap();
        canonical_json(&serde_json::to_value(typed).unwrap())
    }

    fn canonical(text: &str) -> String {
        canonical_json(&serde_json::from_str::<Value>(text).unwrap())
    }

    const COLUMN: &str =
        r#""name":"g","type":"point","nullable":false,"invisible":false,"autoIncrement":false"#;
    const INDEX: &str = r#""name":"k","kind":"INDEX","parts":[{"column":"a","length":10,"desc":false}],"invisible":false"#;
    const PARTITION: &str = r#""version":"50100","clause":"PARTITION BY HASH (id)","method":"HASH","expr":"id","partitions":[]"#;

    /// 판정 4: 저장 뒤 NaN 이 null 이 되는 수 3개는 없음·null·수가 그대로 왕복하고, 수 NaN 은 null 로 쓴다
    #[test]
    fn stored_numbers_keep_absent_null_and_number() {
        for tail in ["", r#","srid":null"#, r#","srid":4326"#] {
            let text = format!("{{{COLUMN}{tail}}}");
            assert_eq!(roundtrip::<Column>(&text), canonical(&text), "{text}");
        }
        for tail in ["", r#","keyBlockSize":null"#, r#","keyBlockSize":8"#] {
            let text = format!("{{{INDEX}{tail}}}");
            assert_eq!(roundtrip::<Index>(&text), canonical(&text), "{text}");
        }
        for tail in ["", r#","count":null"#, r#","count":2"#] {
            let text = format!("{{{PARTITION}{tail}}}");
            assert_eq!(roundtrip::<Partitioning>(&text), canonical(&text), "{text}");
        }
        let column: Column = serde_json::from_str(&format!("{{{COLUMN}}}")).unwrap();
        let nan = serde_json::to_value(Column {
            srid: StoredNum::Num(f64::NAN),
            ..column
        })
        .unwrap();
        assert_eq!(nan["srid"], Value::Null);
        assert_eq!(
            serde_json::from_value::<Column>(nan).unwrap().srid,
            StoredNum::Null
        );
    }

    /// 판정 6: 모델 객체의 모르는 키는 버린다. 리터럴 kind 는 그 값만 받는다
    #[test]
    fn model_objects_drop_unknown_keys_and_check_kind() {
        let evidence = r#"{"level":"incomplete","reason":"r","objects":["t"],"extra":1}"#;
        assert_eq!(
            roundtrip::<SchemaEvidence>(evidence),
            r#"{"level":"incomplete","objects":["t"],"reason":"r"}"#
        );
        let view = r#"{"kind":"view","name":"v","body":"select 1","fidelity":"full"}"#;
        assert_eq!(roundtrip::<View>(view), canonical(view));
        assert!(serde_json::from_str::<View>(&view.replace("\"view\"", "\"table\"")).is_err());
        let table = r#"{"kind":"table","name":"t","columns":[],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"fidelity":"partial","unknown":["checks"],"comparableOptions":["ENGINE"]}"#;
        assert_eq!(roundtrip::<Table>(table), canonical(table));
        assert!(serde_json::from_str::<Table>(&table.replace("\"table\"", "\"view\"")).is_err());
    }

    /// 옛 JSON(루틴 키 없음)도 읽는다: diffSchemas·targetEvidence 가 `routines ?? []` 로 받는다
    #[test]
    fn schema_model_reads_missing_routines_as_empty() {
        let model: SchemaModel =
            serde_json::from_str(r#"{"name":"s","tables":[],"views":[]}"#).unwrap();
        assert!(model.routines.is_empty());
    }
}
