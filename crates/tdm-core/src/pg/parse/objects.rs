//! 테이블 밖 객체의 문장: 확장·시퀀스·타입·도메인·함수·프로시저·뷰·MV
use super::{find_upper, matching_paren};
use crate::model::Fidelity;
use crate::pg::key::routine_name;
use crate::pg::lexer::{is_integer, read_ident, read_qualified, split_top_level, unquote_literal};
use crate::pg::model::*;

/// `CREATE EXTENSION IF NOT EXISTS ` 뒤 `"e" WITH SCHEMA "xs" CASCADE;`
pub(super) fn extension(rest: &str) -> Option<PgExtension> {
    let (name, n) = read_ident(rest)?;
    let rest = rest[n..].strip_prefix(" WITH SCHEMA ")?;
    let (schema, n) = read_ident(rest)?;
    (&rest[n..] == " CASCADE;").then_some(PgExtension {
        kind: PgExtensionKind::Extension,
        name,
        schema,
        fidelity: Fidelity::Full,
    })
}

fn empty_sequence(name: &str) -> PgSequence {
    PgSequence {
        kind: PgSequenceKind::Sequence,
        name: name.to_owned(),
        data_type: None,
        start: String::new(),
        increment: String::new(),
        min: String::new(),
        max: String::new(),
        cache: String::new(),
        cycle: false,
        owned_by: None,
        fidelity: Fidelity::Full,
        parse_error: None,
        raw_ddl: None,
    }
}

pub(super) fn sequence_shell(name: &str, reason: String) -> PgSequence {
    PgSequence {
        parse_error: Some(reason),
        ..empty_sequence(name)
    }
}

/// 시퀀스 이름 뒤 `[ AS t] START WITH n INCREMENT BY n MINVALUE n MAXVALUE n CACHE n[ CYCLE];`. t 는 smallint·integer·bigint 하나다 —
/// 다른 글(끼운 RESTART·OWNED BY 등)이면 읽지 못한 시퀀스라 그 DDL 이 모두 수동이다 (설계 §8.3)
pub(super) fn sequence(name: &str, tail: &str) -> Option<PgSequence> {
    let (data_type, tail) = match tail.strip_prefix(" AS ") {
        Some(rest) => {
            let at = rest.find(" START WITH ")?;
            let data_type = Some(&rest[..at]).filter(|t| SEQUENCE_TYPES.contains(t))?;
            (Some(data_type.to_owned()), &rest[at..])
        }
        None => (None, tail),
    };
    let body = tail.strip_suffix(';')?;
    let (body, cycle) = match body.strip_suffix(" CYCLE") {
        Some(body) => (body, true),
        None => (body, false),
    };
    let words: Vec<&str> = body.split(' ').collect();
    let &[
        "",
        "START",
        "WITH",
        start,
        "INCREMENT",
        "BY",
        increment,
        "MINVALUE",
        min,
        "MAXVALUE",
        max,
        "CACHE",
        cache,
    ] = words.as_slice()
    else {
        return None;
    };
    let numbers = [start, increment, min, max, cache];
    if !numbers.iter().all(|n| is_integer(n)) {
        return None;
    }
    let [start, increment, min, max, cache] = numbers.map(str::to_owned);
    Some(PgSequence {
        data_type,
        start,
        increment,
        min,
        max,
        cache,
        cycle,
        ..empty_sequence(name)
    })
}

fn empty_type(name: &str, type_kind: PgTypeVariant) -> PgType {
    PgType {
        kind: PgTypeKind::Type,
        name: name.to_owned(),
        type_kind,
        labels: None,
        def: String::new(),
        extra: Vec::new(),
        fidelity: Fidelity::Full,
        parse_error: None,
        raw_ddl: None,
    }
}

