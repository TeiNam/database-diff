//! 테이블 밖 객체의 문장: 뷰·MV, 함수·프로시저, 시퀀스, 확장 (타입은 types.rs)
use super::guard::ROUTINE_HEAD;
use super::order::{absent_view_key, references, unique};
use super::{Ctx, Draft, unreadable, view_kind, without_semicolon};
use crate::ddl::Kind;
use crate::diff::{Change, Op};
use crate::pg::lexer::{is_integer, quote_ident, quote_literal};
use crate::pg::model::{
    PgExtension, PgRoutine, PgRoutineKind, PgSequence, PgView, PgViewKind, SEQUENCE_TYPES,
};
use crate::pg::print::{print_sequence, view_statements};

const GRANT_NOTE: &str = "다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요";
const EXECUTE_NOTE: &str = "지우고 다시 만들면 EXECUTE 권한이 처음 상태로 돌아갑니다(새 함수·프로시저는 PUBLIC 이 EXECUTE 할 수 있습니다) — td-export 는 권한을 내지 않으니 REVOKE·GRANT 를 따로 다시 하세요";
const EXTENSION_DROP_REASON: &str =
    "확장은 데이터베이스 전체에서 쓰므로 다른 스키마가 쓰지 않는지 확인한 뒤 지우세요";
const EXTENSION_SCHEMA_REASON: &str = "확장의 스키마 변경은 자동으로 만들지 않습니다";
const ROUTINE_NAME_REASON: &str = "루틴 이름에서 인자 목록을 읽지 못했습니다";

fn view_keyword(kind: PgViewKind) -> &'static str {
    match kind {
        PgViewKind::View => "VIEW",
        PgViewKind::MaterializedView => "MATERIALIZED VIEW",
    }
}

/// 이름의 뷰 변경과 BASE·TARGET 정의 (바뀌지 않은 뷰는 양쪽이 같다)
fn view_sides<'a>(
    ctx: &'a Ctx,
    name: &str,
) -> (
    Option<&'a Change<PgView>>,
    Option<&'a PgView>,
    Option<&'a PgView>,
) {
    let change = ctx.diff.views.iter().find(|c| c.name == name);
    let kept = ctx.diff.unchanged_views.iter().find(|v| v.name == name);
    match change {
        Some(c) => (Some(c), c.from.as_ref(), c.to.as_ref()),
        None => (None, kept, kept),
    }
}

fn view_unread(v: Option<&PgView>) -> bool {
    v.is_some_and(|v| unreadable(&v.parse_error, &v.raw_ddl))
}

/// §8.1-2: 다시 만들 뷰와 없어진 뷰 (BASE 이름·종류)
pub(super) fn view_drops(ctx: &Ctx) -> Vec<Draft> {
    (ctx.views.drops.iter())
        .filter_map(|name| {
            let (change, from, to) = view_sides(ctx, name);
            let view = from?;
            let sql = format!("DROP {} {}", view_keyword(view.kind), ctx.name(name));
            let absent = change.is_some_and(|c| c.op == Op::Drop);
            let unread = view_unread(from) || view_unread(to);
            let op = if absent { Op::Drop } else { Op::Modify };
            let draft = Draft::new(name, view_kind(view.kind), op, sql).unread_if(unread);
            Some(match ctx.views.recreated.get(name) {
                Some(key) => draft.notes(&[GRANT_NOTE]).in_bundle(key),
                None => draft.absent().in_bundle(&absent_view_key(name)),
            })
        })
        .collect()
}

