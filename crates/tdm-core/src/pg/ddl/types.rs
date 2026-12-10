//! 사용자 타입의 문장: enum 값 더하기(`ADD VALUE … BEFORE|AFTER`), 도메인 `ALTER DOMAIN`, 만들기·지우기.
//! enum 값 지우기·순서 바꾸기, 도메인 기본 타입, composite·range 정의 변경은 수동 확인이다 (설계 §8.4)
use super::order::{dependency_order, references};
use super::{Ctx, Draft, unreadable, without_semicolon};
use crate::ddl::Kind;
use crate::diff::{Change, Op};
use crate::pg::lexer::{TokenKind, quote_ident, quote_literal, read_ident, tokens};
use crate::pg::model::{PgType, PgTypeVariant};
use crate::pg::print::{qualified, type_statements};

const ENUM_REASON: &str = "enum 값을 지우거나 순서를 바꾸려면 타입을 다시 만들어야 합니다";
const ENUM_NOTE: &str = "새 enum 값은 이 문장을 커밋한 뒤에야 쓸 수 있습니다 — 한 트랜잭션으로 묶어 실행하면 그 값을 쓰는 뒤 문장이 실패합니다";
const DOMAIN_BASE_REASON: &str = "도메인의 기본 타입·콜레이션 변경은 자동으로 만들지 않습니다";
const DOMAIN_READ_REASON: &str = "도메인 정의를 읽지 못했습니다";
const OTHER_TYPE_REASON: &str =
    "composite 속성·range 정의 변경과 타입 종류 전환은 자동으로 만들지 않습니다";

fn draft(c: &Change<PgType>, sql: String) -> Draft {
    Draft::new(&c.name, Kind::Type, c.op, sql)
}

/// 정의 글(딸린 문장 포함)이 쓰는 같은 스키마 이름: composite 속성·배열 원소·domain 기반·range subtype 타입과 캐스트 타입
fn type_refs(schema: &str, t: &PgType) -> Vec<String> {
    let text = (std::iter::once(&t.def).chain(&t.extra))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    let r = references(schema, &text);
    (r.relations.into_iter().chain(r.casts))
        .filter(|n| *n != t.name)
        .collect()
}

/// 이름 순서대로 그 이름의 변경들
fn in_order<'a>(ctx: &'a Ctx, names: Vec<String>) -> Vec<&'a Change<PgType>> {
    (names.into_iter())
        .flat_map(|n| (ctx.diff.types.iter()).filter(move |c| c.name == n))
        .collect()
}

/// §8.1-5 의 타입 부분: 만들기와 바꾸기. TARGET 정의가 쓰는 타입이 먼저다 (서버가 넘기는 목록은 의존 순서가 아닐 수 있다 —
/// PG 객체는 처음 저장한 순서다). 서로 무관하면 입력 순서
pub(super) fn type_changes(ctx: &Ctx) -> Vec<Draft> {
    let names: Vec<String> = ctx.diff.types.iter().map(|c| c.name.clone()).collect();
    let uses = |name: &str| -> Vec<String> {
        (ctx.diff.types.iter())
            .filter(|c| c.name == name)
            .filter_map(|c| c.to.as_ref())
            .flat_map(|t| type_refs(ctx.schema(), t))
            .collect()
    };
    (in_order(ctx, dependency_order(&names, &uses)).into_iter())
        .flat_map(|c| match (c.op, &c.from, &c.to) {
            (_, _, Some(b)) if unreadable(&b.parse_error, &b.raw_ddl) => {
                let raw = b.raw_ddl.clone().unwrap_or_default();
                vec![draft(c, raw).unread_if(true)]
            }
            (Op::Add, _, Some(b)) => (without_semicolon(type_statements(b)).into_iter())
                .map(|sql| draft(c, sql).in_bundle(&format!("type:{}", c.name)))
                .collect(),
            (Op::Modify, Some(a), Some(b)) => modify(ctx, c, a, b),
            _ => vec![],
        })
        .collect()
}

