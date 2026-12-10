//! ddl.ts: SchemaDiff → BASE 를 TARGET 으로 바꾸는 DDL. 순서는 FK·뷰 의존성 때문에 고정 (스펙 4.6)
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexSet;
use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{read_arg, to_json};
use crate::auto_name::renamed_fk_names;
use crate::card_bundle::{incoming_fk_safe_tables, object_statements, object_statements_many_call};
use crate::comment_text::comment_line;
use crate::ddl_alter::{
    StatementBody, alter, alter_statements, inherit_collation, manual_body, manual_note, sql_body,
};
use crate::ddl_guard::guard_statements;
use crate::diff::{Change, Op, SchemaDiff, TableDiff, ViewDiff, has_text, local_schemas};
use crate::error::CoreError;
use crate::fk_retype::{RETYPED_FIELD, retype_groups};
use crate::js::regex;
use crate::lexer::{
    References, TokenType, object_references, quote_ident as q, quote_string, tokenize,
};
use crate::model::{Fidelity, ForeignKey, IndexKind, Routine, RoutineKind, Table};
use crate::partial_fill::{
    column_note, fill_column, fill_index, generated_reason, has_unknown_generated, index_note,
    printable, table_note,
};
use crate::print::{print_foreign_key, print_routine, print_table, print_view};
use crate::table_rename::{rename_groups, rename_table_sql};

/// `Statement.kind` (`'table' | 'view' | RoutineKind`, PG 는 `materialized_view`·`sequence`·`type`·`extension` 도).
/// card-bundle.ts 의 `Kind` 도 이 타입이다
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Table,
    View,
    Function,
    Procedure,
    MaterializedView,
    Sequence,
    Type,
    Extension,
}

impl Kind {
    /// TS 표기 ('table' 등)
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Table => "table",
            Kind::View => "view",
            Kind::Function => "function",
            Kind::Procedure => "procedure",
            Kind::MaterializedView => "materialized_view",
            Kind::Sequence => "sequence",
            Kind::Type => "type",
            Kind::Extension => "extension",
        }
    }
}

impl From<RoutineKind> for Kind {
    fn from(kind: RoutineKind) -> Self {
        match kind {
            RoutineKind::Function => Kind::Function,
            RoutineKind::Procedure => Kind::Procedure,
        }
    }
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

impl Statement {
    pub fn new(object: &str, kind: Kind, op: Op, body: StatementBody) -> Self {
        Self {
            object: object.to_owned(),
            kind,
            op,
            body,
            related: None,
            depends: None,
            fk_drops: None,
            fk_adds: None,
            frees: None,
            reads: None,
            calls: None,
            keeps_incoming_fks: None,
            evidence_hold: None,
            stale_hold: None,
        }
    }

    /// 문장이 다루는 모든 이름 (TS `st.related ?? [st.object]`)
    pub fn names(&self) -> &[String] {
        self.related
            .as_deref()
            .unwrap_or(std::slice::from_ref(&self.object))
    }
}

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    let arg = |i: usize| args.get(i).unwrap_or(&Value::Null);
    match name {
        "generateDdl" => Some(generate_ddl_call(name, arg(0))),
        "renderDdl" => Some(render_ddl_call(name, arg(0), arg(1))),
        "statementHeader" => Some(
            read_arg::<HeaderArg>(name, arg(0))
                .map(|h| Value::String(statement_header(h.op, h.kind, &h.object))),
        ),
        "statementText" => {
            Some(read_arg::<StatementBody>(name, arg(0)).map(|s| Value::String(statement_text(&s))))
        }
        "objectStatements" => Some(object_statements_call(name, arg(0), arg(1), arg(2))),
        "objectStatementsMany" => Some(object_statements_many_call(name, arg(0), arg(1))),
        _ => None,
    }
}

/// statementHeader 의 인자 (`Pick<Statement, 'op' | 'kind' | 'object'>` — 다른 키는 읽지 않는다)
#[derive(Deserialize)]
struct HeaderArg {
    op: Op,
    kind: Kind,
    object: String,
}

