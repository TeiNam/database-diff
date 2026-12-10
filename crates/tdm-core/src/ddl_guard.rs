//! ddl-guard.ts: 그대로 실행하면 데이터가 어긋나거나 DDL 이 실패하는 테이블·뷰의 문장을 수동 확인 문장으로 바꾼다 (스펙 4.6).
//! 원칙: MySQL 로 검증한 패턴만 실행 SQL 로 내고, 얽힌 조합은 관련 객체 전체를 막는다
use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;

use crate::absence_drops::{AbsenceDrop, AbsenceKind, absence_drops};
use crate::api::{read_arg, to_json};
use crate::completeness::{UNVERIFIED_PREFIX, holds_absence_drops};
use crate::ddl::{Kind, Statement};
use crate::ddl_alter::{StatementBody, is_alter_blocked, manual_body, manual_note};
use crate::diff::{
    Op, RenameKind, SchemaDiff, TableDiff, ViewDiff, has_text, local_schemas, routine_name_key,
};
use crate::error::CoreError;
use crate::fk_retype::retype_groups;
use crate::lexer::object_references;
use crate::model::RoutineKind;
use crate::rename_check::{IgnoredRename, MAPPING_CONFLICT};
use crate::replace_pairs::{
    PAIR_NOTE, PairKeys, half_blocked_pairs, is_routine_statement, pair_reason, routine_pair_key,
};
use crate::statement_check::{
    UNSAFE_IDENTIFIER_REASON, UNSAFE_STATEMENT_REASON, has_safe_identifiers, is_single_statement,
};
use crate::table_rename::rename_groups;

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "holdAllStatements" => Some(hold_all_statements_call(name, args)),
        _ => None,
    }
}

fn hold_all_statements_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let arg = |i: usize| args.get(i).unwrap_or(&Value::Null);
    let stmts: Vec<Statement> = read_arg(name, arg(0))?;
    let reason: String = read_arg(name, arg(1))?;
    let note: String = read_arg(name, arg(2))?;
    to_json(name, &hold_all_statements(stmts, &reason, &note))
}

#[derive(Debug, Clone, PartialEq)]
struct Conflict {
    reason: String,
    notes: Vec<String>,
    /// TARGET 완전성 증거가 없어 막은 충돌 (Statement.evidence_hold)
    evidence: bool,
}

/// TS Map 은 넣은 순서를 지키고, 있는 키에 set 하면 자리를 지킨다 (IndexMap)
type Conflicts = IndexMap<String, Conflict>;

fn conflict(reason: String, note: String) -> Conflict {
    Conflict {
        reason,
        notes: vec![note],
        evidence: false,
    }
}

/// 한 문장이 아니거나 이름이 보수적 이름 규칙을 어긴 문장을 수동 확인으로 돌리고, 의존 문장도 함께 막는다.
/// TS 는 `st !== stmts[i]`(객체 동일성)로 돌린 문장을 가린다 — 여기서는 돌렸는지를 함께 돌려받는다
pub fn guard_statements(
    stmts: Vec<Statement>,
    diff: &SchemaDiff,
) -> Result<Vec<Statement>, CoreError> {
    let marked: Vec<(Statement, bool)> = stmts
        .into_iter()
        .map(|st| {
            Ok(match unsafe_manual(&st)? {
                Some(manual) => (manual, true),
                None => (st, false),
            })
        })
        .collect::<Result<_, CoreError>>()?;
    let (checked, is_unsafe): (Vec<Statement>, Vec<bool>) = marked.into_iter().unzip();
    let unsafe_stmts: Vec<&Statement> = checked
        .iter()
        .zip(&is_unsafe)
        .filter(|(_, u)| **u)
        .map(|(st, _)| st)
        .collect();
    // 삭제·재생성 쌍의 한쪽만 막히면 그 객체도 막힌 것으로 보고 다시 넓힌다 (고정점, replace-pairs). 키는 늘기만 하므로 끝난다
    let mut pairs = PairKeys::default();
    loop {
        let out = guard_with(&checked, &unsafe_stmts, diff, &pairs)?;
        let half = half_blocked_pairs(&out);
        let next = PairKeys {
            relations: pairs
                .relations
                .iter()
                .chain(&half.relations)
                .cloned()
                .collect(),
            routines: pairs
                .routines
                .iter()
                .chain(&half.routines)
                .cloned()
                .collect(),
        };
        if next.relations.len() == pairs.relations.len()
            && next.routines.len() == pairs.routines.len()
        {
            return Ok(out);
        }
        pairs = next;
    }
}

