//! object-stmt.test.ts 의 내부 경우와 조사 §5.2 위험의 TS 탐침 값. applyScript 를 거치는 경우는 version_comment 의 하네스(test_support)로 shop 픽스처에
//! 적용한다 — SET 처리기(세션 SQL_MODE)·ALTER·DROP TABLE 은 다른 모듈의 것이라, 세션 값은 상태(st.sql_mode·defaults)에 바로 두고 루틴·뷰만 본다.
//! 쓴 순서의 MySQL 순서 맞춤, 처음 세션 SQL_MODE 검사(ApplyOptions.sqlMode), applied 수는 다른 모듈의 것이라 옮기지 않는다.
//! 아래 표 OS_DIRECT 는 /tmp/rust-core-t12/probe/os.ts 가 TS createRoutine 으로 찍었다
use serde_json::{Value, json};

use super::*;
use crate::apply::print_dump::print_sql_dump;
use crate::apply::resolve_defaults;
use crate::apply::state::{State, initial_state};
use crate::apply::types::{DEFAULT_SQL_MODE, MYSQL_DEFAULTS, PartialApplyDefaults, RE_EXPORT};
use crate::apply::version_comment::test_support::{Failure, apply_to, shop_model, shop_state};
use crate::canonical::canonical_json;
use crate::diff::diff_schemas;
use crate::lexer::LexMode;
use crate::model::Routine;
use crate::parse_dump::parse_sql_dump;
use crate::parse_routine::parse_routine;
use crate::print::print_routine;

const SHOP_SQL: &str =
    include_str!("../../../../../packages/core/test/fixtures/td-export-0152/shop.sql");

/// shop 에 적용한 상태 (실패하면 문장 번호와 안내로 멈춘다 — TS ok)
fn ok_on(mut st: State, script: &str) -> State {
    apply_to(&mut st, script).unwrap_or_else(|f| panic!("{}: {}", f.index, f.reason));
    st
}

fn ok(script: &str) -> State {
    ok_on(shop_state(), script)
}

/// st 에 적용한 실패 (TS apply 의 error)
fn failed_on(mut st: State, script: &str) -> Failure {
    match apply_to(&mut st, script) {
        Ok(_) => panic!("{script:?} 를 받았다"),
        Err(f) => f,
    }
}

fn failed(script: &str) -> Failure {
    failed_on(shop_state(), script)
}

fn routine<'a>(st: &'a State, name: &str) -> &'a Routine {
    st.model
        .routines
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("루틴 {name} 이 없다"))
}

fn names(st: &State) -> Vec<&str> {
    st.model.routines.iter().map(|r| r.name.as_str()).collect()
}

fn view_names(st: &State) -> Vec<&str> {
    st.model.views.iter().map(|v| v.name.as_str()).collect()
}

fn json_of(r: &Routine) -> Value {
    serde_json::to_value(r).unwrap()
}

fn characteristics_of(script: &str, name: &str) -> Value {
    serde_json::to_value(&routine(&ok(script), name).characteristics).unwrap()
}

/// 세션 SQL_MODE 를 mode 로 둔 shop 상태 (SET 처리기 대신)
fn with_mode(mode: &str) -> State {
    let mut st = shop_state();
    st.sql_mode = mode.into();
    st
}

fn assert_re_export_at(f: &Failure, index: usize, part: &str) {
    assert_eq!(f.index, index, "{f:?}");
    assert!(f.reason.contains(part), "{part:?} 가 없다: {f:?}");
    assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
}

/// TS: 루틴·뷰 › CREATE FUNCTION 은 RETURNS 를 정규화하고(문자열은 CHARSET) 그때 세션 SQL_MODE 를 붙인다
#[test]
fn create_function_normalizes_returns_and_records_the_session_sql_mode() {
    let mut st = ok_on(
        with_mode("STRICT_TRANS_TABLES"),
        "CREATE FUNCTION fn_double(x INT) RETURNS INT DETERMINISTIC RETURN x * 2;",
    );
    st.sql_mode = DEFAULT_SQL_MODE.into();
    let mut st = ok_on(
        st,
        "DELIMITER ;;\nCREATE FUNCTION fn_label(p VARCHAR(10)) RETURNS VARCHAR(20) DETERMINISTIC\nBEGIN\n  RETURN CONCAT('[', p, ']');\nEND;;\nDELIMITER ;",
    );
    let double = json_of(routine(&st, "fn_double"));
    assert_eq!(
        double,
        json!({
            "kind": "function", "name": "fn_double", "params": "x INT", "returns": "int", "sqlMode": "STRICT_TRANS_TABLES",
            "characteristics": { "deterministic": true }, "body": "RETURN x * 2",
        })
    );
    let label = routine(&st, "fn_label");
    assert_eq!(
        (label.returns.as_deref(), label.sql_mode.as_deref()),
        (Some("varchar(20) CHARSET utf8mb4"), Some(DEFAULT_SQL_MODE))
    );
    // 빈 모드('')도 그대로 붙는다 (TS ApplyOptions.sqlMode 의 '' 경우의 이 모듈 몫)
    st.sql_mode = String::new();
    let st = ok_on(st, "CREATE PROCEDURE p1() SELECT 1;");
    assert_eq!(routine(&st, "p1").sql_mode.as_deref(), Some(""));
}

