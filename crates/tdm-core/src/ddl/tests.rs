use std::fs;

use super::*;
use crate::api::call;
use crate::diff::RenameMapping;
use crate::diff::diff_schemas;
use crate::parse_dump::parse_sql_dump;

/// packages/core/test/fixtures 아래 파일 (없으면 None)
pub(crate) fn fixture(rel: &str) -> Option<String> {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/core/test/fixtures"
    );
    fs::read_to_string(format!("{root}/{rel}")).ok()
}

/// helpers.ts tdExport: td-export 0.1.52 형식 헤더·트레일러 (TARGET 완전성의 양성 증거, 15회차)
pub(crate) fn td_export(body: &str) -> String {
    format!(
        "/* Database : shop */\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\n{body}\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n"
    )
}

/// helpers.ts scenario: scenarios/<name> 의 base.sql·target.sql·renames.json 으로 만든 diff
pub(crate) fn scenario_diff(name: &str) -> SchemaDiff {
    let model = |file: &str| {
        let text = fixture(&format!("scenarios/{name}/{file}")).unwrap();
        parse_sql_dump(&text).unwrap().model
    };
    let renames: Vec<RenameMapping> = fixture(&format!("scenarios/{name}/renames.json"))
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap_or_default();
    diff_schemas(&model("base.sql"), &model("target.sql"), &renames)
}

/// ddl.test '골든: %s' (SCENARIOS 72개): expected.sql 과 바이트까지 같은 DDL 을 만든다. MD TARGET 골든(partial-target)은 parseMdDump 가
/// 아직 TS 라 ddl.test(그림자 모드)가 본다
#[test]
fn scenario_goldens_match_expected_sql() {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/core/test/fixtures/scenarios"
    );
    let mut names: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), 72);
    let failed: Vec<&String> = names
        .iter()
        .filter(|name| {
            let d = scenario_diff(name);
            let ddl = render_ddl(&generate_ddl(&d).unwrap(), d.partial);
            fixture(&format!("scenarios/{name}/expected.sql")).as_deref() != Some(ddl.as_str())
        })
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

/// 판정 2 (조사 §5.2 `MARK[s.op]`): 모르는 op 는 경계 오류다 (TS 는 프로토타입을 찾아 '[undefined]' 등을 낸다)
#[test]
fn unknown_op_is_boundary_error() {
    let out = call(
        "statementHeader",
        r#"[{"op":"constructor","kind":"table","object":"t"}]"#,
    );
    assert!(
        out.starts_with(r#"{"err":{"kind":"Error","message":"core 인자 JSON 을 읽을 수 없습니다: statementHeader: unknown variant `constructor`"#),
        "{out}"
    );
    assert_eq!(
        call(
            "statementHeader",
            r#"[{"op":"rename","kind":"table","object":"한글\n이름"}]"#
        ),
        r#"{"ok":"-- [>] TABLE 한글\\n이름"}"#
    );
}

/// 조사 §5.2 `/\b(?:RENAME|CHANGE) COLUMN\b/`: `\b` 는 ASCII 단어 경계다 — '가' 뒤는 경계, 'x' 뒤·COLUMNS 는 아니다.
/// 주석 문장은 보지 않는다 (TS 탐침 /tmp/rust-core-t10/probe/risk.out partial)
#[test]
fn partial_check_note_regex_uses_ascii_word_boundary() {
    let st = |sql: &str, comment: bool| -> Statement {
        serde_json::from_value(serde_json::json!({"object": "t", "kind": "table", "op": "modify", "sql": sql, "comment": comment})).unwrap()
    };
    let note = "-- [MD 기반] 일부 속성(Normal 인덱스 종류, 기본값, 생성 컬럼, 문자셋·콜레이션, CHECK, 파티션)은 비교하지 않았습니다";
    let check = "-- [MD 기반] MD 출처는 CHECK 를 알 수 없어, 실제 DB 에 CHECK 가 있으면 그 컬럼의 RENAME·CHANGE COLUMN 이 오류 3959 로 실패할 수 있습니다";
    let cases = [
        ("ALTER TABLE `t`\n  RENAME COLUMN `a` TO `b`", true),
        ("ALTER TABLE `t`\n  xRENAME COLUMN `a`", false),
        ("ALTER TABLE `t`\n  가CHANGE COLUMN `a` `b` int", true),
        ("ALTER TABLE `t`\n  RENAME COLUMNS", false),
        ("ALTER TABLE `t`\n  CHANGE  COLUMN", false),
    ];
    for (sql, renames) in cases {
        let head = if renames {
            format!("{note}\n{check}")
        } else {
            note.to_owned()
        };
        assert_eq!(
            render_ddl(&[st(sql, false)], true),
            format!("{head}\n\n-- [~] TABLE t\n{sql};\n"),
            "{sql:?}"
        );
    }
    assert_eq!(
        render_ddl(&[st("-- RENAME COLUMN `a`", true)], true),
        format!("{note}\n\n-- [~] TABLE t\n-- RENAME COLUMN `a`\n")
    );
    assert_eq!(render_ddl(&[], true), "");
}

fn view_diff(name: &str) -> ViewDiff {
    ViewDiff {
        op: Op::Add,
        name: name.to_owned(),
        from: None,
        to: None,
        fields: vec![],
    }
}

fn reading(names: &[&str]) -> References {
    References {
        relations: names.iter().map(|n| (*n).to_owned()).collect(),
        routines: vec![],
    }
}

/// 조사 §5.2 ddl.ts:226 재귀 visit: 뷰 의존 사슬이 길어도 스택이 넘치지 않는다 (손으로 쌓는 스택). 읽는 뷰가 먼저다
#[test]
fn sort_views_handles_long_chains() {
    const DEPTH: usize = 100_000;
    let views: Vec<ViewDiff> = (0..DEPTH).map(|i| view_diff(&format!("v{i}"))).collect();
    let reads: Vec<References> = (0..DEPTH)
        .map(|i| reading(&[&format!("v{}", i + 1)]))
        .collect();
    let refs: Vec<&ViewDiff> = views.iter().collect();
    let order = sort_views(&refs, &reads);
    assert_eq!(order, (0..DEPTH).rev().collect::<Vec<_>>());
}

/// 조사 §5.2 `Map<ViewDiff, References>`·`dep !== v`: 뷰는 자리로 가른다 (자기 자신을 읽어도 한 번). 끝낸 뷰는 이름으로 센다 —
/// 같은 이름의 두 번째 뷰는 나오지 않는다 (TS done: Set<string>)
#[test]
fn sort_views_uses_position_identity_and_done_names() {
    let views = [
        view_diff("x"),
        view_diff("y"),
        view_diff("x"),
        view_diff("z"),
    ];
    let reads = [reading(&["y"]), reading(&[]), reading(&[]), reading(&["z"])];
    let refs: Vec<&ViewDiff> = views.iter().collect();
    assert_eq!(sort_views(&refs, &reads), [1, 0, 3]);
}
