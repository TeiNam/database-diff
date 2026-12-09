//! describe('POST /versions/:id/alter — SET SQL_MODE 없이 만든 루틴의 SQL_MODE').
//! 2way 리뷰 5회차 (M-1): 서버는 기준 버전 루틴의 SQL_MODE 최빈값을 처음 세션 SQL_MODE 로 준다 (루틴이 없으면 MySQL 기본 모드)
use serde_json::json;

use super::{Ctx, TABLE, dump_with, int, matches, setup};

const RELAXED: &str = "STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";
const DEFAULT_MODE: &str = "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";
const NEW_PROC: &str =
    "DELIMITER $$\nCREATE PROCEDURE sp_new()\nBEGIN\n  SELECT 1;\nEND$$\nDELIMITER ;";

/// td-export 0.1.52 꼴 루틴 블록 (mode 가 없으면 0.1.52 전 꼴 — 루틴의 SQL_MODE 를 남기지 않는다)
fn routine(name: &str, mode: Option<&str>) -> String {
    let create =
        format!("CREATE DEFINER=`root`@`%` PROCEDURE `{name}`()\nBEGIN\n  SELECT 1;\nEND ;;");
    let block = ["DELIMITER ;;", &create, "DELIMITER ;"].join("\n");
    match mode {
        None => block,
        Some(mode) => format!(
            "SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = '{mode}';\n{block}\nSET SQL_MODE = @OLD_ROUTINE_SQL_MODE;"
        ),
    }
}

/// Schema name 에 루틴들과 TABLE 을 올린 버전
fn base_in(ctx: &Ctx, name: &str, routines: &[String]) -> i64 {
    let body = [routines.join("\n"), String::new(), TABLE.to_owned()].join("\n");
    ctx.ingest(name, &format!("{name}.sql"), &dump_with(name, &body))
        .version_id
}

fn base_with(ctx: &Ctx, routines: &[String]) -> i64 {
    base_in(ctx, "routines", routines)
}

/// 루틴 name 의 sqlMode
async fn mode_of(ctx: &Ctx, version_id: i64, name: &str) -> Option<String> {
    let detail = ctx.get_json(&format!("/api/versions/{version_id}")).await;
    let routines = detail["model"]["routines"].as_array().unwrap().clone();
    let found = routines.into_iter().find(|r| r["name"] == name)?;
    found["sqlMode"].as_str().map(str::to_owned)
}

async fn save_new(ctx: &Ctx, base_id: i64, script: &str) -> i64 {
    let res = ctx.save(base_id, json!({"script": script})).await;
    assert_eq!(res.status, 200, "{}", res.text());
    int(&res.json(), "versionId")
}

/// 기준 버전 루틴의 SQL_MODE 최빈값을 쓴다 — 같은 서버에서 SET SQL_MODE 없이 만든 루틴과 같은 값이다
#[tokio::test]
async fn uses_the_most_common_routine_sql_mode_of_the_base() {
    let ctx = setup().await;
    let routines = [
        routine("sp_a", Some(RELAXED)),
        routine("sp_b", Some(RELAXED)),
        routine("sp_c", Some(DEFAULT_MODE)),
    ];
    let base_id = base_with(&ctx, &routines);
    assert_eq!(
        mode_of(&ctx, base_id, "sp_a").await.as_deref(),
        Some(RELAXED)
    );
    let id = save_new(&ctx, base_id, NEW_PROC).await;
    assert_eq!(mode_of(&ctx, id, "sp_new").await.as_deref(), Some(RELAXED));
    let source = ctx.get(&format!("/api/versions/{id}/source")).await.text();
    let expected = format!("SQL_MODE = '{RELAXED}';\nDELIMITER ;;\nCREATE PROCEDURE `sp_new`");
    assert!(source.contains(&expected), "{source}");
    // 다음 추출과 견줘도 sp_new 의 SQL_MODE 가 바뀌지 않는다
    let diff = ctx
        .get_json(&format!("/api/diff?base={base_id}&target={id}"))
        .await;
    let ddl = diff["ddl"].as_str().unwrap();
    assert!(ddl.contains(&format!("SQL_MODE = '{RELAXED}'")));
}