fn generate_ddl_call(name: &str, diff: &Value) -> Result<Value, CoreError> {
    let diff: SchemaDiff = read_arg(name, diff)?;
    to_json(name, &generate_ddl(&diff)?)
}

/// partial 은 생략하거나 null 이면 TS 기본값 false
fn render_ddl_call(name: &str, stmts: &Value, partial: &Value) -> Result<Value, CoreError> {
    let stmts: Vec<Statement> = read_arg(name, stmts)?;
    let partial: Option<bool> = read_arg(name, partial)?;
    Ok(Value::String(render_ddl(&stmts, partial.unwrap_or(false))))
}

fn object_statements_call(
    name: &str,
    stmts: &Value,
    kind: &Value,
    object: &Value,
) -> Result<Value, CoreError> {
    let stmts: Vec<Statement> = read_arg(name, stmts)?;
    let kind: Kind = read_arg(name, kind)?;
    let object: String = read_arg(name, object)?;
    to_json(name, &object_statements(&stmts, kind, &object))
}

fn mark(op: Op) -> &'static str {
    match op {
        Op::Add => "+",
        Op::Drop => "-",
        Op::Modify => "~",
        Op::Rename => ">",
    }
}

const DEFINER_NOTE: &str = "DEFINER 없이 생성합니다 — 실행한 사용자가 DEFINER 가 됩니다";
const PIN_NOTE: &str = "RENAME INDEX x TO x: FK 를 다시 추가할 때 FK 가 만든 인덱스 이름이 FK 이름으로 바뀌지 않도록 고정합니다";
const RETYPE_NOTE: &str = "FK 컬럼(또는 참조 컬럼)의 타입·문자셋·콜레이션이 바뀌어 FK 를 먼저 삭제하고 마지막에 다시 추가합니다 (error 3780)";
const PARTIAL_NOTE: &str = "-- [MD 기반] 일부 속성(Normal 인덱스 종류, 기본값, 생성 컬럼, 문자셋·콜레이션, CHECK, 파티션)은 비교하지 않았습니다";
const PARTIAL_CHECK_NOTE: &str = "-- [MD 기반] MD 출처는 CHECK 를 알 수 없어, 실제 DB 에 CHECK 가 있으면 그 컬럼의 RENAME·CHANGE COLUMN 이 오류 3959 로 실패할 수 있습니다";

/// 판정 8: 파티션 식 토큰을 읽지 못하면(손으로 만든 식) TS 처럼 LexError 를 그대로 올린다
pub fn generate_ddl(diff: &SchemaDiff) -> Result<Vec<Statement>, CoreError> {
    let altered: Vec<&TableDiff> = diff
        .tables
        .iter()
        .filter(|d| matches!(d.op, Op::Modify | Op::Rename))
        .collect();
    let refs = FkRefs::new(diff);
    let mut out = fk_drop_statements(&altered, &refs);
    out.extend(drop_statements(diff, &refs));
    out.extend(rename_statements(diff));
    // 4. 테이블 생성 (FK 는 8단계에서). to 가 없는 diff 는 정의역 밖이다 (TS `d.to!` 는 TypeError)
    for d in diff.tables.iter().filter(|d| d.op == Op::Add) {
        if let Some(to) = &d.to {
            out.push(Statement::new(&d.name, Kind::Table, d.op, create_table(to)));
        }
    }
    // 5·6. 테이블 변경, 파티션
    for d in &altered {
        let table = |body| Statement::new(&d.name, Kind::Table, d.op, body);
        out.extend(alter_statements(d)?.into_iter().map(table));
    }
    // 7. 테이블 삭제
    for d in diff.tables.iter().filter(|d| d.op == Op::Drop) {
        let body = sql_body(format!("DROP TABLE {}", q(&d.name)), vec![]);
        out.push(Statement::new(&d.name, Kind::Table, d.op, body));
    }
    out.extend(fk_add_statements(diff, &refs));
    // 8-b. 루틴 생성 (뷰가 함수를 부를 수 있어 뷰보다 먼저)
    for r in diff.routines.iter().filter(|r| r.op != Op::Drop) {
        if let Some(to) = &r.to {
            let body = create_routine(to);
            out.push(Statement::new(&r.name, r.kind.into(), r.op, body));
        }
    }
    out.extend(view_statements(diff));
    let guarded = guard_statements(with_depends(out, diff), diff)?;
    Ok(guarded.into_iter().map(with_nbe_note).collect())
}

