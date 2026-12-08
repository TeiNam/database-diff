//! judge-rev.test.ts: JUDGE_REV 강제 (17회차 5). 파서·완전성 판정 규칙을 바꾸고 JUDGE_REV 를 올리지 않으면 기동 시 재판정(stale 감지)이 돌지 않는다.
//! 실출력 픽스처(와 잘린·편집기 공백 제거 변형)의 모델 해시·완전성 판정을 스냅샷으로 두고, 스냅샷 파일에 그 판(judgeRev)을 기록한다.
//! - 결과가 스냅샷과 다른데 판이 같으면 실패 → JUDGE_REV 를 올린다
//! - 판이 스냅샷과 다르면 실패 → UPDATE_JUDGE_SNAPSHOT=1 로 다시 만든다 (판을 올렸거나 새 픽스처만 늘었을 때만 다시 쓴다)
//!
//! 스냅샷은 Node 테스트와 같은 파일(apps/server/test/judge-rev.snapshot.json)을 그대로 쓴다
use std::fs;
use std::path::Path;

use serde_json::{Map, Value, json};
use tdm_core::js::{cmp_utf16, js_trim_end};
use tdm_core::suggest::SourceFormat;
use tdm_server::repos::evidence::{JUDGE_REV, evidence_json};
use tdm_server::services::ingest::{model_hash, parse_source};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packages/core/test/fixtures"
);
const SNAPSHOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../apps/server/test/judge-rev.snapshot.json"
);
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
fn judge(format: SourceFormat, text: &str) -> Value {
    match parse_source(format, text) {
        Ok(parsed) => {
            let model = serde_json::to_value(&parsed.model).unwrap();
            let evidence = parsed
                .model
                .evidence
                .as_ref()
                .map_or_else(|| "none".to_owned(), evidence_json);
            json!({"hash": model_hash(&model), "evidence": evidence})
        }
        Err(e) => json!({"hash": "error", "evidence": e.message}),
    }
}

fn judge_all() -> Map<String, Value> {
    let mut out = Map::new();
    for dir in DIRS {
        let folder = Path::new(FIXTURES).join(dir);
        let mut files: Vec<String> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|f| f.ends_with(".sql") || f.ends_with(".md"))
            .collect();
        files.sort_by(|a, b| cmp_utf16(a, b));
        for file in files {
            let format = if file.ends_with(".md") {
                SourceFormat::Md
            } else {
                SourceFormat::Sql
            };
            let text = fs::read_to_string(folder.join(&file)).unwrap();
            for (suffix, variant) in variants(&text) {
                out.insert(format!("{dir}/{file}{suffix}"), judge(format, &variant));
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

/// 파서·완전성 판정 결과가 바뀌면 JUDGE_REV 를 올려야 한다
#[test]
fn judge_rev_must_rise_when_parser_or_judgement_changes() {
    let results = judge_all();
    let stored: Option<Value> = fs::read_to_string(SNAPSHOT)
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
            || stored_rev.is_some_and(|rev| JUDGE_REV > rev)
            || changed.is_empty());
    if rewrite {
        let text =
            serde_json::to_string_pretty(&json!({"judgeRev": JUDGE_REV, "results": results}));
        fs::write(SNAPSHOT, format!("{}\n", text.unwrap())).unwrap();
        return;
    }
    assert!(
        stored.is_some(),
        "judge-rev.snapshot.json 이 없습니다 — UPDATE_JUDGE_SNAPSHOT=1 로 만드세요"
    );
    assert_eq!(
        stored_rev,
        Some(JUDGE_REV),
        "JUDGE_REV 가 스냅샷의 판과 다릅니다 — UPDATE_JUDGE_SNAPSHOT=1 로 스냅샷을 다시 만드세요"
    );
    assert_eq!(
        changed,
        Vec::<&String>::new(),
        "판정 결과가 스냅샷과 다릅니다 — apps/server/src/repos/evidence.ts·crates/tdm-server/src/repos/evidence.rs 의 JUDGE_REV 를 올리고 UPDATE_JUDGE_SNAPSHOT=1 로 스냅샷을 다시 만드세요"
    );
    assert_eq!(
        added,
        Vec::<&String>::new(),
        "새 픽스처가 스냅샷에 없습니다 — UPDATE_JUDGE_SNAPSHOT=1 로 추가하세요 (판은 그대로)"
    );
}