fn guard_with(
    checked: &[Statement],
    unsafe_stmts: &[&Statement],
    diff: &SchemaDiff,
    pairs: &PairKeys,
) -> Result<Vec<Statement>, CoreError> {
    let mut seeds = seed_conflicts(diff, checked, unsafe_stmts);
    for n in &pairs.relations {
        add_conflict(&mut seeds, n, pair_reason(n), PAIR_NOTE.to_owned(), false);
    }
    let tables = spread_conflicts(diff, seeds, &alter_blocked_tables(diff)?);
    let unparsed = unparsed_objects(diff);
    let unsafe_of = |kind: Kind| {
        unsafe_stmts
            .iter()
            .filter(move |st| st.kind == kind)
            .map(|st| st.object.clone())
    };
    let blocked: IndexSet<String> = blocked_names(diff, &tables)
        .into_iter()
        .chain(unparsed.views)
        .chain(unsafe_of(Kind::View))
        .collect();
    let functions: Vec<String> = unparsed
        .functions
        .into_iter()
        .chain(unsafe_of(Kind::Function))
        .collect();
    let mut views = view_conflicts(
        &diff.views,
        local_schemas(diff).as_ref(),
        blocked,
        &functions,
    );
    for n in &pairs.relations {
        if !views.contains_key(n) {
            views.insert(n.clone(), conflict(pair_reason(n), PAIR_NOTE.to_owned()));
        }
    }
    let absent = absence_drops(diff);
    let is_holding = holds(diff);
    if is_holding {
        for v in &diff.views {
            let is_held = drops_of(&absent, Kind::View, &v.name) || is_suspect(diff, &v.name);
            if is_held && !views.contains_key(&v.name) {
                views.insert(v.name.clone(), evidence_conflict(diff, &v.name));
            }
        }
    }
    let out = if tables.is_empty() && views.is_empty() {
        checked.to_vec()
    } else {
        guard(checked, &tables, &views)
    };
    // 마지막 방어선: 막은 뒤의 문장도 다시 확인한다
    let routine_guard = |st: Statement| {
        if !is_routine_statement(&st) {
            return st;
        }
        if pairs
            .routines
            .contains(&routine_pair_key(st.kind, &st.object))
        {
            return to_manual(&st, &pair_reason(&st.object), &[PAIR_NOTE]);
        }
        let is_absent_drop = st.op == Op::Drop && drops_of(&absent, st.kind, &st.object);
        if is_holding && !st.body.comment && (is_absent_drop || is_suspect(diff, &st.object)) {
            let reason = evidence_conflict(diff, &st.object).reason;
            return Statement {
                evidence_hold: Some(true),
                ..to_manual(&st, &reason, &[EVIDENCE_NOTE])
            };
        }
        st
    };
    out.into_iter()
        .map(|st| single_or_manual(routine_guard(st)))
        .collect()
}

/// 부재 기반 파괴 문장 (15회차 원칙, 17회차 3 일반화 — absence-drops): TARGET 에 없다는 이유로 나오는 객체·컬럼·파티션(LIST 값)·
/// 인덱스·PRIMARY KEY·FK·CHECK 삭제는 TARGET 이 완전한 덤프라는 양성 증거(diff.target_evidence = complete)가 있을 때만 실행한다.
/// 증거가 없거나(unknown — td-export 0.1.15 SQL, 끝 표식 없는 MD 등) 불완전하면 그 객체의 문장을 수동 확인으로 돌린다.
/// 정의가 끊겼을 수 있는 객체(evidence.objects)는 생성·변경 문장도 실행하지 않는다
const EVIDENCE_NOTE: &str = "TARGET 이 완전한 덤프라는 증거가 없으면 객체·컬럼·파티션·인덱스·FK·CHECK 삭제와 끊긴 객체의 문장을 실행하지 않습니다";
/// TS UNKNOWN_EVIDENCE.reason (diff 에 증거가 없거나 증거에 이유가 없을 때)
const UNKNOWN_REASON: &str = "판정 정보가 없습니다";

