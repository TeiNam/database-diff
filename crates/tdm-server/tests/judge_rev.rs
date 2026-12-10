//! judge-rev.test.ts: JUDGE_REV 강제 (17회차 5). 파서·완전성 판정 규칙을 바꾸고 JUDGE_REV 를 올리지 않으면 기동 시 재판정(stale 감지)이 돌지 않는다.
//! 실출력 픽스처(와 잘린·편집기 공백 제거 변형)의 모델 해시·완전성 판정을 스냅샷으로 두고, 스냅샷 파일에 그 판(judgeRev)을 기록한다.
//! - 결과가 스냅샷과 다른데 판이 같으면 실패 → JUDGE_REV 를 올린다
//! - 판이 스냅샷과 다르면 실패 → UPDATE_JUDGE_SNAPSHOT=1 로 다시 만든다 (판을 올렸거나 새 픽스처만 늘었을 때만 다시 쓴다)
//!
//! 스냅샷은 Node 테스트가 쓰던 파일(0.1.x 의 apps/server/test/judge-rev.snapshot.json)을 바이트 그대로 옮긴 tests/judge-rev.snapshot.json 이다.
//! PostgreSQL 은 판(PG_JUDGE_REV)과 스냅샷(tests/pg-judge-rev.snapshot.json, td-export 0.1.59 실출력)을 따로 둔다
use std::fs;
use std::path::Path;

use serde_json::{Map, Value, json};
use tdm_core::dialect::Dialect;
use tdm_core::js::{cmp_utf16, js_trim_end};
use tdm_core::suggest::SourceFormat;
use tdm_server::repos::evidence::{JUDGE_REV, PG_JUDGE_REV, evidence_json};
use tdm_server::services::ingest::{model_hash, parse_source};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packages/core/test/fixtures"
);
const SNAPSHOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/judge-rev.snapshot.json");
const PG_FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/pg/td-export-0.1.59"
);
const PG_SNAPSHOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/pg-judge-rev.snapshot.json"
);
/// PG 실출력 디렉터리 (서버 판 × 버전)
const PG_DIRS: [&str; 6] = [
    "pg13/v1", "pg13/v2", "pg17/v1", "pg17/v2", "pg18/v1", "pg18/v2",
];
/// td-export 0.1.59 는 쓰지 않는 끝 표시 (붙이면 complete)
const PG_TRAILER: &str = "/* PostgreSQL database dump complete */\n";
/// 실출력 디렉터리와 손으로 만든 MD (모든 .sql·.md)
const DIRS: [&str; 6] = [
    "td-export-0115",
    "td-export-0130",
    "td-export-0136",
    "td-export-0152",
    "md",
    "dms",
];

/// 판정 규칙이 보는 변형: 원본, 편집기가 줄 끝 공백을 지운 파일, 앞 절반 줄에서 자른 파일
fn variants(text: &str) -> [(&'static str, String); 3] {
    let lines: Vec<&str> = text.split('\n').collect();
    let trimmed: Vec<&str> = lines.iter().map(|line| js_trim_end(line)).collect();
    [
        ("", text.to_owned()),
        ("#trimmed", trimmed.join("\n")),
        ("#half", lines[..lines.len() / 2].join("\n")),
    ]
}

/// `{hash, evidence}`. 파싱이 던지면 hash 는 'error', evidence 는 오류 문구다
fn judge(dialect: Dialect, format: SourceFormat, text: &str) -> Value {
    match parse_source(dialect, format, text) {
        Ok(parsed) => {
            let model = parsed.model_json().unwrap();
            let evidence = parsed
                .evidence()
                .map_or_else(|| "none".to_owned(), evidence_json);
            json!({"hash": model_hash(dialect, &model), "evidence": evidence})
        }
        Err(e) => json!({"hash": "error", "evidence": e.message}),
    }
}

/// 폴더의 그 확장자 파일 (UTF-16 순)
fn files_in(folder: &Path, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let mut files: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|f| keep(f))
        .collect();
    files.sort_by(|a, b| cmp_utf16(a, b));
    files
}

fn judge_all() -> Map<String, Value> {
    let mut out = Map::new();
    for dir in DIRS {
        let folder = Path::new(FIXTURES).join(dir);
        for file in files_in(&folder, |f| f.ends_with(".sql") || f.ends_with(".md")) {
            let format = if file.ends_with(".md") {
                SourceFormat::Md
            } else {
                SourceFormat::Sql
            };
            let text = fs::read_to_string(folder.join(&file)).unwrap();
            for (suffix, variant) in variants(&text) {
                let judged = judge(Dialect::Mysql, format, &variant);
                out.insert(format!("{dir}/{file}{suffix}"), judged);
            }
        }
    }
    out
}