fn modify(ctx: &Ctx, c: &Change<PgType>, a: &PgType, b: &PgType) -> Vec<Draft> {
    let target = ctx.name(&b.name);
    if unreadable(&a.parse_error, &a.raw_ddl) {
        return vec![draft(c, b.def.clone()).unread_if(true)];
    }
    match (a.type_kind, b.type_kind, &a.labels, &b.labels) {
        (PgTypeVariant::Enum, PgTypeVariant::Enum, Some(x), Some(y)) => {
            match enum_values(c, &target, x, y) {
                Some(drafts) => drafts,
                None => vec![draft(c, b.def.clone()).held(ENUM_REASON)],
            }
        }
        (PgTypeVariant::Domain, PgTypeVariant::Domain, ..) => {
            match (domain(ctx.schema(), a), domain(ctx.schema(), b)) {
                (Some(x), Some(y)) if x.base != y.base => {
                    vec![draft(c, b.def.clone()).held(DOMAIN_BASE_REASON)]
                }
                (Some(x), Some(y)) => domain_changes(c, &target, &x, &y),
                _ => vec![draft(c, b.def.clone()).held(DOMAIN_READ_REASON)],
            }
        }
        _ => vec![draft(c, b.def.clone()).held(OTHER_TYPE_REASON)],
    }
}

/// BASE 라벨이 TARGET 라벨 안에 같은 순서로 다 있으면 새 라벨을 TARGET 순서로 더한다 (앞 라벨 뒤, 맨 앞이면 남아 있는 첫 라벨 앞 —
/// 다음 라벨도 새것일 수 있다)
fn enum_values(
    c: &Change<PgType>,
    target: &str,
    base: &[String],
    labels: &[String],
) -> Option<Vec<Draft>> {
    let kept: Vec<&String> = labels.iter().filter(|l| base.contains(l)).collect();
    if kept.len() != base.len() || kept.iter().zip(base).any(|(k, b)| *k != b) {
        return None;
    }
    let added = (labels.iter().enumerate())
        .filter(|(_, l)| !base.contains(l))
        .map(|(i, l)| {
            let place = match (i.checked_sub(1).and_then(|p| labels.get(p)), kept.first()) {
                (Some(prev), _) => format!(" AFTER {}", quote_literal(prev)),
                (None, Some(first)) => format!(" BEFORE {}", quote_literal(first)),
                (None, None) => String::new(),
            };
            let sql = format!("ALTER TYPE {target} ADD VALUE {}{place}", quote_literal(l));
            draft(c, sql).notes(&[ENUM_NOTE])
        })
        .collect();
    Some(added)
}

/// `CREATE DOMAIN "s"."d" AS {base}[ COLLATE …][ DEFAULT …][ [CONSTRAINT "n" ]NOT NULL][ CONSTRAINT "c" CHECK …]…`
/// 와 뒤따르는 `ALTER DOMAIN … ADD CONSTRAINT "c" … NOT VALID` (형식 명세 §2.3)
#[derive(Debug, PartialEq)]
struct Domain {
    /// 기본 타입과 COLLATE
    base: String,
    default: Option<String>,
    /// NOT NULL 이면 Some(이름)
    not_null: Option<Option<String>>,
    /// (이름, 정의) — 뒤따르는 문장의 CHECK 는 정의에 `NOT VALID` 가 붙어 있다
    checks: Vec<(String, String)>,
}