/// 증거가 없으면 unknown 으로 본다 (TS UNKNOWN_EVIDENCE)
fn holds(diff: &SchemaDiff) -> bool {
    diff.target_evidence
        .as_ref()
        .is_none_or(holds_absence_drops)
}

fn is_suspect(diff: &SchemaDiff, name: &str) -> bool {
    diff.target_evidence
        .as_ref()
        .is_some_and(|e| e.objects.iter().any(|o| o == name))
}

fn evidence_conflict(diff: &SchemaDiff, name: &str) -> Conflict {
    let reason = diff
        .target_evidence
        .as_ref()
        .and_then(|e| e.reason.as_deref());
    let reason = reason.unwrap_or(UNKNOWN_REASON);
    Conflict {
        reason: format!("{name}: {UNVERIFIED_PREFIX}: {reason} — TARGET 파일을 확인하세요"),
        notes: vec![EVIDENCE_NOTE.to_owned()],
        evidence: true,
    }
}

/// TS TABLE_KINDS: 테이블과 그 안의 컬럼·파티션·인덱스·PRIMARY KEY·FK·CHECK
fn is_table_part(kind: AbsenceKind) -> bool {
    match kind {
        AbsenceKind::Table
        | AbsenceKind::Column
        | AbsenceKind::Partition
        | AbsenceKind::Index
        | AbsenceKind::PrimaryKey
        | AbsenceKind::ForeignKey
        | AbsenceKind::Check => true,
        AbsenceKind::View | AbsenceKind::Function | AbsenceKind::Procedure => false,
    }
}

/// 그 객체(테이블은 안의 컬럼·인덱스 등 포함)에 부재 기반 삭제가 있다. 루틴은 종류도 맞춘다 (함수 f 와 프로시저 f 는 별개)
fn drops_of(absent: &[AbsenceDrop], kind: Kind, name: &str) -> bool {
    absent.iter().any(|a| {
        a.object == name
            && match kind {
                Kind::Table => is_table_part(a.kind),
                Kind::View => a.kind == AbsenceKind::View,
                Kind::Function => a.kind == AbsenceKind::Function,
                Kind::Procedure => a.kind == AbsenceKind::Procedure,
                // MySQL 부재 목록에 없는 PG 종류
                Kind::MaterializedView | Kind::Sequence | Kind::Type | Kind::Extension => false,
            }
    })
}

/// TS `{ ...old, ...new }`: new 에 없는 키(notes·delimited)는 old 의 값이 남는다
fn with_body(old: &StatementBody, new: StatementBody) -> StatementBody {
    StatementBody {
        notes: new.notes.or_else(|| old.notes.clone()),
        delimited: new.delimited.or(old.delimited),
        ..new
    }
}

fn to_manual(st: &Statement, reason: &str, notes: &[&str]) -> Statement {
    if st.body.comment {
        return st.clone();
    }
    let all = st.body.notes.iter().flatten().cloned();
    let all = all.chain(notes.iter().map(|n| (*n).to_owned())).collect();
    let body = with_body(&st.body, manual_body(reason, &st.body.sql, all));
    // TS `const { delimited: _, ...rest } = st`: delimited 를 뺀다
    let body = StatementBody {
        delimited: None,
        ..body
    };
    Statement { body, ..st.clone() }
}