/// 스크립트의 SET SQL_MODE 가 앞선다
#[tokio::test]
async fn the_scripts_set_sql_mode_wins() {
    let ctx = setup().await;
    let base_id = base_with(&ctx, &[routine("sp_a", Some(RELAXED))]);
    let script = format!("SET SQL_MODE = 'NO_ENGINE_SUBSTITUTION';\n{NEW_PROC}");
    let id = save_new(&ctx, base_id, &script).await;
    assert_eq!(
        mode_of(&ctx, id, "sp_new").await.as_deref(),
        Some("NO_ENGINE_SUBSTITUTION")
    );
}

/// 리뷰 6회차 M-2: SET [SESSION] sql_mode = DEFAULT 뒤에 만든 루틴도 짐작한 서버 sql_mode 를 쓴다 — MySQL 기본 모드가 아니다
#[tokio::test]
async fn sql_mode_default_resolves_to_the_guessed_server_mode() {
    let ctx = setup().await;
    let routines = [
        routine("sp_a", Some(RELAXED)),
        routine("sp_b", Some(RELAXED)),
    ];
    let base_id = base_with(&ctx, &routines);
    let script = format!(
        "SET sql_mode = 'NO_ENGINE_SUBSTITUTION';\nSET SESSION sql_mode = DEFAULT;\n{NEW_PROC}"
    );
    let id = save_new(&ctx, base_id, &script).await;
    assert_eq!(mode_of(&ctx, id, "sp_new").await.as_deref(), Some(RELAXED));
}

/// 루틴이 없거나 루틴에 SQL_MODE 기록이 없으면(td-export 0.1.52 전) 지금처럼 MySQL 기본 모드다
#[tokio::test]
async fn without_routine_sql_modes_the_mysql_default_is_used() {
    let ctx = setup().await;
    let id = save_new(&ctx, ctx.base_id, NEW_PROC).await;
    assert_eq!(
        mode_of(&ctx, id, "sp_new").await.as_deref(),
        Some(DEFAULT_MODE)
    );
    let legacy = base_with(&ctx, &[routine("sp_a", None), routine("sp_b", None)]);
    assert_eq!(mode_of(&ctx, legacy, "sp_a").await, None);
    let id = save_new(&ctx, legacy, NEW_PROC).await;
    assert_eq!(
        mode_of(&ctx, id, "sp_new").await.as_deref(),
        Some(DEFAULT_MODE)
    );
}

/// 처음 세션 SQL_MODE 로 쓸 수 없는 값(묶음 모드·ANSI_QUOTES 등)의 루틴은 세지 않고, 그런 루틴뿐이어도 ALTER 는 받는다
#[tokio::test]
async fn unusable_routine_sql_modes_are_not_counted() {
    let ctx = setup().await;
    let traditional = "STRICT_TRANS_TABLES,STRICT_ALL_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,TRADITIONAL,NO_ENGINE_SUBSTITUTION";
    let routines = [
        routine("sp_a", Some(traditional)),
        routine("sp_b", Some(traditional)),
        routine("sp_c", Some("ANSI_QUOTES")),
        routine("sp_d", Some(RELAXED)),
    ];
    let mixed = base_with(&ctx, &routines);
    let id = save_new(&ctx, mixed, NEW_PROC).await;
    assert_eq!(mode_of(&ctx, id, "sp_new").await.as_deref(), Some(RELAXED));
    let unusable = base_in(&ctx, "odd", &[routine("sp_a", Some(traditional))]);
    let altered = ctx
        .save(unusable, json!({"script": "ALTER TABLE member ADD x INT;"}))
        .await
        .json();
    assert!(matches(&altered, &json!({"status": "ok"})), "{altered}");
    let id = save_new(&ctx, int(&altered, "versionId"), NEW_PROC).await;
    assert_eq!(
        mode_of(&ctx, id, "sp_new").await.as_deref(),
        Some(DEFAULT_MODE)
    );
}
