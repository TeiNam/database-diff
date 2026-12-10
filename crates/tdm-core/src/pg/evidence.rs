//! PG 덤프의 완전성 증거 (설계 §5). 앞 규칙이 먼저다: 비스키마 문장 > 끊김 > td-export 조회 실패 표시 > 헤더 없음 >
//! 마지막 최상위 항목이 끝 표시(complete) > 끝 표시 없음(unknown, 0.1.59 이하)
use super::model::PgSchemaModel;
use crate::completeness::{Cut, complete, incomplete, judge_target, negative_evidence, unknown};
use crate::model::{SchemaEvidence, is_unidentified};

pub const PG_NO_TRAILER: &str = concat!(
    "td-export 0.1.59 이하의 PostgreSQL 정의서에는 끝 표시가 없어 끝까지 내보냈는지 확인할 수 없습니다 — 끝 표시(",
    trailer_text!(),
    ")를 쓰는 td-export 로 다시 내보내면 DROP 문장을 SQL 로 냅니다"
);
const NO_HEADER: &str = "td-export PostgreSQL 정의서의 머리(1행 /* Database : x */ 와 2–5행 SET 네 줄)가 없습니다 — td-export 0.1.54 이상이 내보낸 파일을 고치지 않고 올리세요";

/// 조회 실패 표시(`/* DDL 조회 실패 … */`)가 무엇의 자리인가 — 바로 앞 섹션 라벨로 정한다
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FailedPart {
    /// `/* Table : x */` 의 x (테이블·뷰)
    Table(String),
    /// `/* Extensions, Types, Sequences & Functions */` 섹션 전체
    Preamble,
    /// 라벨 바로 뒤가 아닌 표시
    Unknown,
}

#[derive(Debug, Clone)]
pub(super) struct Failure {
    pub line: usize,
    pub part: FailedPart,
}

/// 파서가 모은 구조 사실
#[derive(Debug, Clone, Default)]
pub(super) struct PgFacts {
    pub non_schema_lines: Vec<usize>,
    /// `;` 없이 끝난 마지막 문장과 그 문장이 붙은 객체
    pub cut: Option<Cut>,
    /// 문자열·인용 식별자·달러 인용·블록 주석 안에서 끝났거나 서버가 이어 읽는 문자열이 있다 (lexer `Scan::unterminated`)
    pub unterminated: bool,
    pub failures: Vec<Failure>,
    /// 1행 `/* Database : x */` 와 2–5행 SET 4줄이 있다
    pub header: bool,
    /// 마지막 최상위 항목이 `/* PostgreSQL database dump complete */`
    pub trailer: bool,
}

/// 원문 판정 (모델의 `evidence`)
pub(super) fn dump_evidence(f: &PgFacts) -> SchemaEvidence {
    if let Some(e) = negative_evidence(&f.non_schema_lines, f.cut.as_ref(), f.unterminated) {
        return e;
    }
    if !f.failures.is_empty() {
        return failure_evidence(&f.failures);
    }
    if !f.header {
        return incomplete(NO_HEADER, Vec::new());
    }
    if f.trailer {
        complete()
    } else {
        unknown(PG_NO_TRAILER)
    }
}

/// objects 는 조회에 실패한 테이블·뷰. 확장·타입·시퀀스·함수 섹션의 실패는 어떤 객체인지 몰라 사유에만 쓴다
fn failure_evidence(failures: &[Failure]) -> SchemaEvidence {
    let tables: Vec<String> = (failures.iter())
        .filter_map(|f| match &f.part {
            FailedPart::Table(name) => Some(name.clone()),
            FailedPart::Preamble | FailedPart::Unknown => None,
        })
        .collect();
    let preamble = (failures.iter().any(|f| f.part == FailedPart::Preamble))
        .then(|| "확장·타입·시퀀스·함수".to_owned());
    let listed = (!tables.is_empty()).then(|| format!("테이블·뷰 {}", tables.join(", ")));
    let stray = (failures.iter())
        .filter(|f| f.part == FailedPart::Unknown)
        .map(|f| format!("줄 {}", f.line));
    let parts: Vec<String> = preamble.into_iter().chain(listed).chain(stray).collect();
    let reason = format!(
        "td-export 정의서에 조회 실패 표시가 있습니다 ({}) — 빠진 정의가 있으니 실행 로그의 경고를 확인하고 다시 내보내세요",
        parts.join("; ")
    );
    incomplete(reason, tables)
}

/// diff·DDL 가드가 보는 TARGET 판정. MySQL `target_evidence` 와 같은 규칙이다: 식별 불가 파싱 실패(어느 종류든)·객체 0개는
/// incomplete, 그 밖은 원문 판정 (없으면 unknown)
pub fn pg_target_evidence(model: &PgSchemaModel) -> SchemaEvidence {
    let tables = model.tables.iter().map(|t| (&t.name, &t.parse_error));
    let views = model.views.iter().map(|v| (&v.name, &v.parse_error));
    let routines = model.routines.iter().map(|r| (&r.name, &r.parse_error));
    let sequences = model.sequences.iter().map(|s| (&s.name, &s.parse_error));
    let types = model.types.iter().map(|t| (&t.name, &t.parse_error));
    let unidentified = (tables
        .chain(views)
        .chain(routines)
        .chain(sequences)
        .chain(types))
    .any(|(name, error)| is_unidentified(name, error.as_deref()));
    let empty = model.extensions.is_empty()
        && model.types.is_empty()
        && model.sequences.is_empty()
        && model.routines.is_empty()
        && model.tables.is_empty()
        && model.views.is_empty();
    judge_target(model.evidence.as_ref(), unidentified, empty)
}