/// 읽지 못한 타입. 갈래는 머리 모양으로 어림한다
pub(super) fn type_shell(name: &str, tail: Option<&str>, domain: bool, reason: String) -> PgType {
    let guess = |t: &str| {
        if t.starts_with(" AS ENUM ") {
            PgTypeVariant::Enum
        } else if t.starts_with(" AS RANGE ") {
            PgTypeVariant::Range
        } else {
            PgTypeVariant::Composite
        }
    };
    let type_kind = match (domain, tail) {
        (true, _) => PgTypeVariant::Domain,
        (false, tail) => tail.map_or(PgTypeVariant::Composite, guess),
    };
    PgType {
        parse_error: Some(reason),
        ..empty_type(name, type_kind)
    }
}

/// `CREATE TYPE|DOMAIN "s"."x"` 뒤 → 타입. def 는 문장 원문(끝 `;` 없이), enum 은 라벨도 푼다
pub(super) fn create_type(name: &str, text: &str, tail: &str, domain: bool) -> Option<PgType> {
    let def = text.strip_suffix(';')?.to_owned();
    let (type_kind, labels) = if domain {
        tail.starts_with(" AS ")
            .then_some((PgTypeVariant::Domain, None))?
    } else {
        type_variant(tail)?
    };
    Some(PgType {
        labels,
        def,
        ..empty_type(name, type_kind)
    })
}

/// `CREATE TYPE` 이름 뒤: ` AS ENUM (…);`(라벨), ` AS RANGE (…);`, ` AS (…);`(복합)
fn type_variant(tail: &str) -> Option<(PgTypeVariant, Option<Vec<String>>)> {
    if let Some(list) = tail.strip_prefix(" AS ENUM (") {
        let labels = split_top_level(list.strip_suffix(");")?);
        let labels: Option<Vec<String>> = labels.iter().map(|l| unquote_literal(l)).collect();
        return Some((PgTypeVariant::Enum, Some(labels?)));
    }
    if tail.starts_with(" AS RANGE (") {
        return Some((PgTypeVariant::Range, None));
    }
    tail.starts_with(" AS (")
        .then_some((PgTypeVariant::Composite, None))
}

/// pg_get_functiondef 머리 `schema.name(args)`
pub(super) struct RoutineHead<'a> {
    pub schema: Option<String>,
    pub fname: String,
    /// `routine_name(fname, identity 인자 타입)`
    pub name: String,
    /// 인자 괄호 안 원문
    pub args: &'a str,
    /// 인자 괄호 뒤 글
    pub after: &'a str,
}

/// `CREATE OR REPLACE FUNCTION|PROCEDURE ` 뒤. 인자를 읽지 못하면 None (이름을 모른다)
pub(super) fn routine_head(rest: &str) -> Option<RoutineHead<'_>> {
    let (schema, fname, open) = read_qualified(rest)?;
    let close = matching_paren(rest, open)?;
    let args = &rest[open + 1..close];
    let name = routine_name(&fname, &identity_args(args)?);
    Some(RoutineHead {
        schema,
        fname,
        name,
        args,
        after: &rest[close + 1..],
    })
}

/// pg_get_function_arguments 의 인자 방식 (td-export 는 PG14+ 프로시저의 IN 도 쓴다)
const ARG_MODES: [&str; 4] = ["IN", "OUT", "INOUT", "VARIADIC"];

/// format_type 의 여러 단어 기본 타입 — 이름 없는 인자에서 첫 단어를 이름으로 읽지 않게 한다
const MULTIWORD_TYPES: [&str; 7] = [
    "bit varying",
    "character varying",
    "double precision",
    "time with time zone",
    "time without time zone",
    "timestamp with time zone",
    "timestamp without time zone",
];

/// identity 인자 타입: OUT 인자를 빼고 방식·이름·DEFAULT 를 뗀다
fn identity_args(args: &str) -> Option<Vec<String>> {
    let mut types = Vec::new();
    for arg in split_top_level(args) {
        let arg = find_upper(&arg, &["DEFAULT"]).map_or(arg.as_str(), |at| arg[..at].trim_end());
        let (mode, arg) = (ARG_MODES.iter())
            .find_map(|m| Some((*m, arg.strip_prefix(*m)?.strip_prefix(' ')?)))
            .unwrap_or(("", arg));
        if mode != "OUT" {
            types.push(arg_type(arg)?);
        }
    }
    Some(types)
}