/// FK 가 참조하는 같은 스키마 테이블 (TARGET 이름). BASE FK 는 rename 된 테이블을 새 이름으로 옮긴다
struct FkRefs<'a> {
    /// TS `new Map(…oldName → name)`: 빈 옛 이름은 옮긴 이름으로 보지 않는다. 옛 이름이 겹치면 뒤의 것이 남는다
    target_name: HashMap<&'a str, &'a str>,
}

impl<'a> FkRefs<'a> {
    fn new(diff: &'a SchemaDiff) -> Self {
        let target_name = diff
            .tables
            .iter()
            .filter_map(|d| {
                let old = d.old_name.as_deref().filter(|o| !o.is_empty())?;
                Some((old, d.name.as_str()))
            })
            .collect();
        Self { target_name }
    }

    /// 처음 나온 순서대로 겹친 이름을 뺀다 (TS `[...new Set(…)]`)
    fn of(&self, fks: &[&ForeignKey], base: bool) -> Vec<String> {
        let names: IndexSet<&str> = fks
            .iter()
            .filter(|f| f.ref_schema.is_none())
            .map(|f| match self.target_name.get(f.ref_table.as_str()) {
                Some(target) if base => target,
                _ => f.ref_table.as_str(),
            })
            .collect();
        names.into_iter().map(str::to_owned).collect()
    }
}

/// 1. FK 삭제 (rename 전 테이블·FK 이름 사용)
fn fk_drop_statements(altered: &[&TableDiff], refs: &FkRefs) -> Vec<Statement> {
    let mut out = vec![];
    for d in altered {
        let drops: Vec<&Change<ForeignKey>> = d
            .foreign_keys
            .iter()
            .filter(|f| matches!(f.op, Op::Drop | Op::Modify))
            .collect();
        if drops.is_empty() {
            continue;
        }
        let pinned = pinned_indexes(d, &drops);
        let drop_clauses = drops
            .iter()
            .map(|f| format!("DROP FOREIGN KEY {}", q(&base_fk_name(d, &f.name))));
        let pin_clauses = pinned
            .iter()
            .map(|n| format!("RENAME INDEX {} TO {}", q(n), q(n)));
        let clauses: Vec<String> = drop_clauses.chain(pin_clauses).collect();
        let is_retyped = drops
            .iter()
            .any(|f| f.fields.iter().any(|x| x == RETYPED_FIELD));
        let notes = [
            (!pinned.is_empty()).then_some(PIN_NOTE),
            is_retyped.then_some(RETYPE_NOTE),
        ];
        let notes = notes.into_iter().flatten().map(str::to_owned).collect();
        let from: Vec<&ForeignKey> = drops.iter().filter_map(|f| f.from.as_ref()).collect();
        let body = sql_body(
            alter(d.old_name.as_deref().unwrap_or(&d.name), &clauses),
            notes,
        );
        out.push(Statement {
            fk_drops: Some(refs.of(&from, true)),
            ..Statement::new(&d.name, Kind::Table, d.op, body)
        });
    }
    out
}