/// TS: … › 같은 이름(대소문자 무시)은 1304, IF NOT EXISTS 는 그대로 둔다; DROP … IF EXISTS
#[test]
fn same_name_is_1304_and_if_exists_variants_pass() {
    let f = failed("CREATE FUNCTION TAX(a INT) RETURNS INT DETERMINISTIC RETURN a;");
    assert!(f.reason.contains("1304"), "{f:?}");
    let st = ok("CREATE FUNCTION IF NOT EXISTS tax(a INT) RETURNS INT DETERMINISTIC RETURN a;");
    assert_eq!(st.model.routines.len(), 2);
    let st =
        ok("DROP FUNCTION tax; DROP PROCEDURE IF EXISTS nope; DROP VIEW IF EXISTS big_paid, nope;");
    assert_eq!(names(&st), ["mark_paid"]);
    assert_eq!(view_names(&st), ["paid_orders"]);
    assert!(failed("DROP PROCEDURE nope;").reason.contains("1305"));
    assert!(failed("DROP VIEW big_paid, nope;").reason.contains("1051"));
}

/// TS: CREATE FUNCTION·PROCEDURE › 프로시저: returns 가 없고, DEFINER 는 버리며, 특성을 읽는다
#[test]
fn procedure_has_no_returns_drops_definer_and_reads_characteristics() {
    let st = ok(
        "CREATE DEFINER=`root`@`localhost` PROCEDURE p_log(IN p_id INT)\n  MODIFIES SQL DATA\n  SQL SECURITY INVOKER\n  COMMENT 'it''s'\nINSERT INTO audit(id) VALUES (p_id);",
    );
    assert_eq!(
        json_of(routine(&st, "p_log")),
        json!({
            "kind": "procedure", "name": "p_log", "params": "IN p_id INT", "body": "INSERT INTO audit(id) VALUES (p_id)", "sqlMode": DEFAULT_SQL_MODE,
            "characteristics": { "dataAccess": "MODIFIES SQL DATA", "security": "INVOKER", "comment": "it's" },
        })
    );
}

/// TS: … › 함수와 프로시저는 이름 공간이 따로다 (같은 이름이 함께 있을 수 있고, 같은 종류끼리만 1304)
#[test]
fn functions_and_procedures_have_separate_namespaces() {
    let st = ok("CREATE PROCEDURE tax() SELECT 1;");
    let kinds: Vec<String> = st
        .model
        .routines
        .iter()
        .map(|r| format!("{}:{}", json!(r.kind).as_str().unwrap(), r.name))
        .collect();
    assert_eq!(
        kinds,
        ["function:tax", "procedure:mark_paid", "procedure:tax"]
    );
    assert!(
        failed("CREATE PROCEDURE Mark_Paid() SELECT 1;")
            .reason
            .contains("1304")
    );
}

/// 이름 차례의 canonicalJson (TS byName)
fn by_name(routines: &[Routine]) -> String {
    let mut sorted = routines.to_vec();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    canonical_json(&serde_json::to_value(&sorted).unwrap())
}

/// TS: … › td-export 의 루틴 블록(SQL_MODE 저장·DELIMITER·복원)을 그대로 붙여도 덤프를 읽은 모델과 같다 (블록의 SQL_MODE 는 처음 값과 같다)
#[test]
fn td_export_routine_block_matches_the_dump() {
    let start = SHOP_SQL.find("/* Routines */").unwrap();
    let end = SHOP_SQL.find("/* Table :").unwrap();
    let block = &SHOP_SQL[start..end];
    let st = ok(&format!(
        "DROP FUNCTION tax; DROP PROCEDURE mark_paid;\n{block}"
    ));
    assert_eq!(by_name(&st.model.routines), by_name(&shop_model().routines));
}

