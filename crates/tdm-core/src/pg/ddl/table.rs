//! 테이블 문장: FK 해제·추가, 이름 바꾸기, 새 테이블, 있는 테이블 바꾸기(제약·인덱스·하위 파티션·코멘트), 테이블·하위 파티션 삭제.
//! 하위 파티션·인덱스·제약·코멘트 문장의 object·kind 는 그 테이블이다
use std::collections::HashSet;

use super::order::{dependency_order, ident};
use super::{Ctx, Draft, columns, split_statements, unreadable};
use crate::ddl::Kind;
use crate::diff::{Change, Op};
use crate::pg::diff::{PgReferencingForeignKey, PgTableDiff};
use crate::pg::lexer::{TokenKind, find_top_level_keyword, quote_ident, quote_literal, tokens};
use crate::pg::model::{
    PgConstraint, PgConstraintKind, PgIndex, PgPartition, PgRelkind, PgSequence, PgTable,
};
use crate::pg::print::{partition_statements, print_table_blocks};
use crate::table_rename::order;

const PARTITION_KEY_REASON: &str = "파티션 키 변경은 자동으로 만들지 않습니다";
const RELKIND_REASON: &str = "일반·파티션·외부 테이블 사이 전환은 자동으로 만들지 않습니다";
const FOREIGN_REASON: &str = "외부 테이블의 서버·옵션 변경은 자동으로 만들지 않습니다";
const PARTITION_PART_REASON: &str =
    "하위 파티션의 파티션 키·외부 서버·옵션·자체 제약 변경은 자동으로 만들지 않습니다";
const REKEY_REASON: &str =
    "참조하는 키가 TARGET 에 없어 FK 를 다시 더할 수 없습니다 — 두 덤프가 서로 맞는지 확인하세요";

/// 짝지은(바뀌거나 이름을 바꾼) 테이블 하나
pub(super) struct Table<'a> {
    pub ctx: &'a Ctx<'a>,
    pub d: &'a PgTableDiff,
    pub from: &'a PgTable,
    pub to: &'a PgTable,
    /// TARGET 이름으로 한정한 테이블
    pub target: String,
    unread: bool,
}

impl Table<'_> {
    pub fn draft(&self, sql: String) -> Draft {
        Draft::new(&self.d.name, Kind::Table, self.d.op, sql).unread_if(self.unread)
    }

    pub fn hint(&self, reason: &str) -> Draft {
        Draft::hint(&self.d.name, Kind::Table, self.d.op, reason)
    }

    /// `ALTER TABLE "s"."t" {clause}` (외부 테이블은 `ALTER FOREIGN TABLE`)
    pub fn alter(&self, clause: &str) -> String {
        format!("ALTER {} {} {clause}", keyword(self.to), self.target)
    }

    /// 지우고 다시 만드는 묶음의 열쇠
    pub fn key(&self, what: &str, name: &str) -> String {
        format!("{what}:{}.{name}", self.d.name)
    }
}

fn keyword(t: &PgTable) -> &'static str {
    match t.relkind {
        PgRelkind::Foreign => "FOREIGN TABLE",
        PgRelkind::Ordinary | PgRelkind::Partitioned => "TABLE",
    }
}

fn paired<'a>(ctx: &'a Ctx<'a>) -> Vec<Table<'a>> {
    (ctx.diff.tables.iter())
        .filter(|d| matches!(d.op, Op::Modify | Op::Rename))
        .filter_map(|d| {
            let (from, to) = (d.from.as_ref()?, d.to.as_ref()?);
            Some(Table {
                ctx,
                d,
                from,
                to,
                target: ctx.name(&d.name),
                unread: unreadable(&from.parse_error, &from.raw_ddl)
                    || unreadable(&to.parse_error, &to.raw_ddl),
            })
        })
        .collect()
}

fn side<T>(c: &Change<T>) -> Option<&T> {
    c.from.as_ref().or(c.to.as_ref())
}

/// FK 와 NOT VALID 제약은 td-export 처럼 마지막(§8.1-11)에 더한다
fn is_late(c: &PgConstraint) -> bool {
    c.kind == PgConstraintKind::Foreign || c.deferred
}