/// 인자의 타입: 이름이 앞에 있으면 뗀다
fn arg_type(arg: &str) -> Option<String> {
    let multiword = (MULTIWORD_TYPES.iter()).any(|t| {
        arg.strip_prefix(*t)
            .is_some_and(|r| r.is_empty() || r.starts_with('['))
    });
    if multiword {
        return Some(arg.to_owned());
    }
    let (_, n) = read_ident(arg)?;
    let data_type = arg[n..].strip_prefix(' ').unwrap_or(arg);
    (!data_type.is_empty()).then(|| data_type.to_owned())
}

fn empty_routine(kind: PgRoutineKind, name: &str, fname: String, after_tables: bool) -> PgRoutine {
    PgRoutine {
        kind,
        name: name.to_owned(),
        fname,
        args: String::new(),
        returns: None,
        def: String::new(),
        after_tables,
        fidelity: Fidelity::Full,
        parse_error: None,
        raw_ddl: None,
    }
}

pub(super) fn routine_shell(
    kind: PgRoutineKind,
    name: &str,
    fname: String,
    after_tables: bool,
    reason: String,
) -> PgRoutine {
    PgRoutine {
        parse_error: Some(reason),
        ..empty_routine(kind, name, fname, after_tables)
    }
}

/// def 는 문장 원문(끝 `;` 없이). 함수는 머리 다음 줄이 ` RETURNS …` 다
pub(super) fn routine(
    kind: PgRoutineKind,
    head: &RoutineHead,
    text: &str,
    after_tables: bool,
) -> Option<PgRoutine> {
    let def = text.strip_suffix(';')?.to_owned();
    let returns = (head.after.strip_prefix("\n RETURNS "))
        .map(|r| r.find('\n').map_or(r, |at| &r[..at]).to_owned());
    if kind == PgRoutineKind::Function && returns.is_none() {
        return None;
    }
    let base = empty_routine(kind, &head.name, head.fname.clone(), after_tables);
    Some(PgRoutine {
        args: head.args.to_owned(),
        returns,
        def,
        ..base
    })
}

fn empty_view(kind: PgViewKind, name: &str) -> PgView {
    PgView {
        kind,
        name: name.to_owned(),
        options: None,
        check_option: None,
        body: String::new(),
        indexes: Vec::new(),
        comment: None,
        column_comments: Vec::new(),
        fidelity: Fidelity::Full,
        parse_error: None,
        raw_ddl: None,
    }
}

pub(super) fn view_shell(kind: PgViewKind, name: &str, reason: String) -> PgView {
    PgView {
        parse_error: Some(reason),
        ..empty_view(kind, name)
    }
}

/// 뷰 이름 뒤 `[ WITH (…)] AS\n{body}[\nWITH LOCAL|CASCADED CHECK OPTION];` (MV 는 끝이 `\nWITH NO DATA;`)
pub(super) fn view(kind: PgViewKind, name: &str, tail: &str) -> Option<PgView> {
    let (options, tail) = match tail.strip_prefix(" WITH ") {
        Some(rest) if rest.starts_with('(') => {
            let close = matching_paren(rest, 0)?;
            (Some(rest[1..close].to_owned()), &rest[close + 1..])
        }
        _ => (None, tail),
    };
    let body = tail.strip_prefix(" AS\n")?.strip_suffix(';')?;
    let (body, check_option) = match kind {
        PgViewKind::View => check_option(body),
        PgViewKind::MaterializedView => (body.strip_suffix("\nWITH NO DATA")?, None),
    };
    Some(PgView {
        options,
        check_option,
        body: body.to_owned(),
        ..empty_view(kind, name)
    })
}

/// 본문 끝의 `\nWITH LOCAL|CASCADED CHECK OPTION` 을 뗀다
fn check_option(body: &str) -> (&str, Option<String>) {
    for option in ["LOCAL", "CASCADED"] {
        let clause = format!("\nWITH {option} CHECK OPTION");
        if let Some(body) = body.strip_suffix(clause.as_str()) {
            return (body, Some(option.to_owned()));
        }
    }
    (body, None)
}