/// TS: … › 루틴을 만들고 지워도 입력 모델은 그대로다
#[test]
fn creating_and_dropping_leaves_the_input_model_alone() {
    let base = shop_model();
    let before = serde_json::to_string(&base).unwrap();
    let st = ok_on(
        initial_state(&base, "shop", MYSQL_DEFAULTS.clone(), DEFAULT_SQL_MODE),
        "CREATE FUNCTION f_m(a INT) RETURNS INT DETERMINISTIC RETURN a; CREATE PROCEDURE p_m() SELECT 1; DROP FUNCTION tax; DROP PROCEDURE mark_paid; DROP VIEW big_paid;",
    );
    assert_eq!(names(&st), ["f_m", "p_m"]);
    assert_eq!(serde_json::to_string(&base).unwrap(), before);
    assert_eq!(base.routines.len(), 2);
}

/// TS: … › 문장 끝의 ';' 는 본문이 아니다 (구분자를 바꾼 스크립트의 '…; //' 꼴)
#[test]
fn trailing_semicolons_are_not_part_of_the_body() {
    let st = ok(&[
        "DELIMITER //",
        "CREATE FUNCTION fn_t(x INT) RETURNS INT DETERMINISTIC RETURN x + 1; //",
        "CREATE PROCEDURE sp_t() SELECT 1 ; //",
        "CREATE PROCEDURE sp_u()",
        "BEGIN",
        "  SELECT 2;",
        "END; //",
        "CREATE FUNCTION fn_v() RETURNS INT DETERMINISTIC RETURN 1;; //",
        "CREATE FUNCTION fn_w() RETURNS VARCHAR(5) DETERMINISTIC RETURN 'a;'; //",
        "DELIMITER ;",
    ]
    .join("\n"));
    let bodies: Vec<&str> = ["fn_t", "sp_t", "sp_u", "fn_v", "fn_w"]
        .iter()
        .map(|n| routine(&st, n).body.as_str())
        .collect();
    assert_eq!(
        bodies,
        [
            "RETURN x + 1",
            "SELECT 1",
            "BEGIN\n  SELECT 2;\nEND",
            "RETURN 1",
            "RETURN 'a;'"
        ]
    );
}

/// TS: … › 끝의 ';' 를 뗀 루틴은 print·parse 왕복 경고가 없고 같은 모델이다
#[test]
fn stripped_routines_round_trip_through_print_and_parse() {
    let st = ok(
        "DELIMITER //\nCREATE FUNCTION fn_t(x INT) RETURNS INT DETERMINISTIC RETURN x + 1; //\nCREATE PROCEDURE sp_u()\nBEGIN\n  SELECT 2;\nEND; //\nDELIMITER ;",
    );
    let again = parse_sql_dump(&print_sql_dump(&st.model).unwrap()).unwrap();
    assert!(again.warnings.is_empty(), "{:?}", again.warnings);
    let canonical = |rs: &[Routine]| canonical_json(&serde_json::to_value(rs).unwrap());
    assert_eq!(
        canonical(&again.model.routines),
        canonical(&st.model.routines)
    );
}

/// TS: … › 끝에 주석이 따르는 ';' 와 본문 끝의 줄 주석 속 ';' 는 건드리지 않는다
#[test]
fn semicolons_followed_by_comments_stay_in_the_body() {
    let st = ok(
        "DELIMITER //\nCREATE FUNCTION fn_c() RETURNS INT DETERMINISTIC RETURN 1 -- end;\n//\nCREATE FUNCTION fn_d() RETURNS INT DETERMINISTIC RETURN 2; /* x */ //\nDELIMITER ;",
    );
    assert_eq!(routine(&st, "fn_c").body, "RETURN 1 -- end;");
    assert_eq!(routine(&st, "fn_d").body, "RETURN 2; /* x */");
}

/// TS: … › IF NOT EXISTS 인데 없으면 만든다 (DEFINER 와 함께 써도 된다)
#[test]
fn if_not_exists_creates_only_missing_routines() {
    let st = ok(
        "CREATE DEFINER=`root`@`localhost` FUNCTION IF NOT EXISTS fn_new(a INT) RETURNS INT DETERMINISTIC RETURN a;\nCREATE PROCEDURE IF NOT EXISTS mark_paid() SELECT 1;",
    );
    assert_eq!(names(&st), ["tax", "mark_paid", "fn_new"]);
    assert_eq!(routine(&st, "mark_paid").params, "IN p_id int");
}

/// TS: … › RETURNS %s → %s
#[test]
fn returns_types_are_normalized() {
    for (type_, expected) in [
        ("DECIMAL(10,2)", "decimal(10,2)"),
        ("INT UNSIGNED", "int unsigned"),
        ("TEXT", "text CHARSET utf8mb4"),
        ("CHAR(3)", "char(3) CHARSET utf8mb4"),
        ("JSON", "json"),
    ] {
        let st = ok(&format!(
            "CREATE FUNCTION f_t() RETURNS {type_} DETERMINISTIC RETURN NULL;"
        ));
        assert_eq!(routine(&st, "f_t").returns.as_deref(), Some(expected));
    }
}