/// 모든 실행 문장을 수동 확인으로 돌린다 (16회차 2): 저장 모델이 원문을 지금 파서로 다시 읽은 모델과 다른 버전(stale-model)이 낀
/// diff 는 어느 문장이 원문과 다른 모델에서 나왔는지 가릴 수 없다. 돌린 문장에 stale_hold 를 단다 (요약 탭이 센다).
/// 주석 문장은 그대로 둔다 — 경계를 넘으면 같은 값의 사본이다 (판정 1)
pub fn hold_all_statements(stmts: Vec<Statement>, reason: &str, note: &str) -> Vec<Statement> {
    stmts
        .into_iter()
        .map(|st| {
            if st.body.comment {
                return st;
            }
            Statement {
                stale_hold: Some(true),
                ..to_manual(&st, &format!("{}: {reason}", st.object), &[note])
            }
        })
        .collect()
}

/// 한 문장이 아니면 그 사유를, 한 문장이어도 이름이 보수적 이름 규칙을 어기면 그 사유를 단 수동 확인 문장. 그대로면 None (statement-check)
fn unsafe_manual(st: &Statement) -> Result<Option<Statement>, CoreError> {
    let reason = if !is_single_statement(&st.body)? {
        UNSAFE_STATEMENT_REASON
    } else if !has_safe_identifiers(&st.body) {
        UNSAFE_IDENTIFIER_REASON
    } else {
        return Ok(None);
    };
    Ok(Some(to_manual(
        st,
        &format!("{}: {reason}", st.object),
        &[],
    )))
}

fn single_or_manual(st: Statement) -> Result<Statement, CoreError> {
    Ok(unsafe_manual(&st)?.unwrap_or(st))
}

/// 본 ALTER 가 수동 확인인 테이블은 그 테이블의 모든 문장(FK 해제·재추가, rename, 파티션 등)을 막는다 (본 ALTER 없이 FK 해제·재추가만
/// 실행하면 재추가가 실패해 FK 가 사라진다). 그 테이블을 참조하는 FK·읽는 뷰·묶인 rename/fk-retype 묶음은 spread_conflicts 가 넓힌다
const ALTER_BLOCKED_NOTE: &str =
    "본 ALTER 가 수동 확인이라 이 테이블의 다른 문장(FK 해제·추가 등)도 함께 실행하지 않습니다";

fn alter_blocked_tables(diff: &SchemaDiff) -> Result<Vec<&TableDiff>, CoreError> {
    diff.tables
        .iter()
        .filter(|d| matches!(d.op, Op::Modify | Op::Rename))
        .map(|d| Ok(is_alter_blocked(d)?.then_some(d)))
        .filter_map(Result::transpose)
        .collect()
}

/// 있는 키에 더하면 자리·첫 사유·evidence 를 지키고 안내만 잇는다
fn add_conflict(out: &mut Conflicts, table: &str, reason: String, note: String, evidence: bool) {
    match out.get_mut(table) {
        Some(prev) => prev.notes.push(note),
        None => {
            out.insert(
                table.to_owned(),
                Conflict {
                    reason,
                    notes: vec![note],
                    evidence,
                },
            );
        }
    }
}

/// 출발점: 순서로 풀 수 없는 rename ('이름 충돌'로 적용되지 않은 매핑)과 매핑 충돌(서로 다른 원본이 같은 목적지로 가는 다대일·
/// 일대다 매핑, 17회차 2) — 컬럼·인덱스는 TARGET 테이블, 테이블 매핑은 옛·새 이름 테이블 모두 (옛 이름 테이블이 그대로 남거나
/// 지워지고 새 이름 테이블이 따로 만들어진다), diff 가 찾은 수동 확인 테이블, 생성이 막힌 새 테이블.
/// 인덱스 매핑은 값이 없어(DROP·ADD 로 다시 만든다) 출발점이 아니다
fn kind_label(kind: RenameKind) -> Option<&'static str> {
    match kind {
        RenameKind::Table => Some("테이블"),
        RenameKind::Column => Some("컬럼"),
        RenameKind::Index => None,
    }
}

