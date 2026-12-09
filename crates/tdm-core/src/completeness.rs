//! completeness.ts: 덤프 원문이 완전한 td-export 스키마 출력이라는 증거 (14회차 1 → 15회차 원칙 전환). 파서가 모은 구조 사실로
//! 증거 수준을 정하고, diff·DDL 가드는 target_evidence 의 수준만 본다: complete 가 아니면(incomplete·unknown) 부재 기반 파괴 문장
//! — TARGET 에 없다는 이유로 나오는 DROP TABLE·VIEW·FUNCTION·PROCEDURE·COLUMN·PARTITION(행이 지워지는 파티션 재구성 포함) — 을
//! 수동 확인으로 돌린다
use std::collections::HashMap;
use std::sync::LazyLock;

use indexmap::IndexSet;
use regex_lite::{Captures, Regex};

use crate::js::{SPACE_CLASS, js_trim, regex};
use crate::model::{EvidenceLevel, SchemaEvidence, SchemaModel, is_unidentified};

static CREATE_TABLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)^CREATE{s}+TABLE{s}"))
});
/// SET @OLD_X = @@X: 헤더(또는 루틴 앞)가 세션 값을 저장한다
static SAVE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)(@OLD_\w+){s}*={s}*@@\w+"))
});
/// SET X = @OLD_X: 트레일러(또는 루틴 뒤)가 되돌린다. mysqldump 는 실행 주석으로 감싸 문장 끝에 닫는 '*/' 가 남는다
/// (/*!40103 SET TIME_ZONE=@OLD_TIME_ZONE */). `$` 는 글 끝뿐이다 (`m` 없음)
static RESTORE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)={s}*(@OLD_\w+){s}*(?:,|(?:\*/{s}*)?$)"))
});
/// 루틴 하나를 감싸는 저장 변수 (td-export 0.1.52+). 루틴 바로 뒤에서 복원하므로 파일 헤더가 아니다
const ROUTINE_SAVE: &str = "@old_routine_sql_mode";

pub fn is_create_table(ddl: &str) -> bool {
    CREATE_TABLE_RE.is_match(ddl)
}

/// 수동 확인 사유 머리말 (화면·문서에서 같은 문구로 찾는다)
pub const UNVERIFIED_PREFIX: &str = "TARGET 이 완전한 덤프인지 확인할 수 없음";

/// complete 가 아니면 부재 기반 파괴 문장을 실행하지 않는다
pub fn holds_absence_drops(e: &SchemaEvidence) -> bool {
    e.level != EvidenceLevel::Complete
}

pub(crate) fn complete() -> SchemaEvidence {
    SchemaEvidence {
        level: EvidenceLevel::Complete,
        reason: None,
        objects: vec![],
    }
}

pub(crate) fn incomplete(reason: impl Into<String>, objects: Vec<String>) -> SchemaEvidence {
    SchemaEvidence {
        level: EvidenceLevel::Incomplete,
        reason: Some(reason.into()),
        objects,
    }
}

pub(crate) fn unknown(reason: impl Into<String>) -> SchemaEvidence {
    SchemaEvidence {
        level: EvidenceLevel::Unknown,
        reason: Some(reason.into()),
        objects: vec![],
    }
}

/// diff·DDL 가드가 보는 TARGET 판정. 식별 불가 파싱 실패 문장·객체 0개는 원문 판정과 무관하게 incomplete (어떤 정의를 잃었는지
/// 모르거나 잘못된 파일일 수 있다). 원문 판정이 없는 모델(직접 만든 모델·옛 JSON)은 unknown
pub fn target_evidence(model: &SchemaModel) -> SchemaEvidence {
    let tables = model.tables.iter().map(|t| (&t.name, &t.parse_error));
    let views = model.views.iter().map(|v| (&v.name, &v.parse_error));
    let unidentified = tables
        .chain(views)
        .any(|(name, error)| is_unidentified(name, error.as_deref()));
    let empty = model.tables.is_empty() && model.views.is_empty() && model.routines.is_empty();
    judge_target(model.evidence.as_ref(), unidentified, empty)
}