/// 깊이 0 의 `COLLATE`·`DEFAULT`·`CONSTRAINT`·`NOT NULL` 앞에서 자른 조각들
fn clauses(text: &str) -> Vec<&str> {
    let words: Vec<(TokenKind, usize, &str)> = (tokens(text).into_iter())
        .filter(|t| !matches!(t.kind, TokenKind::Space | TokenKind::Comment))
        .map(|t| (t.kind, t.start, &text[t.start..t.end]))
        .collect();
    let mut depth = 0usize;
    let mut cuts = vec![0];
    for (k, (kind, start, word)) in words.iter().enumerate() {
        match (kind, *word) {
            (TokenKind::Punct, "(" | "[") => depth += 1,
            (TokenKind::Punct, ")" | "]") => depth = depth.saturating_sub(1),
            (TokenKind::Word, "COLLATE" | "DEFAULT" | "CONSTRAINT") if depth == 0 => {
                cuts.push(*start)
            }
            (TokenKind::Word, "NOT")
                if depth == 0 && words.get(k + 1).is_some_and(|w| w.2 == "NULL") =>
            {
                cuts.push(*start)
            }
            _ => {}
        }
    }
    cuts.push(text.len());
    (cuts.windows(2))
        .filter_map(|w| text.get(w[0]..w[1]))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn domain(schema: &str, t: &PgType) -> Option<Domain> {
    let target = qualified(schema, &t.name);
    let rest = t.def.strip_prefix(&format!("CREATE DOMAIN {target} AS "))?;
    let parts = clauses(rest);
    let (first, tail) = parts.split_first()?;
    let mut d = Domain {
        base: (*first).to_owned(),
        default: None,
        not_null: None,
        checks: vec![],
    };
    let mut named: Option<String> = None;
    for part in tail {
        if part.starts_with("COLLATE ") && d.default.is_none() && d.checks.is_empty() {
            d.base = format!("{} {part}", d.base);
        } else if let Some(x) = part.strip_prefix("DEFAULT ") {
            d.default = Some(x.to_owned());
        } else if *part == "NOT NULL" {
            d.not_null = Some(named.take());
        } else {
            let c = part.strip_prefix("CONSTRAINT ")?;
            let (name, n) = read_ident(c)?;
            match c[n..].trim() {
                "" => named = Some(name),
                def => d.checks.push((name, def.to_owned())),
            }
        }
    }
    let late = (t.extra.iter()).map(|x| {
        let c = x.strip_prefix(&format!("ALTER DOMAIN {target} ADD CONSTRAINT "))?;
        let (name, n) = read_ident(c)?;
        Some((name, c[n..].trim().to_owned()))
    });
    let late: Option<Vec<(String, String)>> = late.collect();
    // 다시 써서 원문과 같을 때만 믿는다
    (named.is_none() && print_domain(&target, &d) == t.def).then_some(())?;
    Some(Domain {
        checks: d.checks.into_iter().chain(late?).collect(),
        ..d
    })
}

fn print_domain(target: &str, d: &Domain) -> String {
    let default = d.default.as_ref().map(|x| format!(" DEFAULT {x}"));
    let not_null = d.not_null.as_ref().map(|name| match name {
        Some(n) => format!(" CONSTRAINT {} NOT NULL", quote_ident(n)),
        None => " NOT NULL".to_owned(),
    });
    let checks = (d.checks.iter()).map(|(n, def)| format!(" CONSTRAINT {} {def}", quote_ident(n)));
    let head = format!("CREATE DOMAIN {target} AS {}", d.base);
    [head]
        .into_iter()
        .chain(default)
        .chain(not_null)
        .chain(checks)
        .collect()
}

fn domain_changes(c: &Change<PgType>, target: &str, a: &Domain, b: &Domain) -> Vec<Draft> {
    let alter = |clause: String| draft(c, format!("ALTER DOMAIN {target} {clause}"));
    let default = (a.default != b.default).then(|| match &b.default {
        Some(x) => alter(format!("SET DEFAULT {x}")),
        None => alter("DROP DEFAULT".to_owned()),
    });
    // PG17+ 는 NOT NULL 도 이름 있는 제약이다. 기본 이름은 `{도메인}_not_null`
    let effective = |name: &Option<String>| {
        name.clone()
            .unwrap_or_else(|| format!("{}_not_null", c.name))
    };
    let not_null = match (&a.not_null, &b.not_null) {
        (None, Some(name)) => {
            let set = alter("SET NOT NULL".to_owned());
            let rename = (name.is_some()).then(|| {
                alter(format!(
                    "RENAME CONSTRAINT {} TO {}",
                    quote_ident(&effective(&None)),
                    quote_ident(&effective(name))
                ))
            });
            [Some(set), rename].into_iter().flatten().collect()
        }
        (Some(_), None) => vec![alter("DROP NOT NULL".to_owned())],
        (Some(x), Some(y)) if effective(x) != effective(y) => vec![alter(format!(
            "RENAME CONSTRAINT {} TO {}",
            quote_ident(&effective(x)),
            quote_ident(&effective(y))
        ))],
        _ => vec![],
    };
    let def_of = |d: &Domain, name: &str| {
        d.checks
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, x)| x.clone())
    };
    let drop = |name: &str| alter(format!("DROP CONSTRAINT {}", quote_ident(name)));
    let add = |name: &str, def: &str| alter(format!("ADD CONSTRAINT {} {def}", quote_ident(name)));
    let gone = (a.checks.iter())
        .filter(|(n, _)| def_of(b, n).is_none())
        .map(|(n, _)| drop(n).absent());
    let checks = (b.checks.iter()).flat_map(|(n, def)| match def_of(a, n) {
        None => vec![add(n, def)],
        Some(old) if old != *def => {
            let key = format!("domain:{}.{n}", c.name);
            vec![drop(n).in_bundle(&key), add(n, def).in_bundle(&key)]
        }
        Some(_) => vec![],
    });
    default
        .into_iter()
        .chain(not_null)
        .chain(gone)
        .chain(checks)
        .collect()
}

