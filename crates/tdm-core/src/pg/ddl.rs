//! PostgreSQL 마이그레이션 DDL: `PgSchemaDiff` → BASE 를 TARGET 으로 바꾸는 문장 (설계 §8). 이 도구는 문장을 실행하지 않는다.
//! 순서(§8.1): FK 해제 → 다시 만들(또는 없어진) 뷰·MV 삭제 → 시그니처가 바뀌는 루틴 삭제 → 이름 바꾸기 → 확장·타입·시퀀스 →
//! 루틴 → 새 테이블 → 있는 테이블 바꾸기 → 행 타입 루틴 → 뷰·MV 만들기 → FK 추가 → 없어진 객체 삭제.
//! 문장 하나에 SQL 하나, 끝 `;` 없이 낸다(공용 `render_ddl` 이 붙인다). 식별자는 늘 인용하고 스키마로 한정한다
use std::collections::{HashMap, HashSet};

use super::diff::PgSchemaDiff;
use super::model::{PgRoutine, PgViewKind};
use crate::ddl::{Kind, Statement};
use crate::ddl_alter::{StatementBody, manual_body, manual_note, sql_body};
use crate::diff::Op;

mod columns;
mod guard;
mod objects;
mod order;
mod rekey;
mod table;
mod types;

pub(crate) use rekey::fk_target;

/// 가드 전의 문장과 가드가 보는 표시
#[derive(Debug, Clone)]
struct Draft {
    st: Statement,
    /// TARGET 에 없다는 이유로 지우는 문장 (증거 가드 대상)
    absent: bool,
    /// 함께 실행해야 하는 묶음의 열쇠들. 한 문장이 수동이면 열쇠를 함께 가진 문장이 모두 수동이고, 그 문장의 다른 묶음도 따라간다
    bundles: Vec<String>,
    /// 원문을 모델로 다 읽지 못한 객체(parseError·왕복 불일치)의 문장 — 모두 수동
    unread: bool,
    /// 루틴 문장 (`SET check_function_bodies = false;` 머리를 허용한다)
    routine: bool,
}

impl Draft {
    fn new(object: &str, kind: Kind, op: Op, sql: String) -> Self {
        Self::with_body(object, kind, op, sql_body(sql, vec![]))
    }

    /// 실행할 SQL 없이 이유만 보이는 수동 확인 문장
    fn hint(object: &str, kind: Kind, op: Op, reason: &str) -> Self {
        Self::with_body(object, kind, op, manual_note(reason))
    }

    fn with_body(object: &str, kind: Kind, op: Op, body: StatementBody) -> Self {
        Self {
            st: Statement::new(object, kind, op, body),
            absent: false,
            bundles: vec![],
            unread: false,
            routine: false,
        }
    }

    fn absent(self) -> Self {
        Self {
            absent: true,
            ..self
        }
    }

    fn in_bundle(self, key: &str) -> Self {
        self.in_bundles(&[key.to_owned()])
    }

    fn in_bundles(self, keys: &[String]) -> Self {
        let bundles = (self.bundles.iter()).chain(keys).cloned().collect();
        Self { bundles, ..self }
    }

    fn unread_if(self, unread: bool) -> Self {
        Self {
            unread: self.unread || unread,
            ..self
        }
    }

    fn routine(self) -> Self {
        Self {
            routine: true,
            ..self
        }
    }

    fn notes(self, notes: &[&str]) -> Self {
        if notes.is_empty() {
            return self;
        }
        let all = (self.st.body.notes.iter().flatten().cloned())
            .chain(notes.iter().map(|n| (*n).to_owned()))
            .collect();
        let body = StatementBody {
            notes: Some(all),
            ..self.st.body.clone()
        };
        Self {
            st: Statement { body, ..self.st },
            ..self
        }
    }

    fn fk_drops(self, tables: Vec<String>) -> Self {
        let st = Statement {
            fk_drops: (!tables.is_empty()).then_some(tables),
            ..self.st
        };
        Self { st, ..self }
    }

    fn fk_adds(self, tables: Vec<String>) -> Self {
        let st = Statement {
            fk_adds: (!tables.is_empty()).then_some(tables),
            ..self.st
        };
        Self { st, ..self }
    }

    fn reads(self, names: Vec<String>) -> Self {
        let st = Statement {
            reads: (!names.is_empty()).then_some(names),
            ..self.st
        };
        Self { st, ..self }
    }