fn is_fk(c: &Change<PgConstraint>) -> bool {
    side(c).is_some_and(|x| x.kind == PgConstraintKind::Foreign)
}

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

pub(super) fn index_signature(i: &PgIndex) -> (bool, &str) {
    let unique = i.def.starts_with("CREATE UNIQUE INDEX ");
    let tail = find_top_level_keyword(&i.def, "USING").and_then(|at| i.def.get(at..));
    (unique, tail.unwrap_or(&i.def))
}

/// FK 가 참조하는 같은 스키마 테이블의 TARGET 이름 (BASE 정의면 rename 을 반영한다)
fn referenced(ctx: &Ctx, c: &PgConstraint, base: bool) -> Vec<String> {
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
struct ChangedKey {
    base_table: String,
    target_table: String,
    columns: Vec<String>,
}

fn changed_keys(tables: &[Table]) -> Vec<ChangedKey> {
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
fn rekeyed<'a>(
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
fn rekeyed_elsewhere<'a>(ctx: &'a Ctx, keys: &[ChangedKey]) -> Vec<&'a PgReferencingForeignKey> {
    (ctx.diff.referencing_foreign_keys.iter())
        .filter(|r| {
            fk_key(ctx, &r.constraint).is_some_and(|(table, columns)| {
                (keys.iter()).any(|k| k.target_table == table && k.columns == columns)
            })
        })
        .collect()
}

/// 그대로인 테이블의 FK 문장 (`DROP CONSTRAINT …`·`ADD CONSTRAINT …`), 다시 더하기와 한 묶음
fn elsewhere(ctx: &Ctx, r: &PgReferencingForeignKey, clause: &str) -> Draft {
    let sql = format!("ALTER TABLE {} {clause}", ctx.name(&r.table));
    let key = format!("constraint:{}.{}", r.table, r.constraint.name);
    Draft::new(&r.table, Kind::Table, Op::Modify, sql).in_bundle(&key)
}

/// 키 때문에 지웠던 FK 를 TARGET 정의로 다시 더하는 문장. 참조 키가 TARGET 에 없으면(덤프가 어긋남) 수동이다
fn readd(ctx: &Ctx, tables: &[Table], d: Draft, fk: &PgConstraint) -> Draft {
    let d = d.fk_adds(referenced(ctx, fk, false));
    let found = fk_key(ctx, fk).is_some_and(|(table, columns)| {
        (tables.iter().filter(|t| t.d.name == table)).any(|t| {
            keys_of(t.to.constraints.iter(), t.to.indexes.iter(), &t.to.name).any(|k| k == columns)
        })
    });
    if found { d } else { d.held(REKEY_REASON) }
}

/// §8.1-1: 바뀌거나 없어질 FK 와 바뀔 키를 참조하는 FK 를 지운다 (이름 바꾸기 전이라 BASE 테이블 이름)
pub(super) fn fk_drops(ctx: &Ctx) -> Vec<Draft> {
    let tables = paired(ctx);
    let drop = |t: &Table, fk: &PgConstraint| {
        let sql = format!(
            "ALTER {} {} DROP CONSTRAINT {}",
            keyword(t.from),
            ctx.name(&t.from.name),
            quote_ident(&fk.name)
        );
        t.draft(sql).fk_drops(referenced(ctx, fk, true))
    };
    let own = (tables.iter()).flat_map(|t| {
        (t.d.constraints.iter())
            .filter(|c| is_fk(c) && matches!(c.op, Op::Drop | Op::Modify))
            .filter_map(|c| {
                let fk = c.from.as_ref()?;
                let d = drop(t, fk);
                Some(match c.op {
                    Op::Drop => d.absent(),
                    _ => d.in_bundle(&t.key("constraint", &fk.name)),
                })
            })
            .collect::<Vec<_>>()
    });
    let keys = changed_keys(&tables);
    let keyed = (rekeyed(&tables, &keys).into_iter())
        .map(|(t, fk, _)| drop(t, fk).in_bundle(&t.key("constraint", &fk.name)));
    let elsewhere = (rekeyed_elsewhere(ctx, &keys).into_iter()).map(|r| {
        let clause = format!("DROP CONSTRAINT {}", quote_ident(&r.constraint.name));
        elsewhere(ctx, r, &clause).fk_drops(referenced(ctx, &r.constraint, false))
    });
    own.chain(keyed).chain(elsewhere).collect()
}