/// §8.1-10: 뷰·MV 만들기(의존 순) → 인덱스·코멘트 → MV 마다 REFRESH. 다시 만들지 않는 뷰는 코멘트·MV 인덱스만 바꾼다
pub(super) fn view_creates(ctx: &Ctx) -> Vec<Draft> {
    let creates = (ctx.views.creates.iter()).flat_map(|name| {
        let (change, from, to) = view_sides(ctx, name);
        let Some(view) = to else {
            return vec![];
        };
        let op = if change.is_some_and(|c| c.op == Op::Add) {
            Op::Add
        } else {
            Op::Modify
        };
        let unread = view_unread(from) || view_unread(to);
        let drafts = create_view(ctx, view, op);
        // 새 뷰도 만들기·인덱스·코멘트·REFRESH 가 한 묶음이다
        let bundle =
            (ctx.views.recreated.get(name).cloned()).unwrap_or_else(|| format!("view:{name}"));
        (drafts.into_iter())
            .map(|d| d.unread_if(unread).in_bundle(&bundle))
            .collect()
    });
    let targeted = (ctx.diff.views.iter())
        .filter(|c| c.op == Op::Modify && !ctx.views.recreated.contains_key(&c.name))
        .flat_map(|c| view_changes(ctx, c));
    creates.chain(targeted).collect()
}

fn create_view(ctx: &Ctx, v: &PgView, op: Op) -> Vec<Draft> {
    let kind = view_kind(v.kind);
    if unreadable(&v.parse_error, &v.raw_ddl) {
        let raw = v.raw_ddl.clone().unwrap_or_default();
        return vec![Draft::new(&v.name, kind, op, raw)];
    }
    let refs = references(ctx.schema(), &v.body).relations;
    let reads: Vec<String> = refs.into_iter().filter(|n| *n != v.name).collect();
    let statements = without_semicolon(view_statements(ctx.schema(), v));
    let refresh = (v.kind == PgViewKind::MaterializedView).then(|| {
        let sql = format!("REFRESH MATERIALIZED VIEW {}", ctx.name(&v.name));
        Draft::new(&v.name, kind, Op::Modify, sql)
    });
    (statements.into_iter().enumerate())
        .map(|(i, sql)| {
            let d = Draft::new(&v.name, kind, op, sql);
            if i == 0 { d.reads(reads.clone()) } else { d }
        })
        .chain(refresh)
        .collect()
}

fn comment_sql(object: &str, target: &str, text: Option<&str>) -> String {
    let value = text.map_or_else(|| "NULL".to_owned(), quote_literal);
    format!("COMMENT ON {object} {target} IS {value}")
}

/// 다시 만들지 않는 뷰의 코멘트·컬럼 코멘트·MV 인덱스 변경
fn view_changes(ctx: &Ctx, c: &Change<PgView>) -> Vec<Draft> {
    let (Some(from), Some(to)) = (&c.from, &c.to) else {
        return vec![];
    };
    let kind = view_kind(to.kind);
    let draft = |sql: String| Draft::new(&to.name, kind, Op::Modify, sql);
    let target = ctx.name(&to.name);
    let has = |f: &str| c.fields.iter().any(|x| x == f);
    let comment = (has("comment")).then(|| {
        draft(comment_sql(
            view_keyword(to.kind),
            &target,
            to.comment.as_deref(),
        ))
    });
    let column_text = |v: &PgView, column: &str| {
        (v.column_comments.iter())
            .find(|cc| cc.column == column)
            .map(|cc| cc.comment.clone())
    };
    let columns = unique(
        (to.column_comments.iter().chain(&from.column_comments)).map(|cc| cc.column.clone()),
    );
    let column_comments = (columns.into_iter())
        .filter(|col| has("columnComments") && column_text(from, col) != column_text(to, col))
        .map(|col| {
            let target = format!("{target}.{}", quote_ident(&col));
            draft(comment_sql(
                "COLUMN",
                &target,
                column_text(to, &col).as_deref(),
            ))
        });
    let indexes = if has("indexes") {
        mv_index_changes(ctx, from, to)
    } else {
        vec![]
    };
    comment
        .into_iter()
        .chain(column_comments)
        .chain(indexes)
        .collect()
}