/// TS: … › RETURNS 의 CHARSET 은 스키마 기본 문자셋을 따르고, 직접 쓴 CHARSET·COLLATE 는 다시 뽑아 올리라고 안내한다
#[test]
fn returns_charset_follows_schema_defaults() {
    let with_defaults = |charset: &str, collation: Option<&str>| {
        let given = PartialApplyDefaults {
            charset: Some(charset.into()),
            collation: collation.map(str::to_owned),
        };
        initial_state(
            &shop_model(),
            "shop",
            resolve_defaults(&given).unwrap(),
            DEFAULT_SQL_MODE,
        )
    };
    let st = ok_on(
        with_defaults("latin1", None),
        "CREATE FUNCTION f_l() RETURNS VARCHAR(5) DETERMINISTIC RETURN 'a';",
    );
    assert_eq!(
        routine(&st, "f_l").returns.as_deref(),
        Some("varchar(5) CHARSET latin1")
    );
    let st = ok_on(
        with_defaults("utf8mb4", Some("utf8mb4_unicode_ci")),
        "CREATE FUNCTION f_u() RETURNS VARCHAR(5) DETERMINISTIC RETURN 'a';",
    );
    assert_eq!(
        routine(&st, "f_u").returns.as_deref(),
        Some("varchar(5) CHARSET utf8mb4 COLLATE utf8mb4_unicode_ci")
    );
    let f =
        failed("CREATE FUNCTION f_c() RETURNS VARCHAR(5) CHARSET latin1 DETERMINISTIC RETURN 'a';");
    assert_re_export_at(&f, 1, "CHARSET·COLLATE");
}

/// TS: … › 본문이 없거나 괄호가 없는 CREATE 는 1064 로 거부한다 (입력 모델은 그대로)
#[test]
fn create_without_body_or_parentheses_is_1064() {
    let f = failed("CREATE FUNCTION f_x() RETURNS INT DETERMINISTIC;");
    assert_eq!(f.index, 1);
    assert!(f.reason.contains("루틴 본문"), "{f:?}");
    assert!(f.reason.ends_with("(MySQL 1064)"), "{f:?}");
    let f = failed("CREATE FUNCTION f_y RETURNS INT DETERMINISTIC RETURN 1;");
    assert_eq!(f.index, 1);
    assert!(f.reason.ends_with("(MySQL 1064)"), "{f:?}");
}

/// TS: … › 현재 스키마로 한정한 루틴 이름은 테이블처럼 받고 이름만 남긴다. 다른 스키마는 거부한다 (백틱 안의 점은 이름의 일부다)
#[test]
fn names_qualified_by_the_current_schema_are_accepted() {
    for (ddl, name) in [
        (
            "CREATE FUNCTION shop.f_q() RETURNS INT DETERMINISTIC RETURN 1;",
            "f_q",
        ),
        ("CREATE PROCEDURE `shop` . `p_q`() SELECT 1;", "p_q"),
        (
            "CREATE DEFINER=`root`@`localhost` FUNCTION IF NOT EXISTS shop.f_q() RETURNS INT DETERMINISTIC RETURN 1;",
            "f_q",
        ),
    ] {
        let st = ok(ddl);
        let r = routine(&st, name);
        assert_eq!((r.name.as_str(), r.params.as_str()), (name, ""), "{ddl}");
    }
    let st =
        ok("CREATE FUNCTION IF NOT EXISTS `shop`.tax(a INT) RETURNS INT DETERMINISTIC RETURN a;");
    assert_eq!(st.model.routines.len(), 2);
    for ddl in [
        "CREATE FUNCTION other.f_q() RETURNS INT DETERMINISTIC RETURN 1;",
        "CREATE PROCEDURE `Shop`.p_q() SELECT 1;",
    ] {
        let f = failed(ddl);
        assert_eq!(f.index, 1, "{ddl}");
        assert!(f.reason.contains("다른 스키마"), "{f:?}");
    }
    let st = ok("CREATE FUNCTION `a.b`() RETURNS INT DETERMINISTIC RETURN 1;");
    let r = routine(&st, "a.b");
    assert_eq!((json!(r.kind), r.params.as_str()), (json!("function"), ""));
}