/// `order` 로 정한 이름 바꾸기 절들. 맞바꾸기·이어 바꾸기는 임시 이름을 거치고, 그때는 한 묶음이다
fn rename_clauses(
    pending: Vec<(String, String)>,
    used: impl Iterator<Item = String>,
) -> (Vec<(String, String)>, bool) {
    let count = pending.len();
    let mut used: HashSet<String> = used.collect();
    let clauses = order(pending, &mut used);
    let through_temp = clauses.len() > count;
    (clauses, through_temp)
}

/// 절 하나가 속한 이름 바꾸기 (옛 이름이나 새 이름으로 찾는다)
fn owner_of<'a, T>(
    items: &'a [(String, String, T)],
    (from, to): &(String, String),
) -> Option<&'a T> {
    let by_old = items.iter().find(|(old, _, _)| old == from);
    by_old
        .or_else(|| items.iter().find(|(_, new, _)| new == to))
        .map(|x| &x.2)
}

/// §8.1-4: 테이블 → 컬럼 → 인덱스 → 제약(자동으로 합친 것) 이름 바꾸기
pub(super) fn renames(ctx: &Ctx) -> Vec<Draft> {
    let tables = paired(ctx);
    let renamed: Vec<(String, String, &Table)> = (tables.iter())
        .filter(|t| t.d.op == Op::Rename)
        .map(|t| (t.from.name.clone(), t.to.name.clone(), t))
        .collect();
    let relations = (ctx.diff.tables.iter())
        .flat_map(|d| d.from.iter().chain(&d.to))
        .flat_map(|t| {
            let parts = t.partitions.iter().map(|p| p.name.clone());
            let indexes = t.indexes.iter().map(|i| i.name.clone());
            [t.name.clone()]
                .into_iter()
                .chain(parts)
                .chain(indexes)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let pending = renamed
        .iter()
        .map(|(a, b, _)| (a.clone(), b.clone()))
        .collect();
    let (clauses, temp) = rename_clauses(pending, relations.iter().cloned());
    let table_renames = (clauses.iter()).filter_map(|clause| {
        let t = owner_of(&renamed, clause)?;
        let sql = format!(
            "ALTER {} {} RENAME TO {}",
            keyword(t.to),
            ctx.name(&clause.0),
            quote_ident(&clause.1)
        );
        let d = t.draft(sql);
        Some(if temp {
            d.in_bundle("renames:tables")
        } else {
            d
        })
    });
    let columns = tables.iter().flat_map(|t| {
        let names = (t.from.columns.iter().chain(&t.to.columns)).map(|c| c.name.clone());
        member_renames(t, &t.d.columns, names, "COLUMN")
    });
    let index_items: Vec<(String, String, &Table)> = (tables.iter())
        .flat_map(|t| {
            (t.d.indexes.iter())
                .filter(|c| c.op == Op::Rename)
                .filter_map(move |c| Some((c.old_name.clone()?, c.name.clone(), t)))
        })
        .collect();
    let pending = index_items
        .iter()
        .map(|(a, b, _)| (a.clone(), b.clone()))
        .collect();
    let (clauses, temp) = rename_clauses(pending, relations.into_iter());
    let indexes: Vec<Draft> = (clauses.iter())
        .filter_map(|clause| {
            let t = owner_of(&index_items, clause)?;
            let sql = format!(
                "ALTER INDEX {} RENAME TO {}",
                ctx.name(&clause.0),
                quote_ident(&clause.1)
            );
            let d = t.draft(sql);
            Some(if temp {
                d.in_bundle("renames:indexes")
            } else {
                d
            })
        })
        .collect();
    let constraints = tables.iter().flat_map(|t| {
        let names = (t.from.constraints.iter().chain(&t.to.constraints)).map(|c| c.name.clone());
        member_renames(t, &t.d.constraints, names, "CONSTRAINT")
    });
    (table_renames.collect::<Vec<_>>().into_iter())
        .chain(columns)
        .chain(indexes)
        .chain(constraints)
        .collect()
}

/// 테이블 안 컬럼·제약의 `RENAME {what} "a" TO "b"`
fn member_renames<T>(
    t: &Table,
    changes: &[Change<T>],
    used: impl Iterator<Item = String>,
    what: &str,
) -> Vec<Draft> {
    let pending = (changes.iter())
        .filter(|c| c.op == Op::Rename)
        .filter_map(|c| Some((c.old_name.clone()?, c.name.clone())))
        .collect();
    let (clauses, temp) = rename_clauses(pending, used);
    let key = t.key("renames", what);
    (clauses.into_iter())
        .map(|(a, b)| {
            let d = t.draft(t.alter(&format!(
                "RENAME {what} {} TO {}",
                quote_ident(&a),
                quote_ident(&b)
            )));
            if temp { d.in_bundle(&key) } else { d }
        })
        .collect()
}

/// 새 테이블과 그 td-export 블록 `(블록, 미룬 문장)`
type NewTableBlock<'a> = (&'a PgTableDiff, &'a PgTable, (String, Vec<String>));

/// 새 테이블과 바뀐 시퀀스 중 그 테이블이 소유하는 것 (OWNED BY 는 테이블 블록이 낸다)
fn new_table_blocks<'a>(ctx: &'a Ctx) -> Vec<NewTableBlock<'a>> {
    let sequences: Vec<PgSequence> = (ctx.diff.sequences.iter())
        .filter(|c| matches!(c.op, Op::Add | Op::Modify))
        .filter_map(|c| c.to.clone())
        .collect();
    (ctx.diff.tables.iter())
        .filter(|d| d.op == Op::Add)
        .filter_map(|d| {
            let t = d.to.as_ref()?;
            Some((d, t, print_table_blocks(ctx.schema(), t, &sequences)))
        })
        .collect()
}