/// MV 인덱스는 이름으로 짝짓는다: 없어진 것은 지우고, 정의가 바뀐 것은 지웠다가 만들고, 새것은 만든다
fn mv_index_changes(ctx: &Ctx, from: &PgView, to: &PgView) -> Vec<Draft> {
    let kind = view_kind(to.kind);
    let drop = |name: &str| {
        Draft::new(
            &to.name,
            kind,
            Op::Modify,
            format!("DROP INDEX {}", ctx.name(name)),
        )
    };
    let gone = (from.indexes.iter())
        .filter(|i| !to.indexes.iter().any(|j| j.name == i.name))
        .map(|i| drop(&i.name).absent());
    let replaced = (to.indexes.iter()).flat_map(|j| {
        let old = from.indexes.iter().find(|i| i.name == j.name);
        let key = format!("index:{}", j.name);
        let create = Draft::new(&to.name, kind, Op::Modify, j.def.clone());
        match old {
            None => vec![create],
            Some(i) if i.def != j.def || i.table != j.table => {
                vec![drop(&i.name).in_bundle(&key), create.in_bundle(&key)]
            }
            Some(_) => vec![],
        }
    });
    gone.chain(replaced).collect()
}

fn routine_kind(kind: PgRoutineKind) -> (Kind, &'static str) {
    match kind {
        PgRoutineKind::Function => (Kind::Function, "FUNCTION"),
        PgRoutineKind::Procedure => (Kind::Procedure, "PROCEDURE"),
    }
}

/// `DROP FUNCTION "s"."f"(identity 인자 타입)` — 인자는 객체 이름 `f(…)` 의 괄호 부분이다
fn drop_routine(ctx: &Ctx, r: &PgRoutine, op: Op) -> Draft {
    let (kind, keyword) = routine_kind(r.kind);
    let unread = unreadable(&r.parse_error, &r.raw_ddl);
    match r
        .name
        .strip_prefix(r.fname.as_str())
        .filter(|a| a.starts_with('('))
    {
        Some(args) => {
            let sql = format!("DROP {keyword} {}{args}", ctx.name(&r.fname));
            Draft::new(&r.name, kind, op, sql).unread_if(unread)
        }
        None => Draft::hint(&r.name, kind, op, ROUTINE_NAME_REASON),
    }
}

/// §8.1-3: 인자 이름·반환 타입·종류가 바뀌어 `CREATE OR REPLACE` 로 바꿀 수 없는 루틴의 옛 것
pub(super) fn routine_drops(ctx: &Ctx) -> Vec<Draft> {
    (ctx.diff.routines.iter())
        .filter(|c| ctx.replaced.contains(&c.name))
        .filter_map(|c| {
            let key = format!("routine:{}", c.name);
            let drop = drop_routine(ctx, c.from.as_ref()?, Op::Modify);
            Some(drop.notes(&[EXECUTE_NOTE]).in_bundle(&key))
        })
        .collect()
}

/// §8.1-6·9: 루틴 만들기·바꾸기 (`SET check_function_bodies = false;` + TARGET 원문). `after_tables` 는 행 타입 루틴
pub(super) fn routines(ctx: &Ctx, after_tables: bool) -> Vec<Draft> {
    (ctx.diff.routines.iter())
        .filter(|c| matches!(c.op, Op::Add | Op::Modify))
        .filter_map(|c| {
            let r = c.to.as_ref()?;
            if r.after_tables != after_tables {
                return None;
            }
            let (kind, _) = routine_kind(r.kind);
            let unread = unreadable(&r.parse_error, &r.raw_ddl)
                || c.from
                    .as_ref()
                    .is_some_and(|f| unreadable(&f.parse_error, &f.raw_ddl));
            let body = match &r.raw_ddl {
                Some(raw) if unread => raw.clone(),
                _ => format!("{ROUTINE_HEAD}\n{}", r.def),
            };
            let d = Draft::new(&r.name, kind, c.op, body)
                .routine()
                .unread_if(unread);
            Some(if ctx.replaced.contains(&c.name) {
                d.in_bundle(&format!("routine:{}", c.name))
            } else {
                d
            })
        })
        .collect()
}

/// §8.1-5: 확장 → 타입 → 시퀀스 만들기·바꾸기
pub(super) fn preamble(ctx: &Ctx) -> Vec<Draft> {
    let extensions = ctx.diff.extensions.iter().flat_map(|c| extension(ctx, c));
    let types = super::types::type_changes(ctx);
    let sequences = ctx.diff.sequences.iter().flat_map(|c| sequence(ctx, c));
    extensions.chain(types).chain(sequences).collect()
}