/// TS: … › NO_BACKSLASH_ESCAPES 세션: 백슬래시가 든 COMMENT 는 받지 않고, 그렇지 않은 루틴은 NBE 규칙으로 읽는다.
/// 문장 나누기가 SET 뒤 문장을 NBE 로 읽고, 루틴이 기억하는 세션 값은 상태에 둔다
#[test]
fn nbe_session_rejects_backslash_comments_and_reads_nbe_rules() {
    const NBE: &str = "SET sql_mode = 'NO_BACKSLASH_ESCAPES';\n";
    let f = failed_on(
        with_mode("NO_BACKSLASH_ESCAPES"),
        &format!(
            "{NBE}CREATE FUNCTION f_b() RETURNS INT DETERMINISTIC COMMENT 'C:\\new' RETURN 1;"
        ),
    );
    assert_re_export_at(&f, 2, "NO_BACKSLASH_ESCAPES");
    let st = ok_on(
        with_mode("NO_BACKSLASH_ESCAPES"),
        &format!("{NBE}CREATE FUNCTION f_b() RETURNS INT DETERMINISTIC COMMENT 'it''s' RETURN 1;"),
    );
    let plain = routine(&st, "f_b");
    assert_eq!(
        (
            plain.characteristics.comment.as_deref(),
            plain.sql_mode.as_deref()
        ),
        (Some("it's"), Some("NO_BACKSLASH_ESCAPES"))
    );
    let st = ok_on(
        with_mode("NO_BACKSLASH_ESCAPES"),
        &format!("{NBE}CREATE FUNCTION f_c() RETURNS VARCHAR(9) DETERMINISTIC RETURN 'a\\';"),
    );
    assert_eq!(routine(&st, "f_c").body, "RETURN 'a\\'");
    let st = ok("CREATE FUNCTION f_d() RETURNS INT DETERMINISTIC COMMENT 'C:\\new' RETURN 1;");
    assert_eq!(
        routine(&st, "f_d").characteristics.comment.as_deref(),
        Some("C:\new")
    );
}

/// TS: … › 구분자 덩어리에 루틴 하나만 받는다: %s
#[test]
fn one_routine_per_delimiter_chunk() {
    for script in [
        "DELIMITER ;;\nCREATE FUNCTION f() RETURNS INT RETURN 1; ALTER TABLE orders ADD c INT;\n",
        "DELIMITER ;;\nCREATE FUNCTION f() RETURNS INT DETERMINISTIC RETURN 1; ALTER TABLE orders ADD c INT;",
        "DELIMITER //\nCREATE FUNCTION f() RETURNS INT RETURN 1; DROP TABLE orders;\n//\nDELIMITER ;\n",
        "DELIMITER //\nCREATE FUNCTION f() RETURNS INT RETURN 1;\nDROP TABLE orders;\n//\nDELIMITER ;\n",
        "DELIMITER ;;\nCREATE PROCEDURE p() BEGIN SELECT 1; END; ALTER TABLE orders ADD c INT;\n",
        "DELIMITER $$\nCREATE PROCEDURE p() BEGIN SELECT 1; END; ALTER TABLE orders ADD c INT;\n",
        "DELIMITER //\nCREATE FUNCTION f() RETURNS INT DETERMINISTIC RETURN 1;\nCREATE FUNCTION g() RETURNS INT DETERMINISTIC RETURN 2;\n//\nDELIMITER ;\n",
        "CREATE FUNCTION f() RETURNS INT RETURN 1\\g ALTER TABLE orders ADD c INT;",
        "DELIMITER ;;\nCREATE FUNCTION IF NOT EXISTS tax(a INT) RETURNS INT RETURN a; DROP TABLE orders;\n",
    ] {
        assert_re_export_at(&failed(script), 1, "루틴 하나");
    }
}

/// TS: … › DELIMITER 줄 뒤의 주석·따옴표 인자도 mysql 클라이언트처럼 읽어 뒤 문장이 루틴에 딸려 가지 않는다 (리뷰 1회차 I-2)
#[test]
fn delimiter_arguments_keep_following_statements_out_of_the_routine() {
    for head in [
        "DELIMITER $$ -- 프로시저 시작",
        "DELIMITER $$ # 프로시저",
        "DELIMITER '$$'",
    ] {
        let script = format!(
            "{head}\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND$$\nDELIMITER ;\nALTER TABLE orders ADD COLUMN nick VARCHAR(20);\nDROP TABLE order_audit;\n"
        );
        let mut st = shop_state();
        let executed: Vec<String> = apply_to(&mut st, &script)
            .unwrap()
            .into_iter()
            .map(|c| c.executed)
            .collect();
        assert_eq!(
            executed,
            [
                "CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND",
                "ALTER TABLE orders ADD COLUMN nick VARCHAR(20)",
                "DROP TABLE order_audit"
            ],
            "{head}"
        );
        assert_eq!(routine(&st, "p").body, "BEGIN\n  SELECT 1;\nEND", "{head}");
    }
}