/// TARGET 판정 규칙 (MySQL·PostgreSQL 공통): 식별 불가 파싱 실패 → incomplete, 원문 판정 incomplete → 그대로,
/// 객체 0개 → incomplete, 그 밖은 원문 판정 (없으면 unknown)
pub(crate) fn judge_target(
    evidence: Option<&SchemaEvidence>,
    unidentified: bool,
    empty: bool,
) -> SchemaEvidence {
    let objects = || evidence.map_or_else(Vec::new, |e| e.objects.clone());
    if unidentified {
        return incomplete(
            "TARGET 에 식별할 수 없는 파싱 실패 문장이 있습니다",
            objects(),
        );
    }
    if let Some(e) = evidence
        && e.level == EvidenceLevel::Incomplete
    {
        return e.clone();
    }
    if empty {
        return incomplete("TARGET 에 객체가 없습니다", objects());
    }
    evidence
        .cloned()
        .unwrap_or_else(|| unknown("원문 판정이 없는 모델입니다 (판정 전에 저장한 버전 등)"))
}

/// SQL 문장 순서대로 세션 변수 저장·복원을 기록한다. td-export 0.1.30+ 은 헤더(첫 CREATE 앞)에서 FOREIGN_KEY_CHECKS(0.1.52+ 는
/// SQL_MODE 도)를 저장하고 파일 끝 트레일러(마지막 CREATE 뒤)에서 되돌린다. 루틴마다의 @OLD_ROUTINE_SQL_MODE 도 저장·복원 쌍이다.
/// 목록은 TS Map·Set 처럼 넣은 순서를 지킨다 (사유 문구의 변수 순서)
#[derive(Debug, Clone, Default)]
pub struct SqlTrail {
    /// 저장한 변수(소문자)를 TS Map 에 넣은 순서로 둔다. 복원하면 그 자리를 비운다 (판정 12: Map.delete 처럼 O(1))
    saved: Vec<Option<String>>,
    /// 아직 복원하지 않은 변수 → saved 안의 자리
    open: HashMap<String, usize>,
    /// 첫 스키마 문장 앞에서 저장한 변수
    header: IndexSet<String>,
    /// 마지막 스키마 문장 뒤에서 복원한 변수
    trailer: IndexSet<String>,
    seen_schema: bool,
}

/// 변수 이름 묶음(소문자). 묶음 1 은 필수라 맞으면 늘 있다
fn variable(c: &Captures) -> String {
    c.get(1)
        .map_or(String::new(), |m| m.as_str().to_lowercase())
}

impl SqlTrail {
    /// 줄 번호는 TS 도 읽지 않는다 (TS `set(ddl, line)` 과 같은 모양을 지킨다)
    pub fn set(&mut self, ddl: &str, _line: usize) {
        for c in RESTORE_RE.captures_iter(ddl) {
            let v = variable(&c);
            if let Some(at) = self.open.remove(&v) {
                self.saved[at] = None;
            }
            self.trailer.insert(v);
        }
        for c in SAVE_RE.captures_iter(ddl) {
            let v = variable(&c);
            if !self.seen_schema && v != ROUTINE_SAVE {
                self.header.insert(v.clone());
            }
            // Map.set: 이미 있으면 자리를 지키고, 없으면(복원 뒤 다시 저장도) 끝에 넣는다
            if !self.open.contains_key(&v) {
                self.open.insert(v.clone(), self.saved.len());
                self.saved.push(Some(v));
            }
        }
    }

    /// 스키마 문장(CREATE …): 그 앞의 복원은 트레일러가 아니다
    pub fn schema(&mut self) {
        self.seen_schema = true;
        // clear 는 남은 용량만큼 걸린다 (hashbrown). 새로 만들어 TS Set.clear 처럼 O(1) 로 둔다 (판정 12)
        self.trailer = IndexSet::new();
    }

    pub fn header_saves(&self) -> Vec<String> {
        self.header.iter().cloned().collect()
    }

    pub fn pending(&self) -> Vec<String> {
        self.saved.iter().flatten().cloned().collect()
    }

    /// 헤더가 저장한 변수 중 하나 이상을 마지막 스키마 문장 뒤에서 되돌렸다
    pub fn has_trailer(&self) -> bool {
        self.header.iter().any(|v| self.trailer.contains(v))
    }
}

/// 구분자 없이 끝난 마지막 문장
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    pub line: usize,
    pub object: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SqlFacts {
    /// td-export 메타 주석 '/* Database : x */' 가 있음
    pub named: bool,
    pub non_schema_lines: Vec<usize>,
    pub cut: Option<Cut>,
    /// 문자열·주석 안에서 끝남
    pub truncated: bool,
    pub trail: SqlTrail,
}

