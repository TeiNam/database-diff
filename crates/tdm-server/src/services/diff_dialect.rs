//! diff 의 dialect 갈래: core 가 읽은 버전 모델과 diff 결과 (MySQL·PostgreSQL). diff_service 는 이 두 enum 으로 계산 순서를 함께 쓴다
use axum::http::StatusCode;
use serde_json::Value;
use tdm_core::ddl::{Statement, generate_ddl};
use tdm_core::diff::{Change, Op, RenameMapping, SchemaDiff, diff_schemas};
use tdm_core::model::SchemaModel;
use tdm_core::pg::ddl::generate_pg_ddl;
use tdm_core::pg::diff::{PgSchemaDiff, diff_pg_schemas};
use tdm_core::pg::model::PgSchemaModel;
use tdm_core::rename_check::IgnoredRename;

use crate::app::ApiError;
use crate::errors::AppError;

pub const CROSS_DIALECT: &str = "MySQL 버전과 PostgreSQL 버전은 비교할 수 없습니다";

/// core 가 읽은 버전 모델
#[derive(Debug, Clone)]
pub enum CoreModel {
    Mysql(SchemaModel),
    Postgresql(PgSchemaModel),
}

/// diff 결과
#[derive(Debug, Clone)]
pub enum AnyDiff {
    Mysql(SchemaDiff),
    Postgresql(PgSchemaDiff),
}

/// rename 키를 뽑는 데 보는 테이블 변경 (MySQL·PG 테이블 diff 의 공통 필드)
pub struct TableRenames<'a> {
    pub op: Op,
    pub name: &'a str,
    pub old_name: Option<&'a str>,
    /// rename 된 컬럼 (옛 이름, 새 이름)
    pub columns: Vec<(&'a str, &'a str)>,
    pub indexes: Vec<(&'a str, &'a str)>,
}

/// rename op 의 (옛 이름, 새 이름). core 는 rename 에 늘 oldName 을 채운다 (TS `oldName!`)
fn renamed<T>(changes: &[Change<T>]) -> Vec<(&str, &str)> {
    (changes.iter())
        .filter(|c| c.op == Op::Rename)
        .map(|c| (c.old_name.as_deref().unwrap_or_default(), c.name.as_str()))
        .collect()
}

impl AnyDiff {
    /// 두 버전의 diff. dialect 가 다른 쌍은 ref_for 가 먼저 400 으로 막는다
    pub fn of(
        base: &CoreModel,
        target: &CoreModel,
        renames: &[RenameMapping],
    ) -> Result<Self, ApiError> {
        match (base, target) {
            (CoreModel::Mysql(b), CoreModel::Mysql(t)) => {
                Ok(Self::Mysql(diff_schemas(b, t, renames)))
            }
            (CoreModel::Postgresql(b), CoreModel::Postgresql(t)) => {
                Ok(Self::Postgresql(diff_pg_schemas(b, t, renames)))
            }
            (CoreModel::Mysql(_), CoreModel::Postgresql(_))
            | (CoreModel::Postgresql(_), CoreModel::Mysql(_)) => {
                Err(AppError::new(StatusCode::BAD_REQUEST, CROSS_DIALECT).into())
            }
        }
    }

    /// 응답 JSON 은 안의 diff 그대로다 (MySQL 응답이 바뀌지 않는다, PG 는 `dialect` 를 싣는다)
    pub fn to_json(&self) -> serde_json::Result<Value> {
        match self {
            Self::Mysql(d) => serde_json::to_value(d),
            Self::Postgresql(d) => serde_json::to_value(d),
        }
    }

    /// BASE 를 TARGET 으로 바꾸는 문장 (가드 전)
    pub fn statements(&self) -> Result<Vec<Statement>, ApiError> {
        match self {
            Self::Mysql(d) => Ok(generate_ddl(d)?),
            Self::Postgresql(d) => Ok(generate_pg_ddl(d)),
        }
    }

    /// partial 출처(MD)가 낀 비교 — PG 는 SQL 만 받으므로 늘 false
    pub fn partial(&self) -> bool {
        match self {
            Self::Mysql(d) => d.partial,
            Self::Postgresql(_) => false,
        }
    }

    pub fn ignored_renames(&self) -> &[IgnoredRename] {
        match self {
            Self::Mysql(d) => &d.ignored_renames,
            Self::Postgresql(d) => &d.ignored_renames,
        }
    }

    pub fn table_renames(&self) -> Vec<TableRenames<'_>> {
        match self {
            Self::Mysql(d) => (d.tables.iter())
                .map(|t| TableRenames {
                    op: t.op,
                    name: &t.name,
                    old_name: t.old_name.as_deref(),
                    columns: renamed(&t.columns),
                    indexes: renamed(&t.indexes),
                })
                .collect(),
            Self::Postgresql(d) => (d.tables.iter())
                .map(|t| TableRenames {
                    op: t.op,
                    name: &t.name,
                    old_name: t.old_name.as_deref(),
                    columns: renamed(&t.columns),
                    indexes: renamed(&t.indexes),
                })
                .collect(),
        }
    }
}