/// TS: … › 루틴 하나인 덩어리는 그대로 받는다 (라벨·끝 주석·문자열 속 ;)
#[test]
fn single_routine_chunks_are_kept() {
    let st = ok(&[
        "DELIMITER //",
        "CREATE PROCEDURE sp_l() lbl: BEGIN SELECT ';'; END lbl //",
        "CREATE FUNCTION fn_c2() RETURNS INT DETERMINISTIC RETURN 1; -- 끝\n//",
        "DELIMITER ;",
    ]
    .join("\n"));
    assert_eq!(
        [
            routine(&st, "sp_l").body.as_str(),
            routine(&st, "fn_c2").body.as_str()
        ],
        ["lbl: BEGIN SELECT ';'; END lbl", "RETURN 1; -- 끝"]
    );
}

/// TS: … › isCreateRoutine: FUNCTION·PROCEDURE 만 (DEFINER 가 있어도, 소문자여도) 루틴 생성문으로 본다
#[test]
fn is_create_routine_reads_function_and_procedure_only() {
    for ddl in [
        "CREATE FUNCTION f() RETURNS INT RETURN 1",
        "create definer = 'a'@'b' procedure p() select 1",
        "CREATE\n  PROCEDURE p() SELECT 1",
    ] {
        assert!(is_create_routine(ddl), "{ddl}");
    }
    for ddl in [
        "CREATE TABLE function (a INT)",
        "CREATE AGGREGATE FUNCTION f RETURNS INT SONAME \"x.so\"",
        "CREATE FUNCTIONS_X",
        "CREATE VIEW v AS SELECT 1",
        "DROP FUNCTION f",
    ] {
        assert!(!is_create_routine(ddl), "{ddl}");
    }
}

/// 조사 §5.2 (object-stmt :13): JS 의 \s(U+FEFF 는 들고 U+0085·U+200B 는 빠진다)·\S(ASCII 밖 글자도)·\b(ASCII 낱말 경계)·/i(ASCII 만 — 'ſ' 는 'F' 가 아니다).
/// TS 탐침 값 (probe/values.ts os_is_create_routine)
#[test]
fn is_create_routine_matches_ts_probe() {
    for (ddl, want) in [
        ("CREATE\u{A0}FUNCTION f() RETURNS INT RETURN 1", true),
        ("CREATE\u{3000}PROCEDURE p() SELECT 1", true),
        ("CREATE\u{FEFF}PROCEDURE p() SELECT 1", true),
        ("CREATE\u{85}PROCEDURE p() SELECT 1", false),
        ("CREATE\u{200B}PROCEDURE p() SELECT 1", false),
        ("CREATE FUNCTION\u{E9}() RETURNS INT RETURN 1", true),
        ("CREATE FUNCTION_x() RETURNS INT RETURN 1", false),
        ("CREATE FUNCTION1 f()", false),
        ("CREATE DEFINER=\u{A0}x\u{A0}PROCEDURE p() SELECT 1", true),
        ("CREATE DEFINER = 한@😀 PROCEDURE p() SELECT 1", true),
        ("CREATE DEFINER=x\u{85}y PROCEDURE p() SELECT 1", true),
        ("create procedure p() select 1", true),
        ("CREATE PROCEDURE", true),
        ("CREATE PROCEDURE\u{2028}p() SELECT 1", true),
        (" CREATE PROCEDURE p() SELECT 1", false),
        ("CREATE DEFINER=PROCEDURE p() SELECT 1", false),
        ("CREATE \u{17F}UNCTION f() RETURNS INT RETURN 1", false),
        ("CREATE DEFINER = `a` @ `b` PROCEDURE p() SELECT 1", false),
    ] {
        assert_eq!(is_create_routine(ddl), want, "{ddl:?}");
    }
}

/// TS: 손으로 쓴 기본값 특성 › %s 는 저장하지 않는다 (함수·프로시저)
#[test]
fn default_characteristics_are_not_stored() {
    for clause in [
        "LANGUAGE SQL",
        "NOT DETERMINISTIC",
        "CONTAINS SQL",
        "SQL SECURITY DEFINER",
        "COMMENT ''",
    ] {
        let procedure = format!("CREATE PROCEDURE p_d() {clause} SELECT 1;");
        assert_eq!(characteristics_of(&procedure, "p_d"), json!({}), "{clause}");
        let function = format!("CREATE FUNCTION f_d() RETURNS INT {clause} RETURN 1;");
        assert_eq!(characteristics_of(&function, "f_d"), json!({}), "{clause}");
    }
}

