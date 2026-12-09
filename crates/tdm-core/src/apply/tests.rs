//! apply/index.ts: resolveDefaults·경계 분기, applyScript 의 TS 탐침 값 (ts_values.rs — 조사 §5.2 위험). applyScript 를 거치는 TS 테스트는
//! '../src' 래퍼로 Rust 를 부른다 — 여기에는 TS 값 표와 경계(종류·LongComment)·내부 도우미만 둔다
use serde_json::{Value, json};

use super::*;
use crate::apply::comment_length::{CommentOf, LONG_COMMENT_KIND, LongComment};
use crate::apply::types::{
    ApplyDefaults, ApplyOptions, ApplyResult, MYSQL_DEFAULTS, PartialApplyDefaults,
};
use crate::apply::version_comment::test_support::td_export;
use crate::lexer::tokenize;
use crate::model::{SchemaModel, Table};
use crate::parse_dump::parse_sql_dump;

mod ts_values;

fn given(charset: Option<&str>, collation: Option<&str>) -> PartialApplyDefaults {
    PartialApplyDefaults {
        charset: charset.map(str::to_owned),
        collation: collation.map(str::to_owned),
    }
}

fn resolved(charset: Option<&str>, collation: Option<&str>) -> (String, String) {
    let d = resolve_defaults(&given(charset, collation)).unwrap();
    (d.charset, d.collation)
}

fn pair(charset: &str, collation: &str) -> (String, String) {
    (charset.into(), collation.into())
}

fn refused(charset: Option<&str>, collation: Option<&str>) -> (&'static str, String) {
    let e = resolve_defaults(&given(charset, collation)).unwrap_err();
    (e.kind, e.message)
}

/// apply-script.test.ts: 안 준 값(undefined 포함)은 MySQL 기본값이다
#[test]
fn missing_values_are_the_mysql_defaults() {
    assert_eq!(
        resolve_defaults(&PartialApplyDefaults::default()).unwrap(),
        *MYSQL_DEFAULTS
    );
    assert_eq!(resolved(None, None), pair("utf8mb4", "utf8mb4_0900_ai_ci"));
}

#[test]
fn one_value_decides_the_other() {
    assert_eq!(
        resolved(Some("latin1"), None),
        pair("latin1", "latin1_swedish_ci")
    );
    assert_eq!(
        resolved(Some("UTF8"), None),
        pair("utf8mb3", "utf8mb3_general_ci")
    );
    assert_eq!(
        resolved(Some("utf8mb4"), None),
        pair("utf8mb4", "utf8mb4_0900_ai_ci")
    );
    assert_eq!(
        resolved(None, Some("latin1_bin")),
        pair("latin1", "latin1_bin")
    );
    assert_eq!(
        resolved(None, Some("utf8_general_ci")),
        pair("utf8mb3", "utf8mb3_general_ci")
    );
}

#[test]
fn both_values_are_canonicalized_and_must_match() {
    assert_eq!(
        resolved(Some("LATIN1"), Some("Latin1_Bin")),
        pair("latin1", "latin1_bin")
    );
    assert_eq!(
        refused(Some("latin1"), Some("utf8mb4_bin")),
        (
            "ApplyFailure",
            "스키마 기본 콜레이션 utf8mb4_bin 은 문자셋 latin1 의 콜레이션이 아닙니다 (MySQL 1253)"
                .into()
        )
    );
    assert_eq!(
        refused(Some("nope"), None),
        (
            "ApplyFailure",
            "알 수 없는 문자셋입니다: nope (MySQL 1115)".into()
        )
    );
    assert_eq!(
        refused(None, Some("nope_ci")),
        (
            "ApplyFailure",
            "알 수 없는 콜레이션입니다: nope_ci (MySQL 1273)".into()
        )
    );
    // 콜레이션을 먼저 본다
    assert_eq!(
        refused(Some("latin1"), Some("nope_ci")).1,
        "알 수 없는 콜레이션입니다: nope_ci (MySQL 1273)"
    );
}

