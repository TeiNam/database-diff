use serde_json::json;

use super::*;
use crate::ddl::generate_ddl;
use crate::ddl::tests::td_export;
use crate::diff::diff_schemas;
use crate::diff::tests::same;
use crate::parse_dump::parse_sql_dump;

/// 조사 §5.2 Conflicts Map 삽입 순서: 있는 키에 더하면 자리·첫 사유를 지키고 안내만 잇는다. evidence 는 처음 넣은 값을 따른다
#[test]
fn add_conflict_keeps_first_position_reason_and_evidence() {
    let mut out = Conflicts::new();
    add_conflict(&mut out, "b", "b1".into(), "nb1".into(), false);
    add_conflict(&mut out, "a", "a1".into(), "na1".into(), true);
    add_conflict(&mut out, "b", "b2".into(), "nb2".into(), true);
    add_conflict(&mut out, "a", "a2".into(), "na2".into(), false);
    let got: Vec<_> = out
        .iter()
        .map(|(k, c)| (k.as_str(), c.reason.as_str(), c.notes.clone(), c.evidence))
        .collect();
    assert_eq!(
        got,
        [
            ("b", "b1", vec!["nb1".to_owned(), "nb2".to_owned()], false),
            ("a", "a1", vec!["na1".to_owned(), "na2".to_owned()], true),
        ]
    );
    // 문장이 없는 막힌 테이블의 안내 문장은 Conflicts 순서로 붙는다
    let extra = guard(&[], &out, &Conflicts::new());
    same(
        &extra,
        r#"[{"object":"b","kind":"table","op":"modify","sql":"-- [수동 확인 필요] b1","comment":true,"notes":["nb1","nb2"]},
            {"object":"a","kind":"table","op":"modify","sql":"-- [수동 확인 필요] a1","comment":true,"notes":["na1","na2"],"evidenceHold":true}]"#,
    );
}

/// 조사 §5.2 고정점(ddl-guard.ts:24-36): 새 뷰가 수동 확인이면 첫 바퀴에서는 DROP TABLE 이 실행 문장으로 남아 한쪽만 막힌 쌍이 되고,
/// 다음 바퀴에서 그 테이블도 막는다 (client-boundary.test '테이블→뷰', TS 탐침 /tmp/rust-core-t10/probe/pair.out)
#[test]
fn half_blocked_pair_spreads_in_next_round() {
    let model = |body: &str| parse_sql_dump(&td_export(body)).unwrap().model;
    let precious = "CREATE TABLE `precious` (\n  `id` int NOT NULL\n) ENGINE=InnoDB;";
    let base = model(&format!(
        "{precious}\nCREATE TABLE `x` (\n  `id` int NOT NULL\n) ENGINE=InnoDB;"
    ));
    let target = model(&format!(
        "{precious}\nCREATE ALGORITHM=UNDEFINED DEFINER=`root`@`localhost` SQL SECURITY DEFINER VIEW `x` AS select 1 /* /*! */ AS `a`;"
    ));
    let stmts = generate_ddl(&diff_schemas(&base, &target, &[])).unwrap();
    same(
        &stmts,
        r#"[{"object":"x","kind":"table","op":"drop","sql":"-- [수동 확인 필요] x: 같은 이름 객체의 삭제·재생성 중 한쪽이 수동 확인이라 함께 실행하지 않습니다 — 직접 작성하세요\n-- DROP TABLE `x`","comment":true,"notes":["같은 이름 객체의 삭제·재생성은 함께 실행해야 합니다 (삭제만 실행하면 객체가 사라집니다)"]},
            {"object":"x","kind":"view","op":"add","sql":"-- [수동 확인 필요] x: 파싱할 수 없는 뷰입니다. 원문을 확인하세요","comment":true}]"#,
    );
}

/// holdAllStatements: 실행 문장은 delimited 를 빼고 수동 확인으로, 주석 문장은 그대로 (TS 탐침 risk.out hold)
#[test]
fn hold_all_statements_turns_executable_ones_manual() {
    let stmts: Vec<Statement> = serde_json::from_value(json!([
        {"object": "r", "kind": "procedure", "op": "add", "sql": "DELIMITER ;;\nCREATE PROCEDURE `r`() SELECT 1;;\nDELIMITER ;", "comment": false, "notes": ["n"], "delimited": true},
        {"object": "c", "kind": "table", "op": "add", "sql": "-- x", "comment": true}
    ]))
    .unwrap();
    same(
        &hold_all_statements(stmts, "이유", "안내"),
        r#"[{"object":"r","kind":"procedure","op":"add","sql":"-- [수동 확인 필요] r: 이유\n-- DELIMITER ;;\n-- CREATE PROCEDURE `r`() SELECT 1;;\n-- DELIMITER ;","comment":true,"notes":["n","안내"],"staleHold":true},
            {"object":"c","kind":"table","op":"add","sql":"-- x","comment":true}]"#,
    );
}