/// TS: … › 다섯 가지를 함께 써도 저장하지 않는다
#[test]
fn all_five_default_characteristics_together_are_not_stored() {
    let all = "LANGUAGE SQL NOT DETERMINISTIC CONTAINS SQL SQL SECURITY DEFINER COMMENT ''";
    let procedure = format!("CREATE PROCEDURE p_d() {all} SELECT 1;");
    assert_eq!(characteristics_of(&procedure, "p_d"), json!({}));
    let function = "CREATE FUNCTION f_d() RETURNS INT COMMENT '' SQL SECURITY DEFINER CONTAINS SQL NOT DETERMINISTIC LANGUAGE SQL RETURN 1;";
    assert_eq!(characteristics_of(function, "f_d"), json!({}));
}

/// TS: … › 기본값이 아닌 %s 는 SHOW CREATE 가 찍는 그대로 남긴다
#[test]
fn non_default_characteristics_are_kept() {
    for (clause, expected) in [
        ("DETERMINISTIC", json!({ "deterministic": true })),
        ("NO SQL", json!({ "dataAccess": "NO SQL" })),
        ("READS SQL DATA", json!({ "dataAccess": "READS SQL DATA" })),
        (
            "MODIFIES SQL DATA",
            json!({ "dataAccess": "MODIFIES SQL DATA" }),
        ),
        ("SQL SECURITY INVOKER", json!({ "security": "INVOKER" })),
        ("COMMENT 'x'", json!({ "comment": "x" })),
    ] {
        let script = format!("CREATE PROCEDURE p_k() {clause} SELECT 1;");
        assert_eq!(characteristics_of(&script, "p_k"), expected, "{clause}");
    }
}

/// TS: … › 기본값과 아닌 것이 섞이면 기본값만 뺀다 (키 차례는 보지 않는다 — 판정 1)
#[test]
fn mixed_characteristics_keep_only_non_defaults() {
    let script = "CREATE FUNCTION f_k(a INT) RETURNS INT LANGUAGE SQL NOT DETERMINISTIC READS SQL DATA SQL SECURITY INVOKER COMMENT 'c' RETURN a;";
    assert_eq!(
        characteristics_of(script, "f_k"),
        json!({ "dataAccess": "READS SQL DATA", "security": "INVOKER", "comment": "c" })
    );
}

/// TS: … › 기본값을 덧붙여 쓴 CREATE 는 덧붙이지 않은 CREATE 와 같은 모델이고, print·parse 왕복이 그대로다
#[test]
fn spelled_defaults_equal_plain_and_round_trip() {
    let plain = ok("CREATE FUNCTION f_r(a INT) RETURNS INT DETERMINISTIC RETURN a;");
    let spelled = ok(
        "CREATE FUNCTION f_r(a INT) RETURNS INT LANGUAGE SQL DETERMINISTIC CONTAINS SQL SQL SECURITY DEFINER COMMENT '' RETURN a;",
    );
    let (plain, spelled) = (routine(&plain, "f_r"), routine(&spelled, "f_r"));
    let canonical = |r: &Routine| canonical_json(&json_of(r));
    assert_eq!(canonical(spelled), canonical(plain));
    let again = Routine {
        sql_mode: spelled.sql_mode.clone(),
        ..parse_routine(&print_routine(spelled, false), &LexMode::default()).unwrap()
    };
    assert_eq!(canonical(&again), canonical(spelled));
}

/// TS: … › 덤프에서 읽은 루틴을 기본값을 덧붙여 다시 만들어도 diff 에 변경으로 나오지 않는다 (빈 COMMENT 포함)
#[test]
fn recreated_dump_routine_with_spelled_defaults_is_no_change() {
    let script = [
        "DROP PROCEDURE mark_paid;",
        "DELIMITER $$",
        "CREATE PROCEDURE mark_paid(IN p_id int) LANGUAGE SQL NOT DETERMINISTIC MODIFIES SQL DATA SQL SECURITY DEFINER COMMENT ''",
        "BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END$$",
        "DELIMITER ;",
    ]
    .join("\n");
    let st = ok(&script);
    assert!(
        diff_schemas(&shop_model(), &st.model, &[])
            .routines
            .is_empty()
    );
}

/// TS: … › NO_BACKSLASH_ESCAPES 세션의 빈 COMMENT 는 본문에 백슬래시가 있어도 받는다
#[test]
fn nbe_session_accepts_empty_comment_with_backslash_body() {
    let script = "SET sql_mode = 'NO_BACKSLASH_ESCAPES';\nCREATE FUNCTION f_e() RETURNS VARCHAR(9) DETERMINISTIC COMMENT '' RETURN 'a\\';";
    let st = ok_on(with_mode("NO_BACKSLASH_ESCAPES"), script);
    assert_eq!(
        serde_json::to_value(&routine(&st, "f_e").characteristics).unwrap(),
        json!({ "deterministic": true })
    );
}

