//! 컬럼 문장 (설계 §8.2): 더하기·지우기, 타입(USING 없음, 기본값은 DROP DEFAULT 뒤 다시 SET DEFAULT), 기본값, NOT NULL,
//! PG18 NOT NULL 이름, identity, 생성식(지웠다가 다시 더하기), 코멘트. 자동으로 만들지 않는 변경은 수동 확인이다
use super::Draft;
use super::order::ident;
use super::table::{Table, index_signature};
use crate::diff::{Change, Op};
use crate::pg::diff::effective_not_null_name as effective_name;
use crate::pg::lexer::{TokenKind, is_integer, quote_ident, quote_literal, tokens};
use crate::pg::model::{PgColumn, PgIdentity};
use crate::pg::print::{column_line, identity_clause};

const USING_NOTE: &str = "자동 형변환이 없으면 USING 식을 붙여야 합니다";
const ROUNDING_NOTE: &str =
    "numeric 소수 자릿수나 시간 소수 초 정밀도가 줄어 기존 값이 오류 없이 반올림됩니다";
/// typmod 가 없을 때 time·timestamp·interval 의 소수 초 정밀도
const DEFAULT_SECOND_PRECISION: u32 = 6;
const NOT_NULL_ADD_NOTE: &str = "DEFAULT 없는 NOT NULL 컬럼은 행이 있는 테이블에 더할 수 없습니다 — 기본값을 주거나, NOT NULL 없이 더해 값을 채운 뒤 SET NOT NULL 하세요";
const NO_INHERIT_REASON: &str = "NOT NULL 의 NO INHERIT 변경은 자동으로 만들지 않습니다";
const FDW_REASON: &str = "외부 테이블 컬럼 옵션 변경은 자동으로 만들지 않습니다";
const SERIAL_REASON: &str = "serial(기본값 시퀀스) ↔ identity 전환은 자동으로 만들지 않습니다";
const IDENTITY_REASON: &str = "identity 시퀀스 이름·옵션 글을 읽지 못해 자동으로 만들지 않습니다";
const IDENTITY_NAME_REASON: &str = "identity 시퀀스 이름이 BASE 와 다릅니다 — 이름(ALTER SEQUENCE … RENAME TO)과 종류·옵션 변경은 직접 맞추세요";
const VIRTUAL_REASON: &str =
    "VIRTUAL 생성 컬럼을 일반 컬럼으로 바꾸면 값을 잃으므로 자동으로 만들지 않습니다";
const TO_GENERATED_REASON: &str =
    "일반 컬럼을 생성 컬럼으로 바꾸려면 컬럼을 지우고 다시 만들어야 해 지금 값이 사라집니다";
const GENERATED_USE_REASON: &str = "생성 컬럼이 쓰는 컬럼이라 PG 가 타입 변경을 거부합니다 — 생성 컬럼을 지우고 다시 만들어야 합니다";
/// identity 시퀀스 옵션 (td-export 출력 순서)
const SEQUENCE_OPTIONS: [&str; 5] = [
    "START WITH",
    "INCREMENT BY",
    "MINVALUE",
    "MAXVALUE",
    "CACHE",
];

fn has(c: &Change<PgColumn>, field: &str) -> bool {
    c.fields.iter().any(|f| f == field)
}

/// `ADD COLUMN` 뒤 글 (미룬 기본값도 함께 — 그 시퀀스를 가진 테이블은 이미 있다)
fn add_line(c: &PgColumn) -> String {
    let line = column_line(&PgColumn {
        default_deferred: false,
        ..c.clone()
    });
    line.trim_start().to_owned()
}

pub(super) fn drops(t: &Table) -> Vec<Draft> {
    (t.d.columns.iter())
        .filter(|c| c.op == Op::Drop)
        .filter_map(|c| {
            let x = c.from.as_ref()?;
            let sql = t.alter(&format!("DROP COLUMN {}", quote_ident(&x.name)));
            Some(t.blocked(t.draft(sql).absent()))
        })
        .collect()
}