fn conflict_note(reason: &str, label: &str) -> Option<String> {
    if reason == "이름 충돌" {
        return Some(format!("이 다른 {label} 이름과 겹쳐 적용하지 못했습니다"));
    }
    (reason == MAPPING_CONFLICT).then(|| {
        format!(
            "이 같은 목적지(또는 같은 원본)로 가는 다른 {label} 매핑과 겹쳐 어느 것도 적용하지 않았습니다 — 서로 다른 원본의 값이 한 대상에 합쳐집니다"
        )
    })
}

/// 값 대응을 사람이 정해야 해 그 테이블 문장을 막는 무시된 rename 매핑 (PG 가드도 같은 규칙·글을 쓴다)
pub(crate) struct RenameConflict<'a> {
    /// 막을 테이블 (컬럼 매핑은 TARGET 테이블, 테이블 매핑은 옛·새 이름)
    pub names: IndexSet<&'a str>,
    label: &'static str,
    reason: &'a str,
    pub note: String,
}

impl RenameConflict<'_> {
    pub(crate) fn why(&self, name: &str) -> String {
        let (label, reason) = (self.label, self.reason);
        format!("{name}: {label} rename {reason} — 값 대응을 확인해 직접 작성하세요")
    }
}

pub(crate) fn rename_conflict(ignored: &IgnoredRename) -> Option<RenameConflict<'_>> {
    let (m, reason) = (&ignored.mapping, &ignored.reason);
    let label = kind_label(m.kind)?;
    let tail = conflict_note(reason, label)?;
    let names: IndexSet<&str> = match (m.kind, &m.table) {
        (RenameKind::Table, _) => [m.from.as_str(), m.to.as_str()].into_iter().collect(),
        (_, Some(table)) => [table.as_str()].into_iter().collect(),
        (_, None) => IndexSet::new(),
    };
    Some(RenameConflict {
        names,
        label,
        reason,
        note: format!("{label} rename {}→{} {tail}", m.from, m.to),
    })
}

fn seed_conflicts(
    diff: &SchemaDiff,
    stmts: &[Statement],
    unsafe_stmts: &[&Statement],
) -> Conflicts {
    let mut out = Conflicts::new();
    for conflict in diff.ignored_renames.iter().filter_map(rename_conflict) {
        for name in &conflict.names {
            let note = conflict.note.clone();
            add_conflict(&mut out, name, conflict.why(name), note, false);
        }
    }
    for t in &diff.manual_tables {
        add_conflict(&mut out, &t.table, t.reason.clone(), t.note.clone(), false);
    }
    if holds(diff) {
        let absent = absence_drops(diff);
        for d in &diff.tables {
            if drops_of(&absent, Kind::Table, &d.name) || is_suspect(diff, &d.name) {
                let reason = evidence_conflict(diff, &d.name).reason;
                add_conflict(&mut out, &d.name, reason, EVIDENCE_NOTE.to_owned(), true);
            }
        }
    }
    // 생성 문장이 수동 확인(주석)인 새 테이블: 이유(파싱 실패, MD 생성식 미상·파싱 실패 등)와 무관하게 CREATE 를 실행하지 않으므로
    // 그 테이블을 참조하는 FK(바뀌는 FK 는 DROP/ADD 를 함께)·읽는 뷰도 막는다. 실제로 만든 문장으로 판정해 이유가 늘어도 빠지지 않는다
    for st in stmts {
        if st.kind != Kind::Table || st.op != Op::Add || !st.body.comment || st.fk_adds.is_some() {
            continue;
        }
        let reason = format!(
            "{}: 생성 문장이 수동 확인이라 실행하지 않습니다 — 원문을 확인해 직접 실행하세요",
            st.object
        );
        let note = "생성 문장을 실행하지 않는 테이블입니다".to_owned();
        add_conflict(&mut out, &st.object, reason, note, false);
    }
    for st in unsafe_stmts.iter().filter(|st| st.kind == Kind::Table) {
        for n in st.names() {
            let reason =
                format!("{n}: {UNSAFE_STATEMENT_REASON} — 이 테이블의 문장을 실행하지 않습니다");
            let note = "실행 문장이 한 문장이 아닌 테이블입니다".to_owned();
            add_conflict(&mut out, n, reason, note, false);
        }
    }
    out
}

