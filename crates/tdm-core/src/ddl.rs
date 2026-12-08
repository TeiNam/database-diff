//! ddl.ts: SchemaDiff → BASE 를 TARGET 으로 바꾸는 DDL 문장 타입
use serde::{Deserialize, Serialize};

use crate::ddl_alter::StatementBody;
use crate::diff::Op;

/// `Statement.kind` (`'table' | 'view' | RoutineKind`). card-bundle.ts 의 `Kind` 도 이 타입이다
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Table,
    View,
    Function,
    Procedure,
}

/// `StatementBody` 를 펼친 문장 (TS 의 `interface Statement extends StatementBody`)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Statement {
    pub object: String,
    pub kind: Kind,
    pub op: Op,
    #[serde(flatten)]
    pub body: StatementBody,
    /// 한 문장이 여러 테이블을 함께 다룰 때 그 테이블들의 TARGET 이름 (object 포함)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related: Option<Vec<String>>,
    /// 함께 실행해야 하는 묶음의 테이블들 (TARGET 이름, object 포함)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depends: Option<Vec<String>>,
    /// 이 문장이 해제하는 FK 가 참조하는 같은 스키마 테이블 (TARGET 이름)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fk_drops: Option<Vec<String>>,
    /// 이 문장이 추가하는 FK 가 참조하는 같은 스키마 테이블 (TARGET 이름)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fk_adds: Option<Vec<String>>,
    /// 이 테이블 rename 이 비우는 BASE 이름
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frees: Option<Vec<String>>,
    /// 뷰 생성 문장의 본문이 FROM/JOIN 으로 읽는 테이블·뷰
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<String>>,
    /// 뷰 생성 문장의 본문이 호출하는 함수 이름
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<Vec<String>>,
    /// 이 테이블을 참조하는 다른 테이블 FK 의 컬럼·키를 건드리지 않음
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keeps_incoming_fks: Option<bool>,
    /// TARGET 이 완전한 덤프라는 증거가 없어 수동 확인으로 돌린 부재 기반 파괴 문장
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence_hold: Option<bool>,
    /// 예전 파서로 저장된 모델이 낀 diff 라 수동 확인으로 돌린 실행 문장 (holdAllStatements)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_hold: Option<bool>,
}
