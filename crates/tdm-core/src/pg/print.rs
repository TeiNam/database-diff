//! PG 모델 → td-export 0.1.54+ PostgreSQL 출력 글 (형식 명세 §2.3–§2.6).
//! 파서가 객체마다 원문과 바이트 비교하므로 td-export 의 문장 모양·순서를 그대로 낸다.
//! 문장은 `;` 로 끝나고, 여러 문장은 `\n` 으로 잇는다(끝 줄바꿈 없음)
use std::iter::once;

use indexmap::IndexMap;

use super::key::object_key;
// td-export 와 같은 인용 규칙: 식별자는 늘 `"…"`, 문자열은 `'…'` (안의 따옴표는 두 번)
use super::lexer::{quote_ident, quote_literal};
use super::model::*;
use crate::model::literal;

pub(crate) fn qualified(schema: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(schema), quote_ident(name))
}

/// 파싱하지 못한 객체는 원문을 그대로 낸다 (MySQL print 와 같이 parseError·rawDdl 이 둘 다 있을 때)
fn unparsed<'a>(parse_error: &Option<String>, raw_ddl: &'a Option<String>) -> Option<&'a str> {
    parse_error.as_deref().filter(|e| !e.is_empty())?;
    raw_ddl.as_deref().filter(|raw| !raw.is_empty())
}

/// 있는 조각만 그대로 잇는다
fn concat<const N: usize>(parts: [Option<String>; N]) -> String {
    parts.into_iter().flatten().collect()
}

/// 외부 테이블·외부 파티션의 ` SERVER "srv"[ OPTIONS (…)]`
fn server_clause(server: &Option<String>, options: &Option<String>) -> String {
    let Some(server) = server else {
        return String::new();
    };
    let options = options.as_ref().map(|o| format!(" OPTIONS ({o})"));
    concat([Some(format!(" SERVER {}", quote_ident(server))), options])
}

fn partition_clause(partition_by: &Option<String>) -> String {
    concat([partition_by
        .as_ref()
        .map(|key| format!(" PARTITION BY {key}"))])
}

fn constraint_clause(c: &PgConstraint) -> String {
    format!("CONSTRAINT {} {}", quote_ident(&c.name), c.def)
}

fn add_constraint(target: &str, c: &PgConstraint) -> String {
    format!("ALTER TABLE {target} ADD {};", constraint_clause(c))
}

fn column_options(target: &str, column: &str, options: &str) -> String {
    format!(
        "ALTER FOREIGN TABLE {target} ALTER COLUMN {} OPTIONS ({options});",
        quote_ident(column)
    )
}

fn index_statement(index: &PgIndex) -> String {
    format!("{};", index.def)
}

/// `COMMENT ON {object} {target} IS '…';` 와 컬럼 코멘트들 (릴레이션 코멘트 → 컬럼 순)
fn comment_statements<'a>(
    object: &str,
    target: &str,
    comment: Option<&str>,
    columns: impl Iterator<Item = (&'a str, &'a str)>,
) -> Vec<String> {
    let relation =
        comment.map(|text| format!("COMMENT ON {object} {target} IS {};", quote_literal(text)));
    let columns = columns.map(|(column, text)| {
        format!(
            "COMMENT ON COLUMN {target}.{} IS {};",
            quote_ident(column),
            quote_literal(text)
        )
    });
    relation.into_iter().chain(columns).collect()
}

