//! 완전성 판정(설계 §5): 원문 증거의 규칙 순서와 TARGET 판정
use super::*;

const MARKER: &str = "/* DDL 조회 실패 — 실행 로그의 경고를 확인하세요 */";

#[test]
fn trailer_makes_complete() {
    let parsed = parse_pg_dump(&format!("{}{TRAILER}\n", sales()));
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    let e = evidence(&parsed);
    assert_eq!(e.level, EvidenceLevel::Complete);
    assert_eq!(pg_target_evidence(&parsed.model), e);
    // 끝 표시 뒤에 무엇이 더 있으면 끝 표시가 아니다
    let after = parse_pg_dump(&format!("{}{TRAILER}\n/* x */\n", sales()));
    assert_eq!(evidence(&after).level, EvidenceLevel::Unknown);
}

#[test]
fn failure_marker_makes_incomplete() {
    let text = sales();
    let label = "/* Table : orders */\n";
    let start = text.find(label).unwrap() + label.len();
    let end = start + text[start..].find("\n\n\n").unwrap();
    // td-export 는 실패해도 끝 표시를 쓴다
    let failed = format!("{}{MARKER}{}{TRAILER}\n", &text[..start], &text[end..]);
    let parsed = parse_pg_dump(&failed);
    let e = evidence(&parsed);
    assert_eq!(e.level, EvidenceLevel::Incomplete);
    assert_eq!(e.objects, ["orders"]);
    assert!(parsed.model.tables.iter().all(|t| t.name != "orders"));
    assert_eq!(pg_target_evidence(&parsed.model), e);
    let line = text[..start].lines().count() + 1;
    assert_eq!(
        codes(&parsed),
        [(
            ParseWarningCode::Incomplete,
            ParseWarningKind::Schema,
            "sales".into(),
            line as f64
        )]
    );
}

#[test]
fn preamble_failure_marker_makes_incomplete() {
    let body = format!(
        "/* Extensions, Types, Sequences & Functions */\n{MARKER}\n\n{}{TRAILER}\n",
        block("t", &["CREATE TABLE \"s\".\"t\" (\n    \"a\" integer\n);"])
    );
    let e = evidence(&parse_pg_dump(&dump(&body)));
    assert_eq!(e.level, EvidenceLevel::Incomplete);
    assert!(e.objects.is_empty());
    assert!(e.reason.unwrap().contains("확장·타입·시퀀스·함수"));
}

#[test]
fn cut_file_is_incomplete() {
    let text = sales();
    let cut = &text[..text.trim_end().len() - 20];
    let parsed = parse_pg_dump(cut);
    let e = evidence(&parsed);
    assert_eq!(e.level, EvidenceLevel::Incomplete);
    assert_eq!(e.objects, ["shipments"]);
    // 잘린 문장 안에서 끝난 파일 (달러 인용)
    let body = "/* Extensions, Types, Sequences & Functions */\nCREATE OR REPLACE FUNCTION s.f()\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT";
    let e = evidence(&parse_pg_dump(&dump(body)));
    assert_eq!(e.level, EvidenceLevel::Incomplete);
}

#[test]
fn non_schema_statement_warns() {
    let text = sales();
    let parsed = parse_pg_dump(&format!("{text}INSERT INTO \"s\".\"t\" VALUES (1);\n"));
    let line = text.lines().count() + 1;
    assert_eq!(
        codes(&parsed),
        [(
            ParseWarningCode::NonSchema,
            ParseWarningKind::Schema,
            "sales".into(),
            line as f64
        )]
    );
    let e = evidence(&parsed);
    assert_eq!(e.level, EvidenceLevel::Incomplete);
    assert!(e.reason.unwrap().contains(&format!("줄 {line}")));
}

#[test]
fn target_evidence_rules() {
    let parsed = parse_pg_dump(&format!("{}{TRAILER}\n", sales()));
    let mut m = parsed.model;
    let complete = m.evidence.clone();
    // 원문 판정이 없는 모델은 unknown
    m.evidence = None;
    assert_eq!(pg_target_evidence(&m).level, EvidenceLevel::Unknown);
    // 식별 불가 파싱 실패(어느 종류든)는 incomplete
    m.evidence = complete.clone();
    m.routines[0].name = UNIDENTIFIED_NAME.into();
    m.routines[0].parse_error = Some(String::new());
    let e = pg_target_evidence(&m);
    assert_eq!(e.level, EvidenceLevel::Incomplete);
    // 객체가 하나도 없으면 incomplete
    let empty = PgSchemaModel {
        dialect: PgDialect::Postgresql,
        name: "s".into(),
        extensions: vec![],
        types: vec![],
        sequences: vec![],
        routines: vec![],
        tables: vec![],
        views: vec![],
        evidence: complete,
    };
    assert_eq!(pg_target_evidence(&empty).level, EvidenceLevel::Incomplete);
}
