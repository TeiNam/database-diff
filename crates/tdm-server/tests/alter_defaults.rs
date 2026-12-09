//! alter-defaults.test.ts: ALTER 적용 대화상자의 스키마 기본값 제안과 처음 세션 SQL_MODE 짐작
mod common;

use common::{LoggedIn, Res, logged_in_app};
use serde_json::{Value, json};
use tdm_core::model::{Routine, RoutineCharacteristics, RoutineKind};
use tdm_server::services::alter_defaults::suggest_sql_mode;
use tdm_server::services::ingest::{IngestInput, ingest};

const GENERAL: &str = " DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_general_ci";
const NINE: &str = " DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci";
const LATIN1: &str = " DEFAULT CHARSET=latin1";

/// 테이블 하나. options 는 `) ENGINE=InnoDB` 뒤에 그대로 붙는다
fn table(name: &str, options: &str) -> String {
    format!(
        "CREATE TABLE `{name}` (\n  `id` int NOT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB{options};"
    )
}

fn dump(schema: &str, tables: &[String]) -> String {
    let body: Vec<&str> = tables.iter().flat_map(|t| [t.as_str(), ""]).collect();
    let head = format!("/* Database : {schema} */");
    [
        vec![head.as_str(), "SET NAMES utf8mb4;", ""],
        body,
        vec![""],
    ]
    .concat()
    .join("\n")
}

/// `setup(tables)`: 로그인한 앱과 그 테이블들을 올린 기준 버전
async fn setup(tables: &[String]) -> (LoggedIn, i64) {
    let s = logged_in_app().await;
    let text = dump("shop", tables);
    let input = IngestInput {
        database_name: "db-01",
        schema_name: "shop",
        filename: "shop.sql",
        text: &text,
        user_id: 1,
        ..IngestInput::default()
    };
    let base_id = ingest(&s.t.ctx.db.lock(), &input).unwrap().version_id;
    (s, base_id)
}

/// viewer 의 `GET /versions/:id/alter-defaults`
async fn suggest(s: &LoggedIn, id: i64) -> Res {
    let url = format!("/api/versions/{id}/alter-defaults");
    s.t.inject("GET", &url).logged_in(&s.viewer).send().await
}

async fn suggested(tables: &[String]) -> Value {
    let (s, base_id) = setup(tables).await;
    let res = suggest(&s, base_id).await;
    assert_eq!(res.status, 200, "{}", res.text());
    res.json()
}

fn defaults(charset: &str, collation: &str) -> Value {
    json!({"defaults": {"charset": charset, "collation": collation}})
}

// describe('GET /versions/:id/alter-defaults')

/// 테이블이 가장 많이 쓰는 문자셋·콜레이션 쌍을 돌려준다
#[tokio::test]
async fn returns_the_most_common_charset_collation_pair() {
    let tables = [table("a", GENERAL), table("b", GENERAL), table("c", NINE)];
    assert_eq!(
        suggested(&tables).await,
        defaults("utf8mb4", "utf8mb4_general_ci")
    );
}

/// COLLATE 없이 DEFAULT CHARSET 만 있으면 그 문자셋의 기본 콜레이션을 쓴다
#[tokio::test]
async fn charset_alone_gets_its_default_collation() {
    let tables = [table("a", LATIN1), table("b", LATIN1), table("c", NINE)];
    assert_eq!(
        suggested(&tables).await,
        defaults("latin1", "latin1_swedish_ci")
    );
}

/// 쓴 이름이 달라도 MySQL 표기로 맞춰 센다 (utf8 = utf8mb3)
#[tokio::test]
async fn names_are_counted_in_mysql_spelling() {
    let tables = [
        table("a", " DEFAULT CHARSET=utf8"),
        table("b", " DEFAULT CHARSET=utf8mb3"),
        table("c", NINE),
    ];
    assert_eq!(
        suggested(&tables).await,
        defaults("utf8mb3", "utf8mb3_general_ci")
    );
}

/// 개수가 같으면 이름순으로 먼저 나온 테이블의 쌍을 돌려준다
#[tokio::test]
async fn ties_go_to_the_first_table_by_name() {
    let tables = [table("b", NINE), table("a", LATIN1)];
    assert_eq!(
        suggested(&tables).await,
        defaults("latin1", "latin1_swedish_ci")
    );
}