/// TS: DROP FUNCTION·PROCEDURE › 스키마를 붙인 이름은 이 스키마일 때만 받는다; 종류가 다르면 없는 것이다 (1305)
#[test]
fn drop_routine_takes_current_schema_names_and_kinds() {
    assert_eq!(names(&ok("DROP FUNCTION shop.tax;")), ["mark_paid"]);
    assert_eq!(names(&ok("DROP PROCEDURE `shop`.`MARK_PAID`;")), ["tax"]);
    assert!(failed("DROP FUNCTION other.tax;").reason.contains("other"));
    assert!(failed("DROP FUNCTION mark_paid;").reason.contains("1305"));
    assert_eq!(
        ok("DROP FUNCTION IF EXISTS mark_paid;")
            .model
            .routines
            .len(),
        2
    );
}

/// TS: … › 이름 뒤에 다른 내용이 있으면 1064 로 거부한다
#[test]
fn drop_routine_rejects_trailing_content() {
    let f = failed("DROP FUNCTION tax, mark_paid;");
    assert_eq!(f.index, 1);
    assert!(f.reason.contains("(MySQL 1064)"), "{f:?}");
    assert!(
        failed("DROP PROCEDURE mark_paid CASCADE;")
            .reason
            .contains("(MySQL 1064)")
    );
}

/// TS: … › 지운 루틴이 다시 만들어지면 새 정의가 된다 (DROP 후 CREATE)
#[test]
fn dropped_routine_can_be_created_again() {
    let st =
        ok("DROP FUNCTION tax; CREATE FUNCTION tax(b INT) RETURNS INT DETERMINISTIC RETURN b + 1;");
    let r = routine(&st, "tax");
    assert_eq!(
        (r.params.as_str(), r.returns.as_deref(), r.body.as_str()),
        ("b INT", Some("int"), "RETURN b + 1")
    );
}

/// TS: DROP VIEW › 스키마를 붙인 이름과 RESTRICT·CASCADE 를 받고, 입력 모델은 그대로다
#[test]
fn drop_view_takes_qualified_names_and_restrict_or_cascade() {
    assert_eq!(
        view_names(&ok("DROP VIEW shop.big_paid RESTRICT;")),
        ["paid_orders"]
    );
    assert!(
        ok("DROP VIEW paid_orders, `big_paid` CASCADE;")
            .model
            .views
            .is_empty()
    );
}

/// TS: … › 하나라도 없으면(IF EXISTS 제외) 아무것도 지우지 않고 없는 이름을 모두 알려 준다
#[test]
fn drop_view_names_every_missing_view() {
    let f = failed("DROP VIEW big_paid, nope, nada;");
    assert_eq!(f.index, 1);
    assert!(f.reason.contains("`nope`, `nada`"), "{f:?}");
    assert!(f.reason.contains("(MySQL 1051)"), "{f:?}");
    assert!(failed("DROP VIEW other.big_paid;").reason.contains("other"));
    // 처리기는 지우기 전에 멈춘다 (applyScript 는 실패하면 상태를 통째로 버린다)
    let mut st = shop_state();
    assert!(apply_to(&mut st, "DROP VIEW big_paid, nope;").is_err());
    assert_eq!(view_names(&st), ["paid_orders", "big_paid"]);
}

/// 조사 §5.2 (object-stmt :13-16·:25·:54·:97): createRoutine 을 바로 부른 TS 결과 — 정규식의 JS \s·\S·\w(ASCII 만)·\b, IF NOT EXISTS 를 뗀 '$1',
/// 끝 ';' 사이의 JS 공백(/^\s*$/ — U+0085 는 공백이 아니다), 특성의 차례(Object.fromEntries — 판정 1 로 키 차례는 보지 않는다)
#[test]
fn create_routine_matches_ts_probe() {
    for (ddl, nbe, want) in OS_DIRECT {
        let mut st = shop_state();
        let got = create_routine(&mut st, ddl, *nbe)
            .map(|()| {
                st.model
                    .routines
                    .iter()
                    .map(|r| canonical_json(&json_of(r)))
                    .collect::<Vec<_>>()
            })
            .map_err(|e| [e.kind.to_owned(), e.message]);
        let want = want
            .map(|rs| rs.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
            .map_err(|e| e.map(str::to_owned));
        assert_eq!(got, want, "{ddl:?}");
    }
}

mod ts_values;
use ts_values::*;