/// 경계: undefined 는 JSON 에서 null 이 되고 기본값 {} 로 읽는다. applyScript 는 인자가 모자라면 경계 오류다 (판정 2)
#[test]
fn dispatch_reads_absent_defaults_and_prints_dumps() {
    let defaults = |args: &[Value]| dispatch("resolveDefaults", args).unwrap().unwrap();
    let mysql = serde_json::to_value(&*MYSQL_DEFAULTS).unwrap();
    assert_eq!(defaults(&[]), mysql);
    assert_eq!(defaults(&[Value::Null]), mysql);
    assert_eq!(defaults(&[json!({})]), mysql);
    let utf8: ApplyDefaults =
        serde_json::from_value(defaults(&[json!({ "charset": "UTF8" })])).unwrap();
    assert_eq!(utf8.collation, "utf8mb3_general_ci");
    assert_eq!(
        dispatch("resolveDefaults", &[json!({ "charset": "nope" })])
            .unwrap()
            .unwrap_err()
            .kind,
        "ApplyFailure"
    );
    let model = json!({ "name": "s", "tables": [], "views": [], "routines": [] });
    let dump = dispatch("printSqlDump", &[model]).unwrap().unwrap();
    assert!(
        dump.as_str()
            .unwrap()
            .starts_with("/* Database : s */\nSET NAMES utf8mb4;")
    );
    assert_eq!(
        dispatch("printSqlDump", &[]).unwrap().unwrap_err().kind,
        "Error"
    );
    assert_eq!(
        dispatch("applyScript", &[]).unwrap().unwrap_err().kind,
        "Error"
    );
}

// ── applyScript: TS 탐침 값 (ts_values.rs) ──

/// risk.ts 의 BASE_SQL (table-stmt.test.ts 의 member·orders, 스키마 shop)
const BASE_BODY: &str = "CREATE TABLE `member` (\n  `id` int unsigned NOT NULL AUTO_INCREMENT,\n  `email` varchar(100) NOT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;\n\nCREATE TABLE `orders` (\n  `id` int NOT NULL AUTO_INCREMENT,\n  `member_id` int unsigned NOT NULL,\n  PRIMARY KEY (`id`),\n  KEY `member_id` (`member_id`),\n  CONSTRAINT `orders_ibfk_1` FOREIGN KEY (`member_id`) REFERENCES `member` (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";
/// risk.ts 의 DEP_SQL: 생성 컬럼·CHECK 가 있는 테이블 (ADD 로는 만들 수 없다)
const DEP_BODY: &str = "CREATE TABLE `g` (\n  `a` int DEFAULT NULL,\n  `b` int DEFAULT NULL,\n  `n` int DEFAULT NULL,\n  `ga` int GENERATED ALWAYS AS ((`n` + `a`)) VIRTUAL,\n  `gb` int GENERATED ALWAYS AS ((`n` + `b`)) VIRTUAL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;\n\nCREATE TABLE `k` (\n  `a` int DEFAULT NULL,\n  `b` int DEFAULT NULL,\n  `n` int DEFAULT NULL,\n  CONSTRAINT `c1` CHECK ((`n` > `a`)),\n  CONSTRAINT `c2` CHECK ((`n` > `b`)),\n  CONSTRAINT `c3` CHECK ((`a` > 0))\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";

fn model_of(body: &str) -> SchemaModel {
    parse_sql_dump(&td_export(body)).unwrap().model
}

fn shop() -> ApplyOptions {
    ApplyOptions {
        schema_name: "shop".into(),
        defaults: None,
        sql_mode: None,
    }
}