/// 1-b. 삭제될 테이블의 FK 도 먼저 제거 (부모/자식 DROP 순서 무관하게, error 3730 방지),
/// 2. 뷰 삭제, 루틴 삭제(변경은 삭제 후 8-b 에서 다시 만든다)
fn drop_statements(diff: &SchemaDiff, refs: &FkRefs) -> Vec<Statement> {
    let mut out = vec![];
    for d in diff.tables.iter().filter(|d| d.op == Op::Drop) {
        let fks: Vec<&ForeignKey> = d.from.iter().flat_map(|t| &t.foreign_keys).collect();
        if fks.is_empty() {
            continue;
        }
        let clauses: Vec<String> = fks
            .iter()
            .map(|f| format!("DROP FOREIGN KEY {}", q(&f.name)))
            .collect();
        let body = sql_body(alter(&d.name, &clauses), vec![]);
        out.push(Statement {
            fk_drops: Some(refs.of(&fks, true)),
            ..Statement::new(&d.name, Kind::Table, d.op, body)
        });
    }
    for v in diff.views.iter().filter(|v| v.op == Op::Drop) {
        let body = sql_body(format!("DROP VIEW {}", q(&v.name)), vec![]);
        out.push(Statement::new(&v.name, Kind::View, v.op, body));
    }
    for r in diff.routines.iter().filter(|r| r.op != Op::Add) {
        // drop 은 BASE 정의의 이름이다 (from 이 없으면 정의역 밖이라 diff 의 이름을 쓴다)
        let name = match (&r.op, &r.from) {
            (Op::Drop, Some(from)) => from.name.as_str(),
            _ => r.name.as_str(),
        };
        let keyword = Kind::from(r.kind).as_str().to_uppercase();
        let drop = format!("DROP {keyword} IF EXISTS {}", q(name));
        // TARGET 을 파싱하지 못하면 다시 만들 수 없으므로 삭제도 실행하지 않는다
        let unparsed =
            r.op == Op::Modify && r.to.as_ref().is_some_and(|t| has_text(&t.parse_error));
        let body = if unparsed {
            let reason = format!(
                "{name}: 바뀐 루틴을 파싱할 수 없어 삭제·재생성하지 않습니다. 원문을 확인하세요"
            );
            manual_body(&reason, &drop, vec![])
        } else {
            sql_body(drop, vec![])
        };
        out.push(Statement::new(&r.name, r.kind.into(), r.op, body));
    }
    out
}

/// 3. 테이블 rename (이름이 얽힌 rename 은 한 문장으로 묶는다)
fn rename_statements(diff: &SchemaDiff) -> Vec<Statement> {
    // 변경 없는 테이블·뷰 이름도 임시 이름 후보에서 뺀다 (RENAME 실패 1050 방지)
    let table_names = diff
        .tables
        .iter()
        .flat_map(|d| [&d.name, d.old_name.as_ref().unwrap_or(&d.name)]);
    let taken: HashSet<String> = diff
        .object_names
        .iter()
        .chain(table_names)
        .cloned()
        .collect();
    let mut out = vec![];
    for g in rename_groups(&diff.tables, &taken) {
        let Some(first) = g.tables.first() else {
            continue;
        };
        let olds = g
            .tables
            .iter()
            .map(|d| d.old_name.as_deref().unwrap_or_default());
        let frees: Vec<String> = olds
            .filter(|n| !g.tables.iter().any(|d| d.name == *n))
            .map(str::to_owned)
            .collect();
        let sql = rename_table_sql(&g.clauses);
        // 순수 테이블 rename 은 MySQL 이 들어오는 FK 의 참조를 새 이름으로 옮긴다 — 카드에 자식 FK 해제가 필요 없다 (15회차 2, 8.4 실측).
        // 얽힌 rename 묶음(맞바꾸기·연쇄·임시 이름 경유)도 절마다 같은 규칙이라 FK 는 물리 테이블을 따라간다 (16회차 3, 8.4 실측)
        let st = if g.tables.len() == 1 {
            Statement::new(&first.name, Kind::Table, first.op, sql_body(sql, vec![]))
        } else {
            let pairs: Vec<String> = g
                .tables
                .iter()
                .map(|d| format!("{}→{}", d.old_name.as_deref().unwrap_or_default(), d.name))
                .collect();
            let note = format!(
                "얽힌 테이블 rename 을 한 문장으로 함께 적용합니다: {}",
                pairs.join(", ")
            );
            let body = sql_body(sql, vec![note]);
            Statement {
                related: Some(g.tables.iter().map(|d| d.name.clone()).collect()),
                ..Statement::new(&first.name, Kind::Table, Op::Rename, body)
            }
        };
        out.push(Statement {
            frees: Some(frees),
            keeps_incoming_fks: Some(true),
            ..st
        });
    }
    out
}