/// SQL 덤프 공통 음성 증거 (앞 규칙이 먼저): 비스키마 문장 > 구분자 없이 끊긴 끝 문장 > 문자열·주석 안에서 끝남.
/// objects 는 끊긴 문장의 객체다. 어느 것도 없으면 None
pub(crate) fn negative_evidence(
    non_schema_lines: &[usize],
    cut: Option<&Cut>,
    truncated: bool,
) -> Option<SchemaEvidence> {
    let objects = || {
        let object = cut.and_then(|c| c.object.clone());
        object.into_iter().collect::<Vec<_>>()
    };
    if !non_schema_lines.is_empty() {
        let lines: Vec<String> = non_schema_lines.iter().map(ToString::to_string).collect();
        let reason = format!(
            "스키마 정의가 아닌 문장이 있습니다 (줄 {})",
            lines.join(", ")
        );
        return Some(incomplete(reason, objects()));
    }
    if let Some(cut) = cut {
        let reason = format!(
            "파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 {}) — 파일이 잘렸을 수 있습니다",
            cut.line
        );
        return Some(incomplete(reason, objects()));
    }
    truncated.then(|| {
        incomplete(
            "파일이 문자열·주석 안에서 끝났습니다 — 파일이 잘렸을 수 있습니다",
            objects(),
        )
    })
}

/// SQL 증거. 음성 증거(비스키마 > 끊김 > 트레일러 없음)가 먼저, 헤더(메타 주석·SET)가 없으면 unknown, 헤더·트레일러가 모두 있으면 complete
pub fn sql_evidence(f: &SqlFacts) -> SchemaEvidence {
    if let Some(e) = negative_evidence(&f.non_schema_lines, f.cut.as_ref(), f.truncated) {
        return e;
    }
    let header = f.trail.header_saves();
    if header.is_empty() {
        return unknown(
            "td-export 헤더 SET(@OLD_…)·트레일러가 없습니다 (td-export 0.1.15 형식 등) — 파일 끝을 확인할 수 없어 삭제 문장은 수동 확인입니다",
        );
    }
    let pending = f.trail.pending();
    if !pending.is_empty() || !f.trail.has_trailer() {
        let vars = if pending.is_empty() {
            &header
        } else {
            &pending
        };
        let reason = format!(
            "td-export 트레일러({} 복원)가 없습니다 — 파일이 잘렸을 수 있습니다",
            vars.join(", ")
        );
        return incomplete(reason, vec![]);
    }
    if !f.named {
        return unknown(
            "td-export 헤더(/* Database : … */)가 없습니다 — td-export 출력인지 확인할 수 없어 삭제 문장은 수동 확인입니다",
        );
    }
    complete()
}

/// td-export MD 구조: 1행 스키마 이름(제목)과 '## Table List' 섹션 (td-export 는 2행에 '====…' 를 내지만 손으로 만든 정의서의
/// '# 이름' 제목도 받는다 — 객체 목록이 있어야 섹션 누락을 판정할 수 있다)
pub const TABLE_LIST_HEADING: &str = "Table List";

pub fn has_md_structure(lines: &[&str], headings: &[&str]) -> bool {
    lines.first().is_some_and(|l| !js_trim(l).is_empty()) && headings.contains(&TABLE_LIST_HEADING)
}

/// 표 한 줄의 칸 구분자 수 (이스케이프한 '\|' 제외)
fn pipes(line: &str) -> usize {
    line.replace("\\|", "").matches('|').count()
}

fn is_table_row(line: &str) -> bool {
    line.starts_with('|') && line.ends_with('|') && !line.ends_with("\\|")
}

/// 섹션 본문에 머리글(header 로 시작)·구분 줄·데이터 행 1개 이상인 표가 있다
pub fn has_table(body: &[&str], header: &str) -> bool {
    let Some(at) = body.iter().position(|l| l.starts_with(header)) else {
        return false;
    };
    let line = |i: usize| body.get(i).copied().unwrap_or_default();
    line(at + 1).starts_with("|---") && is_table_row(line(at + 2))
}

/// 섹션 끝 상태 (16회차 1): td-export(0.1.15~0.1.52)는 섹션마다 공백 한 칸짜리 줄(' ')로 끝낸다 — 그 줄로 끝나야만 Closed.
/// 끝 줄 ' ' 은 없지만 마지막 내용 줄이 완결된 줄 — 머리글만큼 칸이 있는 표 행, 완결된 목록 항목(is_complete_item: Index·FK 줄),
/// 코드 블록 닫기(```) — 이면 Unmarked: 편집기가 줄 끝 공백을 지운 파일인지 줄 경계에서 잘린 파일인지 구별할 수 없다. 그 밖은 Open
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionEnd {
    Closed,
    Unmarked,
    Open,
}

