use super::*;
use crate::model::{SchemaEvidence, SchemaModel};

/// TS 탐침이 찍은 JSON
fn evidence(json: &str) -> SchemaEvidence {
    serde_json::from_str(json).unwrap()
}

enum Step<'a> {
    Set(&'a str, usize),
    Schema,
}
use Step::{Schema, Set};

/// 문장 순서, 기대 headerSaves, 기대 pending, 기대 hasTrailer
type TrailCase<'a> = (&'a [Step<'a>], &'a [&'a str], &'a [&'a str], bool);

fn trail(steps: &[Step]) -> SqlTrail {
    let mut t = SqlTrail::default();
    for step in steps {
        match step {
            Set(ddl, line) => t.set(ddl, *line),
            Schema => t.schema(),
        }
    }
    t
}

fn facts(trail: SqlTrail) -> SqlFacts {
    SqlFacts {
        named: true,
        non_schema_lines: vec![],
        cut: None,
        truncated: false,
        trail,
    }
}

/// 조사 §5.2 SAVE_RE·RESTORE_RE matchAll — 한 문장의 저장·복원을 모두 읽는다 (`\w` 는 ASCII, `\s` 는 JS 공백, 복원은 `,` 또는
/// 끝(닫는 `*/` 허용) 앞). SqlTrail 삽입 순서 — 다시 저장한 변수는 Map 자리를 지키고, 복원 뒤 다시 저장하면 끝으로 간다 (값은 TS 탐침)
#[test]
fn sql_trail_reads_every_save_and_restore_in_insertion_order() {
    let cases: [TrailCase; 6] = [
        (
            &[
                Set(
                    "SET @OLD_A = @@A, @old_b=@@b, @OLD_é = @@x, @OLD_C\u{3000}=\u{3000}@@C",
                    1,
                ),
                Set("SET @OLD_D=@@D;", 2),
            ],
            &["@old_a", "@old_b", "@old_c", "@old_d"],
            &["@old_a", "@old_b", "@old_c", "@old_d"],
            false,
        ),
        (
            &[
                Set(
                    "SET @OLD_A=@@A, @OLD_B=@@B, @OLD_C=@@C, @OLD_D=@@D, @OLD_E=@@E",
                    1,
                ),
                Schema,
                Set("/*!40103 SET A=@OLD_A */", 9),
                Set("SET B = @OLD_B ,C=@OLD_C", 10),
                Set("SET D=@OLD_D;", 11),
                Set("SET E=@old_e */ x", 12),
            ],
            &["@old_a", "@old_b", "@old_c", "@old_d", "@old_e"],
            &["@old_d", "@old_e"],
            true,
        ),
        (
            &[
                Set("SET @OLD_B=@@B", 1),
                Set("SET @OLD_A=@@A", 2),
                Set("SET X=@OLD_B", 3),
                Set("SET @OLD_B=@@B", 4),
                Set("SET @OLD_A=@@A", 5),
            ],
            &["@old_b", "@old_a"],
            &["@old_a", "@old_b"],
            true,
        ),
        (
            &[
                Set("SET @OLD_FK=@@FK, @OLD_SQL_MODE=@@SQL_MODE", 1),
                Set("SET FK=@OLD_FK", 2),
                Schema,
                Set("SET @old_routine_sql_mode=@@sql_mode", 7),
                Set("SET sql_mode=@old_routine_sql_mode", 8),
            ],
            &["@old_fk", "@old_sql_mode"],
            &["@old_sql_mode"],
            false,
        ),
        (
            &[
                Set("SET @OLD_ROUTINE_SQL_MODE=@@SQL_MODE", 1),
                Set("SET @OLD_FK=@@FK", 2),
                Schema,
                Set("SET FK=@OLD_FK", 3),
            ],
            &["@old_fk"],
            &["@old_routine_sql_mode"],
            true,
        ),
        (
            &[Set("SET @OLD_FK=@@FK", 1), Schema, Set("SET FK=@OLD_FK", 3)],
            &["@old_fk"],
            &[],
            true,
        ),
    ];
    for (i, (steps, header, pending, has_trailer)) in cases.into_iter().enumerate() {
        let t = trail(steps);
        assert_eq!(t.header_saves(), header, "{i}");
        assert_eq!(t.pending(), pending, "{i}");
        assert_eq!(t.has_trailer(), has_trailer, "{i}");
    }
}

/// 판정 12: 복원·스키마 문장은 TS `Map.delete`·`Set.clear` 처럼 O(1) 이다. 저장한 순서대로 많이 복원해도(앞에서 지우는
/// shift_remove 면 제곱), 큰 트레일러 뒤에 복원·스키마 문장이 번갈아 와도(hashbrown `clear` 는 용량만큼 걸린다) 선형이다.
/// 복원 뒤 다시 저장한 변수는 끝으로 간다
#[test]
fn many_saves_restores_and_schema_statements_stay_linear() {
    const N: usize = 20_000;
    let mut t = SqlTrail::default();
    for i in 0..N {
        t.set(&format!("SET @OLD_V{i}=@@V{i}"), i);
    }
    let restores: Vec<String> = (0..N).map(|i| format!("V{i}=@OLD_V{i}")).collect();
    t.set(&format!("SET {}", restores.join(", ")), N);
    for i in 0..N {
        t.set("SET V0=@OLD_V0", N + i);
        t.schema();
    }
    t.set("SET @OLD_V1=@@V1", 2 * N);
    assert_eq!(t.pending(), ["@old_v1"]);
    assert_eq!(t.header_saves().len(), N);
    assert!(!t.has_trailer());
}

/// 사유 문구의 변수 순서는 SqlTrail 삽입 순서다 (pending 이 있으면 pending, 없으면 headerSaves)
#[test]
fn trailer_reason_lists_variables_in_trail_order() {
    let missing = |vars: &str| {
        format!(
            r#"{{"level":"incomplete","reason":"td-export 트레일러({vars} 복원)가 없습니다 — 파일이 잘렸을 수 있습니다","objects":[]}}"#
        )
    };
    let order = trail(&[
        Set("SET @OLD_B=@@B", 1),
        Set("SET @OLD_A=@@A", 2),
        Set("SET X=@OLD_B", 3),
        Set("SET @OLD_B=@@B", 4),
        Set("SET @OLD_A=@@A", 5),
    ]);
    assert_eq!(
        sql_evidence(&facts(order)),
        evidence(&missing("@old_a, @old_b"))
    );
    let early = trail(&[Set("SET @OLD_FK=@@FK", 1), Set("SET FK=@OLD_FK", 2), Schema]);
    assert_eq!(sql_evidence(&facts(early)), evidence(&missing("@old_fk")));
}

/// 음성 증거(비스키마 > 끊김 > 문자열·주석 안 끝 > 트레일러 없음)가 먼저, 헤더가 없으면 unknown (값은 TS 탐침)
#[test]
fn sql_evidence_prefers_negative_evidence() {
    let complete = trail(&[Set("SET @OLD_FK=@@FK", 1), Schema, Set("SET FK=@OLD_FK", 3)]);
    let cut = |object: Option<&str>| {
        Some(Cut {
            line: 12,
            object: object.map(str::to_owned),
        })
    };
    let base = facts(complete);
    let cases = [
        (
            SqlFacts {
                non_schema_lines: vec![3, 10],
                cut: cut(Some("b")),
                truncated: true,
                ..base.clone()
            },
            r#"{"level":"incomplete","reason":"스키마 정의가 아닌 문장이 있습니다 (줄 3, 10)","objects":["b"]}"#,
        ),
        (
            SqlFacts {
                cut: cut(Some("b")),
                truncated: true,
                ..base.clone()
            },
            r#"{"level":"incomplete","reason":"파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 12) — 파일이 잘렸을 수 있습니다","objects":["b"]}"#,
        ),
        (
            SqlFacts {
                cut: cut(None),
                ..base.clone()
            },
            r#"{"level":"incomplete","reason":"파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 12) — 파일이 잘렸을 수 있습니다","objects":[]}"#,
        ),
        (
            SqlFacts {
                truncated: true,
                ..base.clone()
            },
            r#"{"level":"incomplete","reason":"파일이 문자열·주석 안에서 끝났습니다 — 파일이 잘렸을 수 있습니다","objects":[]}"#,
        ),
        (
            SqlFacts {
                trail: SqlTrail::default(),
                ..base.clone()
            },
            r#"{"level":"unknown","reason":"td-export 헤더 SET(@OLD_…)·트레일러가 없습니다 (td-export 0.1.15 형식 등) — 파일 끝을 확인할 수 없어 삭제 문장은 수동 확인입니다","objects":[]}"#,
        ),
        (
            SqlFacts {
                named: false,
                ..base.clone()
            },
            r#"{"level":"unknown","reason":"td-export 헤더(/* Database : … */)가 없습니다 — td-export 출력인지 확인할 수 없어 삭제 문장은 수동 확인입니다","objects":[]}"#,
        ),
        (base, r#"{"level":"complete","objects":[]}"#),
    ];
    for (f, expected) in cases {
        assert_eq!(sql_evidence(&f), evidence(expected), "{expected}");
    }
}

/// 구조 없음·빈 목록은 비스키마, 그다음 누락 > 표 없음(마지막 섹션과 중복 제거) > 끝나지 않음 > 끝 표식 없음 (값은 TS 탐침)
#[test]
fn md_evidence_reasons_in_order() {
    let base = || MdFacts {
        structured: true,
        listed: 2,
        schema_sections: 2,
        ..MdFacts::default()
    };
    let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let not_schema = r#"{"level":"incomplete","reason":"Table List 가 비었거나 스키마 표(Columns 표)가 없습니다 — 스키마 정의서가 아닙니다","objects":[]}"#;
    let cases = [
        (
            MdFacts {
                structured: false,
                listed: 0,
                ..base()
            },
            r#"{"level":"incomplete","reason":"td-export MD 구조(스키마 제목·## Table List)가 없습니다 — 스키마 정의서가 아닙니다","objects":[]}"#,
            true,
        ),
        (
            MdFacts {
                listed: 0,
                ..base()
            },
            not_schema,
            true,
        ),
        (
            MdFacts {
                schema_sections: 0,
                ..base()
            },
            not_schema,
            true,
        ),
        (
            MdFacts {
                missing: names(&["a", "b"]),
                tableless: names(&["c"]),
                open_last: Some("d".into()),
                ..base()
            },
            r#"{"level":"incomplete","reason":"Table List 의 객체 섹션이 없습니다 (a, b) — 파일이 잘렸을 수 있습니다","objects":["d"]}"#,
            false,
        ),
        (
            MdFacts {
                tableless: names(&["c", "d"]),
                open_last: Some("d".into()),
                ..base()
            },
            r#"{"level":"incomplete","reason":"스키마 표(Columns 표 머리글 + 1행 이상)가 없는 섹션이 있습니다 (c, d)","objects":["c","d"]}"#,
            false,
        ),
        (
            MdFacts {
                open_last: Some("d".into()),
                unmarked_last: Some("e".into()),
                ..base()
            },
            r#"{"level":"incomplete","reason":"마지막 섹션(d)이 끝나지 않았습니다 — 파일이 잘렸을 수 있습니다","objects":["d"]}"#,
            false,
        ),
        (
            MdFacts {
                unmarked_last: Some("e".into()),
                ..base()
            },
            r#"{"level":"unknown","reason":"MD 끝 표식이 없음 — 편집기가 줄 끝 공백을 지웠다면 원본을 올려 주세요 (마지막 섹션 e)","objects":[]}"#,
            false,
        ),
        (base(), r#"{"level":"complete","objects":[]}"#, false),
    ];
    for (f, expected, non_schema) in cases {
        let judged = md_evidence(&f);
        assert_eq!(
            (judged.evidence, judged.non_schema),
            (evidence(expected), non_schema),
            "{expected}"
        );
    }
}

/// 끝 줄 ' ' 만 closed. 빈 줄(JS trim 으로 빈 줄 — U+0085 는 내용)은 건너뛰고, 완결된 줄(머리글만큼 칸이 있는 표 행·목록 항목·```)은 unmarked
#[test]
fn section_end_reads_last_lines() {
    let is_item = |l: &str| l.starts_with("- ");
    let cases: [(&[&str], SectionEnd); 15] = [
        (&[], SectionEnd::Open),
        (&["a", " "], SectionEnd::Closed),
        (&["a", " ", "", "\t"], SectionEnd::Closed),
        (&["a", "\u{3000}"], SectionEnd::Open),
        (&["a", "\u{85}"], SectionEnd::Open),
        (&["```", ""], SectionEnd::Unmarked),
        (&["- k"], SectionEnd::Unmarked),
        (&["x"], SectionEnd::Open),
        (&["|a|b|", "|---|---|", "|1|2|"], SectionEnd::Unmarked),
        (&["|a|b|", "|---|---|", "|1|"], SectionEnd::Open),
        (&["|a|b|", "|---|---|"], SectionEnd::Open),
        (&["|a|b|", "|---|---|", "|1|2\\|"], SectionEnd::Open),
        (&["|a\\|b|", "|---|", "|1|"], SectionEnd::Unmarked),
        (
            &["x", "|a|b|", "|---|---|", "|1|2|3|"],
            SectionEnd::Unmarked,
        ),
        (&["|a|", "|---|", "|1\\|2|"], SectionEnd::Unmarked),
    ];
    for (body, expected) in cases {
        assert_eq!(section_end(body, is_item), expected, "{body:?}");
    }
}

/// 머리글(시작 일치) 다음 줄이 '|---' 로 시작하고 그다음 줄이 표 행이어야 한다
#[test]
fn has_table_needs_header_rule_and_row() {
    let cases: [(&[&str], bool); 6] = [
        (&["x", "|Column|Type|", "|---|---|", "|a|int|"], true),
        (&["|Column|", "|---|"], false),
        (&["|Column|", "|--|", "|a|"], false),
        (&["|Column|", "|---|", "|a\\|"], false),
        (&["|Columnx|", "|---|", "|a|"], false),
        (&["y|Column|", "|---|", "|a|"], false),
    ];
    for (body, expected) in cases {
        assert_eq!(has_table(body, "|Column|"), expected, "{body:?}");
    }
}

/// 1행이 JS trim 으로 비지 않고 '## Table List' 머리글이 있다 (머리글은 대소문자를 가린다)
#[test]
fn md_structure_needs_title_and_table_list() {
    let cases: [(&[&str], &[&str], bool); 6] = [
        (&["s"], &["Table List"], true),
        (&["\u{3000}"], &["Table List"], false),
        (&["\u{85}"], &["Table List"], true),
        (&[], &["Table List"], false),
        (&["s"], &["table list"], false),
        (&[" s "], &["x", "Table List"], true),
    ];
    for (lines, headings, expected) in cases {
        assert_eq!(has_md_structure(lines, headings), expected, "{lines:?}");
    }
}

/// `/^CREATE\s+TABLE\s/i`: ASCII 대소문자 무시, JS 공백 (U+0085 는 공백이 아니다)
#[test]
fn create_table_needs_js_space_after_table() {
    let cases = [
        ("CREATE TABLE `t`", true),
        ("create\u{3000}table\tx", true),
        ("CREATE TABLE`t`", false),
        ("CREATE TABLEx", false),
        (" CREATE TABLE t", false),
        ("CREATE  TABLE\u{85}t", false),
        ("CREATE\u{85}TABLE t", false),
    ];
    for (ddl, expected) in cases {
        assert_eq!(is_create_table(ddl), expected, "{ddl:?}");
    }
}

fn model(tables: &[(&str, Option<&str>)], extra: &str) -> SchemaModel {
    let tables: Vec<String> = tables
        .iter()
        .map(|(name, parse_error)| {
            let error = parse_error.map_or(String::new(), |e| format!(r#","parseError":"{e}""#));
            format!(
                r#"{{"kind":"table","name":"{name}","columns":[],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"fidelity":"full"{error}}}"#
            )
        })
        .collect();
    let text = format!(
        r#"{{"name":"s","tables":[{}],"views":[]{extra}}}"#,
        tables.join(",")
    );
    serde_json::from_str(&text).unwrap()
}

/// TS: targetEvidence › '원문 판정이 없는 모델(직접 만든 모델·옛 JSON)은 unknown'
#[test]
fn model_without_source_judgement_is_unknown() {
    let judged = target_evidence(&model(&[("a", None)], r#","routines":[]"#));
    assert_eq!(
        judged,
        evidence(
            r#"{"level":"unknown","reason":"원문 판정이 없는 모델입니다 (판정 전에 저장한 버전 등)","objects":[]}"#
        )
    );
    assert!(holds_absence_drops(&judged));
}

/// TS: targetEvidence › '식별할 수 없는 파싱 실패 문장·객체 0개는 원문 판정과 무관하게 incomplete'.
/// 식별 불가는 parseError 가 있고(빈 문자열도) 이름이 '(unknown)' 인 것이다. objects 는 원문 판정의 것을 싣는다 (값은 TS 탐침)
#[test]
fn unidentified_failure_or_no_objects_is_incomplete() {
    let complete = r#","evidence":{"level":"complete","objects":[]}"#;
    let unidentified = r#"{"level":"incomplete","reason":"TARGET 에 식별할 수 없는 파싱 실패 문장이 있습니다","objects":[]}"#;
    let cases = [
        (
            model(
                &[("a", None), ("(unknown)", Some("x"))],
                r#","routines":[],"evidence":{"level":"complete","objects":["o"]}"#,
            ),
            r#"{"level":"incomplete","reason":"TARGET 에 식별할 수 없는 파싱 실패 문장이 있습니다","objects":["o"]}"#,
        ),
        (model(&[("(unknown)", Some(""))], complete), unidentified),
        (
            model(&[("(unknown)", None)], complete),
            r#"{"level":"complete","objects":[]}"#,
        ),
        (
            model(&[], complete),
            r#"{"level":"incomplete","reason":"TARGET 에 객체가 없습니다","objects":[]}"#,
        ),
        (
            model(
                &[],
                r#","evidence":{"level":"incomplete","reason":"r","objects":["t"]}"#,
            ),
            r#"{"level":"incomplete","reason":"r","objects":["t"]}"#,
        ),
        (
            model(
                &[("a", None)],
                r#","evidence":{"level":"unknown","reason":"u","objects":[]}"#,
            ),
            r#"{"level":"unknown","reason":"u","objects":[]}"#,
        ),
    ];
    for (m, expected) in cases {
        assert_eq!(target_evidence(&m), evidence(expected), "{expected}");
    }
    assert!(!holds_absence_drops(&evidence(
        r#"{"level":"complete","objects":[]}"#
    )));
}