/// 생성 문장을 실행하지 않는 파싱 실패 객체 이름: 새 함수, TARGET 뷰 (그 함수를 부르거나 그 뷰를 읽는 뷰를 막는다. 뷰는 프로시저를
/// 부를 수 없다). 바뀌는 루틴은 옛 정의를 지우지 않으므로(2단계 수동 확인) 남는다
struct Unparsed {
    functions: Vec<String>,
    views: Vec<String>,
}

fn unparsed_objects(diff: &SchemaDiff) -> Unparsed {
    let functions = diff.routines.iter().filter(|r| {
        r.kind == RoutineKind::Function
            && r.op == Op::Add
            && r.to.as_ref().is_some_and(|t| has_text(&t.parse_error))
    });
    let views = diff
        .views
        .iter()
        .filter(|v| v.op != Op::Drop && v.to.as_ref().is_some_and(|t| has_text(&t.parse_error)));
    Unparsed {
        functions: functions.map(|r| r.name.clone()).collect(),
        views: views.map(|v| v.name.clone()).collect(),
    }
}

/// 막힌 테이블의 옛·새 이름
fn blocked_names(diff: &SchemaDiff, conflicts: &Conflicts) -> IndexSet<String> {
    let old_names = diff
        .tables
        .iter()
        .filter(|d| conflicts.contains_key(&d.name))
        .filter_map(|d| d.old_name.clone().filter(|o| !o.is_empty()));
    conflicts.keys().cloned().chain(old_names).collect()
}