/// 확장 스키마가 파일 스키마·public·pg_* 가 아니면 td-export 처럼 그 스키마를 먼저 만든다
fn extension(ctx: &Ctx, c: &Change<PgExtension>) -> Vec<Draft> {
    let draft = |sql: String| Draft::new(&c.name, Kind::Extension, c.op, sql);
    match (c.op, &c.to) {
        (Op::Add, Some(e)) => {
            let own =
                e.schema == ctx.schema() || e.schema == "public" || e.schema.starts_with("pg_");
            let schema = (!own).then(|| {
                draft(format!(
                    "CREATE SCHEMA IF NOT EXISTS {}",
                    quote_ident(&e.schema)
                ))
            });
            let create = draft(format!(
                "CREATE EXTENSION IF NOT EXISTS {} WITH SCHEMA {} CASCADE",
                quote_ident(&e.name),
                quote_ident(&e.schema)
            ));
            schema.into_iter().chain([create]).collect()
        }
        (Op::Modify, Some(e)) => {
            let sql = format!(
                "ALTER EXTENSION {} SET SCHEMA {}",
                quote_ident(&e.name),
                quote_ident(&e.schema)
            );
            vec![draft(sql).held(EXTENSION_SCHEMA_REASON)]
        }
        _ => vec![],
    }
}

/// 원문을 다 읽지 못했거나 타입·숫자 칸이 생성기 꼴(파서가 읽는 꼴: smallint·integer·bigint, 정수)이 아닌 시퀀스 — 그 글을 SQL 에
/// 싣지 않고 모든 문장을 수동으로 둔다 (설계 §8.3)
fn unread_sequence(s: &PgSequence) -> bool {
    let typed = (s.data_type.as_deref()).is_none_or(|t| SEQUENCE_TYPES.contains(&t));
    let numbers = [&s.start, &s.increment, &s.min, &s.max, &s.cache];
    unreadable(&s.parse_error, &s.raw_ddl) || !typed || !numbers.iter().all(|n| is_integer(n))
}

fn sequence(ctx: &Ctx, c: &Change<PgSequence>) -> Vec<Draft> {
    let draft = |sql: String| Draft::new(&c.name, Kind::Sequence, c.op, sql);
    let unread = |s: &Option<PgSequence>| s.as_ref().is_some_and(unread_sequence);
    let is_unread = unread(&c.from) || unread(&c.to);
    match (c.op, &c.from, &c.to) {
        (Op::Add, _, Some(s)) => {
            let printed = print_sequence(ctx.schema(), s);
            let sql = printed.strip_suffix(';').unwrap_or(&printed).to_owned();
            vec![draft(sql).unread_if(is_unread)]
        }
        (Op::Modify, _, Some(b)) if is_unread => {
            let raw = b
                .raw_ddl
                .clone()
                .unwrap_or_else(|| print_sequence(ctx.schema(), b));
            vec![draft(raw).unread_if(true)]
        }
        (Op::Modify, Some(a), Some(b)) => {
            let options = sequence_options(a, b);
            let alter = (!options.is_empty()).then(|| {
                draft(format!(
                    "ALTER SEQUENCE {} {}",
                    ctx.name(&b.name),
                    options.join(" ")
                ))
            });
            // 소유가 바뀌면 먼저 푼다: 8단계의 DROP COLUMN·DROP TABLE 이 옛 소유 시퀀스를 함께 지우기 때문이다.
            // 새 소유는 sequence_owners 가 테이블 변경 뒤에 단다
            let disown = (a.owned_by.is_some() && a.owned_by != b.owned_by).then(|| {
                draft(format!(
                    "ALTER SEQUENCE {} OWNED BY NONE",
                    ctx.name(&b.name)
                ))
            });
            alter.into_iter().chain(disown).collect()
        }
        _ => vec![],
    }
}

