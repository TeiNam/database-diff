//! dms_mapping.rs 의 단위 테스트 (TS dms-mapping.test.ts 의 내부 함수 경우와 조사 §2.5 위험)
use serde_json::json;

use super::*;

fn parse_text(text: &str) -> Result<ParsedDmsMapping, CoreError> {
    parse_dms_mapping(text, &ParseDmsOptions::default())
}

fn parse(rules: Value) -> ParsedDmsMapping {
    parse_text(&json!({ "rules": rules }).to_string()).unwrap()
}

fn not_json() -> Result<ParsedDmsMapping, CoreError> {
    Err(CoreError::dms_parse_error("JSON 형식이 아닙니다"))
}

// 룰 하나 (object-locator 의 schema-name 기본값 legacy)
fn sel(id: &str, table: &str, action: &str) -> Value {
    json!({ "rule-id": id, "rule-type": "selection", "object-locator": { "schema-name": "legacy", "table-name": table }, "rule-action": action })
}

fn rename(id: &str, target: &str, locator: Value, value: &str) -> Value {
    json!({ "rule-id": id, "rule-type": "transformation", "rule-target": target, "object-locator": locator, "rule-action": "rename", "value": value })
}

fn table_rename(id: &str, table: &str, value: &str) -> Value {
    rename(
        id,
        "table",
        json!({ "schema-name": "legacy", "table-name": table }),
        value,
    )
}

fn column_rename(id: &str, table: &str, column: &str, value: &str) -> Value {
    rename(
        id,
        "column",
        json!({ "schema-name": "legacy", "table-name": table, "column-name": column }),
        value,
    )
}

fn warning(rule_id: &str, code: DmsWarningCode, message: &str) -> DmsWarning {
    DmsWarning {
        rule_id: rule_id.into(),
        code,
        message: message.into(),
    }
}

fn rule_ids(tables: &[DmsTableRename]) -> Vec<&str> {
    tables.iter().map(|t| t.rule_id.as_str()).collect()
}

// --- dms-mapping.test.ts 의 내부 함수(likeMatch·compileSelection) 경우 ---

/// TS: '% 는 LIKE 처럼 아무 문자열, _ 는 글자 그대로, 대소문자 무시'
#[test]
fn percent_is_any_string_underscore_is_literal_ignoring_case() {
    assert!(like_match("tb_%", "TB_PRM"));
    assert!(!like_match("tb_prm", "tbxprm"));
    assert!(like_match("%", "anything"));
}

/// TS: '룰이 없으면 전부 대상, exclude 가 include 보다 우선'
#[test]
fn no_rules_select_all_and_exclude_wins_over_include() {
    assert!(compile_selection(&parse(json!([])).mapping)("any"));
    let mapping = parse(json!([
        sel("1", "tb_%", "include"),
        sel("2", "tb_tmp%", "exclude")
    ]))
    .mapping;
    assert_eq!(
        ["tb_prm", "tb_tmp_bak", "audit"].map(compile_selection(&mapping)),
        [true, false, false]
    );
}

/// TS: 'exclude 만 있으면 나머지는 전부 대상'
#[test]
fn exclude_only_selects_the_rest() {
    let mapping = parse(json!([sel("1", "tb_tmp%", "exclude")])).mapping;
    assert_eq!(
        ["tb_prm", "TB_TMP_BAK"].map(compile_selection(&mapping)),
        [true, false]
    );
}

/// TS: 'table-name 이 없는 selection 은 % 로 본다'
#[test]
fn selection_without_table_name_is_percent() {
    let mapping = parse(json!([{ "rule-id": "1", "rule-type": "selection", "object-locator": { "schema-name": "legacy" }, "rule-action": "include" }])).mapping;
    assert_eq!(mapping.selection.include, ["%"]);
    assert!(compile_selection(&mapping)("x"));
}