/// 8. FK 추가
fn fk_add_statements(diff: &SchemaDiff, refs: &FkRefs) -> Vec<Statement> {
    let mut out = vec![];
    for d in &diff.tables {
        let adds: Vec<&ForeignKey> = match d.op {
            Op::Add => d.to.iter().flat_map(|t| &t.foreign_keys).collect(),
            Op::Drop => vec![],
            Op::Modify | Op::Rename => d
                .foreign_keys
                .iter()
                .filter(|f| matches!(f.op, Op::Add | Op::Modify))
                .filter_map(|f| f.to.as_ref())
                .collect(),
        };
        if adds.is_empty() {
            continue;
        }
        let clauses: Vec<String> = adds
            .iter()
            .map(|f| format!("ADD {}", print_foreign_key(f)))
            .collect();
        let body = sql_body(alter(&d.name, &clauses), vec![]);
        out.push(Statement {
            fk_adds: Some(refs.of(&adds, false)),
            ..Statement::new(&d.name, Kind::Table, d.op, body)
        });
    }
    out
}

/// 9. 뷰 생성·교체 (뷰가 참조하는 뷰를 먼저). to 가 없는 뷰는 정의역 밖이다 (TS `v.to!` 는 TypeError)
fn view_statements(diff: &SchemaDiff) -> Vec<Statement> {
    let names: Vec<String> = diff
        .object_names
        .iter()
        .cloned()
        .chain(diff.routines.iter().map(|r| r.name.clone()))
        .collect();
    let local = local_schemas(diff);
    let views: Vec<&ViewDiff> = diff
        .views
        .iter()
        .filter(|v| v.op != Op::Drop && v.to.is_some())
        .collect();
    let reads: Vec<References> = views
        .iter()
        .map(|v| {
            let body = v.to.as_ref().map_or("", |t| t.body.as_str());
            object_references(body, &names, local.as_ref())
        })
        .collect();
    let mut out = vec![];
    for i in sort_views(&views, &reads) {
        let (v, read) = (views[i], &reads[i]);
        let Some(to) = &v.to else {
            continue;
        };
        out.push(if has_text(&to.parse_error) {
            let reason = format!("{}: 파싱할 수 없는 뷰입니다. 원문을 확인하세요", v.name);
            Statement::new(&v.name, Kind::View, v.op, manual_note(&reason))
        } else {
            let body = sql_body(print_view(to, true), vec![DEFINER_NOTE.to_owned()]);
            Statement {
                reads: Some(read.relations.clone()),
                calls: Some(read.routines.clone()),
                ..Statement::new(&v.name, Kind::View, v.op, body)
            }
        });
    }
    out
}

/// 문자열 리터럴의 백슬래시 이스케이프('C:\\temp', '\n')는 NO_BACKSLASH_ESCAPES 세션에서 글자 그대로 읽혀 값이 오류 없이 달라진다.
/// 그런 리터럴이 있는 실행 문장에 안내를 붙인다. SQL_MODE 를 앞에서 고정하는 루틴 문장은 그 모드로 읽히므로 뺀다 (13회차)
const NBE_NOTE: &str = "[NBE 세션 주의] 문자열 값에 백슬래시 이스케이프가 있어 NO_BACKSLASH_ESCAPES 세션에서 실행하면 값이 달라집니다 — 그 모드가 없는 세션에서 실행하세요";
/// TS `/^SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = /`
const PINNED_MODE: &str = "SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = ";