/// PG 정의서(.sql, 올리지 않는 cross-schema FK 파일은 뺀다)와 그 변형, 끝 표시를 붙인 파일
fn judge_all_pg() -> Map<String, Value> {
    let mut out = Map::new();
    for dir in PG_DIRS {
        let folder = Path::new(PG_FIXTURES).join(dir);
        let is_schema_file = |f: &str| f.ends_with(".sql") && !f.ends_with(".cross-schema-fk.sql");
        for file in files_in(&folder, is_schema_file) {
            let text = fs::read_to_string(folder.join(&file)).unwrap();
            let trailer = ("#trailer", format!("{text}{PG_TRAILER}"));
            for (suffix, variant) in variants(&text).into_iter().chain([trailer]) {
                let judged = judge(Dialect::Postgresql, SourceFormat::Sql, &variant);
                out.insert(format!("{dir}/{file}{suffix}"), judged);
            }
        }
    }
    out
}

/// `a?.hash === b?.hash && a?.evidence === b?.evidence`
fn same_as(a: Option<&Value>, b: Option<&Value>) -> bool {
    let field = |v: Option<&Value>, key: &str| v.and_then(|v| v.get(key)).cloned();
    field(a, "hash") == field(b, "hash") && field(a, "evidence") == field(b, "evidence")
}

// describe('JUDGE_REV 스냅샷')

/// 스냅샷 파일·그 판·판 상수 이름
struct Snapshot {
    path: &'static str,
    rev: i64,
    rev_name: &'static str,
}

/// 파서·완전성 판정 결과가 바뀌면 JUDGE_REV 를 올려야 한다
#[test]
fn judge_rev_must_rise_when_parser_or_judgement_changes() {
    let snapshot = Snapshot {
        path: SNAPSHOT,
        rev: JUDGE_REV,
        rev_name: "JUDGE_REV",
    };
    check_snapshot(&snapshot, judge_all());
}

/// PG 파서·완전성 판정 결과가 바뀌면 PG_JUDGE_REV 를 올려야 한다 (MySQL 버전은 다시 판정하지 않는다)
#[test]
fn pg_judge_rev_must_rise_when_pg_parser_or_judgement_changes() {
    let snapshot = Snapshot {
        path: PG_SNAPSHOT,
        rev: PG_JUDGE_REV,
        rev_name: "PG_JUDGE_REV",
    };
    check_snapshot(&snapshot, judge_all_pg());
}

fn check_snapshot(snapshot: &Snapshot, results: Map<String, Value>) {
    let file_name = Path::new(snapshot.path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let stored: Option<Value> = fs::read_to_string(snapshot.path)
        .ok()
        .map(|text| serde_json::from_str(&text).unwrap());
    let stored_results = stored
        .as_ref()
        .and_then(|s| s["results"].as_object())
        .cloned()
        .unwrap_or_default();
    // 판정이 바뀐(또는 사라진) 기존 항목, 스냅샷에 없는 새 픽스처 항목
    let changed: Vec<&String> = stored_results
        .keys()
        .filter(|k| !same_as(stored_results.get(*k), results.get(*k)))
        .collect();
    let added: Vec<&String> = results
        .keys()
        .filter(|k| !stored_results.contains_key(*k))
        .collect();
    let stored_rev = stored.as_ref().and_then(|s| s["judgeRev"].as_i64());
    // 판을 올렸거나, 기존 항목이 그대로이고 새 픽스처만 늘었으면 다시 쓴다
    let rewrite = std::env::var("UPDATE_JUDGE_SNAPSHOT").as_deref() == Ok("1")
        && (stored.is_none()
            || stored_rev.is_some_and(|rev| snapshot.rev > rev)
            || changed.is_empty());
    if rewrite {
        let text =
            serde_json::to_string_pretty(&json!({"judgeRev": snapshot.rev, "results": results}));
        fs::write(snapshot.path, format!("{}\n", text.unwrap())).unwrap();
        return;
    }
    let rev_name = snapshot.rev_name;
    assert!(
        stored.is_some(),
        "{file_name} 이 없습니다 — UPDATE_JUDGE_SNAPSHOT=1 로 만드세요"
    );
    assert_eq!(
        stored_rev,
        Some(snapshot.rev),
        "{rev_name} 가 스냅샷의 판과 다릅니다 — UPDATE_JUDGE_SNAPSHOT=1 로 스냅샷을 다시 만드세요"
    );
    assert_eq!(
        changed,
        Vec::<&String>::new(),
        "판정 결과가 스냅샷과 다릅니다 — crates/tdm-server/src/repos/evidence.rs 의 {rev_name} 를 올리고 UPDATE_JUDGE_SNAPSHOT=1 로 스냅샷을 다시 만드세요"
    );
    assert_eq!(
        added,
        Vec::<&String>::new(),
        "새 픽스처가 스냅샷에 없습니다 — UPDATE_JUDGE_SNAPSHOT=1 로 추가하세요 (판은 그대로)"
    );
}