pub fn section_end(body: &[&str], is_complete_item: impl Fn(&str) -> bool) -> SectionEnd {
    let mut lines = body;
    while let Some((&last, rest)) = lines.split_last()
        && js_trim(last).is_empty()
    {
        if last == " " {
            return SectionEnd::Closed;
        }
        lines = rest;
    }
    let Some((&last, before)) = lines.split_last() else {
        return SectionEnd::Open;
    };
    if last == "```" || is_complete_item(last) {
        return SectionEnd::Unmarked;
    }
    if !is_table_row(last) {
        return SectionEnd::Open;
    }
    // 마지막 줄이 든 표의 머리글: 위로 이어지는 '|' 줄의 첫 줄
    let head = before
        .iter()
        .rposition(|l| !l.starts_with('|'))
        .map_or(0, |i| i + 1);
    let header = lines.get(head).copied().unwrap_or_default();
    if before.len() >= head + 2 && pipes(last) >= pipes(header) {
        SectionEnd::Unmarked
    } else {
        SectionEnd::Open
    }
}

/// 끝 표식 없는 마지막 섹션의 판정 미상 사유 (화면·문서에서 같은 문구로 찾는다)
pub const MD_UNMARKED_REASON: &str =
    "MD 끝 표식이 없음 — 편집기가 줄 끝 공백을 지웠다면 원본을 올려 주세요";

#[derive(Debug, Clone, Default)]
pub struct MdFacts {
    /// 제목·## Table List
    pub structured: bool,
    /// Table List 항목 수
    pub listed: usize,
    /// 스키마 표가 있는 섹션 수
    pub schema_sections: usize,
    /// Table List 에 있는데 섹션이 없는 객체
    pub missing: Vec<String>,
    /// 스키마 표가 없는 섹션
    pub tableless: Vec<String>,
    /// 끝나지 않은 마지막 섹션의 객체
    pub open_last: Option<String>,
    /// 끝 표식(' ' 줄) 없이 완결된 줄로 끝난 마지막 섹션의 객체
    pub unmarked_last: Option<String>,
}

/// `mdEvidence` 의 결과 `{ evidence, nonSchema }`
#[derive(Debug, Clone, PartialEq)]
pub struct MdEvidence {
    pub evidence: SchemaEvidence,
    pub non_schema: bool,
}

/// MD 증거와 비스키마 여부 (구조가 없거나, Table List 가 비었거나, 스키마 표가 하나도 없으면 스키마 정의서가 아니다 — 업로드 거부)
pub fn md_evidence(f: &MdFacts) -> MdEvidence {
    let judged = |evidence, non_schema| MdEvidence {
        evidence,
        non_schema,
    };
    if !f.structured {
        let reason =
            "td-export MD 구조(스키마 제목·## Table List)가 없습니다 — 스키마 정의서가 아닙니다";
        return judged(incomplete(reason, vec![]), true);
    }
    if f.listed == 0 || f.schema_sections == 0 {
        let reason =
            "Table List 가 비었거나 스키마 표(Columns 표)가 없습니다 — 스키마 정의서가 아닙니다";
        return judged(incomplete(reason, vec![]), true);
    }
    let last: Vec<String> = f.open_last.iter().cloned().collect();
    if !f.missing.is_empty() {
        let reason = format!(
            "Table List 의 객체 섹션이 없습니다 ({}) — 파일이 잘렸을 수 있습니다",
            f.missing.join(", ")
        );
        return judged(incomplete(reason, last), false);
    }
    if !f.tableless.is_empty() {
        let reason = format!(
            "스키마 표(Columns 표 머리글 + 1행 이상)가 없는 섹션이 있습니다 ({})",
            f.tableless.join(", ")
        );
        let objects: IndexSet<String> = f.tableless.iter().chain(&last).cloned().collect();
        return judged(incomplete(reason, objects.into_iter().collect()), false);
    }
    if let Some(open) = &f.open_last {
        let reason = format!("마지막 섹션({open})이 끝나지 않았습니다 — 파일이 잘렸을 수 있습니다");
        return judged(incomplete(reason, last), false);
    }
    if let Some(unmarked) = &f.unmarked_last {
        let reason = format!("{MD_UNMARKED_REASON} (마지막 섹션 {unmarked})");
        return judged(unknown(reason), false);
    }
    judged(complete(), false)
}

#[cfg(test)]
mod tests;