fn with_nbe_note(st: Statement) -> Statement {
    if st.body.comment
        || st.body.sql.starts_with(PINNED_MODE)
        || !has_backslash_literal(&st.body.sql)
    {
        return st;
    }
    let notes = st
        .body
        .notes
        .iter()
        .flatten()
        .cloned()
        .chain([NBE_NOTE.to_owned()]);
    let body = StatementBody {
        notes: Some(notes.collect()),
        ..st.body.clone()
    };
    Statement { body, ..st }
}

/// 읽을 수 없는 문장(LexError — lexer 가 내는 유일한 오류)은 단일 문장 검사(guard_statements)가 이미 수동 확인으로 돌린다
fn has_backslash_literal(sql: &str) -> bool {
    tokenize(sql).is_ok_and(|toks| {
        toks.iter()
            .any(|t| t.t == TokenType::String && sql[t.bs..t.be].contains('\\'))
    })
}

fn with_depends(stmts: Vec<Statement>, diff: &SchemaDiff) -> Vec<Statement> {
    let groups = retype_groups(&diff.tables);
    let safe = incoming_fk_safe_tables(diff);
    if groups.is_empty() && safe.is_empty() {
        return stmts;
    }
    let mark = |st: Statement| {
        if st.kind != Kind::Table {
            return st;
        }
        // rename 된 테이블의 본 ALTER(op rename, related 없음)도 같은 판정이다. 묶음 RENAME(related)은 이미 keeps_incoming_fks 를 단다
        let keeps = matches!(st.op, Op::Modify | Op::Rename)
            && st.related.is_none()
            && safe.contains(&st.object);
        let depends = groups
            .get(&st.object)
            .cloned()
            .or_else(|| st.depends.clone());
        let keeps_incoming_fks = if keeps {
            Some(true)
        } else {
            st.keeps_incoming_fks
        };
        Statement {
            depends,
            keeps_incoming_fks,
            ..st
        }
    };
    stmts.into_iter().map(mark).collect()
}

/// diff 의 FK 이름(rename 된 테이블의 자동 이름은 새 테이블 이름으로 바꾼 것)에 해당하는 BASE FK 이름
fn base_fk_name(d: &TableDiff, name: &str) -> String {
    let (Some(old), Some(from)) = (d.old_name.as_deref().filter(|o| !o.is_empty()), &d.from) else {
        return name.to_owned();
    };
    let fks = &from.foreign_keys;
    let renamed = renamed_fk_names(fks, old, &d.name);
    let base = renamed
        .iter()
        .position(|n| n == name)
        .and_then(|i| fks.get(i));
    base.map_or(name, |f| f.name.as_str()).to_owned()
}

/// FK 가 자동으로 만든 인덱스는 같은 컬럼에 이름 있는 FK 를 다시 추가하면 그 FK 이름으로 바뀐다 (SHOW CREATE 로는 직접 만든
/// 인덱스와 구별할 수 없다). 삭제하는 FK 의 컬럼으로 시작하는 BASE 인덱스를 같은 이름으로 RENAME 해 두면 이름이 고정된다
fn pinned_indexes(d: &TableDiff, drops: &[&Change<ForeignKey>]) -> Vec<String> {
    let added: Vec<&str> = d
        .foreign_keys
        .iter()
        .filter(|f| matches!(f.op, Op::Add | Op::Modify))
        .map(|f| f.name.as_str())
        .collect();
    let starts_with = |cols: &[&str], prefix: &[String]| {
        !prefix.is_empty()
            && prefix
                .iter()
                .enumerate()
                .all(|(i, c)| cols.get(i) == Some(&c.as_str()))
    };
    // 5단계에서 삭제·재생성·rename 하는 인덱스는 그 문장이 이름을 정한다
    let changed: HashSet<&str> = d
        .indexes
        .iter()
        .map(|i| i.old_name.as_deref().unwrap_or(&i.name))
        .collect();
    let base_indexes = d.from.iter().flat_map(|t| &t.indexes);
    base_indexes
        .filter(|i| {
            matches!(i.kind, IndexKind::Index | IndexKind::Unique)
                && !changed.contains(i.name.as_str())
                && added.iter().any(|n| *n != i.name)
        })
        .filter(|i| {
            let cols: Vec<&str> = i
                .parts
                .iter()
                .map(|p| p.column.as_deref().unwrap_or_default())
                .collect();
            drops
                .iter()
                .filter_map(|f| f.from.as_ref())
                .any(|f| starts_with(&cols, &f.columns))
        })
        .map(|i| i.name.clone())
        .collect()
}

