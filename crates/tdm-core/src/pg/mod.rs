//! PostgreSQL 지원 (td-export 0.1.54+ PG `.sql`). MySQL 모듈과 따로 둔다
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