/// 옵션이 없는 테이블, 알 수 없는 문자셋, binary 는 세지 않는다
#[tokio::test]
async fn tables_without_options_unknown_charsets_and_binary_are_not_counted() {
    let tables = [
        table("a", ""),
        table("b", ""),
        table("c", ""),
        table("d", " DEFAULT CHARSET=binary"),
        table("e", " DEFAULT CHARSET=binary"),
        table("f", " DEFAULT CHARSET=klingon"),
        table("g", " DEFAULT CHARSET=klingon"),
        table("h", " DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin"),
    ];
    assert_eq!(suggested(&tables).await, defaults("utf8mb4", "utf8mb4_bin"));
}

/// 문자셋을 알 수 있는 테이블이 없으면 defaults 는 null (호출한 쪽이 MySQL 기본값을 쓴다)
#[tokio::test]
async fn no_known_charset_gives_null() {
    let tables = [table("a", ""), table("b", " DEFAULT CHARSET=binary")];
    assert_eq!(suggested(&tables).await, json!({"defaults": null}));
}

/// 없는 버전은 404
#[tokio::test]
async fn missing_version_is_404() {
    let (s, _) = setup(&[table("a", GENERAL)]).await;
    assert_eq!(suggest(&s, 9999).await.status, 404);
}

// describe('suggestSqlMode'): 리뷰 5회차 M-1 — SET SQL_MODE 없이 만든 루틴이 기억할 서버 sql_mode 는 기준 버전 루틴의 SQL_MODE 최빈값으로 짐작한다

const STRICT: &str = "STRICT_TRANS_TABLES,NO_ENGINE_SUBSTITUTION";

fn proc(name: &str, sql_mode: Option<&str>) -> Routine {
    Routine {
        kind: RoutineKind::Procedure,
        name: name.to_owned(),
        params: String::new(),
        returns: None,
        characteristics: RoutineCharacteristics::default(),
        body: "SELECT 1".to_owned(),
        sql_mode: sql_mode.map(str::to_owned),
        parse_error: None,
        raw_ddl: None,
    }
}

fn suggest_mode(routines: &[Routine]) -> Option<String> {
    suggest_sql_mode(routines).unwrap()
}

/// 가장 많은 루틴이 쓰는 SQL_MODE 를 MySQL 표기로 맞춰 센다 — 쓴 순서·대소문자가 달라도 같은 값이다
#[test]
fn counts_modes_in_mysql_spelling() {
    let routines = [
        proc("a", Some("NO_ZERO_DATE")),
        proc("b", Some("no_engine_substitution,strict_trans_tables")),
        proc("c", Some(STRICT)),
    ];
    assert_eq!(suggest_mode(&routines).as_deref(), Some(STRICT));
}

/// 개수가 같으면 먼저 나온 루틴의 값이고, 빈 모드도 하나의 값이다
#[test]
fn ties_go_to_the_first_routine_and_empty_mode_counts() {
    let empty_first = [proc("a", Some("")), proc("b", Some(STRICT))];
    assert_eq!(suggest_mode(&empty_first).as_deref(), Some(""));
    let strict_first = [proc("a", Some(STRICT)), proc("b", Some(""))];
    assert_eq!(suggest_mode(&strict_first).as_deref(), Some(STRICT));
}

/// SQL_MODE 기록이 없는 루틴과 처음 세션 SQL_MODE 로 쓸 수 없는 값은 세지 않고, 셀 루틴이 없으면 None
#[test]
fn unrecorded_and_unusable_modes_are_not_counted() {
    let routines = [
        proc("a", Some("ANSI")),
        proc("b", Some("ANSI")),
        proc("c", Some("REAL_AS_FLOAT")),
        proc("d", None),
        proc("e", Some(STRICT)),
    ];
    assert_eq!(suggest_mode(&routines).as_deref(), Some(STRICT));
    let none = [proc("a", None), proc("b", Some("NO_SUCH_MODE"))];
    assert_eq!(suggest_mode(&none), None);
    assert_eq!(suggest_mode(&[]), None);
}