/// 바뀐 시퀀스 옵션 절 (TARGET 값)
fn sequence_options(a: &PgSequence, b: &PgSequence) -> Vec<String> {
    let data_type = (a.data_type != b.data_type)
        .then(|| format!("AS {}", b.data_type.as_deref().unwrap_or("bigint")));
    let pairs = [
        ("START WITH", &a.start, &b.start),
        ("INCREMENT BY", &a.increment, &b.increment),
        ("MINVALUE", &a.min, &b.min),
        ("MAXVALUE", &a.max, &b.max),
        ("CACHE", &a.cache, &b.cache),
    ];
    let numbers = (pairs.into_iter())
        .filter(|(_, x, y)| x != y)
        .map(|(key, _, y)| format!("{key} {y}"));
    let cycle = (a.cycle != b.cycle).then(|| if b.cycle { "CYCLE" } else { "NO CYCLE" }.to_owned());
    data_type.into_iter().chain(numbers).chain(cycle).collect()
}

/// 새로 만들거나 소유가 바뀐 시퀀스의 `OWNED BY` (있는 테이블 쪽, 테이블 변경 뒤). 새 테이블 쪽은 그 테이블 블록이 낸다
pub(super) fn sequence_owners(ctx: &Ctx) -> Vec<Draft> {
    let is_new_table =
        |name: &str| (ctx.diff.tables.iter()).any(|d| d.op == Op::Add && d.name == name);
    (ctx.diff.sequences.iter())
        .filter(|c| c.op == Op::Add || c.fields.iter().any(|f| f == "ownedBy"))
        .filter_map(|c| {
            let s = c.to.as_ref()?;
            let owner = s.owned_by.as_ref()?;
            if is_new_table(&owner.table) || unread_sequence(s) {
                return None;
            }
            let sql = format!(
                "ALTER SEQUENCE {} OWNED BY {}.{}",
                ctx.name(&s.name),
                ctx.name(&owner.table),
                quote_ident(&owner.column)
            );
            Some(Draft::new(&s.name, Kind::Sequence, c.op, sql))
        })
        .collect()
}

/// 지울 테이블·컬럼이 소유한 시퀀스는 PG 가 함께 지운다
fn owner_dropped(ctx: &Ctx, s: &PgSequence) -> bool {
    let Some(owner) = &s.owned_by else {
        return false;
    };
    (ctx.diff.tables.iter()).any(|d| {
        let base = d.old_name.as_deref().unwrap_or(&d.name);
        base == owner.table
            && (d.op == Op::Drop
                || (d.columns.iter()).any(|c| c.op == Op::Drop && c.name == owner.column))
    })
}

/// §8.1-12: 없어진 함수·프로시저 → 시퀀스 → 타입 → 확장 (테이블·하위 파티션은 table.rs 가 먼저 낸다)
pub(super) fn drops(ctx: &Ctx) -> Vec<Draft> {
    let routines = (ctx.diff.routines.iter())
        .filter(|c| c.op == Op::Drop)
        .filter_map(|c| Some(drop_routine(ctx, c.from.as_ref()?, Op::Drop).absent()));
    let sequences = (ctx.diff.sequences.iter())
        .filter(|c| c.op == Op::Drop)
        .filter_map(|c| c.from.as_ref())
        .filter(|s| !owner_dropped(ctx, s))
        .map(|s| {
            let sql = format!("DROP SEQUENCE {}", ctx.name(&s.name));
            let unread = unreadable(&s.parse_error, &s.raw_ddl);
            Draft::new(&s.name, Kind::Sequence, Op::Drop, sql)
                .absent()
                .unread_if(unread)
        });
    let types = super::types::type_drops(ctx);
    let extensions = (ctx.diff.extensions.iter())
        .filter(|c| c.op == Op::Drop)
        .map(|c| {
            let sql = format!("DROP EXTENSION {}", quote_ident(&c.name));
            Draft::new(&c.name, Kind::Extension, Op::Drop, sql)
                .absent()
                .held(EXTENSION_DROP_REASON)
        });
    routines
        .chain(sequences)
        .chain(types)
        .chain(extensions)
        .collect()
}