/// 문장 머리 주석: '-- [~] TABLE 이름'. 이름의 줄바꿈은 이스케이프된다 (comment-text)
pub fn statement_header(op: Op, kind: Kind, object: &str) -> String {
    // `materialized_view` 는 `MATERIALIZED VIEW` 로 보인다 (MySQL 종류에는 `_` 가 없다)
    let kind = kind.as_str().to_uppercase().replace('_', " ");
    comment_line(&format!("[{}] {kind} {object}", mark(op)))
}

/// 조사 §5.2: JS `\b` 는 ASCII 단어 경계다 (regex-lite 도 같다)
static RENAMES_COLUMN: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:RENAME|CHANGE) COLUMN\b"));

pub fn render_ddl(stmts: &[Statement], partial: bool) -> String {
    if stmts.is_empty() {
        return String::new();
    }
    let blocks = stmts.iter().map(|s| {
        let notes = s.body.notes.iter().flatten().map(|n| comment_line(n));
        let lines: Vec<String> = [statement_header(s.op, s.kind, &s.object)]
            .into_iter()
            .chain(notes)
            .chain([statement_text(&s.body)])
            .collect();
        lines.join("\n")
    });
    let head = partial.then(|| {
        let renames_column = stmts
            .iter()
            .any(|s| !s.body.comment && RENAMES_COLUMN.is_match(&s.body.sql));
        if renames_column {
            format!("{PARTIAL_NOTE}\n{PARTIAL_CHECK_NOTE}")
        } else {
            PARTIAL_NOTE.to_owned()
        }
    });
    let all: Vec<String> = head.into_iter().chain(blocks).collect();
    format!("{}\n", all.join("\n\n"))
}

/// 화면·파일에 찍을 문장 본문: 주석과 DELIMITER 로 감싼 루틴은 그대로, 나머지는 ';' 를 붙인다
pub fn statement_text(s: &StatementBody) -> String {
    if s.comment || s.delimited == Some(true) {
        s.sql.clone()
    } else {
        format!("{};", s.sql)
    }
}

/// DELIMITER ;; 로 감싸 mysql 클라이언트에 그대로 붙여 넣을 수 있게 한다. SQL_MODE 를 알면 앞뒤로 설정·복원한다
fn create_routine(r: &Routine) -> StatementBody {
    if has_text(&r.parse_error) {
        return manual_note(&format!(
            "{}: 파싱할 수 없는 루틴입니다. 원문을 확인하세요",
            r.name
        ));
    }
    let lines = [
        "DELIMITER ;;".to_owned(),
        format!("{};;", print_routine(r, true)),
        "DELIMITER ;".to_owned(),
    ];
    let sql: Vec<String> = match &r.sql_mode {
        None => lines.to_vec(),
        Some(mode) => {
            let set = format!(
                "SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = {};",
                quote_string(mode)
            );
            [set]
                .into_iter()
                .chain(lines)
                .chain(["SET SQL_MODE = @OLD_SQL_MODE;".to_owned()])
                .collect()
        }
    };
    StatementBody {
        sql: sql.join("\n"),
        comment: false,
        notes: Some(vec![DEFINER_NOTE.to_owned()]),
        delimited: Some(true),
    }
}

