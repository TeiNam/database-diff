//! FK 가 기대는 키 (§8.1-1·11): FK 정의가 참조하는 테이블·컬럼, 바뀌거나 없어질 PK·UNIQUE·유일 인덱스,
//! 그 키를 참조해 먼저 지웠다가 마지막에 다시 더할 FK
use super::order::ident;
use super::table::{Table, index_signature};
use super::{Ctx, Draft};
use crate::ddl::Kind;
use crate::diff::Op;
use crate::pg::diff::PgReferencingForeignKey;
use crate::pg::lexer::{TokenKind, tokens};
use crate::pg::model::{PgConstraint, PgConstraintKind, PgIndex};

const REKEY_REASON: &str =
    "참조하는 키가 TARGET 에 없어 FK 를 다시 더할 수 없습니다 — 두 덤프가 서로 맞는지 확인하세요";

/// 괄호 목록 `(a, b)` 의 맨 이름들. 이름 말고 다른 것이 있으면 None
fn name_list(words: &[(TokenKind, &str)]) -> Option<Vec<String>> {
    let (open, rest) = words.split_first()?;
    if open.1 != "(" {
        return None;
    }
    let mut names = vec![];
    for pair in rest.chunks(2) {
        let name = ident(pair.first()?.0, pair.first()?.1)?;
        names.push(name);
        match pair.get(1).map(|w| w.1) {
            Some(",") => {}
            Some(")") => return Some(names),
            _ => return None,
        }
    }
    None
}

fn words(text: &str) -> Vec<(TokenKind, &str)> {
    (tokens(text).into_iter())
        .filter(|t| !matches!(t.kind, TokenKind::Space | TokenKind::Comment))
        .map(|t| (t.kind, &text[t.start..t.end]))
        .collect()
}

/// FK 정의 `… REFERENCES {schema}.{t}(컬럼) …` 의 (t, 컬럼). 같은 스키마가 아니면 None
pub(crate) fn fk_target(schema: &str, def: &str) -> Option<(String, Vec<String>)> {
    let w = words(def);
    let at = w
        .iter()
        .position(|(k, x)| *k == TokenKind::Word && x.eq_ignore_ascii_case("REFERENCES"))?;
    let qualifier = ident(w.get(at + 1)?.0, w.get(at + 1)?.1)?;
    let name = ident(w.get(at + 3)?.0, w.get(at + 3)?.1)?;
    let dotted = w.get(at + 2).is_some_and(|x| x.1 == ".");
    (qualifier == schema && dotted).then_some(())?;
    let columns = w.get(at + 4..).and_then(name_list).unwrap_or_default();
    Some((name, columns))
}

/// PK·UNIQUE 정의나 유일 인덱스의 `USING` 뒤 글에서 첫 괄호 목록의 컬럼 (정렬, 식이면 None)
fn key_columns(text: &str) -> Option<Vec<String>> {
    let w = words(text);
    let open = w.iter().position(|x| x.1 == "(")?;
    let mut list = name_list(w.get(open..)?)?;
    list.sort();
    Some(list)
}

/// FK 가 참조하는 같은 스키마 테이블의 TARGET 이름 (BASE 정의면 rename 을 반영한다)
pub(super) fn referenced(ctx: &Ctx, c: &PgConstraint, base: bool) -> Vec<String> {
    let found = fk_target(ctx.schema(), &c.def).map(|(t, _)| t);
    let name = found.map(|t| if base { ctx.target_of(&t) } else { t });
    name.into_iter().collect()
}

/// PK·UNIQUE 제약과 그 테이블(`table`)의 유일 인덱스가 거는 키 (정렬한 컬럼)
fn keys_of<'a>(
    constraints: impl Iterator<Item = &'a PgConstraint>,
    indexes: impl Iterator<Item = &'a PgIndex>,
    table: &'a str,
) -> impl Iterator<Item = Vec<String>> {
    let constraints = constraints
        .filter(|c| matches!(c.kind, PgConstraintKind::Primary | PgConstraintKind::Unique))
        .filter_map(|c| key_columns(&c.def));
    let indexes = indexes
        .filter(move |i| i.table == table && index_signature(i).0)
        .filter_map(|i| key_columns(index_signature(i).1));
    constraints.chain(indexes)
}

/// 바뀌거나 없어질 키
pub(super) struct ChangedKey {
    base_table: String,
    target_table: String,
    columns: Vec<String>,
}

