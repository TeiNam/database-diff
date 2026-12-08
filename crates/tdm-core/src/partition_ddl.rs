//! partition-ddl.ts: 파티션 변경 → 최소 DDL. 월별 RANGE 파티션 운영(앞쪽 DROP, MAXVALUE 앞 추가)을 우선 처리한다
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexSet;
use regex_lite::Regex;

use crate::comment_text::{comment_line, comment_lines};
use crate::diff::TableDiff;
use crate::js::{SPACE_CLASS, StoredNum, is_js_space, number_to_string, regex};
use crate::lexer::quote_ident as q;
use crate::model::{PartitionDef, Partitioning};
use crate::partition_values::{compare_bounds, is_all_max, paren_values, upper_bound};

/// `/\s*COMMENT\s*=?\s*'(?:[^']|'')*'/i` (첫 일치만 지운다)
static COMMENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i){s}*COMMENT{s}*=?{s}*'(?:[^']|'')*'"))
});
/// TS `/\bSUBPARTITION\s+BY\b[\s\S]*?(?=\(\s*PARTITION\b|$)/i` 의 앞부분. regex-lite 에 lookahead 가 없어 끝은 PARTITION_LIST 로 찾는다
static SUBPARTITION_BY: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?i)\bSUBPARTITION{SPACE_CLASS}+BY\b")));
/// 위 lookahead 의 `\(\s*PARTITION\b`: 파티션 목록을 여는 괄호
static PARTITION_LIST: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?i)\({SPACE_CLASS}*PARTITION\b")));
static HASH_METHOD: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^(?:LINEAR{SPACE_CLASS}+)?(?:HASH|KEY)\b")));
static VALUES_IN: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)^{s}*VALUES{s}+IN{s}*\("))
});

fn strip_comment(def: &str) -> Cow<'_, str> {
    COMMENT_RE.replace(def, "")
}

fn same_structure(a: &PartitionDef, b: &PartitionDef) -> bool {
    a.name == b.name && strip_comment(&a.def) == strip_comment(&b.def)
}

fn print_part(p: &PartitionDef) -> String {
    format!(" PARTITION {} {}", q(&p.name), p.def)
}

fn print_parts<'a>(ps: impl IntoIterator<Item = &'a PartitionDef>) -> String {
    ps.into_iter()
        .map(print_part)
        .collect::<Vec<_>>()
        .join(",\n")
}

