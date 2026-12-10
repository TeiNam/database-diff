//! 순서 정하기: 정의 글의 `{schema}.{이름}` 참조, 다시 만들 뷰·MV, 의존 순서 (설계 §8.1-2·10).
//! 참조는 td-export 처럼 정의 텍스트에서 찾는다 — 이름 해석은 하지 않으므로 넉넉하게(더 많이) 다시 만든다
use std::collections::{HashMap, HashSet};

use crate::diff::Op;
use crate::pg::diff::PgSchemaDiff;
use crate::pg::lexer::{TokenKind, tokens};
use crate::pg::model::PgView;

/// 다시 만들어야 하는 정의 변경 (코멘트·컬럼 코멘트·MV 인덱스만 바뀐 뷰는 그 문장만 낸다)
const DEFINITION_FIELDS: [&str; 5] = ["kind", "options", "checkOption", "body", "rawDdl"];
/// 이 컬럼 변경이 있는 테이블을 읽는 뷰는 ALTER 를 막는다
const BLOCKING_COLUMN_FIELDS: [&str; 3] = ["type", "collation", "generated"];

/// 정의 글이 `{schema}.{이름}` 으로 가리키는 것. 이름 뒤에 `(` 가 오면 함수이고, `::` 뒤는 캐스트 타입이다
#[derive(Debug, Default)]
pub(super) struct Refs {
    pub relations: Vec<String>,
    pub functions: Vec<String>,
    pub casts: Vec<String>,
}

pub(super) fn ident(kind: TokenKind, piece: &str) -> Option<String> {
    match kind {
        TokenKind::Word => Some(piece.to_owned()),
        TokenKind::QuotedIdent => (piece.strip_prefix('"'))
            .and_then(|s| s.strip_suffix('"'))
            .map(|s| s.replace("\"\"", "\"")),
        _ => None,
    }
}