/// §8.1-7: 새 테이블 (FK·NOT VALID 제약·미룬 기본값은 §8.1-11). td-export 블록 순서라 하위 파티션 인덱스 이름이 지켜진다
pub(super) fn new_tables(ctx: &Ctx) -> Vec<Draft> {
    (new_table_blocks(ctx).into_iter())
        .flat_map(|(d, t, (block, _))| {
            let draft = |sql: String| Draft::new(&d.name, Kind::Table, Op::Add, sql);
            if unreadable(&t.parse_error, &t.raw_ddl) {
                let raw = t.raw_ddl.clone().unwrap_or(block);
                return vec![draft(raw).unread_if(true)];
            }
            split_statements(&block).into_iter().map(draft).collect()
        })
        .collect()
}

/// §8.1-8: 있는 테이블 바꾸기. 제약 지우기 → 인덱스 지우기 → 컬럼 지우기·바꾸기·더하기 → 생성식 다시 만들기 → 하위 파티션 →
/// 제약 더하기 → 인덱스 만들기 → 코멘트
pub(super) fn alter_tables(ctx: &Ctx) -> Vec<Draft> {
    (paired(ctx).iter())
        .flat_map(|t| {
            let drafts: Vec<Draft> = [
                table_fields(t),
                constraint_drops(t),
                index_drops(t),
                columns::drops(t),
                columns::changes(t, false),
                columns::adds(t),
                columns::changes(t, true),
                partitions(t),
                constraint_adds(t, false),
                index_adds(t),
                comments(t),
            ]
            .concat();
            if drafts.is_empty() && t.unread {
                let raw = t.to.raw_ddl.clone().unwrap_or_default();
                return vec![t.draft(raw)];
            }
            drafts
        })
        .collect()
}

