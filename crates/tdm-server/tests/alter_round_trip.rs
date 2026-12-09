//! alter-round-trip.test.ts: 안전망 비교는 객체·경고 수에 비례해야 한다 — 파싱하지 못한 테이블이 수천 개인 기준도 미리보기·저장마다 오래 멈추지 않는다
//! (경고마다 기준의 경고를 모두 훑으면 8,000개에 5.8 초, 16,000개면 그 네 배가 걸렸다. 느린 CI 를 생각해 한도를 넉넉히 둔다)
use std::time::{Duration, Instant};

use tdm_core::model::{Fidelity, SchemaModel, Table, TableKind};
use tdm_core::parse_dump::{ParseWarning, ParseWarningCode, ParseWarningKind, ParsedDump};
use tdm_server::services::alter_round_trip::{RoundTripInput, round_trip_mismatches};

const UNPARSED_TABLES: usize = 16000;
const TIME_BOUND: Duration = Duration::from_millis(3000);
const PARSE_ERROR: &str = "알 수 없는 컬럼 속성 'FOO' (줄 2)";

fn unparsed_table(k: usize) -> Table {
    Table {
        kind: TableKind::Table,
        name: format!("bad{k}"),
        columns: Vec::new(),
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
        checks: Vec::new(),
        options: Vec::new(),
        partition: None,
        fidelity: Fidelity::Full,
        unknown: None,
        comparable_options: None,
        parse_error: Some(PARSE_ERROR.to_owned()),
        raw_ddl: Some(format!(
            "CREATE TABLE `bad{k}` (\n  `x` int NOT NULL FOO\n)"
        )),
    }
}

fn unparsed_schema(n: usize) -> ParsedDump {
    let tables: Vec<Table> = (0..n).map(unparsed_table).collect();
    let warnings = tables
        .iter()
        .enumerate()
        .map(|(k, t)| ParseWarning {
            code: ParseWarningCode::ParseError,
            kind: ParseWarningKind::Table,
            object: t.name.clone(),
            line: (k + 2) as f64,
            message: PARSE_ERROR.to_owned(),
        })
        .collect();
    let model = SchemaModel {
        name: "shop".to_owned(),
        tables,
        views: Vec::new(),
        routines: Vec::new(),
        routines_unknown: None,
        evidence: None,
    };
    ParsedDump { model, warnings }
}

/// 파싱하지 못한 테이블 16000개를 건드리지 않은 결과는 짧은 시간에 통과한다
#[test]
fn untouched_unparsed_tables_pass_quickly() {
    let dump = unparsed_schema(UNPARSED_TABLES);
    let started = Instant::now();
    let input = RoundTripInput {
        base: &dump.model,
        base_again: &|| Ok(dump.clone()),
        applied: &dump.model,
        reparsed: &dump,
    };
    assert_eq!(round_trip_mismatches(&input).unwrap(), Vec::<String>::new());
    let elapsed = started.elapsed();
    assert!(elapsed < TIME_BOUND, "{elapsed:?}");
}

/// 기준을 다시 읽을 때 없던 경고는 여전히 막는다
#[test]
fn warnings_absent_from_the_base_reread_still_block() {
    let dump = unparsed_schema(3);
    let extra = ParseWarning {
        message: "다른 경고".to_owned(),
        ..dump.warnings[0].clone()
    };
    let reparsed = ParsedDump {
        warnings: [dump.warnings.clone(), vec![extra]].concat(),
        ..dump.clone()
    };
    let input = RoundTripInput {
        base: &dump.model,
        base_again: &|| Ok(dump.clone()),
        applied: &dump.model,
        reparsed: &reparsed,
    };
    assert_eq!(round_trip_mismatches(&input).unwrap(), ["table `bad0`"]);
}