pub(super) fn adds(t: &Table) -> Vec<Draft> {
    (t.d.columns.iter())
        .filter(|c| c.op == Op::Add)
        .filter_map(|c| {
            let y = c.to.as_ref()?;
            // identity·생성 컬럼은 값을 PG 가 채운다
            let unfilled =
                y.not_null && y.default.is_none() && y.identity.is_none() && y.generated.is_none();
            let note = unfilled.then_some(NOT_NULL_ADD_NOTE);
            let d = t.draft(t.alter(&format!("ADD COLUMN {}", add_line(y))));
            Some(hold_unread_identity(d, [y]).notes(&note.into_iter().collect::<Vec<_>>()))
        })
        .collect()
}

/// 생성식 변경을 어떻게 낼까
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Generated {
    /// 생성식 변경이 없다
    Same,
    /// STORED 생성 컬럼을 일반 컬럼으로 (값을 지킨다, PG13+)
    DropExpression,
    /// 생성 컬럼끼리: 지웠다가 다시 더한다 (계산 값이라 잃는 데이터가 없다)
    Recreate,
    /// 값을 잃으므로 수동 (VIRTUAL → 일반, 일반 → 생성)
    Manual(&'static str),
}

fn generated(c: &Change<PgColumn>) -> Generated {
    let (Some(x), Some(y)) = (&c.from, &c.to) else {
        return Generated::Same;
    };
    if !has(c, "generated") {
        return Generated::Same;
    }
    match (&x.generated, &y.generated) {
        (Some(g), None) if g.stored => Generated::DropExpression,
        (Some(_), None) => Generated::Manual(VIRTUAL_REASON),
        (None, Some(_)) => Generated::Manual(TO_GENERATED_REASON),
        (Some(_), Some(_)) => Generated::Recreate,
        (None, None) => Generated::Same,
    }
}

/// 바뀐 컬럼. `regenerated` 면 생성식을 다시 만드는 컬럼만 낸다 — 새 식이 이번에 더하는 컬럼을 쓸 수 있어 컬럼 더하기 뒤에 온다
pub(super) fn changes(t: &Table, regenerated: bool) -> Vec<Draft> {
    (t.d.columns.iter())
        .filter(|c| matches!(c.op, Op::Modify | Op::Rename) && !c.fields.is_empty())
        .filter(|c| (generated(c) == Generated::Recreate) == regenerated)
        .flat_map(|c| change(t, c))
        .collect()
}

fn change(t: &Table, c: &Change<PgColumn>) -> Vec<Draft> {
    let (Some(x), Some(y)) = (&c.from, &c.to) else {
        return vec![];
    };
    let column = quote_ident(&y.name);
    let alter = |clause: &str| t.alter(&format!("ALTER COLUMN {column} {clause}"));
    let hint = |reason: &str| t.hint(reason).notes(&[&format!("컬럼 {column}")]);
    let manual = [
        ("fdwOptions", FDW_REASON),
        ("notNullNoInherit", NO_INHERIT_REASON),
    ]
    .into_iter()
    .filter(|(f, _)| has(c, f))
    .map(|(_, reason)| hint(reason));
    let serial = (x.identity.is_none() && y.identity.is_some() && x.default.is_some())
        || (x.identity.is_some() && y.identity.is_none() && y.default.is_some());
    let body = match generated(c) {
        _ if serial && has(c, "identity") => vec![hint(SERIAL_REASON)],
        Generated::Manual(reason) => vec![hint(reason)],
        Generated::Recreate => recreate(t, y),
        plan => {
            let drop_expression =
                (plan == Generated::DropExpression).then(|| t.draft(alter("DROP EXPRESSION")));
            // identity 를 빼면 DROP IDENTITY 가 DROP NOT NULL 보다 먼저다 (PG 는 identity 컬럼의 DROP NOT NULL 을 거부한다).
            // 더할 때는 SET NOT NULL 이 먼저다
            let identity = identity(c, x, y, &alter, t, &hint);
            let (early, late) = if y.identity.is_none() {
                (identity, vec![])
            } else {
                (vec![], identity)
            };
            (drop_expression.into_iter())
                .chain(early)
                .chain(retype(t, c, x, y, &alter))
                .chain(not_null(t, c, x, y, &alter))
                .chain(late)
                .collect()
        }
    };
    body.into_iter().chain(manual).collect()
}

/// typmod `(…)` 와 배열 `[]` 를 뺀 기본 타입 이름
fn base_type(t: &str) -> String {
    let mut depth = 0usize;
    let kept: String = (t.chars())
        .filter(|ch| match ch {
            '(' => {
                depth += 1;
                false
            }
            ')' => {
                depth = depth.saturating_sub(1);
                false
            }
            '[' | ']' => false,
            _ => depth == 0,
        })
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 첫 `(…)` 의 숫자들 (`numeric(12,2)` → [12, 2], `interval day to second(3)` → [3])
fn typmod(t: &str) -> Vec<u32> {
    let inner = (t.split_once('(')).and_then(|(_, rest)| rest.split_once(')'));
    (inner.into_iter())
        .flat_map(|(mods, _)| mods.split(','))
        .filter_map(|n| n.trim().parse().ok())
        .collect()
}

/// 기본 타입이 같고 값이 오류 없이 반올림되도록 좁힌다: numeric 소수 자릿수(typmod 가 없으면 제한 없음, `numeric(p)` 는 0),
/// time·timestamp·interval 소수 초 정밀도. 길이 typmod(`varchar(n)` 등)·numeric 전체 자릿수는 넘치면 오류로 멈추므로 아니다
fn rounds(x: &str, y: &str) -> bool {
    let base = base_type(x);
    if base != base_type(y) {
        return false;
    }
    let (a, b) = (typmod(x), typmod(y));
    if base == "numeric" {
        let scale = |m: &[u32]| m.first().map(|_| m.get(1).copied().unwrap_or(0));
        return match (scale(&a), scale(&b)) {
            (None, Some(_)) => true,
            (Some(from), Some(to)) => to < from,
            _ => false,
        };
    }
    // `time with time zone`·`timestamp without time zone`·`interval day to second` 처럼 뒤에 낱말이 붙는다
    let timed = ["time", "timestamp", "interval"]
        .iter()
        .any(|p| base.split(' ').next() == Some(p));
    let precision = |m: &[u32]| m.first().copied().unwrap_or(DEFAULT_SECOND_PRECISION);
    timed && precision(&b) < precision(&a)
}

/// 타입·콜레이션 변경 묶음: [DROP DEFAULT] → TYPE … [COLLATE …] → [SET DEFAULT]. 타입이 같아도 기본값 변경은 여기서 낸다
fn retype(
    t: &Table,
    c: &Change<PgColumn>,
    x: &PgColumn,
    y: &PgColumn,
    alter: &dyn Fn(&str) -> String,
) -> Vec<Draft> {
    let is_retype = has(c, "type") || has(c, "collation");
    if !is_retype {
        return (has(c, "default"))
            .then(|| match &y.default {
                Some(value) => t.draft(alter(&format!("SET DEFAULT {value}"))),
                None => t.draft(alter("DROP DEFAULT")),
            })
            .into_iter()
            .collect();
    }
    let key = t.key("retype", &y.name);
    let collate = y
        .collation
        .as_ref()
        .map(|co| format!(" COLLATE {co}"))
        .unwrap_or_default();
    let notes: Vec<&str> = [
        (base_type(&x.r#type) != base_type(&y.r#type), USING_NOTE),
        (rounds(&x.r#type, &y.r#type), ROUNDING_NOTE),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, note)| note)
    .collect();
    let drop_default = x.default.is_some().then(|| t.draft(alter("DROP DEFAULT")));
    let retyped = t
        .draft(alter(&format!("TYPE {}{collate}", y.r#type)))
        .notes(&notes);
    let retyped = match used_by_generated(t, x) {
        true => retyped.held(GENERATED_USE_REASON),
        false => retyped,
    };
    let set_default = (y.default.as_ref())
        .filter(|_| x.default.is_some() || has(c, "default"))
        .map(|value| t.draft(alter(&format!("SET DEFAULT {value}"))));
    (drop_default.into_iter())
        .chain([retyped])
        .chain(set_default)
        .map(|d| t.blocked(d.in_bundle(&key)))
        .collect()
}

/// 타입을 바꿀 때 남아 있는 BASE 생성 컬럼(먼저 지우는 것 빼고)이 이 컬럼을 쓴다 — PG 13–18 은 타입·콜레이션 변경을 거부한다
fn used_by_generated(t: &Table, x: &PgColumn) -> bool {
    let dropped = |name: &str| {
        (t.d.columns.iter())
            .any(|c| c.op == Op::Drop && c.from.as_ref().is_some_and(|f| f.name == name))
    };
    (t.from.columns.iter())
        .filter(|g| !dropped(&g.name))
        .filter_map(|g| g.generated.as_ref())
        .any(|g| mentions(&g.expr, &x.name))
}

/// NOT NULL 켜기·끄기와 PG18 NOT NULL 제약 이름
fn not_null(
    t: &Table,
    c: &Change<PgColumn>,
    x: &PgColumn,
    y: &PgColumn,
    alter: &dyn Fn(&str) -> String,
) -> Vec<Draft> {
    let rename = |from: String, to: String| {
        t.draft(t.alter(&format!(
            "RENAME CONSTRAINT {} TO {}",
            quote_ident(&from),
            quote_ident(&to)
        )))
    };
    let target_name = effective_name(&t.to.name, y);
    if has(c, "notNull") {
        if !y.not_null {
            return vec![t.draft(alter("DROP NOT NULL"))];
        }
        // PG18 은 SET NOT NULL 이 기본 이름의 제약을 만든다
        let made = effective_name(
            &t.to.name,
            &PgColumn {
                not_null_name: None,
                ..y.clone()
            },
        );
        let renamed = (y.not_null_name.is_some() && made != target_name).then(|| {
            rename(
                made.unwrap_or_default(),
                target_name.clone().unwrap_or_default(),
            )
        });
        return [t.draft(alter("SET NOT NULL"))]
            .into_iter()
            .chain(renamed)
            .collect();
    }
    if !has(c, "notNullName") {
        return vec![];
    }
    // PG18 은 이름 바꾸기 뒤에도 옛 제약 이름을 지키므로 BASE 이름은 BASE 테이블·컬럼으로 낸다
    match (effective_name(&t.from.name, x), target_name) {
        (Some(from), Some(to)) if from != to => vec![rename(from, to)],
        _ => vec![],
    }
}

/// td-export identity 옵션 글 `START WITH n INCREMENT BY n MINVALUE n MAXVALUE n CACHE n[ CYCLE]` 의 값(정수)과 CYCLE.
/// 유니코드 공백 전부(`split_whitespace`)로 낱말을 나눠 이 꼴만 받는다 — 다른 낱말(RESTART·OWNED BY 등)이 끼면 None (설계 §8.3)
fn identity_options(text: &str) -> Option<(Vec<(&'static str, String)>, bool)> {
    let mut words = text.split_whitespace();
    let mut values = vec![];
    for key in SEQUENCE_OPTIONS {
        let named = key.split(' ').all(|k| words.next() == Some(k));
        let value = words.next().filter(|v| named && is_integer(v))?;
        values.push((key, value.to_owned()));
    }
    match (words.next(), words.next()) {
        (None, _) => Some((values, false)),
        (Some("CYCLE"), None) => Some((values, true)),
        _ => None,
    }
}

/// 컬럼의 identity 옵션 글을 생성기가 읽지 못하면 그 글을 싣는 문장(identity 더하기·컬럼 더하기·새 테이블)은 수동이다
pub(super) fn hold_unread_identity<'a>(
    d: Draft,
    columns: impl IntoIterator<Item = &'a PgColumn>,
) -> Draft {
    let unread = (columns.into_iter())
        .filter_map(|c| c.identity.as_ref()?.options.as_deref())
        .any(|o| identity_options(o).is_none());
    if unread { d.held(IDENTITY_REASON) } else { d }
}

/// identity 더하기·빼기, 종류(ALWAYS·BY DEFAULT), 옵션 (`SET …` 절을 한 문장에)
fn identity(
    c: &Change<PgColumn>,
    x: &PgColumn,
    y: &PgColumn,
    alter: &dyn Fn(&str) -> String,
    t: &Table,
    hint: &dyn Fn(&str) -> Draft,
) -> Vec<Draft> {
    if !has(c, "identity") {
        return vec![];
    }
    match (&x.identity, &y.identity) {
        (None, Some(id)) => {
            let add = t.draft(alter(&format!("ADD{}", identity_clause(id))));
            vec![hold_unread_identity(add, [y])]
        }
        (Some(_), None) => vec![t.draft(alter("DROP IDENTITY"))],
        (Some(a), Some(b)) if a.sequence_name != b.sequence_name => {
            match (&a.sequence_name, &b.sequence_name) {
                (Some(from), Some(to)) => {
                    let note = format!("시퀀스 {from} → {to}");
                    vec![hint(IDENTITY_NAME_REASON).notes(&[&note])]
                }
                // 한쪽에 시퀀스 글이 없으면(괄호 없는 identity) 이름을 몰라 견줄 수 없다
                _ => vec![hint(IDENTITY_REASON)],
            }
        }
        (Some(a), Some(b)) => match identity_clauses(a, b) {
            Some(clauses) if clauses.is_empty() => vec![],
            Some(clauses) => vec![t.draft(alter(&clauses.join(" ")))],
            None => vec![hint(IDENTITY_REASON)],
        },
        (None, None) => vec![],
    }
}

/// 시퀀스 이름이 같은 두 identity 의 `SET …` 절. 옵션 글을 읽지 못하면 None
fn identity_clauses(a: &PgIdentity, b: &PgIdentity) -> Option<Vec<String>> {
    let kind = (a.always != b.always).then(|| {
        let kind = if b.always { "ALWAYS" } else { "BY DEFAULT" };
        format!("SET GENERATED {kind}")
    });
    let options = match (&a.options, &b.options) {
        (Some(p), Some(q)) => {
            let ((old, old_cycle), (new, new_cycle)) = (identity_options(p)?, identity_options(q)?);
            let numbers = (new.into_iter().zip(old))
                .filter(|(n, o)| n.1 != o.1)
                .map(|((key, value), _)| format!("SET {key} {value}"));
            let cycle = (old_cycle != new_cycle).then(|| {
                if new_cycle {
                    "SET CYCLE"
                } else {
                    "SET NO CYCLE"
                }
                .to_owned()
            });
            numbers.chain(cycle).collect()
        }
        (None, None) => vec![],
        _ => return None,
    };
    Some(kind.into_iter().chain(options).collect())
}

/// 정의 글이 컬럼 `column` 을 맨 이름으로 쓰는가 (한정자·`.` 뒤 이름·함수 이름·`::` 뒤 타입은 빼고)
fn mentions(text: &str, column: &str) -> bool {
    let words: Vec<(TokenKind, &str)> = (tokens(text).into_iter())
        .filter(|t| !matches!(t.kind, TokenKind::Space | TokenKind::Comment))
        .map(|t| (t.kind, &text[t.start..t.end]))
        .collect();
    let piece = |k: usize| words.get(k).map(|w| w.1);
    (0..words.len()).any(|k| {
        let prev = k.checked_sub(1).and_then(piece);
        ident(words[k].0, words[k].1).as_deref() == Some(column)
            && !matches!(prev, Some(".") | Some("::"))
            && !matches!(piece(k + 1), Some(".") | Some("("))
    })
}

/// 생성식 변경: 컬럼을 지웠다가 TARGET 정의로 더하고, DROP COLUMN 이 함께 지운(그대로인) 인덱스·제약을 다시 만든다
/// 4단계가 이름을 이미 바꿨으므로 TARGET 이름으로 지운다
fn recreate(t: &Table, y: &PgColumn) -> Vec<Draft> {
    let key = t.key("generated", &y.name);
    let drop = t.alter(&format!("DROP COLUMN {}", quote_ident(&y.name)));
    let add = t.alter(&format!("ADD COLUMN {}", add_line(y)));
    let untouched_index = |name: &str| !t.d.indexes.iter().any(|i| i.name == name);
    let untouched_constraint = |name: &str| !t.d.constraints.iter().any(|i| i.name == name);
    let indexes = (t.to.indexes.iter())
        .filter(|i| untouched_index(&i.name) && mentions(index_signature(i).1, &y.name))
        .map(|i| i.def.clone());
    let constraints = (t.to.constraints.iter())
        .filter(|k| untouched_constraint(&k.name) && mentions(&k.def, &y.name))
        .map(|k| {
            t.alter(&format!(
                "ADD CONSTRAINT {} {}",
                quote_ident(&k.name),
                k.def
            ))
        });
    ([drop, add].into_iter())
        .chain(indexes)
        .chain(constraints)
        .map(|sql| hold_unread_identity(t.blocked(t.draft(sql).in_bundle(&key)), [y]))
        .collect()
}

/// 새 컬럼·바뀐 컬럼의 코멘트. 다시 만든 생성 컬럼은 코멘트를 잃었으므로 다시 단다
pub(super) fn comments(t: &Table) -> Vec<Draft> {
    (t.d.columns.iter())
        .filter_map(|c| {
            let y = c.to.as_ref()?;
            let wanted = match c.op {
                Op::Add => y.comment.is_some(),
                Op::Modify | Op::Rename => {
                    has(c, "comment")
                        || (generated(c) == Generated::Recreate && y.comment.is_some())
                }
                Op::Drop => false,
            };
            let value = y
                .comment
                .as_deref()
                .map_or_else(|| "NULL".to_owned(), quote_literal);
            let sql = format!(
                "COMMENT ON COLUMN {}.{} IS {value}",
                t.target,
                quote_ident(&y.name)
            );
            wanted.then(|| t.draft(sql))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_type_drops_typmod_and_array() {
        assert_eq!(base_type("character varying(50)"), "character varying");
        assert_eq!(
            base_type("timestamp(3) with time zone"),
            "timestamp with time zone"
        );
        assert_eq!(base_type("numeric(12,2)[]"), "numeric");
    }

    #[test]
    fn identity_options_change_only_what_differs() {
        let id = |options: &str| PgIdentity {
            always: true,
            sequence_name: Some("\"s\".\"q\"".to_owned()),
            options: Some(options.to_owned()),
        };
        let a = id("START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1");
        let b = PgIdentity {
            always: false,
            ..id("START WITH 1 INCREMENT BY 5 MINVALUE 1 MAXVALUE 2147483647 CACHE 1 CYCLE")
        };
        assert_eq!(
            identity_clauses(&a, &b).unwrap(),
            [
                "SET GENERATED BY DEFAULT",
                "SET INCREMENT BY 5",
                "SET CYCLE"
            ]
        );
        assert!(identity_clauses(&a, &id("START 1")).is_none());
    }

    /// 최종 리뷰 B-C1 (4차): 옵션 글은 유니코드 공백 전부(`split_whitespace`)로 낱말을 나눠 td-export 꼴(값은 정수)만 받는다. 다른 낱말(RESTART·OWNED BY)이
    /// 끼면 읽지 못한 글이고, 받은 값은 낱말로 다시 써서 낸다
    #[test]
    fn identity_options_accept_only_the_td_export_shape() {
        let id = |options: &str| PgIdentity {
            always: true,
            sequence_name: Some("\"s\".\"q\"".to_owned()),
            options: Some(options.to_owned()),
        };
        let a = id("START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1");
        for forged in [
            "START WITH 1 INCREMENT BY 2\tRESTART\tWITH\t1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1",
            "START WITH 1 INCREMENT BY 2\nRESTART\n1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1",
            "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 2\tRESTART",
            "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1 CYCLE OWNED BY \"s\".\"t\".\"b\"",
            "START WITH 1 INCREMENT BY 1.5 MINVALUE 1 MAXVALUE 2147483647 CACHE 1",
        ] {
            assert!(identity_clauses(&a, &id(forged)).is_none(), "{forged:?}");
        }
        let spread = id("START WITH 1\tINCREMENT BY\n5 MINVALUE 1 MAXVALUE 2147483647 CACHE 1");
        assert_eq!(
            identity_clauses(&a, &spread).unwrap(),
            ["SET INCREMENT BY 5"]
        );
    }

    #[test]
    fn mentions_skips_qualified_and_function_names() {
        assert!(mentions("CHECK ((qty > 0))", "qty"));
        assert!(mentions("btree (\"Qty\")", "Qty"));
        assert!(!mentions("CHECK ((s.qty(1) > t.qty))", "qty"));
    }
}