fn table_summary(t: &Table) -> Value {
    let columns: Vec<Value> = t
        .columns
        .iter()
        .map(|c| json!([c.name, c.r#type, c.nullable, c.default, c.comment]))
        .collect();
    let indexes: Vec<Value> = t.indexes.iter().map(|i| json!([i.kind, i.name])).collect();
    let fks: Vec<Value> = t
        .foreign_keys
        .iter()
        .map(|f| json!([f.name, f.ref_table, f.ref_columns]))
        .collect();
    let options: Vec<Value> = t.options.iter().map(|o| json!([o.key, o.value])).collect();
    json!({ "name": t.name, "columns": columns, "indexes": indexes, "fks": fks, "options": options })
}

/// risk.ts summary 와 같은 모양 (수는 정수로 쓴다 — serde_json 은 1.0 과 1 을 다르게 본다)
fn summary(result: Result<ApplyResult, CoreError>) -> Value {
    match result {
        Err(e) => json!({ "throws": [e.kind, e.message] }),
        Ok(ApplyResult::Err { error, .. }) => json!({ "error": {
            "index": error.index as u64,
            "line": error.line as u64,
            "statement": error.statement,
            "reason": error.reason,
        } }),
        Ok(ApplyResult::Ok {
            model,
            applied,
            renames,
            defaults,
            ..
        }) => json!({
            "applied": applied as u64,
            "renames": renames,
            "defaults": defaults,
            "tables": model.tables.iter().map(table_summary).collect::<Vec<_>>(),
        }),
    }
}

/// 스크립트마다 Rust 결과가 TS 결과와 같다 (BOM·CRLF, 500자 자르기, 숨은 실패, 오류 갈래, applied 수, rename 차례, 처음 defaults(판정 8),
/// ASCII 로만 접는 정규식, 무시하는 문장, 표 문장, 의존 검사의 차례, 긴 COMMENT 안내)
#[test]
fn apply_script_matches_ts_values() {
    let (base, dep) = (model_of(BASE_BODY), model_of(DEP_BODY));
    let mismatches: Vec<String> = ts_values::APPLY_RISK
        .iter()
        .filter_map(|(name, model, script, opts, want)| {
            let script: String = serde_json::from_str(script).unwrap();
            let opts: ApplyOptions = serde_json::from_str(opts).unwrap();
            let want: Value = serde_json::from_str(want).unwrap();
            let model = if *model == "dep" { &dep } else { &base };
            let got = summary(apply_script(model, &script, &opts));
            (got != want).then(|| format!("{name}:\n  ts   {want}\n  rust {got}"))
        })
        .collect();
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// 문장을 멈추는 종류 (TS `ApplyFailure·ParseError·LexError·UnsafeValueError` — LongComment·DigitLeadingNameError 는 그 하위 종류). 그 밖은 경계 오류다
#[test]
fn stop_kinds_are_the_ts_caught_classes() {
    let long = CoreError::from(LongComment {
        of: CommentOf::Column,
        subject: "컬럼 `c` 의 COMMENT".into(),
    });
    for e in [
        CoreError::apply_failure("m"),
        long,
        CoreError::parse_error("m"),
        CoreError::digit_leading_name_error("m"),
        CoreError::lex_error("m"),
        CoreError::unsafe_value_error("m"),
    ] {
        assert!(is_stop(&e), "{}", e.kind);
    }
    assert!(!is_stop(&CoreError::error("m")));
    assert!(!is_stop(&CoreError::dms_parse_error("m")));
}

/// 긴 COMMENT(LongComment)는 세션 SQL_MODE 에 맞는 ApplyFailure 안내로 문장을 멈춘다 — 경계로 LongComment 가 나가지 않는다 (나가면 runtime.ts 가 모르는 종류로 던진다).
/// 바꾸지 않으면 안내가 세션을 모르는 문구(RE_EXPORT)로 끝나 1629·1688·1628 을 밝히지 않는다
#[test]
fn long_comments_become_session_reasons_at_the_boundary() {
    let model = serde_json::to_value(model_of(BASE_BODY)).unwrap();
    let column = format!(
        "ALTER TABLE member ADD c INT COMMENT '{}';",
        "가".repeat(1025)
    );
    let index = format!(
        "ALTER TABLE member ADD KEY k (email) COMMENT '{}';",
        "x".repeat(1025)
    );
    let table = format!("CREATE TABLE n (c INT) COMMENT '{}';", "x".repeat(2049));
    for (script, errno) in [(column, "1629"), (index, "1688"), (table, "1628")] {
        let args = json!([model, script, { "schemaName": "shop" }]);
        let out = crate::api::call("applyScript", &args.to_string());
        assert!(!out.contains(LONG_COMMENT_KIND), "{out}");
        let envelope: Value = serde_json::from_str(&out).unwrap();
        let reason = envelope["ok"]["error"]["reason"]
            .as_str()
            .unwrap_or_default();
        assert!(reason.ends_with(&format!("(MySQL {errno})")), "{out}");
    }
}

/// TS `ddl.split(/\s+/).slice(0, 3).join(' ')`: JS 공백으로 나눈 앞 세 조각 — 앞·뒤 공백은 빈 조각이 된다 (H15)
#[test]
fn head_words_keep_empty_pieces_like_js_split() {
    assert_eq!(
        head_words("CREATE\tTRIGGER  trg BEFORE"),
        "CREATE TRIGGER trg"
    );
    assert_eq!(head_words(" CREATE TRIGGER x"), " CREATE TRIGGER");
    assert_eq!(head_words("HANDLER t "), "HANDLER t ");
    assert_eq!(head_words("a\u{3000}b\u{FEFF}c d"), "a b c");
    assert_eq!(head_words(""), "");
    assert_eq!(head_words(" "), " ");
}

/// TS withoutCommentEnd: 붙은 '*' '/' 만 떼고 원문은 JS trimEnd 로 다듬는다 (U+3000·U+FEFF 도 공백이다)
#[test]
fn without_comment_end_trims_js_spaces() {
    let statement = "SET a = 1\u{3000}\u{FEFF} */";
    let toks = tokenize(statement).unwrap();
    let (ddl, rest) = without_comment_end(statement, &toks);
    assert_eq!((ddl, rest.len()), ("SET a = 1", toks.len() - 2));
    let apart = "SET a = 1 * /";
    let toks = tokenize(apart).unwrap();
    assert_eq!(without_comment_end(apart, &toks), (apart, &toks[..]));
    let semis = tokenize("x;;").unwrap();
    assert_eq!(without_trailing_semicolons(&semis).len(), 1);
    assert!(without_trailing_semicolons(&tokenize(";").unwrap()).is_empty());
}

/// 손으로 고친 덤프 (Task 11 리뷰 판정): 컬럼 없는 FK·없는 컬럼의 SET NULL FK 가 있는 테이블의 ALTER 는 TS 에서 TypeError 다 — 문장 거부(ApplyFailure)가
/// 아닌 경계 오류(kind Error)로 끝난다 (판정 2). 그 키를 읽지 않는 RENAME TABLE 은 받는다
#[test]
fn hand_edited_fks_end_in_boundary_errors() {
    const MEMBER: &str = "CREATE TABLE `member` (\n  `id` int unsigned NOT NULL AUTO_INCREMENT,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";
    let orders = |fk: &str| {
        format!(
            "{MEMBER}\n\nCREATE TABLE `orders` (\n  `id` int NOT NULL AUTO_INCREMENT,\n  `member_id` int unsigned DEFAULT NULL,\n  PRIMARY KEY (`id`),\n  KEY `member_id` (`member_id`),\n  {fk}\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;"
        )
    };
    for fk in [
        "CONSTRAINT `orders_ibfk_1` FOREIGN KEY () REFERENCES `member` (`id`)",
        "CONSTRAINT `orders_ibfk_1` FOREIGN KEY (`nope`) REFERENCES `member` (`id`) ON DELETE SET NULL",
    ] {
        let model = model_of(&orders(fk));
        for script in [
            "ALTER TABLE orders ADD x INT;",
            "ALTER TABLE orders COMMENT = 'c';",
        ] {
            let e = apply_script(&model, script, &shop()).unwrap_err();
            assert_eq!(e.kind, "Error", "{fk} {script}: {}", e.message);
        }
        let renamed = apply_script(&model, "RENAME TABLE orders TO o2;", &shop()).unwrap();
        assert!(matches!(renamed, ApplyResult::Ok { .. }), "{fk}");
    }
}

/// 최종 리뷰 M-1: 컬럼 자리 표(keys/columns.rs)는 apply_script 호출 사이에 남지 않는다. 앞 호출이 `t.a` 를 둘째 자리로 남겨도, 같은 이름 컬럼이 둘인
/// 손으로 고친 덤프의 결과는 혼자 돌릴 때와 같다 — TS(컬럼 배열마다 WeakMap)처럼 앞의 `a` 를 PRIMARY KEY 컬럼으로 보아 NOT NULL 로 바꾼다
#[test]
fn column_positions_do_not_leak_between_calls() {
    let table = |columns: &str| {
        model_of(&format!(
            "CREATE TABLE `t` (\n{columns},\n  PRIMARY KEY (`a`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;"
        ))
    };
    let dup = table("  `a` int DEFAULT NULL,\n  `a` bigint DEFAULT NULL");
    let script = "ALTER TABLE t COMMENT = 'c';";
    let alone = summary(apply_script(&dup, script, &shop()));
    let nullable = |s: &Value| {
        let columns = s["tables"][0]["columns"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        columns.iter().map(|c| c[2].clone()).collect::<Vec<_>>()
    };
    assert_eq!(nullable(&alone), [json!(false), json!(true)], "{alone}");
    let other = table("  `x` int NOT NULL,\n  `a` int NOT NULL");
    let left = apply_script(&other, script, &shop());
    assert!(matches!(left, Ok(ApplyResult::Ok { .. })));
    assert_eq!(summary(apply_script(&dup, script, &shop())), alone);
}