    /// 실행하지 않는 수동 확인 문장으로 바꾼다 (이미 주석 문장이면 그대로)
    fn held(self, reason: &str) -> Self {
        if self.st.body.comment {
            return self;
        }
        let notes = self.st.body.notes.clone().unwrap_or_default();
        let body = manual_body(reason, &self.st.body.sql, notes);
        Self {
            st: Statement { body, ..self.st },
            ..self
        }
    }
}

/// 문장을 만드는 동안 함께 보는 것
struct Ctx<'a> {
    diff: &'a PgSchemaDiff,
    /// BASE 테이블 이름 → TARGET 이름 (rename 한 테이블)
    renamed: HashMap<String, String>,
    /// 지우고 다시 만드는 루틴 (인자 이름·반환 타입·종류가 바뀜)
    replaced: HashSet<String>,
    views: order::ViewPlan,
}

impl<'a> Ctx<'a> {
    fn new(diff: &'a PgSchemaDiff) -> Self {
        let renamed = (diff.tables.iter())
            .filter(|d| d.op == Op::Rename)
            .filter_map(|d| Some((d.old_name.clone()?, d.name.clone())))
            .collect();
        let replaced: HashSet<String> = (diff.routines.iter())
            .filter(|c| c.op == Op::Modify)
            .filter(|c| (c.from.iter().zip(&c.to)).any(|(a, b)| needs_drop(a, b)))
            .map(|c| c.name.clone())
            .collect();
        let views = order::view_plan(diff, &replaced);
        Self {
            diff,
            renamed,
            replaced,
            views,
        }
    }

    fn schema(&self) -> &str {
        &self.diff.schema
    }

    /// `"schema"."name"`
    fn name(&self, name: &str) -> String {
        super::print::qualified(self.schema(), name)
    }

    /// BASE 테이블 이름의 TARGET 이름 (rename 반영)
    fn target_of(&self, base: &str) -> String {
        self.renamed
            .get(base)
            .map_or(base, String::as_str)
            .to_owned()
    }
}

/// `CREATE OR REPLACE` 로 바꿀 수 없는 루틴 변경: 종류, 인자 글(이름·DEFAULT·OUT), 반환 타입
fn needs_drop(a: &PgRoutine, b: &PgRoutine) -> bool {
    a.kind != b.kind || a.args != b.args || a.returns != b.returns
}

/// 원문을 모델로 다 읽지 못했다 (parseError 면 rawDdl 도 있다)
fn unreadable(parse_error: &Option<String>, raw_ddl: &Option<String>) -> bool {
    raw_ddl.is_some() || parse_error.as_deref().is_some_and(|e| !e.is_empty())
}

fn view_kind(kind: PgViewKind) -> Kind {
    match kind {
        PgViewKind::View => Kind::View,
        PgViewKind::MaterializedView => Kind::MaterializedView,
    }
}

/// 출력기가 낸 문장들(각각 `;`)의 끝 `;` 를 뗀다. 글을 다시 나누지 않는다 — 모델 글(뷰 본문·기본값·CHECK 등)에 끼운 여분의
/// 문장은 출력기가 낸 한 문장 안에 남아 안전 검사(§8.3)가 수동으로 돌린다 (최종 리뷰 B-C1)
fn without_semicolon(statements: Vec<String>) -> Vec<String> {
    (statements.into_iter())
        .map(|s| s.strip_suffix(';').map(str::to_owned).unwrap_or(s))
        .collect()
}

pub fn generate_pg_ddl(diff: &PgSchemaDiff) -> Vec<Statement> {
    let ctx = Ctx::new(diff);
    let steps = [
        table::fk_drops(&ctx),
        objects::view_drops(&ctx),
        objects::routine_drops(&ctx),
        table::renames(&ctx),
        objects::preamble(&ctx),
        objects::routines(&ctx, false),
        table::new_tables(&ctx),
        table::alter_tables(&ctx),
        objects::sequence_owners(&ctx),
        objects::routines(&ctx, true),
        objects::view_creates(&ctx),
        table::fk_adds(&ctx),
        table::drops(&ctx),
        objects::drops(&ctx),
    ];
    guard::finish(steps.into_iter().flatten().collect(), diff)
}

#[cfg(test)]
mod tests;