/// partial 출처 테이블은 알 수 없는 속성을 안내하고, 생성 컬럼 표현식을 모르면 수동 확인으로 돌린다.
/// 파싱 실패 테이블은 출처와 무관하게 실행하지 않는다 (SQL 출처는 원문을 주석으로 보여 준다). 의존 문장 전파는 ddl-guard 가 한다
fn create_table(t: &Table) -> StatementBody {
    if has_text(&t.parse_error) && t.fidelity == Fidelity::Partial {
        return manual_note(&format!(
            "{}: 파싱할 수 없는 MD 정의입니다. 원문을 확인하세요",
            t.name
        ));
    }
    if has_text(&t.parse_error) {
        let reason = format!(
            "{}: 파싱할 수 없는 테이블 정의입니다 — 원문을 확인해 직접 실행하세요",
            t.name
        );
        return manual_body(&reason, &print_table(t, true), vec![]);
    }
    let columns: Vec<_> = t.columns.iter().map(|c| fill_column(c, None)).collect();
    let indexes: Vec<_> = t.indexes.iter().map(|i| fill_index(i, None)).collect();
    let notes: Vec<String> = table_note(t)
        .into_iter()
        .chain(columns.iter().filter_map(column_note))
        .chain(indexes.iter().filter_map(index_note))
        .collect();
    let missing: Vec<String> = columns
        .iter()
        .filter(|c| has_unknown_generated(c))
        .map(|c| c.name.clone())
        .collect();
    let printed = Table {
        columns: columns
            .iter()
            .map(|c| printable(&inherit_collation(c, t)))
            .collect(),
        indexes,
        ..t.clone()
    };
    let sql = print_table(&printed, false);
    if missing.is_empty() {
        sql_body(sql, notes)
    } else {
        manual_body(&generated_reason(&t.name, &missing), &sql, notes)
    }
}

/// 참조하는 뷰를 먼저. reads: 뷰마다 본문이 쓰는 객체 이름 (object_references — 별칭·컬럼명·문자열의 같은 이름은 참조가 아니다).
/// 뷰는 FROM/JOIN 참조(relations)로만 정렬한다 (뷰 이름과 같은 함수 호출은 그 뷰 참조가 아니다).
/// TS 의 `Map<ViewDiff, References>` 키(객체 동일성)는 views 의 자리로 가르고, 재귀 visit 은 손으로 쌓는 스택으로 푼다 (긴 의존 사슬).
/// 끝낸 뷰는 이름으로 센다 (TS done: Set<string>). 돌려주는 값은 views 의 자리다
pub(crate) fn sort_views(views: &[&ViewDiff], reads: &[References]) -> Vec<usize> {
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, v) in views.iter().enumerate() {
        by_name.entry(v.name.as_str()).or_default().push(i);
    }
    // TS `for (const dep of views) if (dep !== v && used.has(dep.name))`: 읽는 이름의 뷰를 views 순서로 (자기 자리는 뺀다)
    let deps_of = |at: usize| -> Vec<usize> {
        let used: HashSet<&str> = reads[at].relations.iter().map(String::as_str).collect();
        let mut deps: Vec<usize> = used
            .iter()
            .filter_map(|n| by_name.get(n))
            .flatten()
            .copied()
            .filter(|&d| d != at)
            .collect();
        deps.sort();
        deps
    };
    let mut done: HashSet<&str> = HashSet::new();
    let mut out = vec![];
    for start in 0..views.len() {
        if !done.insert(views[start].name.as_str()) {
            continue;
        }
        // (뷰 자리, 그 뷰가 읽는 뷰들, 다음에 볼 자리)
        let mut stack = vec![(start, deps_of(start), 0)];
        while let Some((at, deps, next)) = stack.last_mut() {
            match deps.get(*next).copied() {
                Some(dep) => {
                    *next += 1;
                    if done.insert(views[dep].name.as_str()) {
                        stack.push((dep, deps_of(dep), 0));
                    }
                }
                None => {
                    out.push(*at);
                    stack.pop();
                }
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests;