/// 컬럼 줄: 타입 → COLLATE → NOT NULL → identity → 생성식|DEFAULT (td-export 순서, pg_dump 와 반대)
pub(crate) fn column_line(c: &PgColumn) -> String {
    let not_null = c.not_null.then(|| {
        let name = c
            .not_null_name
            .as_ref()
            .map(|n| format!(" CONSTRAINT {}", quote_ident(n)));
        let no_inherit = c.not_null_no_inherit.then(|| " NO INHERIT".to_owned());
        concat([name, Some(" NOT NULL".to_owned()), no_inherit])
    });
    let tail = match (&c.generated, &c.default) {
        (Some(g), _) => {
            let storage = if g.stored { "STORED" } else { "VIRTUAL" };
            Some(format!(" GENERATED ALWAYS AS ({}) {storage}", g.expr))
        }
        // Foreign Keys 섹션의 SET DEFAULT 로 낸다
        (None, Some(_)) if c.default_deferred => None,
        (None, default) => default.as_ref().map(|d| format!(" DEFAULT {d}")),
    };
    concat([
        Some(format!("    {} {}", quote_ident(&c.name), c.r#type)),
        c.collation
            .as_ref()
            .map(|collation| format!(" COLLATE {collation}")),
        not_null,
        c.identity.as_ref().map(identity_clause),
        tail,
    ])
}

pub(crate) fn identity_clause(id: &PgIdentity) -> String {
    let kind = if id.always { "ALWAYS" } else { "BY DEFAULT" };
    let sequence = match (&id.sequence_name, &id.options) {
        (Some(name), Some(options)) => format!(" (SEQUENCE NAME {name} {options})"),
        (Some(name), None) => format!(" (SEQUENCE NAME {name})"),
        (None, Some(options)) => format!(" ({options})"),
        (None, None) => String::new(),
    };
    format!(" GENERATED {kind} AS IDENTITY{sequence}")
}

/// `CREATE [FOREIGN ]TABLE … (\n    항목,\n    …\n)[ PARTITION BY …][ SERVER …];` — 항목은 컬럼 → 인라인 제약
fn create_table(target: &str, t: &PgTable) -> String {
    let keyword = match t.relkind {
        PgRelkind::Foreign => "CREATE FOREIGN TABLE",
        PgRelkind::Ordinary | PgRelkind::Partitioned => "CREATE TABLE",
    };
    let entries: Vec<String> = (t.columns.iter().map(column_line))
        .chain(
            (t.constraints.iter().filter(|c| !c.deferred))
                .map(|c| format!("    {}", constraint_clause(c))),
        )
        .collect();
    format!(
        "{keyword} {target} (\n{}\n){}{};",
        entries.join(",\n"),
        partition_clause(&t.partition_by),
        server_clause(&t.server, &t.options)
    )
}

/// 하위 파티션 하나: PARTITION OF → 외부 컬럼 옵션 → 자체 제약(FK 빼고) → 코멘트 (partition.rs)
pub(crate) fn partition_statements(schema: &str, p: &PgPartition) -> Vec<String> {
    let target = qualified(schema, &p.name);
    let (keyword, object) = match p.server {
        Some(_) => ("CREATE FOREIGN TABLE", "FOREIGN TABLE"),
        None => ("CREATE TABLE", "TABLE"),
    };
    let create = format!(
        "{keyword} {target} PARTITION OF {} {}{}{};",
        qualified(schema, &p.of),
        p.bound,
        partition_clause(&p.partition_by),
        server_clause(&p.server, &p.options)
    );
    once(create)
        .chain((p.column_options.iter()).map(|o| column_options(&target, &o.column, &o.options)))
        .chain((p.constraints.iter().filter(|c| !c.deferred)).map(|c| add_constraint(&target, c)))
        .chain(comment_statements(
            object,
            &target,
            p.comment.as_deref(),
            std::iter::empty(),
        ))
        .collect()
}

/// 이 테이블 컬럼이 소유한 시퀀스의 `ALTER SEQUENCE … OWNED BY …;` (컬럼 순)
fn owned_by(schema: &str, target: &str, t: &PgTable, sequences: &[PgSequence]) -> Vec<String> {
    let owns = |s: &PgSequence, column: &str| {
        (s.owned_by.as_ref()).is_some_and(|o| o.table == t.name && o.column == column)
    };
    (t.columns.iter())
        .flat_map(|c| {
            (sequences.iter().filter(move |s| owns(s, &c.name))).map(move |s| {
                format!(
                    "ALTER SEQUENCE {} OWNED BY {target}.{};",
                    qualified(schema, &s.name),
                    quote_ident(&c.name)
                )
            })
        })
        .collect()
}

/// Foreign Keys 섹션 문장: 미룬 기본값(컬럼 순) → 미룬 제약(목록 순) → 하위 파티션 FK
fn deferred_statements(schema: &str, target: &str, t: &PgTable) -> Vec<String> {
    let defaults = (t.columns.iter().filter(|c| c.default_deferred)).filter_map(|c| {
        let default = c.default.as_ref()?;
        let column = quote_ident(&c.name);
        Some(format!(
            "ALTER TABLE {target} ALTER COLUMN {column} SET DEFAULT {default};"
        ))
    });
    let constraints =
        (t.constraints.iter().filter(|c| c.deferred)).map(|c| add_constraint(target, c));
    let partitions = t.partitions.iter().flat_map(|p| {
        let child = qualified(schema, &p.name);
        (p.constraints.iter().filter(|c| c.deferred)).map(move |c| add_constraint(&child, c))
    });
    defaults.chain(constraints).chain(partitions).collect()
}

/// 테이블 블록 (`/* Table : x */` 줄과 끝 빈 줄 없이)과 그 테이블의 Foreign Keys 섹션 문장들.
/// 블록 순서: CREATE → 외부 컬럼 옵션 → 하위 파티션 → 인덱스 → OWNED BY → 코멘트 (ddl.rs fetch_table_ddl).
/// td-export 는 일반 테이블의 인덱스를 CREATE 바로 뒤에 쓰지만, 외부 테이블은 인덱스가 없고
/// 파티션 테이블은 외부 테이블일 수 없어 이 순서와 같다
pub fn print_table_blocks(
    schema: &str,
    t: &PgTable,
    sequences: &[PgSequence],
) -> (String, Vec<String>) {
    if let Some(raw) = unparsed(&t.parse_error, &t.raw_ddl) {
        return (raw.to_owned(), Vec::new());
    }
    let (block, deferred) = table_statements(schema, t, sequences);
    (block.join("\n"), deferred)
}

/// `print_table_blocks` 의 문장들 (각각 `;`, 원문 여부는 보지 않는다). DDL 은 이 목록을 그대로 문장으로 쓴다 —
/// 모델 글에 끼운 여분의 문장은 한 문장 안에 남아 안전 검사가 잡는다
pub(crate) fn table_statements(
    schema: &str,
    t: &PgTable,
    sequences: &[PgSequence],
) -> (Vec<String>, Vec<String>) {
    let target = qualified(schema, &t.name);
    let object = match t.relkind {
        PgRelkind::Foreign => "FOREIGN TABLE",
        PgRelkind::Ordinary | PgRelkind::Partitioned => "TABLE",
    };
    let fdw = (t.columns.iter())
        .filter_map(|c| Some(column_options(&target, &c.name, c.fdw_options.as_ref()?)));
    let column_comments =
        (t.columns.iter()).filter_map(|c| Some((c.name.as_str(), c.comment.as_deref()?)));
    let block: Vec<String> = once(create_table(&target, t))
        .chain(fdw)
        .chain(
            t.partitions
                .iter()
                .flat_map(|p| partition_statements(schema, p)),
        )
        .chain(t.indexes.iter().map(index_statement))
        .chain(owned_by(schema, &target, t, sequences))
        .chain(comment_statements(
            object,
            &target,
            t.comment.as_deref(),
            column_comments,
        ))
        .collect();
    (block, deferred_statements(schema, &target, t))
}

/// `CREATE [MATERIALIZED ]VIEW …[ WITH (…)] AS\n{body}[\nWITH … CHECK OPTION|\nWITH NO DATA];` → 인덱스 → 코멘트
pub fn print_view(schema: &str, v: &PgView) -> String {
    if let Some(raw) = unparsed(&v.parse_error, &v.raw_ddl) {
        return raw.to_owned();
    }
    view_statements(schema, v).join("\n")
}

/// `print_view` 의 문장들 (각각 `;`, 원문 여부는 보지 않는다)
pub(crate) fn view_statements(schema: &str, v: &PgView) -> Vec<String> {
    let target = qualified(schema, &v.name);
    let (object, no_data) = match v.kind {
        PgViewKind::View => ("VIEW", None),
        PgViewKind::MaterializedView => ("MATERIALIZED VIEW", Some("\nWITH NO DATA".to_owned())),
    };
    let create = concat([
        Some(format!("CREATE {object} {target}")),
        v.options.as_ref().map(|o| format!(" WITH ({o})")),
        Some(format!(" AS\n{}", v.body)),
        v.check_option
            .as_ref()
            .map(|c| format!("\nWITH {c} CHECK OPTION")),
        no_data,
        Some(";".to_owned()),
    ]);
    let column_comments =
        (v.column_comments.iter()).map(|c| (c.column.as_str(), c.comment.as_str()));
    once(create)
        .chain(v.indexes.iter().map(index_statement))
        .chain(comment_statements(
            object,
            &target,
            v.comment.as_deref(),
            column_comments,
        ))
        .collect()
}

/// pg_get_functiondef 원문 + `;`
pub fn print_routine(r: &PgRoutine) -> String {
    match unparsed(&r.parse_error, &r.raw_ddl) {
        Some(raw) => raw.to_owned(),
        None => format!("{};", r.def),
    }
}

pub fn print_sequence(schema: &str, s: &PgSequence) -> String {
    if let Some(raw) = unparsed(&s.parse_error, &s.raw_ddl) {
        return raw.to_owned();
    }
    let data_type = s
        .data_type
        .as_ref()
        .map(|t| format!(" AS {t}"))
        .unwrap_or_default();
    let cycle = if s.cycle { " CYCLE" } else { "" };
    format!(
        "CREATE SEQUENCE {}{data_type} START WITH {} INCREMENT BY {} MINVALUE {} MAXVALUE {} CACHE {}{cycle};",
        qualified(schema, &s.name),
        s.start,
        s.increment,
        s.min,
        s.max,
        s.cache
    )
}

/// CREATE 원문 + 뒤따르는 문장들, 각각 `;`
pub fn print_type(t: &PgType) -> String {
    if let Some(raw) = unparsed(&t.parse_error, &t.raw_ddl) {
        return raw.to_owned();
    }
    type_statements(t).join("\n")
}

/// `print_type` 의 문장들 (각각 `;`, 원문 여부는 보지 않는다)
pub(crate) fn type_statements(t: &PgType) -> Vec<String> {
    once(&t.def)
        .chain(&t.extra)
        .map(|statement| format!("{statement};"))
        .collect()
}

/// `CREATE EXTENSION` 문장 하나. 앞의 `CREATE SCHEMA IF NOT EXISTS "{schema}";`(확장 스키마가 파일
/// 스키마·public·pg_* 가 아닐 때 td-export 가 따로 내는 문장)는 내지 않는다
pub fn print_extension(e: &PgExtension) -> String {
    format!(
        "CREATE EXTENSION IF NOT EXISTS {} WITH SCHEMA {} CASCADE;",
        quote_ident(&e.name),
        quote_ident(&e.schema)
    )
}

/// 테이블 블록 + Foreign Keys 문장들 (파서가 테이블 원문과 견주는 글)
pub fn print_table(schema: &str, t: &PgTable, sequences: &[PgSequence]) -> String {
    let (block, deferred) = print_table_blocks(schema, t, sequences);
    once(block).chain(deferred).collect::<Vec<_>>().join("\n")
}

/// kind·name(대소문자 그대로)이 같은 객체의 글. kind 는 `object_key` 와 같은 객체 자신의 kind 글자
pub fn print_object(model: &PgSchemaModel, kind: &str, name: &str) -> Option<String> {
    let schema = model.name.as_str();
    match kind {
        "table" => (model.tables.iter().find(|t| t.name == name))
            .map(|t| print_table(schema, t, &model.sequences)),
        "view" | "materialized_view" => (model.views.iter())
            .find(|v| v.name == name && literal(&v.kind) == kind)
            .map(|v| print_view(schema, v)),
        "function" | "procedure" => (model.routines.iter())
            .find(|r| r.name == name && literal(&r.kind) == kind)
            .map(print_routine),
        "sequence" => {
            (model.sequences.iter().find(|s| s.name == name)).map(|s| print_sequence(schema, s))
        }
        "type" => model.types.iter().find(|t| t.name == name).map(print_type),
        "extension" => (model.extensions.iter().find(|e| e.name == name)).map(print_extension),
        _ => None,
    }
}

/// 객체 자신의 kind 글자(serde 이름)로 만든 키
fn key<K: serde::Serialize>(kind: &K, name: &str) -> String {
    object_key(&literal(kind), name)
}

/// `object_key(kind, name)` → 글. 확장 → 시퀀스 → 타입 → 함수 → 테이블 → 뷰 순
pub fn print_model(model: &PgSchemaModel) -> IndexMap<String, String> {
    let schema = model.name.as_str();
    let extensions = (model.extensions.iter()).map(|e| (key(&e.kind, &e.name), print_extension(e)));
    let sequences =
        (model.sequences.iter()).map(|s| (key(&s.kind, &s.name), print_sequence(schema, s)));
    let types = (model.types.iter()).map(|t| (key(&t.kind, &t.name), print_type(t)));
    let routines = (model.routines.iter()).map(|r| (key(&r.kind, &r.name), print_routine(r)));
    let tables = (model.tables.iter()).map(|t| {
        (
            key(&t.kind, &t.name),
            print_table(schema, t, &model.sequences),
        )
    });
    let views = (model.views.iter()).map(|v| (key(&v.kind, &v.name), print_view(schema, v)));
    extensions
        .chain(sequences)
        .chain(types)
        .chain(routines)
        .chain(tables)
        .chain(views)
        .collect()
}

#[cfg(test)]
mod tests;