fn table_fields(t: &Table) -> Vec<Draft> {
    let has = |f: &str| t.d.fields.iter().any(|x| x == f);
    let reasons = [
        (has("partitionBy"), PARTITION_KEY_REASON),
        (has("relkind"), RELKIND_REASON),
        (has("server") || has("options"), FOREIGN_REASON),
    ];
    (reasons.into_iter())
        .filter(|(on, _)| *on)
        .map(|(_, reason)| t.hint(reason))
        .collect()
}

fn constraint_drops(t: &Table) -> Vec<Draft> {
    (t.d.constraints.iter())
        .filter(|c| !is_fk(c) && matches!(c.op, Op::Drop | Op::Modify))
        .filter_map(|c| {
            let x = c.from.as_ref()?;
            let d = t.draft(t.alter(&format!("DROP CONSTRAINT {}", quote_ident(&x.name))));
            Some(match c.op {
                Op::Drop => d.absent(),
                _ => d.in_bundle(&t.key("constraint", &x.name)),
            })
        })
        .collect()
}

/// `late` 면 §8.1-11 의 FK·NOT VALID 제약, 아니면 §8.1-8 의 나머지
fn constraint_adds(t: &Table, late: bool) -> Vec<Draft> {
    (t.d.constraints.iter())
        .filter(|c| matches!(c.op, Op::Add | Op::Modify))
        .filter_map(|c| {
            let y = c.to.as_ref().filter(|y| is_late(y) == late)?;
            let d = t.draft(t.alter(&format!(
                "ADD CONSTRAINT {} {}",
                quote_ident(&y.name),
                y.def
            )));
            let d = d.fk_adds(referenced(t.ctx, y, false));
            Some(match c.op {
                Op::Modify => d.in_bundle(&t.key("constraint", &y.name)),
                _ => d,
            })
        })
        .collect()
}

/// 하위 파티션 인덱스가 붙은 부모 인덱스 (서명이 같은 바로 위 부모의 인덱스)
fn parent_index<'a>(table: &'a PgTable, child: &PgIndex) -> Option<&'a PgIndex> {
    let of = (table.partitions.iter())
        .find(|p| p.name == child.table)?
        .of
        .as_str();
    (table.indexes.iter()).find(|p| p.table == of && index_signature(p) == index_signature(child))
}

/// 지우거나 다시 만드는 부모 인덱스에 붙은 하위 파티션 인덱스는 부모와 함께 움직인다
fn follows_parent(t: &Table, child: &PgIndex, table: &PgTable) -> bool {
    parent_index(table, child).is_some_and(|p| {
        (t.d.indexes.iter()).any(|c| {
            matches!(c.op, Op::Drop | Op::Modify) && side(c).is_some_and(|x| x.name == p.name)
        })
    })
}

fn index_drops(t: &Table) -> Vec<Draft> {
    let dropped = |name: &str| (t.d.partitions.iter()).any(|p| p.op == Op::Drop && p.name == name);
    (t.d.indexes.iter())
        .filter(|c| matches!(c.op, Op::Drop | Op::Modify))
        .filter_map(|c| {
            let x = c.from.as_ref()?;
            // 지울 하위 파티션의 인덱스와 부모에 붙은 인덱스는 함께 사라진다
            if (c.op == Op::Drop && dropped(&x.table)) || follows_parent(t, x, t.from) {
                return None;
            }
            let d = t.draft(format!("DROP INDEX {}", t.ctx.name(&x.name)));
            Some(match c.op {
                Op::Drop => d.absent(),
                _ => d.in_bundle(&t.key("index", &x.name)),
            })
        })
        .collect()
}

fn index_adds(t: &Table) -> Vec<Draft> {
    let added = |name: &str| (t.d.partitions.iter()).any(|p| p.op == Op::Add && p.name == name);
    (t.d.indexes.iter())
        .filter(|c| matches!(c.op, Op::Add | Op::Modify))
        .filter_map(|c| {
            let y = c.to.as_ref()?;
            // 새 하위 파티션에는 PG 가 부모 인덱스를 따라 인덱스를 만든다
            let automatic = c.op == Op::Add && added(&y.table) && parent_index(t.to, y).is_some();
            if automatic || (c.op == Op::Modify && follows_parent(t, y, t.to)) {
                return None;
            }
            let d = t.draft(y.def.clone());
            Some(match c.op {
                Op::Modify => d.in_bundle(&t.key("index", &y.name)),
                _ => d,
            })
        })
        .collect()
}