pub(super) fn changed_keys(tables: &[Table]) -> Vec<ChangedKey> {
    let changed = |op: Op| matches!(op, Op::Drop | Op::Modify);
    (tables.iter())
        .flat_map(|t| {
            let constraints = (t.d.constraints.iter())
                .filter(|c| changed(c.op))
                .filter_map(|c| c.from.as_ref());
            let indexes = (t.d.indexes.iter())
                .filter(|c| changed(c.op))
                .filter_map(|c| c.from.as_ref());
            keys_of(constraints, indexes, &t.from.name)
                .map(|columns| ChangedKey {
                    base_table: t.from.name.clone(),
                    target_table: t.d.name.clone(),
                    columns,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// FK 정의가 참조하는 (테이블, 정렬한 컬럼)
fn fk_key(ctx: &Ctx, fk: &PgConstraint) -> Option<(String, Vec<String>)> {
    let (table, mut columns) = fk_target(ctx.schema(), &fk.def)?;
    columns.sort();
    Some((table, columns))
}

/// 바뀌거나 없어질 PK·UNIQUE·유일 인덱스를 참조하는 그대로인 FK: 먼저 지우고 마지막에 다시 더한다 (§8.1-1).
/// FK 는 참조 키의 유일 인덱스에 기대므로 남겨 두면 키를 지울 수 없다. 이것은 바뀌는 테이블 안의 FK (BASE 정의)다
pub(super) fn rekeyed<'a>(
    tables: &'a [Table<'a>],
    keys: &[ChangedKey],
) -> Vec<(&'a Table<'a>, &'a PgConstraint, &'a PgConstraint)> {
    (tables.iter())
        .flat_map(|t| {
            let touched = |name: &str| {
                t.d.constraints
                    .iter()
                    .any(|c| c.name == name || c.old_name.as_deref() == Some(name))
            };
            (t.from.constraints.iter())
                .filter(move |fk| fk.kind == PgConstraintKind::Foreign && !touched(&fk.name))
                .filter_map(move |fk| {
                    let (table, columns) = fk_key(t.ctx, fk)?;
                    (keys.iter())
                        .any(|k| k.base_table == table && k.columns == columns)
                        .then_some(())?;
                    let now = t.to.constraints.iter().find(|c| c.name == fk.name)?;
                    Some((t, fk, now))
                })
        })
        .collect()
}

/// 같은 키를 diff 에 없는(그대로인) 테이블의 FK 가 참조하는 것 (TARGET 정의, 그 테이블은 이름이 그대로다)
pub(super) fn rekeyed_elsewhere<'a>(
    ctx: &'a Ctx,
    keys: &[ChangedKey],
) -> Vec<&'a PgReferencingForeignKey> {
    (ctx.diff.referencing_foreign_keys.iter())
        .filter(|r| {
            fk_key(ctx, &r.constraint).is_some_and(|(table, columns)| {
                (keys.iter()).any(|k| k.target_table == table && k.columns == columns)
            })
        })
        .collect()
}

/// 그대로인 테이블의 FK 문장 (`DROP CONSTRAINT …`·`ADD CONSTRAINT …`), 다시 더하기와 한 묶음
pub(super) fn elsewhere(ctx: &Ctx, r: &PgReferencingForeignKey, clause: &str) -> Draft {
    let sql = format!("ALTER TABLE {} {clause}", ctx.name(&r.table));
    let key = format!("constraint:{}.{}", r.table, r.constraint.name);
    Draft::new(&r.table, Kind::Table, Op::Modify, sql).in_bundle(&key)
}

/// 키 때문에 지웠던 FK 를 TARGET 정의로 다시 더하는 문장. 참조 키가 TARGET 에 없으면(덤프가 어긋남) 수동이다
pub(super) fn readd(ctx: &Ctx, tables: &[Table], d: Draft, fk: &PgConstraint) -> Draft {
    let d = d.fk_adds(referenced(ctx, fk, false));
    let found = fk_key(ctx, fk).is_some_and(|(table, columns)| {
        (tables.iter().filter(|t| t.d.name == table)).any(|t| {
            keys_of(t.to.constraints.iter(), t.to.indexes.iter(), &t.to.name).any(|k| k == columns)
        })
    });
    if found { d } else { d.held(REKEY_REASON) }
}
