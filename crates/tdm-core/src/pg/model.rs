//! PostgreSQL 스키마 모델. td-export PG `.sql` 하나(스키마 하나)를 담는다.
//! serde camelCase 이고 `Option` 은 없으면 키를 쓰지 않는다. 기본값 표시가 있는 `bool` 은 false 면 쓰지 않고
//! 읽을 때 없으면 false 다. 리터럴 `kind`·`dialect` 는 정해진 글자만 받고, 모르는 키는 버린다(MySQL model.rs 와 같다).
//! 정의·식·옵션 글은 td-export 원문 그대로이고, 이름은 인용을 푼 값이며 대소문자를 구분한다
use serde::{Deserialize, Serialize};

use crate::model::{Fidelity, SchemaEvidence};

/// `PgSchemaModel.dialect` 의 리터럴 타입 `'postgresql'`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgDialect {
    Postgresql,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgSchemaModel {
    pub dialect: PgDialect,
    /// 스키마 이름 (헤더의 `CREATE SCHEMA IF NOT EXISTS "x"`)
    pub name: String,
    pub extensions: Vec<PgExtension>,
    pub types: Vec<PgType>,
    pub sequences: Vec<PgSequence>,
    pub routines: Vec<PgRoutine>,
    pub tables: Vec<PgTable>,
    /// 뷰와 MV (td-export 출력 순서)
    pub views: Vec<PgView>,
    /// 원문이 끝까지 온 덤프라는 증거. 없으면 unknown 으로 본다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<SchemaEvidence>,
}

/// `PgTable.kind` 의 리터럴 타입 `'table'`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgTableKind {
    Table,
}

/// 릴레이션 종류 (pg_class.relkind r·p·f)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgRelkind {
    Ordinary,
    Partitioned,
    Foreign,
}

/// 테이블 하나 (파티션 부모·외부 테이블 포함). 하위 파티션은 `partitions` 에 둔다
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgTable {
    pub kind: PgTableKind,
    pub name: String,
    pub relkind: PgRelkind,
    /// 컬럼 순서(attnum)
    pub columns: Vec<PgColumn>,
    /// CREATE TABLE 안의 제약과 Foreign Keys 섹션의 제약(`deferred`). 목록 순서대로 출력한다
    pub constraints: Vec<PgConstraint>,
    /// 하위 파티션 것까지 블록에 나온 순서 그대로 (td-export 는 OID 순으로 섞어 낸다)
    pub indexes: Vec<PgIndex>,
    /// `PARTITION BY` 뒤 원문 (pg_get_partkeydef)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partition_by: Option<String>,
    /// 하위 파티션 (트리 단계 → 이름 순, 하위의 하위 파티션 포함)
    pub partitions: Vec<PgPartition>,
    /// 외부 테이블의 `SERVER` 이름
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// 외부 테이블 `OPTIONS (…)` 괄호 안 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<String>,
    /// 디코딩된 코멘트
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub fidelity: Fidelity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    /// 파싱 실패 또는 왕복 불일치 때의 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_ddl: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgColumn {
    pub name: String,
    /// format_type 원문 (COLLATE 는 뺀다)
    pub r#type: String,
    /// `COLLATE` 뒤 원문 (`pg_catalog."C"`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collation: Option<String>,
    /// 컬럼 줄에 NOT NULL 이 있다. PG18 의 NOT VALID NOT NULL 은 여기가 아니라 `constraints` 의 notnull 이다
    pub not_null: bool,
    /// 원문에 `CONSTRAINT "n" NOT NULL` 이 있을 때만 그 이름 (PG18)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_null_name: Option<String>,
    /// NOT NULL 뒤 ` NO INHERIT` (PG18)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_null_no_inherit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<PgIdentity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated: Option<PgGenerated>,
    /// `DEFAULT` 뒤 원문 (pg_get_expr)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// 기본값이 Foreign Keys 섹션의 `ALTER TABLE … ALTER COLUMN … SET DEFAULT` 에서 왔다
    /// (같은 스키마 다른 테이블의 identity 시퀀스를 쓰는 기본값)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default_deferred: bool,
    /// 디코딩된 코멘트
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// 외부 테이블 컬럼 `OPTIONS (…)` 괄호 안 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fdw_options: Option<String>,
}

/// ` GENERATED ALWAYS|BY DEFAULT AS IDENTITY[ (SEQUENCE NAME … …)]`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgIdentity {
    /// ALWAYS (false 면 BY DEFAULT)
    pub always: bool,
    /// `SEQUENCE NAME` 뒤 원문 (`"s"."q"`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence_name: Option<String>,
    /// 시퀀스 이름 뒤 원문 (`START WITH … CACHE n[ CYCLE]`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<String>,
}