/// §8.1-12 의 타입 부분. 그 타입을 쓰는 지울 타입이 먼저다 (BASE 정의)
pub(super) fn type_drops(ctx: &Ctx) -> Vec<Draft> {
    let gone: Vec<&PgType> = (ctx.diff.types.iter())
        .filter(|c| c.op == Op::Drop)
        .filter_map(|c| c.from.as_ref())
        .collect();
    let names: Vec<String> = gone.iter().map(|t| t.name.clone()).collect();
    let users = |name: &str| -> Vec<String> {
        (gone.iter())
            .filter(|t| type_refs(ctx.schema(), t).iter().any(|n| n == name))
            .map(|t| t.name.clone())
            .collect()
    };
    (in_order(ctx, dependency_order(&names, &users)).into_iter())
        .filter(|c| c.op == Op::Drop)
        .filter_map(|c| {
            let t = c.from.as_ref()?;
            let keyword = match t.type_kind {
                PgTypeVariant::Domain => "DOMAIN",
                PgTypeVariant::Enum | PgTypeVariant::Composite | PgTypeVariant::Range => "TYPE",
            };
            let sql = format!("DROP {keyword} {}", ctx.name(&t.name));
            let unread = unreadable(&t.parse_error, &t.raw_ddl);
            Some(draft(c, sql).absent().unread_if(unread))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Fidelity;
    use crate::pg::model::PgTypeKind;

    fn domain_type(def: &str, extra: &[&str]) -> PgType {
        PgType {
            kind: PgTypeKind::Type,
            name: "d".to_owned(),
            type_kind: PgTypeVariant::Domain,
            labels: None,
            def: def.to_owned(),
            extra: extra.iter().map(|x| (*x).to_owned()).collect(),
            fidelity: Fidelity::Full,
            parse_error: None,
            raw_ddl: None,
        }
    }

    #[test]
    fn domain_parts_round_trip() {
        let t = domain_type(
            "CREATE DOMAIN \"s\".\"d\" AS character varying(10) COLLATE pg_catalog.\"C\" DEFAULT 'x'::character varying CONSTRAINT \"dn\" NOT NULL CONSTRAINT \"ck\" CHECK (((VALUE)::text IS NOT NULL))",
            &[
                "ALTER DOMAIN \"s\".\"d\" ADD CONSTRAINT \"late\" CHECK ((length((VALUE)::text) > 1)) NOT VALID",
            ],
        );
        let d = domain("s", &t).unwrap();
        assert_eq!(d.base, "character varying(10) COLLATE pg_catalog.\"C\"");
        assert_eq!(d.default.as_deref(), Some("'x'::character varying"));
        assert_eq!(d.not_null, Some(Some("dn".to_owned())));
        assert_eq!(
            d.checks.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            ["ck", "late"]
        );
        assert!(d.checks[1].1.ends_with(" NOT VALID"));
        // 모르는 조각이 있으면 읽지 않는다
        let dangling = domain_type("CREATE DOMAIN \"s\".\"d\" AS integer CONSTRAINT \"x\"", &[]);
        assert!(domain("s", &dangling).is_none());
    }
}