/// TS: '% 가 많은 패턴도 긴 이름에서 바로 끝난다'
#[test]
fn many_percents_end_quickly_on_long_names() {
    let pattern = format!("{}%b", vec!["a"; 60].join("%"));
    assert!(!like_match(&pattern, &"a".repeat(5000)));
    assert!(like_match("a%%%b", "aXb"));
}

// --- 위험 (조사 §2.5·§5.2) ---

/// compileLike: Unicode toLowerCase 뒤 비교한다. 위치는 바이트로 세도 UTF-16 과 결과가 같다
#[test]
fn like_match_folds_unicode_case() {
    assert!(like_match("é%😀", "ÉTÉ😀"));
    assert!(like_match("%😀%", "a😀b"));
    assert!(!like_match("😀%😀", "😀"));
    // toLowerCase 는 ß 와 ss 를 같게 보지 않는다. İ 는 i + U+0307 이 된다
    assert!(!like_match("%ß%", "STRASSE"));
    assert!(like_match("i%", "İX"));
}

/// String(rawId): 숫자 id 는 JS Number::toString 이다 (serde_json 은 as_f64 로 읽는다)
#[test]
fn numeric_rule_id_is_js_number_string() {
    let id = |raw: &str| {
        let text = format!(r#"{{"rules":[{{"rule-id":{raw},"rule-type":"x"}}]}}"#);
        parse_text(&text).unwrap().warnings[0].rule_id.clone()
    };
    assert_eq!(id("1e21"), "1e+21");
    assert_eq!(id("12345678901234567890"), "12345678901234567000");
    assert_eq!(id("1.50"), "1.5");
    assert_eq!(id("-0"), "0");
    assert_eq!(id(r#""ab""#), "ab");
    // 그 밖(불리언·null·객체·없음)은 #순번
    assert_eq!(id("true"), "#1");
    assert_eq!(id("null"), "#1");
    assert_eq!(id("{}"), "#1");
}

/// toLocaleString('en-US'): 천 단위 쉼표
#[test]
fn too_many_rules_message_has_thousands_separators() {
    let text = json!({ "rules": vec![json!({}); MAX_DMS_RULES + 1] }).to_string();
    assert_eq!(
        parse_text(&text),
        Err(CoreError::dms_parse_error(
            "룰은 최대 20,000개까지 올릴 수 있습니다 (현재 20,001개)"
        ))
    );
    assert_eq!(
        [0, 999, 1000, 20_000, 1_234_567].map(with_commas),
        ["0", "999", "1,000", "20,000", "1,234,567"]
    );
}

/// clip: UTF-16 64 단위 + …. 대리 쌍을 가르면 남은 반쪽은 U+FFFD 다 (판정 5)
#[test]
fn clip_cuts_utf16_units_and_split_pair_is_replacement_char() {
    let a63 = "a".repeat(63);
    let text = json!({ "rules": [
            rename("1", "table", json!({ "schema-name": "legacy", "table-name": "t" }), "u"),
            rename("2", "table", json!({ "schema-name": "other", "table-name": "t" }), "u"),
        ] })
    .to_string();
    let wanted = format!("{a63}😀");
    let opts = ParseDmsOptions {
        from_schema: Some(wanted),
    };
    assert_eq!(
        parse_dms_mapping(&text, &opts),
        Err(CoreError::dms_parse_error(format!(
            "매핑에 '{a63}\u{FFFD}…' 스키마 룰이 없습니다"
        )))
    );
    // é 는 1 단위, 😀 은 2 단위
    assert_eq!(clip(&"é".repeat(64)), "é".repeat(64));
    assert_eq!(
        clip(&format!("{}😀", "a".repeat(62))),
        format!("{}😀", "a".repeat(62))
    );
    assert_eq!(clip(&"😀".repeat(33)), format!("{}…", "😀".repeat(32)));
    // 경고의 ruleId 도 clip 한다
    let long_id = format!("{a63}😀b");
    let parsed = parse(json!([{ "rule-id": long_id }]));
    assert_eq!(parsed.warnings[0].rule_id, format!("{a63}\u{FFFD}…"));
}

/// 외짝 서로게이트 이스케이프는 serde_json 이 받지 않는다: 'JSON 형식이 아닙니다' (판정 7. TS readRules 도 같다)
#[test]
fn lone_surrogate_escape_is_not_json() {
    for text in [
        r#"{"rules":[{"rule-id":"\ud800"}]}"#,
        r#"{"rules":[{"\udc00":1}]}"#,
        r#"{"rules":["\ude00\ud83d"]}"#,
    ] {
        assert_eq!(parse_text(text), not_json(), "{text}");
    }
    // 짝을 이룬 이스케이프는 받는다
    let parsed = parse_text(r#"{"rules":[{"rule-id":"\ud83d\ude00"}]}"#).unwrap();
    assert_eq!(parsed.warnings[0].rule_id, "😀");
}

/// JSON 은 Value 로 읽는다: 중복 키는 마지막 값이 이긴다. 앞의 BOM 하나만 뗀다
#[test]
fn json_duplicate_keys_last_wins_and_one_bom_is_dropped() {
    let parsed =
        parse_text("\u{FEFF}{\"rules\":[],\"rules\":[{\"rule-id\":\"a\",\"rule-id\":\"b\"}]}")
            .unwrap();
    assert_eq!(parsed.mapping.rule_count, 1.0);
    assert_eq!(parsed.warnings[0].rule_id, "b");
    assert_eq!(parse_text("\u{FEFF}\u{FEFF}{\"rules\":[]}"), not_json());
    assert_eq!(parse_text("{"), not_json());
    for text in ["[]", r#"{"rule":[]}"#, r#"{"rules":{}}"#] {
        assert_eq!(
            parse_text(text),
            Err(CoreError::dms_parse_error("rules 배열이 없습니다")),
            "{text}"
        );
    }
}

/// tooLong: UTF-16 길이 256 초과 (바이트·글자 수가 아니다)
#[test]
fn too_long_counts_utf16_units() {
    // é 256개 = 256 단위(512 바이트)는 받고, 😀 129개 = 258 단위(129 글자)는 버린다
    let parsed = parse(json!([
        table_rename("1", &"é".repeat(256), "u"),
        table_rename("2", &"😀".repeat(129), "v"),
        table_rename("3", &"😀".repeat(128), "w"),
    ]));
    assert_eq!(rule_ids(&parsed.mapping.tables), ["1", "3"]);
    assert_eq!(
        parsed.warnings,
        [warning(
            "2",
            DmsWarningCode::Invalid,
            "이름·값은 256자까지만 지원합니다"
        )]
    );
}

/// takesPrecedence: 둘 다 ToNumber 로 유한하면 수로, 아니면 문자열(UTF-16 코드 단위)로 비교한다
#[test]
fn takes_precedence_uses_to_number_then_utf16() {
    // 수로는 지고 문자열로는 이기는 쌍
    assert!(!takes_precedence("10", "9"));
    assert!(!takes_precedence("1e1", "9"));
    assert!(!takes_precedence("10", "\u{3000}9"));
    assert!(!takes_precedence("", "-1"));
    assert!(takes_precedence("0x10", "17"));
    // 유한하지 않으면 문자열: 😀(0xD83D…) 은 U+FFFF 보다 앞이다 (코드 포인트 순과 반대)
    assert!(takes_precedence("B", "a"));
    assert!(takes_precedence("😀", "\u{FFFF}"));
    assert!(!takes_precedence("Infinity", "1"));
    // 같은 테이블의 rename 이 겹치면 수로 낮은 9 가 이긴다 (문자열로는 0x10 이 앞이다)
    let parsed = parse(json!([
        table_rename("0x10", "t", "a"),
        table_rename("9", "T", "b")
    ]));
    assert_eq!(rule_ids(&parsed.mapping.tables), ["9"]);
    assert_eq!(
        parsed.warnings,
        [warning(
            "0x10",
            DmsWarningCode::Duplicate,
            "같은 대상의 룰이 겹쳐 rule-id 가 낮은 rule 9 만 적용합니다"
        )]
    );
}

/// Map 은 처음 들어온 자리를 지키고 값만 바뀐다. 경고는 toRule → 룰 순서 → conflict(테이블 다음 컬럼) 순이다
#[test]
fn maps_keep_first_position_and_warnings_follow_ts_order() {
    let parsed = parse(json!([
        table_rename("5", "b", "x1"),
        table_rename("6", "a", "x2"),
        { "rule-id": "7" },
        table_rename("1", "B", "x2"),
        column_rename("8", "t", "c", "z"),
        column_rename("9", "t", "d", "Z"),
    ]));
    let tables: Vec<_> = parsed
        .mapping
        .tables
        .iter()
        .map(|t| (t.rule_id.as_str(), t.from.as_str(), t.to.as_str()))
        .collect();
    assert_eq!(tables, [("1", "B", "x2"), ("6", "a", "x2")]);
    let merged = |sources: &str, to: &str| {
        format!(
            "서로 다른 원본({sources})이 같은 이름({to})으로 갑니다 — 두 원본의 데이터가 한 대상에 합쳐지므로 관련 문장을 수동 확인으로 돌립니다"
        )
    };
    assert_eq!(
        parsed.warnings,
        [
            warning(
                "7",
                DmsWarningCode::Invalid,
                "rule-type·rule-action·object-locator.schema-name 이 필요합니다"
            ),
            warning(
                "5",
                DmsWarningCode::Duplicate,
                "같은 대상의 룰이 겹쳐 rule-id 가 낮은 rule 1 만 적용합니다"
            ),
            warning("1", DmsWarningCode::Conflict, &merged("B, a", "x2")),
            warning("6", DmsWarningCode::Conflict, &merged("B, a", "x2")),
            warning("8", DmsWarningCode::Conflict, &merged("t.c, t.d", "z")),
            warning("9", DmsWarningCode::Conflict, &merged("t.c, t.d", "Z")),
        ]
    );
}

/// lower: Unicode toLowerCase 로 같은 대상을 가린다
#[test]
fn same_target_ignores_unicode_case() {
    let parsed = parse(json!([
        table_rename("2", "ÉTAT", "u"),
        table_rename("1", "état", "v")
    ]));
    assert_eq!(rule_ids(&parsed.mapping.tables), ["1"]);
    assert_eq!(parsed.warnings[0].rule_id, "2");
}

/// toSchema 는 schema rename 이 있을 때만 키가 생긴다
#[test]
fn to_schema_key_only_with_schema_rename() {
    let without = serde_json::to_value(parse(json!([sel("1", "t", "include")])).mapping).unwrap();
    assert_eq!(without.get("toSchema"), None);
    let schema = rename("2", "schema", json!({ "schema-name": "legacy" }), "newapp");
    let with = serde_json::to_value(parse(json!([schema])).mapping).unwrap();
    assert_eq!(with.get("toSchema"), Some(&json!("newapp")));
}

/// 선택 인자(opts)는 없거나 null 이면 TS 기본값({})이다
#[test]
fn dispatch_treats_missing_or_null_options_as_default() {
    let text = json!(json!({ "rules": [table_rename("1", "t", "u")] }).to_string());
    let alone = dispatch("parseDmsMapping", std::slice::from_ref(&text));
    assert_eq!(
        dispatch("parseDmsMapping", &[text.clone(), Value::Null]),
        alone
    );
    assert_eq!(dispatch("parseDmsMapping", &[text, json!({})]), alone);
    assert_eq!(
        alone
            .and_then(Result::ok)
            .map(|v| v["mapping"]["tables"][0]["to"].clone()),
        Some(json!("u"))
    );
    assert_eq!(dispatch("other", &[]), None);
}