pub(super) fn references(schema: &str, text: &str) -> Refs {
    let words: Vec<(TokenKind, &str)> = (tokens(text).into_iter())
        .filter(|t| !matches!(t.kind, TokenKind::Space | TokenKind::Comment))
        .map(|t| (t.kind, &text[t.start..t.end]))
        .collect();
    let piece = |k: usize| words.get(k).map(|w| w.1);
    let found: Vec<(String, Ref)> = (0..words.len())
        .filter_map(|k| {
            let (kind, word) = words[k];
            let prev = k.checked_sub(1).and_then(piece);
            let is_qualifier = ident(kind, word).as_deref() == Some(schema)
                && piece(k + 1) == Some(".")
                && prev != Some(".");
            if !is_qualifier {
                return None;
            }
            let (name_kind, name) = *words.get(k + 2)?;
            let what = match (prev, piece(k + 3)) {
                (Some("::"), _) => Ref::Cast,
                (_, Some("(")) => Ref::Function,
                _ => Ref::Relation,
            };
            Some((ident(name_kind, name)?, what))
        })
        .collect();
    let names = |what: Ref| {
        unique(
            (found.iter())
                .filter(|(_, w)| *w == what)
                .map(|(n, _)| n.clone()),
        )
    };
    Refs {
        relations: names(Ref::Relation),
        functions: names(Ref::Function),
        casts: names(Ref::Cast),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ref {
    Relation,
    Function,
    Cast,
}

/// 처음 나온 순서를 지켜 겹친 것을 뺀다
pub(super) fn unique(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    names.filter(|n| seen.insert(n.clone())).collect()
}

/// 의존하는 것이 먼저 오게 늘어놓는다. 서로 무관하면 입력 순서를 지키고, 순환은 입력 순서로 끊는다
pub(super) fn dependency_order(
    names: &[String],
    deps: &dyn Fn(&str) -> Vec<String>,
) -> Vec<String> {
    fn visit(
        name: &str,
        names: &[String],
        deps: &dyn Fn(&str) -> Vec<String>,
        seen: &mut HashSet<String>,
        out: &mut Vec<String>,
    ) {
        if !seen.insert(name.to_owned()) {
            return;
        }
        for dep in deps(name).iter().filter(|d| names.contains(d)) {
            visit(dep, names, deps, seen, out);
        }
        out.push(name.to_owned());
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for name in names {
        visit(name, names, deps, &mut seen, &mut out);
    }
    out
}

/// 지울 뷰·만들 뷰와 그 순서
#[derive(Debug, Default)]
pub(super) struct ViewPlan {
    /// 지울 뷰·MV (BASE 정의를 참조하는 것부터): 다시 만들 것과 없어진 것
    pub drops: Vec<String>,
    /// 만들 뷰·MV (의존 순, TARGET 정의): 다시 만들 것과 새것
    pub creates: Vec<String>,
    /// 다시 만드는 뷰 → 묶음 열쇠 (서로 참조로 이어진 것끼리 한 묶음)
    pub recreated: HashMap<String, String>,
}

/// 바뀌는 테이블을 읽는 뷰·MV 와 정의가 바뀐 뷰·MV, 지우고 다시 만드는 함수를 부르는 뷰, 그리고 그것들을 읽는 뷰는
/// 지웠다가(의존 역순) 다시 만든다. 없어진 뷰도 테이블 변경보다 먼저 지운다 (남겨 두면 컬럼 변경·테이블 삭제를 막는다)
pub(super) fn view_plan(diff: &PgSchemaDiff, replaced: &HashSet<String>) -> ViewPlan {
    let schema = diff.schema.as_str();
    let base: Vec<&PgView> = (diff.views.iter().filter_map(|c| c.from.as_ref()))
        .chain(&diff.unchanged_views)
        .collect();
    let target: Vec<&PgView> = (diff.views.iter().filter_map(|c| c.to.as_ref()))
        .chain(&diff.unchanged_views)
        .collect();
    let base_refs: HashMap<&str, Refs> = (base.iter())
        .map(|v| (v.name.as_str(), references(schema, &v.body)))
        .collect();
    let target_refs: HashMap<&str, Refs> = (target.iter())
        .map(|v| (v.name.as_str(), references(schema, &v.body)))
        .collect();
    let tables = changing_tables(diff);
    let functions: HashSet<&str> = (diff.routines.iter())
        .filter(|c| replaced.contains(&c.name))
        .filter_map(|c| c.from.as_ref().map(|r| r.fname.as_str()))
        .collect();
    let redefined = |name: &str| {
        (diff.views.iter()).any(|c| {
            c.name == name
                && c.op == Op::Modify
                && (c.fields.iter()).any(|f| DEFINITION_FIELDS.contains(&f.as_str()))
        })
    };
    let blocked = |r: &Refs| {
        r.relations.iter().any(|n| tables.contains(n.as_str()))
            || r.functions.iter().any(|n| functions.contains(n.as_str()))
    };
    // 다시 만들 뷰: 씨앗에서 BASE 참조를 거꾸로 따라 닫는다
    let mut set: Vec<String> = (base.iter())
        .filter(|v| in_target(&target, &v.name))
        .filter(|v| redefined(&v.name) || base_refs.get(v.name.as_str()).is_some_and(blocked))
        .map(|v| v.name.clone())
        .collect();
    loop {
        let more: Vec<String> = (base.iter())
            .filter(|v| !set.contains(&v.name) && in_target(&target, &v.name))
            .filter(|v| {
                (base_refs.get(v.name.as_str()))
                    .is_some_and(|r| r.relations.iter().any(|n| set.contains(n)))
            })
            .map(|v| v.name.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        set.extend(more);
    }
    let absent = (diff.views.iter())
        .filter(|c| c.op == Op::Drop)
        .map(|c| c.name.clone());
    let added: Vec<&str> = (diff.views.iter())
        .filter(|c| c.op == Op::Add)
        .map(|c| c.name.as_str())
        .collect();
    let refs_of = |refs: &HashMap<&str, Refs>, name: &str| {
        refs.get(name)
            .map(|r| r.relations.clone())
            .unwrap_or_default()
    };
    // BASE 순서로 늘어놓은 뒤 의존 순서를 정한다. 지울 때는 나를 읽는 뷰가 먼저다
    let in_base = |names: Vec<String>| -> Vec<String> {
        (base.iter())
            .map(|v| v.name.clone())
            .filter(|n| names.contains(n))
            .collect()
    };
    let to_drop = in_base(set.iter().cloned().chain(absent).collect());
    let readers = |name: &str| -> Vec<String> {
        (to_drop.iter())
            .filter(|v| refs_of(&base_refs, v).iter().any(|r| r == name))
            .cloned()
            .collect()
    };
    let drops = dependency_order(&to_drop, &readers);
    // 다시 만들 것(BASE 순서) 다음에 새것(TARGET 순서)
    let to_create: Vec<String> = (in_base(set.clone()).into_iter())
        .chain(added.iter().map(|n| (*n).to_owned()))
        .collect();
    let creates = dependency_order(&to_create, &|n| refs_of(&target_refs, n));
    let edges = (set.iter()).flat_map(|v| {
        let linked = refs_of(&base_refs, v)
            .into_iter()
            .chain(refs_of(&target_refs, v));
        linked.map(move |w| (v.clone(), w))
    });
    let recreated = components(&set, edges.filter(|(_, w)| set.contains(w)).collect());
    ViewPlan {
        drops,
        creates,
        recreated,
    }
}

/// 없어진 뷰·MV 의 DROP 묶음 열쇠
pub(super) fn absent_view_key(name: &str) -> String {
    format!("absent-view:{name}")
}

/// BASE 정의(다 읽지 못했으면 원문)가 `table`(BASE 이름)을 읽는 없어진 뷰·MV 의 DROP 묶음 열쇠. 그 DROP 이 수동이면 남은 뷰가
/// 테이블의 컬럼 타입 변경·컬럼 지우기를 막으므로 그 문장도 이 묶음이다
pub(super) fn absent_readers(diff: &PgSchemaDiff, table: &str) -> Vec<String> {
    (diff.views.iter())
        .filter(|c| c.op == Op::Drop)
        .filter_map(|c| c.from.as_ref())
        .filter(|v| {
            let text = v.raw_ddl.as_deref().unwrap_or(&v.body);
            (references(&diff.schema, text).relations.iter()).any(|n| n == table)
        })
        .map(|v| absent_view_key(&v.name))
        .collect()
}

fn in_target(target: &[&PgView], name: &str) -> bool {
    target.iter().any(|v| v.name == name)
}

/// 그 테이블을 읽는 뷰가 ALTER 를 막는 변경(컬럼 타입·콜레이션·생성식 변경, 컬럼 삭제)이 있는 테이블의 BASE 이름
fn changing_tables(diff: &PgSchemaDiff) -> HashSet<&str> {
    (diff.tables.iter())
        .filter(|d| matches!(d.op, Op::Modify | Op::Rename))
        .filter(|d| {
            (d.columns.iter()).any(|c| {
                c.op == Op::Drop
                    || (c.fields.iter()).any(|f| BLOCKING_COLUMN_FIELDS.contains(&f.as_str()))
            })
        })
        .map(|d| d.old_name.as_deref().unwrap_or(&d.name))
        .collect()
}

/// 이어진 것끼리 같은 열쇠 (`views:{대표 이름}`)
fn components(names: &[String], edges: Vec<(String, String)>) -> HashMap<String, String> {
    let mut group: HashMap<String, String> = names.iter().map(|n| (n.clone(), n.clone())).collect();
    for (a, b) in edges {
        let (Some(ga), Some(gb)) = (group.get(&a).cloned(), group.get(&b).cloned()) else {
            continue;
        };
        for g in group.values_mut().filter(|g| **g == gb) {
            *g = ga.clone();
        }
    }
    (group.into_iter())
        .map(|(name, g)| (name, format!("views:{g}")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_skip_types_and_other_schemas() {
        let body = " SELECT x.a, s.f(1), 'q'::s.t, \"s\".\"Big\".c\n   FROM s.t x\n     JOIN public.u ON true\n     JOIN s.\"v 2\" w ON true";
        let r = references("s", body);
        assert_eq!(r.relations, ["Big", "t", "v 2"]);
        assert_eq!(r.functions, ["f"]);
        assert_eq!(r.casts, ["t"]);
    }

    #[test]
    fn dependencies_come_first_and_cycles_stop() {
        let names: Vec<String> = ["c", "b", "a"].map(String::from).to_vec();
        let deps = |n: &str| match n {
            "c" => vec!["b".to_owned()],
            "b" => vec!["a".to_owned(), "c".to_owned()],
            _ => vec![],
        };
        assert_eq!(dependency_order(&names, &deps), ["a", "b", "c"]);
    }
}