fn names<'a>(ps: impl IntoIterator<Item = &'a PartitionDef>) -> String {
    ps.into_iter()
        .map(|p| q(&p.name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// 안내 문구의 이름 목록 (인용하지 않는다)
fn plain_names<'a>(ps: impl IntoIterator<Item = &'a PartitionDef>) -> String {
    let names: Vec<&str> = ps.into_iter().map(|p| p.name.as_str()).collect();
    names.join(", ")
}

/// 'SUBPARTITION BY … [SUBPARTITIONS n]' 부분(공백 정규화). 서브파티션이 없으면 None
pub fn subpartition_key(p: &Partitioning) -> Option<String> {
    let head = SUBPARTITION_BY.find(&p.clause)?;
    // `[\s\S]*?` 는 lookahead 가 처음 맞는 자리(없으면 `$`, 글 끝)에서 멈춘다
    let end = PARTITION_LIST
        .find_at(&p.clause, head.end())
        .map_or(p.clause.len(), |m| m.start());
    let key = p.clause.get(head.start()..end)?;
    // `.replace(/\s+/g, ' ').trim()`
    Some(
        key.split(is_js_space)
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// sql 이 '--' 로 시작하면 실행할 SQL 이 없는 안내 문장이다 (comment_line 으로 만든다). notes 는 문장 위에 붙는 안내.
/// row_loss: 행이 지워지는 변경 (DROP PARTITION, LIST 값이 사라지는 REORGANIZE) — TARGET 에 없다는 이유로 나오는 파괴 문장
#[derive(Debug, Clone, PartialEq)]
pub struct PartitionStatement {
    pub sql: String,
    pub notes: Option<Vec<String>>,
    pub row_loss: bool,
}

impl PartitionStatement {
    fn plain(sql: String) -> Self {
        Self {
            sql,
            notes: None,
            row_loss: false,
        }
    }

    /// 데이터 확인 안내를 붙인, 행이 지워지는 문장
    fn lossy(sql: String, note: String) -> Self {
        Self {
            sql,
            notes: Some(vec![note]),
            row_loss: true,
        }
    }
}

fn loss_note<'a>(ps: impl IntoIterator<Item = &'a PartitionDef>) -> String {
    let names = plain_names(ps);
    format!("[데이터 확인] {names}: 파티션을 삭제하면 그 안의 행도 함께 삭제됩니다")
}

fn retention_note<'a>(ps: impl IntoIterator<Item = &'a PartitionDef>) -> String {
    let names = plain_names(ps);
    format!(
        "[데이터 확인] {names}: 보관 기간 정리로 앞쪽 파티션을 삭제하면 그 안의 행도 함께 삭제됩니다"
    )
}

/// MySQL 은 LIST REORGANIZE 에서 새 파티션에 없는 값의 행을 오류 없이 지운다
fn vanish_note(values: &[String]) -> String {
    let values = values.join(", ");
    format!(
        "[데이터 확인] 값 {values}: TARGET 파티션에 없어 REORGANIZE 하면 그 값의 행이 삭제됩니다"
    )
}

/// 'VALUES IN (…)' 의 값 목록 (따옴표 밖 공백 제거). 읽을 수 없으면 None
pub fn list_values(def: &str) -> Option<Vec<String>> {
    paren_values(def, &VALUES_IN)
}

pub fn partition_statements(d: &TableDiff) -> Vec<String> {
    partition_bodies(d).into_iter().map(|s| s.sql).collect()
}

pub fn partition_drops_rows(d: &TableDiff) -> bool {
    partition_bodies(d).iter().any(|s| s.row_loss)
}

pub fn list_partition_statements(
    table: &str,
    a: &[PartitionDef],
    b: &[PartitionDef],
    range: bool,
) -> Vec<String> {
    let bodies = list_partition_bodies(table, a, b, range);
    bodies.into_iter().map(|s| s.sql).collect()
}

/// 파티션을 통째로 없애거나 다시 정하는 절 (REMOVE PARTITIONING · PARTITION BY …). 파티션 단위 변경이면 None
pub fn partition_redefinition(d: &TableDiff) -> Option<&str> {
    let p = d.partition.as_ref()?;
    let Some(to) = &p.to else {
        return Some("REMOVE PARTITIONING");
    };
    let is_same = p.from.as_ref().is_some_and(|from| {
        from.method == to.method
            && from.expr == to.expr
            && subpartition_key(from) == subpartition_key(to)
    });
    (!is_same).then_some(to.clause.as_str())
}

pub fn partition_bodies(d: &TableDiff) -> Vec<PartitionStatement> {
    let Some(p) = &d.partition else {
        return vec![];
    };
    let table = q(&d.name);
    if let Some(clause) = partition_redefinition(d) {
        return vec![PartitionStatement::plain(format!(
            "ALTER TABLE {table} {clause}"
        ))];
    }
    // 재정의가 없으면 from·to 가 모두 있다 (partition_redefinition)
    let (Some(from), Some(to)) = (&p.from, &p.to) else {
        return vec![];
    };
    if HASH_METHOD.is_match(&to.method) {
        return hash_bodies(&table, from, to);
    }
    let range = to.method.starts_with("RANGE");
    list_partition_bodies(&table, &from.partitions, &to.partitions, range)
}

/// TS `count ?? 1` (판정 4: 없음·null 은 1, NaN 은 그대로)
fn count_or_one(count: StoredNum) -> f64 {
    match count {
        StoredNum::Num(n) => n,
        StoredNum::Absent | StoredNum::Null => 1.0,
    }
}

/// HASH/KEY 는 DROP PARTITION 이 없다. 뒤쪽 감소는 COALESCE, 뒤쪽 증가는 ADD, 그 밖(이름·정의 변경)은 전체 재정의
fn hash_bodies(table: &str, from: &Partitioning, to: &Partitioning) -> Vec<PartitionStatement> {
    let (a, b) = (from.partitions.as_slice(), to.partitions.as_slice());
    let plain = PartitionStatement::plain;
    if a.is_empty() && b.is_empty() {
        let delta = count_or_one(to.count) - count_or_one(from.count);
        if delta > 0.0 {
            let delta = number_to_string(delta);
            return vec![plain(format!(
                "ALTER TABLE {table} ADD PARTITION PARTITIONS {delta}"
            ))];
        }
        if delta < 0.0 {
            let delta = number_to_string(-delta);
            return vec![plain(format!(
                "ALTER TABLE {table} COALESCE PARTITION {delta}"
            ))];
        }
        return vec![];
    }
    let is_prefix = |short: &[PartitionDef], long: &[PartitionDef]| {
        !short.is_empty()
            && short.len() <= long.len()
            && short.iter().zip(long).all(|(x, y)| same_structure(x, y))
    };
    let notes = comment_note(a, b).map(plain);
    let with_notes = |sql: String| [plain(sql)].into_iter().chain(notes.clone()).collect();
    if a.len() == b.len() && is_prefix(a, b) {
        return notes.into_iter().collect();
    }
    if b.len() < a.len() && is_prefix(b, a) {
        return with_notes(format!(
            "ALTER TABLE {table} COALESCE PARTITION {}",
            a.len() - b.len()
        ));
    }
    if a.len() < b.len() && is_prefix(a, b) {
        let added = print_parts(&b[a.len()..]);
        return with_notes(format!("ALTER TABLE {table} ADD PARTITION (\n{added})"));
    }
    vec![plain(format!("ALTER TABLE {table} {}", to.clause))]
}

/// COMMENT 만 바뀐 파티션 안내 (없으면 None)
fn comment_note(a: &[PartitionDef], b: &[PartitionDef]) -> Option<String> {
    let comment_only: Vec<&PartitionDef> = b
        .iter()
        .filter(|y| {
            a.iter()
                .find(|p| p.name == y.name)
                .is_some_and(|x| x.def != y.def && strip_comment(&x.def) == strip_comment(&y.def))
        })
        .collect();
    if comment_only.is_empty() {
        return None;
    }
    let names = plain_names(comment_only);
    Some(comment_line(&format!(
        "파티션 COMMENT 변경({names}): MySQL은 COMMENT만 바꾸는 DDL이 없습니다. 필요하면 REORGANIZE PARTITION으로 재정의하세요"
    )))
}

pub fn list_partition_bodies(
    table: &str,
    a: &[PartitionDef],
    b: &[PartitionDef],
    range: bool,
) -> Vec<PartitionStatement> {
    let mut out = Vec::new();
    // 1) RANGE 보관 기간 정리: TARGET 이 기존 파티션으로 시작할 때만 앞쪽의 사라진 파티션을 DROP.
    //    LIST 는 위치와 상관없이 값이 TARGET 어디에도 없는 사라진 파티션만 DROP 한다.
    //    나머지는 자리로 고른다 (TS 는 객체 동일성 `gone.includes(p)` — 원소가 서로 다른 객체라 같다)
    let is_gone = gone_mask(a, b, range);
    let pick = |gone: bool| -> Vec<&PartitionDef> {
        let picked = a.iter().zip(&is_gone).filter(|(_, g)| **g == gone);
        picked.map(|(p, _)| p).collect()
    };
    let (gone, rest) = (pick(true), pick(false));
    if !gone.is_empty() {
        let sql = format!(
            "ALTER TABLE {table} DROP PARTITION {}",
            names(gone.iter().copied())
        );
        let note = if range {
            retention_note(gone.iter().copied())
        } else {
            loss_note(gone.iter().copied())
        };
        out.push(PartitionStatement::lossy(sql, note));
    }
    // 2) 공통 앞·뒤를 제외한 가운데 구간만 재구성
    out.extend(middle_body(table, &rest, b, range));
    // 3) COMMENT 만 바뀐 파티션
    out.extend(comment_note(a, b).map(PartitionStatement::plain));
    out
}

/// a 의 자리마다 1) 에서 DROP 할 파티션인가
fn gone_mask(a: &[PartitionDef], b: &[PartitionDef], range: bool) -> Vec<bool> {
    let b_names: HashSet<&str> = b.iter().map(|p| p.name.as_str()).collect();
    if range {
        let lead = leading_gone(a, b, &b_names);
        return (0..a.len()).map(|i| i < lead).collect();
    }
    // LIST 는 값이 TARGET 어딘가에 남는 파티션을 DROP 하면 그 행이 사라지므로 REORGANIZE 로 넘긴다
    let target = all_values(b);
    let values_gone = |p: &PartitionDef| match (list_values(&p.def), &target) {
        (Some(values), Some(target)) => values.iter().all(|v| !target.contains(v)),
        _ => false,
    };
    let gone = |p: &PartitionDef| !b_names.contains(p.name.as_str()) && values_gone(p);
    a.iter().map(gone).collect()
}

fn leading_gone(a: &[PartitionDef], b: &[PartitionDef], b_names: &HashSet<&str>) -> usize {
    let Some(first) = b.first() else {
        return 0;
    };
    if !a.iter().any(|p| p.name == first.name) {
        return 0;
    }
    a.iter()
        .take_while(|p| !b_names.contains(p.name.as_str()))
        .count()
}

/// 2) 의 문장. 공통 앞(pre)·뒤(suf)를 뺀 from = rest[pre..rest.len() - suf], to = b[pre..b.len() - suf]
fn middle_body(
    table: &str,
    rest: &[&PartitionDef],
    b: &[PartitionDef],
    range: bool,
) -> Option<PartitionStatement> {
    let pre = rest
        .iter()
        .zip(b)
        .take_while(|(x, y)| same_structure(x, y))
        .count();
    let tails = rest[pre..].iter().rev().zip(b[pre..].iter().rev());
    let mut suf = tails.take_while(|(x, y)| same_structure(x, y)).count();
    // RANGE 는 재구성 그룹의 전체 범위가 같아야 하므로, 끝 경계가 다르면 뒤쪽 파티션을 함께 묶는다
    if range && rest.len() - suf > pre && b.len() - suf > pre {
        let last_differs = |suf: usize| {
            strip_comment(&rest[rest.len() - suf - 1].def)
                != strip_comment(&b[b.len() - suf - 1].def)
        };
        while suf > 0 && last_differs(suf) {
            suf -= 1;
        }
    }
    let from = &rest[pre..rest.len() - suf];
    let to = &b[pre..b.len() - suf];
    let plain = PartitionStatement::plain;
    match (from.is_empty(), to.is_empty()) {
        (true, true) => None,
        (true, false) if suf == 0 => Some(plain(format!(
            "ALTER TABLE {table} ADD PARTITION (\n{})",
            print_parts(to)
        ))),
        (false, true) if range && suf > 0 => {
            // RANGE 중간 삭제: 다음 파티션과 합쳐 다음 파티션 정의로 재구성하면 지운 구간의 행이 다음 파티션으로 옮겨진다
            let merged = names(rest[pre..=rest.len() - suf].iter().copied());
            let next = print_part(&b[b.len() - suf]);
            let sql = format!("ALTER TABLE {table} REORGANIZE PARTITION {merged} INTO (\n{next})");
            Some(plain(sql))
        }
        (false, true) => {
            let sql = format!(
                "ALTER TABLE {table} DROP PARTITION {}",
                names(from.iter().copied())
            );
            Some(PartitionStatement::lossy(
                sql,
                loss_note(from.iter().copied()),
            ))
        }
        (_, false) => {
            // from 이 비면(suf > 0) MAXVALUE 같은 뒤쪽 파티션 앞에 끼워 넣기: 뒤쪽 첫 파티션을 쪼갠다
            let grow = usize::from(from.is_empty());
            let from = &rest[pre..rest.len() - suf + grow];
            let to = &b[pre..b.len() - suf + grow];
            Some(reorganize(table, from, to, range, suf == 0))
        }
    }
}

/// REORGANIZE 문장. 마지막 파티션 재구성(is_last)은 범위를 늘릴 수만 있어 (줄이면 error 1520 ER_REORG_OUTSIDE_RANGE) RANGE 상한이
/// 줄면 수동 확인 문장이다. LIST 는 새 파티션에 없는 값의 행이 지워진다고 안내한다
fn reorganize(
    table: &str,
    from: &[&PartitionDef],
    to: &[PartitionDef],
    range: bool,
    is_last: bool,
) -> PartitionStatement {
    let (names, parts) = (names(from.iter().copied()), print_parts(to));
    let sql = format!("ALTER TABLE {table} REORGANIZE PARTITION {names} INTO (\n{parts})");
    let shrinks =
        || matches!((from.last(), to.last()), (Some(x), Some(y)) if shrinks_upper_bound(x, y));
    if range && is_last && shrinks() {
        return PartitionStatement::plain(shrink_manual(table, &sql));
    }
    let vanished = if range {
        vec![]
    } else {
        vanished_values(from.iter().copied(), to)
    };
    if vanished.is_empty() {
        PartitionStatement::plain(sql)
    } else {
        PartitionStatement::lossy(sql, vanish_note(&vanished))
    }
}

/// 마지막 파티션 상한이 줄거나, 줄지 않는다고 확신할 수 없으면 true. 새 상한이 MAXVALUE 면 줄지 않고, 같은 종류(정수·날짜·
/// 문자열·단조 함수('리터럴')·튜플)로 비교할 수 있으면 비교한다. 비교할 수 없으면 정의가 그대로일 때만 false
fn shrinks_upper_bound(from: &PartitionDef, to: &PartitionDef) -> bool {
    let (from_def, to_def) = (strip_comment(&from.def), strip_comment(&to.def));
    let (a, b) = (upper_bound(&from_def), upper_bound(&to_def));
    if b.as_deref().is_some_and(is_all_max) {
        return false;
    }
    match a.zip(b).and_then(|(a, b)| compare_bounds(&b, &a)) {
        Some(order) => order == Ordering::Less,
        None => from_def != to_def,
    }
}

fn shrink_manual(table: &str, sql: &str) -> String {
    let reason = comment_line(&format!(
        "[수동 확인 필요] {table}: RANGE 마지막 파티션 상한이 줄거나 비교할 수 없어 REORGANIZE 할 수 없습니다 (error 1520). 새 상한을 넘는 행을 옮기거나 지운 뒤 직접 작성하세요"
    ));
    format!("{reason}\n{}", comment_lines(sql))
}

/// 파티션들의 LIST 값 전체 (처음 나온 순서). 하나라도 읽을 수 없으면 None
fn all_values<'a>(ps: impl IntoIterator<Item = &'a PartitionDef>) -> Option<IndexSet<String>> {
    let mut out = IndexSet::new();
    for p in ps {
        out.extend(list_values(&p.def)?);
    }
    Some(out)
}

/// 재구성 전 파티션에 있었지만 새 파티션에는 없는 LIST 값
fn vanished_values<'a>(
    from: impl IntoIterator<Item = &'a PartitionDef>,
    to: impl IntoIterator<Item = &'a PartitionDef>,
) -> Vec<String> {
    match (all_values(from), all_values(to)) {
        (Some(before), Some(after)) => before.into_iter().filter(|v| !after.contains(v)).collect(),
        _ => vec![],
    }
}

#[cfg(test)]
mod tests;
