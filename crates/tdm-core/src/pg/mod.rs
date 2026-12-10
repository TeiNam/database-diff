//! PostgreSQL 지원 (td-export 0.1.54+ PG `.sql`). MySQL 모듈과 따로 둔다

/// td-export 가 파일을 끝까지 썼다는 표시 (0.1.59 이하는 쓰지 않는다). 사유 글의 `concat!` 에도 쓰려고 매크로로 둔다
macro_rules! trailer_text {
    () => {
        "/* PostgreSQL database dump complete */"
    };
}

pub mod ddl;
pub mod diff;
pub mod evidence;
pub mod key;
pub mod lexer;
pub mod model;
pub mod parse;
pub mod print;

use serde_json::Value;

use crate::api::{read_arg, to_json};
use crate::diff::RenameMapping;
use crate::error::CoreError;

/// td-export PG 정의서의 2–5행 (1행은 `/* Database : … */`). 덤프 종류 판별과 파서·완전성 판정이 함께 쓴다
pub(crate) const HEADER_SETS: [&str; 4] = [
    "SET client_encoding = 'UTF8';",
    "SET standard_conforming_strings = on;",
    "SET search_path = '';",
    "SET check_function_bodies = false;",
];
/// 마지막 최상위 항목이 이 주석이면 TARGET 이 완전하다 (설계 §5)
pub(crate) const TRAILER: &str = trailer_text!();

/// WASM 경계 (api.rs `AREAS`): TS 래퍼는 packages/core/src/rust/pg.ts
pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    let arg = |i: usize| args.get(i).unwrap_or(&Value::Null);
    match name {
        "pgParseDump" => Some(
            read_arg::<String>(name, arg(0))
                .and_then(|text| to_json(name, &parse::parse_pg_dump(&text))),
        ),
        "pgPrintModel" => Some(
            read_arg::<model::PgSchemaModel>(name, arg(0))
                .and_then(|m| to_json(name, &print::print_model(&m))),
        ),
        "pgObjectKey" => Some(read_arg::<String>(name, arg(0)).and_then(|kind| {
            read_arg::<String>(name, arg(1)).map(|n| Value::String(key::object_key(&kind, &n)))
        })),
        "pgDiffSchemas" => Some(diff_call(name, arg(0), arg(1), arg(2))),
        "pgGenerateDdl" => Some(
            read_arg::<diff::PgSchemaDiff>(name, arg(0))
                .and_then(|d| to_json(name, &ddl::generate_pg_ddl(&d))),
        ),
        _ => None,
    }
}

/// renames 는 생략하거나 null 이면 []
fn diff_call(
    name: &str,
    base: &Value,
    target: &Value,
    renames: &Value,
) -> Result<Value, CoreError> {
    let base: model::PgSchemaModel = read_arg(name, base)?;
    let target: model::PgSchemaModel = read_arg(name, target)?;
    let renames: Option<Vec<RenameMapping>> = read_arg(name, renames)?;
    to_json(
        name,
        &diff::diff_pg_schemas(&base, &target, &renames.unwrap_or_default()),
    )
}