/// 더 이상 늘지 않을 때까지 넓힌다: 막힌 테이블이 든 얽힌 rename 묶음의 모든 테이블 (묶음 RENAME 이 실행되지 않으면
/// 다른 테이블의 ALTER 가 엉뚱한 테이블의 데이터를 바꾼다), 막힌 테이블을 참조하는 FK 를
/// 바꾸거나 새로 추가하는 테이블, 막힌 테이블이 든 fk-retype 묶음의 모든 테이블 (묶음은 FK 해제 →
/// 부모·자식 MODIFY → FK 재추가가 함께 실행돼야 한다. 한 테이블 MODIFY 만 빠지면 재추가가 error 3780 으로 실패해 FK 가 사라진다)
fn spread_conflicts(
    diff: &SchemaDiff,
    seeds: Conflicts,
    alter_blocked: &[&TableDiff],
) -> Conflicts {
    if seeds.is_empty() && alter_blocked.is_empty() {
        return seeds;
    }
    // 본 ALTER 가 막힌 테이블(옛·새 이름)은 처음부터 막힌 것으로 보고 넓힌다. 사유는 묶음 사유(fk-retype 등)가 먼저 붙으면 그것을 쓴다
    let alter_names: Vec<&str> = alter_blocked
        .iter()
        .flat_map(|d| {
            [
                Some(d.name.as_str()),
                d.old_name.as_deref().filter(|o| !o.is_empty()),
            ]
        })
        .flatten()
        .collect();
    let mut out = seeds;
    let groups = rename_groups(&diff.tables, &HashSet::new());
    // 새 테이블도 8단계에서 FK 를 추가하므로 함께 본다
    let changed: Vec<&TableDiff> = diff.tables.iter().filter(|d| d.op != Op::Drop).collect();
    // 같은 묶음(이름을 '\n' 으로 이은 키)은 한 번만 본다 (TS Map: 처음 자리에 뒤의 값)
    let retyped: IndexMap<String, Vec<String>> = retype_groups(&diff.tables)
        .into_values()
        .map(|g| (g.join("\n"), g))
        .collect();
    loop {
        let before = out.len();
        let blocked: HashSet<String> = blocked_names(diff, &out)
            .into_iter()
            .chain(alter_names.iter().map(|n| (*n).to_owned()))
            .collect();
        for g in &groups {
            let is_hit = g.tables.iter().any(|d| {
                blocked.contains(&d.name)
                    || d.old_name.as_ref().is_some_and(|o| blocked.contains(o))
            });
            if !is_hit {
                continue;
            }
            let pairs: Vec<String> = g
                .tables
                .iter()
                .map(|d| format!("{}→{}", d.old_name.as_deref().unwrap_or_default(), d.name))
                .collect();
            let note = format!(
                "테이블 rename 묶음({})의 다른 테이블이 수동 확인입니다",
                pairs.join(", ")
            );
            for d in &g.tables {
                if out.contains_key(&d.name) {
                    continue;
                }
                let reason = format!(
                    "{}: 함께 묶인 테이블 rename 이 수동 확인이라 실행하지 않습니다 — 값 대응을 확인해 직접 작성하세요",
                    d.name
                );
                out.insert(d.name.clone(), conflict(reason, note.clone()));
            }
        }
        for g in retyped.values() {
            let Some(hit) = g.iter().find(|n| blocked.contains(*n)) else {
                continue;
            };
            let list = g.join(", ");
            for n in g {
                if out.contains_key(n) {
                    continue;
                }
                let reason = format!(
                    "{n}: FK 로 묶여 컬럼 타입이 함께 바뀌는 테이블({list}) 중 {hit} 의 문장이 수동 확인이라 실행하지 않습니다 — 직접 작성하세요"
                );
                let note = format!(
                    "FK 해제·컬럼 변경·FK 재추가는 묶음({list})을 함께 실행해야 합니다 (error 3780)"
                );
                out.insert(n.clone(), conflict(reason, note));
            }
        }
        for d in &changed {
            if out.contains_key(&d.name) {
                continue;
            }
            let refs = referencing_fks(d, &blocked);
            if refs.is_empty() {
                continue;
            }
            let reason = format!(
                "{}: 참조하는 테이블의 문장이 수동 확인이라 FK 변경을 실행하지 않습니다 — 직접 작성하세요",
                d.name
            );
            let note = format!("FK {} 가 수동 확인 테이블을 참조합니다", refs.join(", "));
            out.insert(d.name.clone(), conflict(reason, note));
        }
        for d in alter_blocked {
            if !out.contains_key(&d.name) {
                let reason = format!(
                    "{}: 본 ALTER 가 수동 확인이라 이 테이블의 문장을 실행하지 않습니다 — 직접 작성하세요",
                    d.name
                );
                out.insert(
                    d.name.clone(),
                    conflict(reason, ALTER_BLOCKED_NOTE.to_owned()),
                );
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// 막힌 테이블을 참조하는 FK: 바뀌는 테이블은 바뀌는 FK, 새 테이블은 추가할 FK 전부
fn referencing_fks<'a>(d: &'a TableDiff, blocked: &HashSet<String>) -> Vec<&'a str> {
    if d.op == Op::Add {
        let fks = d.to.iter().flat_map(|t| &t.foreign_keys);
        return fks
            .filter(|f| f.ref_schema.is_none() && blocked.contains(&f.ref_table))
            .map(|f| f.name.as_str())
            .collect();
    }
    d.foreign_keys
        .iter()
        .filter(|f| {
            let sides = [f.from.as_ref(), f.to.as_ref()];
            sides
                .into_iter()
                .flatten()
                .any(|fk| blocked.contains(&fk.ref_table))
        })
        .map(|f| f.name.as_str())
        .collect()
}

/// 본문이 쓰는 막힌 객체: FROM/JOIN 참조는 막힌 테이블·뷰와, 함수 호출은 막힌 함수와(대소문자 무시) 비교한다 (object_references —
/// 토큰으로 나눌 수 없으면 `이름` 이 나오기만 해도 쓰는 것으로 본다). 막힌 테이블 f 와 같은 이름의 함수 f() 만 부르는 뷰는 막지 않는다
fn blocked_uses(
    body: &str,
    relations: &IndexSet<String>,
    functions: &[String],
    local: Option<&HashSet<String>>,
) -> Vec<String> {
    let candidates: Vec<String> = relations.iter().chain(functions).cloned().collect();
    let refs = object_references(body, &candidates, local);
    let calls: HashSet<String> = refs.routines.iter().map(|r| routine_name_key(r)).collect();
    let called = functions
        .iter()
        .filter(|n| calls.contains(&routine_name_key(n)))
        .cloned();
    refs.relations
        .into_iter()
        .filter(|n| relations.contains(n))
        .chain(called)
        .collect()
}

/// 막힌 테이블·뷰를 읽거나 막힌 함수를 부르는 뷰의 생성·삭제도 막는다. 한 바퀴 안에서도 막은 뷰를 곧바로 막힌 이름에 더한다
fn view_conflicts(
    views: &[ViewDiff],
    local: Option<&HashSet<String>>,
    blocked: IndexSet<String>,
    functions: &[String],
) -> Conflicts {
    let mut out = Conflicts::new();
    let mut names = blocked;
    loop {
        let before = out.len();
        for v in views {
            if out.contains_key(&v.name) {
                continue;
            }
            let bodies = [v.from.as_ref(), v.to.as_ref()].into_iter().flatten();
            let uses = bodies.flat_map(|b| blocked_uses(&b.body, &names, functions, local));
            let hits: IndexSet<String> = uses.collect();
            if hits.is_empty() {
                continue;
            }
            let list: Vec<&str> = hits.iter().map(String::as_str).collect();
            let reason = format!(
                "{}: 읽는 객체({})의 문장이 수동 확인이라 뷰를 바꾸지 않습니다 — 직접 작성하세요",
                v.name,
                list.join(", ")
            );
            out.insert(
                v.name.clone(),
                Conflict {
                    reason,
                    notes: vec![],
                    evidence: false,
                },
            );
            names.insert(v.name.clone());
        }
        if out.len() == before {
            return out;
        }
    }
}

/// 막힌 테이블·뷰의 모든 문장(FK 삭제·추가, 테이블 rename·생성·삭제, ALTER, 파티션, 뷰 삭제·생성)을 실행하지 않는 수동 확인
/// 문장으로 바꾼다. 막힌 테이블의 문장이 하나도 없으면 안내 문장 하나를 만든다
fn guard(stmts: &[Statement], tables: &Conflicts, views: &Conflicts) -> Vec<Statement> {
    let conflicts_of = |st: &Statement| -> Vec<&Conflict> {
        match st.kind {
            Kind::Table => st.names().iter().filter_map(|n| tables.get(n)).collect(),
            Kind::View => views.get(&st.object).into_iter().collect(),
            Kind::Function
            | Kind::Procedure
            | Kind::MaterializedView
            | Kind::Sequence
            | Kind::Type
            | Kind::Extension => vec![],
        }
    };
    let guarded = stmts.iter().map(|st| {
        let hits = conflicts_of(st);
        let Some(first) = hits.first().filter(|_| !st.body.comment) else {
            return st.clone();
        };
        let mut seen = HashSet::new();
        let extra = hits
            .iter()
            .flat_map(|c| &c.notes)
            .filter(|n| seen.insert(n.as_str()));
        let notes = st
            .body
            .notes
            .iter()
            .flatten()
            .chain(extra)
            .cloned()
            .collect();
        Statement {
            body: with_body(&st.body, manual_body(&first.reason, &st.body.sql, notes)),
            evidence_hold: if first.evidence {
                Some(true)
            } else {
                st.evidence_hold
            },
            ..st.clone()
        }
    });
    let covered: HashSet<&str> = stmts
        .iter()
        .filter(|st| st.kind == Kind::Table)
        .flat_map(|st| st.names())
        .map(String::as_str)
        .collect();
    let extra = tables
        .iter()
        .filter(|(name, _)| !covered.contains(name.as_str()))
        .map(|(name, c)| {
            let body = StatementBody {
                notes: Some(c.notes.clone()),
                ..manual_note(&c.reason)
            };
            Statement {
                evidence_hold: c.evidence.then_some(true),
                ..Statement::new(name, Kind::Table, Op::Modify, body)
            }
        });
    guarded.chain(extra).collect()
}

#[cfg(test)]
mod tests;