fn without_semicolon(statements: Vec<String>) -> Vec<String> {
    (statements.into_iter())
        .map(|s| s.strip_suffix(';').map(str::to_owned).unwrap_or(s))
        .collect()
}

/// 새 하위 파티션(PARTITION OF·외부 컬럼 옵션·자체 제약·코멘트)과 경계 바꾸기(DETACH 뒤 ATTACH)
fn partitions(t: &Table) -> Vec<Draft> {
    (t.d.partitions.iter())
        .flat_map(|c| match (c.op, &c.from, &c.to) {
            (Op::Add, _, Some(p)) => (without_semicolon(partition_statements(t.ctx.schema(), p))
                .into_iter())
            .map(|sql| t.draft(sql))
            .collect(),
            (Op::Modify, Some(a), Some(b)) => partition_change(t, c, a, b),
            _ => vec![],
        })
        .collect()
}

fn partition_change(
    t: &Table,
    c: &Change<PgPartition>,
    a: &PgPartition,
    b: &PgPartition,
) -> Vec<Draft> {
    let has = |f: &str| c.fields.iter().any(|x| x == f);
    let manual = [
        "partitionBy",
        "server",
        "options",
        "columnOptions",
        "constraints",
    ]
    .iter()
    .any(|f| has(f))
    .then(|| t.hint(PARTITION_PART_REASON));
    let ctx = t.ctx;
    let child = ctx.name(&b.name);
    let key = t.key("partition", &b.name);
    let moved = (has("of") || has("bound")).then(|| {
        let detach = format!(
            "ALTER TABLE {} DETACH PARTITION {child}",
            ctx.name(&ctx.target_of(&a.of))
        );
        let attach = format!(
            "ALTER TABLE {} ATTACH PARTITION {child} {}",
            ctx.name(&b.of),
            b.bound
        );
        [
            t.draft(detach).in_bundle(&key),
            t.draft(attach).in_bundle(&key),
        ]
    });
    manual
        .into_iter()
        .chain(moved.into_iter().flatten())
        .collect()
}

fn comment_sql(object: &str, target: &str, text: Option<&str>) -> String {
    let value = text.map_or_else(|| "NULL".to_owned(), quote_literal);
    format!("COMMENT ON {object} {target} IS {value}")
}

/// 테이블 → 컬럼 → 하위 파티션 코멘트
fn comments(t: &Table) -> Vec<Draft> {
    let table = (t.d.fields.iter().any(|f| f == "comment")).then(|| {
        t.draft(comment_sql(
            keyword(t.to),
            &t.target,
            t.to.comment.as_deref(),
        ))
    });
    let partitions = (t.d.partitions.iter())
        .filter(|c| c.op == Op::Modify && c.fields.iter().any(|f| f == "comment"))
        .filter_map(|c| {
            let p = c.to.as_ref()?;
            let object = if p.server.is_some() {
                "FOREIGN TABLE"
            } else {
                "TABLE"
            };
            Some(t.draft(comment_sql(
                object,
                &t.ctx.name(&p.name),
                p.comment.as_deref(),
            )))
        });
    table
        .into_iter()
        .chain(columns::comments(t))
        .chain(partitions)
        .collect()
}