/// ` GENERATED ALWAYS AS ({expr}) STORED|VIRTUAL`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgGenerated {
    /// `GENERATED ALWAYS AS (` 와 짝 `)` 사이 원문
    pub expr: String,
    /// false 는 PG18 VIRTUAL
    pub stored: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgConstraintKind {
    Primary,
    Unique,
    Check,
    Exclude,
    Foreign,
    Notnull,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgConstraint {
    pub name: String,
    pub kind: PgConstraintKind,
    /// `CONSTRAINT "n" ` 뒤 원문 (pg_get_constraintdef, `NOT VALID` 포함)
    pub def: String,
    /// Foreign Keys 섹션에서 왔다 (FK, NOT VALID CHECK·NOT NULL). 출력도 그 섹션에 한다
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgIndex {
    pub name: String,
    /// `ON` 대상(자기 또는 하위 파티션)의 이름
    pub table: String,
    /// pg_get_indexdef 원문 (`;` 없음, 파티션 트리는 `ON ONLY` → `ON`)
    pub def: String,
}

/// 외부 파티션 컬럼 하나의 `OPTIONS (…)`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgColumnOptions {
    pub column: String,
    /// 괄호 안 원문
    pub options: String,
}

/// 하위 파티션. 부모 테이블 블록 안에 나오고 자기 블록이 없다
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgPartition {
    pub name: String,
    /// 바로 위 부모 이름
    pub of: String,
    /// `FOR VALUES …` 또는 `DEFAULT`
    pub bound: String,
    /// 다시 파티션된 하위 파티션의 `PARTITION BY` 뒤 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partition_by: Option<String>,
    /// 외부 파티션의 `SERVER` 이름
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// 외부 파티션 `OPTIONS (…)` 괄호 안 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<String>,
    pub column_options: Vec<PgColumnOptions>,
    /// 하위 파티션에만 있는 제약 (FK 는 `deferred`)
    pub constraints: Vec<PgConstraint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PgViewKind {
    View,
    MaterializedView,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgColumnComment {
    pub column: String,
    /// 디코딩된 코멘트
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgView {
    pub kind: PgViewKind,
    pub name: String,
    /// `WITH (…)` 괄호 안 원문 (`security_barrier=true`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<String>,
    /// 'LOCAL' | 'CASCADED' (뷰만)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_option: Option<String>,
    /// `AS\n` 뒤 pg_get_viewdef 원문 (끝 `;` 없음)
    pub body: String,
    /// MV 의 인덱스
    pub indexes: Vec<PgIndex>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub column_comments: Vec<PgColumnComment>,
    pub fidelity: Fidelity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_ddl: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgRoutineKind {
    Function,
    Procedure,
}

/// 함수·프로시저 (pg_get_functiondef)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgRoutine {
    pub kind: PgRoutineKind,
    /// `fname(identity 인자 타입, …)` — `key::routine_name`. 오버로드를 가른다
    pub name: String,
    /// 인용을 푼 함수 이름
    pub fname: String,
    /// 머리의 인자 괄호 안 원문
    pub args: String,
    /// 함수의 `RETURNS` 뒤 원문
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<String>,
    /// pg_get_functiondef 원문 (끝 공백과 `;` 없음)
    pub def: String,
    /// `/* Functions using table row types */` 섹션에서 왔다 (테이블 뒤에 만든다)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub after_tables: bool,
    pub fidelity: Fidelity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_ddl: Option<String>,
}

/// `PgSequence.kind` 의 리터럴 타입 `'sequence'`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgSequenceKind {
    Sequence,
}

/// `ALTER SEQUENCE … OWNED BY "s"."table"."column"` (같은 스키마 테이블)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgOwnedBy {
    pub table: String,
    pub column: String,
}

/// 시퀀스 `AS` 타입 (PG 는 이 셋만 받고 td-export 는 format_type 으로 이 가운데 하나를 쓴다)
pub(crate) const SEQUENCE_TYPES: [&str; 3] = ["smallint", "integer", "bigint"];

/// 시퀀스 (identity 내부 시퀀스는 빠진다). 수는 원문 글자 그대로다
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgSequence {
    pub kind: PgSequenceKind,
    pub name: String,
    /// `AS` 뒤 타입
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_type: Option<String>,
    pub start: String,
    pub increment: String,
    pub min: String,
    pub max: String,
    pub cache: String,
    pub cycle: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<PgOwnedBy>,
    pub fidelity: Fidelity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_ddl: Option<String>,
}

/// `PgType.kind` 의 리터럴 타입 `'type'`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgTypeKind {
    Type,
}

/// 사용자 타입의 갈래 (`PgType.typeKind`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgTypeVariant {
    Enum,
    Domain,
    Composite,
    Range,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgType {
    pub kind: PgTypeKind,
    pub name: String,
    pub type_kind: PgTypeVariant,
    /// enum 만: 디코딩된 라벨 (enumsortorder 순)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    /// CREATE 문 원문 (`;` 없음)
    pub def: String,
    /// 뒤따르는 문장 원문 (`ALTER DOMAIN … NOT VALID` 등, `;` 없음)
    pub extra: Vec<String>,
    pub fidelity: Fidelity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_ddl: Option<String>,
}

/// `PgExtension.kind` 의 리터럴 타입 `'extension'`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PgExtensionKind {
    Extension,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PgExtension {
    pub kind: PgExtensionKind,
    pub name: String,
    /// `WITH SCHEMA` 의 스키마
    pub schema: String,
    pub fidelity: Fidelity,
}