/// §8.1-11: FK·NOT VALID 제약·미룬 기본값 더하기 (새 테이블, 바뀐 테이블, 새 하위 파티션, 키 때문에 지웠던 FK)
pub(super) fn fk_adds(ctx: &Ctx) -> Vec<Draft> {
    let new = (new_table_blocks(ctx).into_iter()).flat_map(|(d, t, (_, late))| {
        let unread = unreadable(&t.parse_error, &t.raw_ddl);
        (without_semicolon(late).into_iter())
            .filter(move |_| !unread)
            .map(move |sql| {
                let refs = fk_target(ctx.schema(), &sql)
                    .map(|(t, _)| t)
                    .into_iter()
                    .collect();
                Draft::new(&d.name, Kind::Table, Op::Add, sql).fk_adds(refs)
            })
    });
    let tables = paired(ctx);
    let changed = tables.iter().flat_map(|t| {
        let partitions = (t.d.partitions.iter())
            .filter(|c| c.op == Op::Add)
            .filter_map(|c| c.to.as_ref())
            .flat_map(|p| {
                let child = ctx.name(&p.name);
                (p.constraints.iter().filter(|c| c.deferred)).map(move |c| {
                    let sql = format!(
                        "ALTER TABLE {child} ADD CONSTRAINT {} {}",
                        quote_ident(&c.name),
                        c.def
                    );
                    t.draft(sql).fk_adds(referenced(ctx, c, false))
                })
            });
        constraint_adds(t, true)
            .into_iter()
            .chain(partitions)
            .collect::<Vec<_>>()
    });
    let keys = changed_keys(&tables);
    let add = |fk: &PgConstraint| format!("ADD CONSTRAINT {} {}", quote_ident(&fk.name), fk.def);
    let keyed = (rekeyed(&tables, &keys).into_iter()).map(|(t, _, fk)| {
        let d = t
            .draft(t.alter(&add(fk)))
            .in_bundle(&t.key("constraint", &fk.name));
        readd(ctx, &tables, d, fk)
    });
    let elsewhere = (rekeyed_elsewhere(ctx, &keys).into_iter()).map(|r| {
        readd(
            ctx,
            &tables,
            elsewhere(ctx, r, &add(&r.constraint)),
            &r.constraint,
        )
    });
    new.chain(changed).chain(keyed).chain(elsewhere).collect()
}

/// §8.1-12: 없어진 테이블(다른 지울 테이블이 FK 로 참조하는 것은 나중에)과 하위 파티션
pub(super) fn drops(ctx: &Ctx) -> Vec<Draft> {
    let dropped: Vec<&PgTableDiff> = (ctx.diff.tables.iter())
        .filter(|d| d.op == Op::Drop)
        .collect();
    let names: Vec<String> = dropped.iter().map(|d| d.name.clone()).collect();
    // 나를 참조하는 지울 테이블이 먼저다
    let referencing = |name: &str| -> Vec<String> {
        (dropped.iter())
            .filter(|d| {
                (d.from.iter().flat_map(|t| &t.constraints)).any(|c| {
                    c.kind == PgConstraintKind::Foreign
                        && fk_target(ctx.schema(), &c.def).is_some_and(|(t, _)| t == name)
                })
            })
            .map(|d| d.name.clone())
            .filter(|n| n != name)
            .collect()
    };
    let tables = (dependency_order(&names, &referencing).into_iter()).filter_map(|name| {
        let t = dropped.iter().find(|d| d.name == name)?.from.as_ref()?;
        let sql = format!("DROP {} {}", keyword(t), ctx.name(&t.name));
        let unread = unreadable(&t.parse_error, &t.raw_ddl);
        Some(
            Draft::new(&t.name, Kind::Table, Op::Drop, sql)
                .absent()
                .unread_if(unread),
        )
    });
    let tables: Vec<Draft> = tables.collect();
    let paired = paired(ctx);
    let partitions = paired.iter().flat_map(|t| {
        let gone: Vec<&PgPartition> = (t.d.partitions.iter())
            .filter(|c| c.op == Op::Drop)
            .filter_map(|c| c.from.as_ref())
            .collect();
        // 지울 하위 파티션 아래의 파티션은 함께 사라진다
        (gone.iter())
            .filter(|p| !gone.iter().any(|q| q.name == p.of))
            .map(|p| {
                let object = if p.server.is_some() {
                    "FOREIGN TABLE"
                } else {
                    "TABLE"
                };
                t.draft(format!("DROP {object} {}", ctx.name(&p.name)))
                    .absent()
            })
            .collect::<Vec<_>>()
    });
    tables.into_iter().chain(partitions).collect()
}
