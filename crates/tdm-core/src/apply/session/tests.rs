//! test/apply/session.test.ts 의 applySet 경우 (applyScript 를 쓰는 경우는 Task 13 까지 TS 에 남는다) 와 §5.2 위험
use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::apply::state::initial_state;
use crate::apply::types::MYSQL_DEFAULTS;
use crate::lexer::tokenize;
use crate::model::SchemaModel;

mod server;

const RELAXED: &str = "STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";

fn state(initial: &str) -> State {
    let empty: SchemaModel =
        serde_json::from_str(r#"{"name":"shop","tables":[],"views":[],"routines":[]}"#).unwrap();
    initial_state(&empty, "shop", MYSQL_DEFAULTS.clone(), initial)
}

fn fresh() -> State {
    state(DEFAULT_SQL_MODE)
}

fn set_in(st: &mut State, sql: &str) -> Result<(), CoreError> {
    let toks = tokenize(sql)?;
    apply_set(st, &mut Cursor::new(&toks, sql))
}

fn set(st: &mut State, sql: &str) {
    set_in(st, sql).unwrap_or_else(|e| panic!("{sql}: {}", e.message));
}

/// TS messageOf: 줄마다 SET 을 적용하다 처음 난 오류의 문구
fn message_of(st: &mut State, sql: &str) -> String {
    for one in sql.split('\n') {
        if let Err(e) = set_in(st, one) {
            return e.message;
        }
    }
    panic!("예외가 나지 않았습니다: {sql}")
}

fn known(v: &str) -> SessionValue {
    SessionValue::Known(v.to_owned())
}

/// apply_set 이 바꿀 수 있는 세션 필드 (TS `expect(st).toEqual(freshState())`)
type Session = (
    (bool, Option<String>, String, Option<String>, bool),
    (BTreeSet<String>, bool, [SessionValue; 4]),
    (
        bool,
        Option<String>,
        BTreeMap<String, String>,
        BTreeSet<String>,
    ),
    Option<String>,
);

fn session(st: &State) -> Session {
    (
        (
            st.fk_checks,
            st.fk_checks_unknown.clone(),
            st.sql_mode.clone(),
            st.sql_mode_unknown.clone(),
            st.sql_mode_guessed,
        ),
        (
            st.guessed_sql_modes.iter().cloned().collect(),
            st.server_sql_mode_changed,
            [
                st.client_charset.clone(),
                st.connection_charset.clone(),
                st.connection_collation.clone(),
                st.results_charset.clone(),
            ],
        ),
        (
            st.time_zone_utc,
            st.time_zone_unknown.clone(),
            st.saved
                .iter()
                .map(|(k, v)| (k.clone(), format!("{v:?}")))
                .collect(),
            st.forgotten.iter().cloned().collect(),
        ),
        st.stored_call.clone(),
    )
}

#[test]
fn set_tracks_fk_checks_save_restore_and_sql_mode_with_default() {
    let mut st = fresh();
    set(
        &mut st,
        "SET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0",
    );
    assert!(!st.fk_checks);
    set(&mut st, "SET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS");
    assert!(st.fk_checks);
    set(
        &mut st,
        "SET SESSION sql_mode = 'no_zero_date,strict_trans_tables'",
    );
    assert_eq!(st.sql_mode, "STRICT_TRANS_TABLES,NO_ZERO_DATE");
    set(&mut st, "SET @@session.sql_mode = DEFAULT");
    assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
    set(&mut st, "SET NAMES utf8mb4, time_zone = '+00:00'");
    assert!(st.fk_checks);
}

#[test]
fn session_expression_values_are_refused_and_unsaved_variables_become_unknown() {
    let mut st = fresh();
    for sql in [
        "SET sql_mode = CONCAT(@@sql_mode, ',X')",
        "SET sql_mode = REPLACE(@@sql_mode, 'NO_ZERO_DATE', '')",
    ] {
        let e = set_in(&mut st, sql).unwrap_err();
        assert_eq!(e.kind, "ApplyFailure", "{sql}");
    }
    set(&mut st, "SET FOREIGN_KEY_CHECKS = @never_saved");
    assert_eq!(
        st.fk_checks_unknown.as_deref(),
        Some(
            "앞의 `SET FOREIGN_KEY_CHECKS = @never_saved` 문장이 세션 FOREIGN_KEY_CHECKS 를 알 수 없는 값으로 정했습니다 — 값을 저장하지 않은 변수입니다: @never_saved"
        )
    );
    set(&mut st, "SET FOREIGN_KEY_CHECKS = 0");
    assert!(!st.fk_checks);
    assert_eq!(st.fk_checks_unknown, None);
}

#[test]
fn expression_tail_is_cut_from_the_token_to_the_end_of_source() {
    let message = message_of(&mut fresh(), "SET sql_mode = CONCAT(@@sql_mode, ',X')");
    assert_eq!(
        message,
        "SET 값은 리터럴·@변수·@@변수만 받습니다: (@@sql_mode, ',X')"
    );
}

/// 처음 세션 SQL_MODE 를 RELAXED 로 두고 세션 값을 NO_ENGINE_SUBSTITUTION 으로 바꾼 상태
fn changed() -> State {
    let mut st = state(RELAXED);
    set(&mut st, "SET sql_mode = 'NO_ENGINE_SUBSTITUTION'");
    st
}

#[test]
fn session_default_returns_to_initial_session_sql_mode() {
    for sql in [
        "SET sql_mode = DEFAULT",
        "SET SESSION sql_mode = DEFAULT",
        "SET LOCAL sql_mode = default",
        "SET @@sql_mode = DEFAULT",
        "SET @@SESSION.sql_mode = DEFAULT",
        "SET @@local.SQL_MODE = DEFAULT",
        "SET NAMES utf8mb4, sql_mode = DEFAULT",
    ] {
        let mut st = changed();
        set(&mut st, sql);
        assert_eq!(st.sql_mode, RELAXED, "{sql}");
    }
}

#[test]
fn global_default_changes_server_value_only() {
    let mut st = changed();
    set(&mut st, "SET GLOBAL sql_mode = DEFAULT");
    assert_eq!(st.sql_mode, "NO_ENGINE_SUBSTITUTION");
}

#[test]
fn default_without_initial_sql_mode_is_mysql_default() {
    let mut st = fresh();
    set(&mut st, "SET sql_mode = 'NO_ENGINE_SUBSTITUTION'");
    set(&mut st, "SET SESSION sql_mode = DEFAULT");
    assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
}

#[test]
fn fk_checks_values_turn_checks_off_and_on() {
    for value in ["FALSE", "false", "'FALSE'", "0", "OFF", "off", "'Off'"] {
        let mut st = fresh();
        set(&mut st, &format!("SET FOREIGN_KEY_CHECKS = {value}"));
        assert!(!st.fk_checks, "{value}");
    }
    for value in ["TRUE", "true", "'TRUE'", "1", "ON", "on", "'On'"] {
        let mut st = fresh();
        set(&mut st, "SET FOREIGN_KEY_CHECKS = 0");
        set(&mut st, &format!("SET FOREIGN_KEY_CHECKS = {value}"));
        assert!(st.fk_checks, "{value}");
    }
}

#[test]
fn fk_checks_session_system_and_user_variable_forms() {
    let mut st = fresh();
    set(&mut st, "SET SESSION foreign_key_checks = FALSE");
    assert!(!st.fk_checks);
    set(&mut st, "SET @@session.foreign_key_checks = TRUE");
    assert!(st.fk_checks);
    set(&mut st, "SET @fk = FALSE");
    set(&mut st, "SET FOREIGN_KEY_CHECKS = @fk");
    assert!(!st.fk_checks);
    // 한 문장 안의 앞 대입은 뒤 대입이 읽는 값을 바꾸지 않는다 (리뷰 11회차 Claude F2)
    set(&mut st, "SET @fk = 1");
    set(&mut st, "SET @fk = FALSE, FOREIGN_KEY_CHECKS = @fk");
    assert!(st.fk_checks);
    assert_eq!(st.saved.get("@fk"), Some(&known("FALSE")));
}

#[test]
fn fk_checks_bad_values_are_refused_without_change() {
    for value in ["2", "NULL", "'x'", "''", "maybe"] {
        let mut st = fresh();
        let message = message_of(&mut st, &format!("SET FOREIGN_KEY_CHECKS = {value}"));
        assert!(message.contains("(MySQL 1231)"), "{value}: {message}");
        assert!(st.fk_checks);
    }
    let mut st = fresh();
    let e = set_in(&mut st, "SET FOREIGN_KEY_CHECKS = DEFAULT").unwrap_err();
    assert_eq!(e.kind, "ApplyFailure");
    assert!(st.fk_checks);
}

const COMBINATION_MODES: [&str; 2] = ["ANSI", "TRADITIONAL"];
const DDL_MODES: [&str; 2] = ["REAL_AS_FLOAT", "ANSI_QUOTES"];

fn single_modes() -> Vec<&'static str> {
    SQL_MODES
        .into_iter()
        .filter(|m| !COMBINATION_MODES.contains(m) && !DDL_MODES.contains(m))
        .collect()
}

#[test]
fn ddl_modes_are_refused_even_mixed_or_lowercase() {
    for name in DDL_MODES {
        for value in [
            name.to_owned(),
            format!("STRICT_TRANS_TABLES,{}", name.to_lowercase()),
        ] {
            let mut st = fresh();
            let message = message_of(&mut st, &format!("SET SQL_MODE = '{value}'"));
            assert!(message.contains(name), "{message}");
            assert!(message.ends_with(RE_EXPORT), "{message}");
            assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
        }
    }
}

#[test]
fn single_modes_are_accepted_in_lowercase() {
    for name in single_modes() {
        let mut st = fresh();
        set(
            &mut st,
            &format!("SET SQL_MODE = '{}'", name.to_lowercase()),
        );
        assert_eq!(st.sql_mode, name);
    }
}

#[test]
fn td_export_header_and_trailer_save_and_restore() {
    let mut st = fresh();
    set(
        &mut st,
        "SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO'",
    );
    assert_eq!(st.sql_mode, "NO_AUTO_VALUE_ON_ZERO");
    set(&mut st, "SET SQL_MODE = @OLD_SQL_MODE");
    assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
}

#[test]
fn empty_values_and_items_are_skipped() {
    let mut st = fresh();
    set(&mut st, "SET SQL_MODE = ''");
    assert_eq!(st.sql_mode, "");
    set(&mut st, "SET SQL_MODE = 'STRICT_TRANS_TABLES,'");
    assert_eq!(st.sql_mode, "STRICT_TRANS_TABLES");
    set(&mut st, "SET SQL_MODE = ',,'");
    assert_eq!(st.sql_mode, "");
}

#[test]
fn unknown_sql_mode_values_are_refused_without_change() {
    for value in [
        "'FOO'",
        "'STRICT_TRANS_TABLES,FOO'",
        "NULL",
        "'MAXDB'",
        "'NO_AUTO_CREATE_USER'",
        "'STRICT_TRANS_TABLES, ANSI_QUOTES'",
        "' ANSI_QUOTES'",
        "ON",
    ] {
        let mut st = fresh();
        let message = message_of(&mut st, &format!("SET SQL_MODE = {value}"));
        assert!(message.contains("(MySQL 1231)"), "{value}: {message}");
        assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
    }
}

#[test]
fn sql_mode_is_stored_in_mysql_order_once_per_name() {
    let mut st = fresh();
    set(
        &mut st,
        "SET SQL_MODE = 'NO_ENGINE_SUBSTITUTION,STRICT_TRANS_TABLES,ONLY_FULL_GROUP_BY,strict_trans_tables,NO_ZERO_DATE'",
    );
    assert_eq!(
        st.sql_mode,
        "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_DATE,NO_ENGINE_SUBSTITUTION"
    );
    let singles = single_modes();
    let reversed: Vec<&str> = singles.iter().rev().copied().collect();
    let mut st = fresh();
    set(&mut st, &format!("SET SQL_MODE = '{}'", reversed.join(",")));
    assert_eq!(st.sql_mode, singles.join(","));
    let defaults: Vec<&str> = DEFAULT_SQL_MODE.split(',').rev().collect();
    let mut st = fresh();
    set(&mut st, &format!("SET SQL_MODE = '{}'", defaults.join(",")));
    assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
}

#[test]
fn system_sql_mode_save_and_restore_keeps_value() {
    let mut st = fresh();
    set(
        &mut st,
        "SET @OLD_MODE = @@SQL_MODE, SQL_MODE = 'NO_BACKSLASH_ESCAPES,PIPES_AS_CONCAT'",
    );
    assert_eq!(st.sql_mode, "PIPES_AS_CONCAT,NO_BACKSLASH_ESCAPES");
    set(&mut st, "SET @CUR_MODE = @@SQL_MODE, SQL_MODE = @OLD_MODE");
    assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
    set(&mut st, "SET SQL_MODE = @CUR_MODE");
    assert_eq!(st.sql_mode, "PIPES_AS_CONCAT,NO_BACKSLASH_ESCAPES");
}

#[test]
fn combination_modes_are_refused_without_change() {
    for name in COMBINATION_MODES {
        for value in [
            name.to_owned(),
            name.to_lowercase(),
            format!("STRICT_TRANS_TABLES,{name}"),
            format!("{name},NO_ENGINE_SUBSTITUTION"),
        ] {
            let mut st = fresh();
            let message = message_of(&mut st, &format!("SET SQL_MODE = '{value}'"));
            assert!(message.contains(name), "{value}: {message}");
            assert!(message.ends_with(RE_EXPORT), "{value}");
            assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
        }
    }
    for name in ["ORACLE", "DB2", "MSSQL", "POSTGRESQL"] {
        let message = message_of(&mut fresh(), &format!("SET SQL_MODE = '{name}'"));
        assert!(message.contains("(MySQL 1231)"), "{message}");
    }
}

#[test]
fn resolve_sql_mode_orders_uppercases_and_dedups() {
    assert_eq!(
        resolve_sql_mode("no_zero_date,,strict_trans_tables,NO_ZERO_DATE").unwrap(),
        "STRICT_TRANS_TABLES,NO_ZERO_DATE"
    );
    assert_eq!(resolve_sql_mode("").unwrap(), "");
    assert_eq!(
        resolve_sql_mode(DEFAULT_SQL_MODE).unwrap(),
        DEFAULT_SQL_MODE
    );
    assert_eq!(resolve_sql_mode("DEFAULT").unwrap(), DEFAULT_SQL_MODE);
    for mode in [
        "NO_SUCH_MODE",
        "ANSI",
        "TRADITIONAL",
        "REAL_AS_FLOAT",
        "ANSI_QUOTES",
    ] {
        let e = resolve_sql_mode(mode).unwrap_err();
        assert_eq!(e.kind, "ApplyFailure");
        assert_eq!(
            e.message,
            message_of(&mut fresh(), &format!("SET SQL_MODE = '{mode}'"))
        );
    }
}

/// §5.2: to_uppercase 는 JS toUpperCase 와 같고 (ſ → S, ı → I, ß → SS), 문구에는 쓴 차례에서 처음 걸린 이름이 들어간다 (Set 넣은 차례)
#[test]
fn resolve_sql_mode_uses_js_uppercase_and_first_offending_name() {
    assert_eq!(
        resolve_sql_mode("ſtrict_trans_tables,ıgnore_space").unwrap(),
        "IGNORE_SPACE,STRICT_TRANS_TABLES"
    );
    let message = |v: &str| resolve_sql_mode(v).unwrap_err().message;
    assert_eq!(
        message("straße"),
        "SQL_MODE 에 쓸 수 없는 값입니다: STRASSE (MySQL 1231)"
    );
    assert_eq!(
        message("ANSI,FOO,BAR"),
        "SQL_MODE 에 쓸 수 없는 값입니다: FOO (MySQL 1231)"
    );
    assert_eq!(
        message("ANSI_QUOTES,traditional,ANSI"),
        format!(
            "SQL_MODE TRADITIONAL 는 다른 모드 여럿을 묶은 이름이라 받을 수 없습니다 — {RE_EXPORT}"
        )
    );
    assert_eq!(
        message("ansi_quotes,REAL_AS_FLOAT,ANSI_QUOTES"),
        format!(
            "SQL_MODE ANSI_QUOTES 는 이후 테이블 정의를 다르게 읽게 해 받을 수 없습니다 — {RE_EXPORT}"
        )
    );
    // 공백은 지우지 않는다 (이름 앞 공백이 문구에 그대로 들어가 두 칸이 된다)
    assert_eq!(
        message("STRICT_TRANS_TABLES, NO_ZERO_DATE"),
        "SQL_MODE 에 쓸 수 없는 값입니다:  NO_ZERO_DATE (MySQL 1231)"
    );
    // 대문자 DEFAULT 만 기본 모드다
    assert_eq!(
        message("default"),
        "SQL_MODE 에 쓸 수 없는 값입니다: DEFAULT (MySQL 1231)"
    );
}

#[test]
fn dispatch_resolves_sql_mode_and_refuses_non_strings() {
    let ok = dispatch("resolveSqlMode", &[Value::String("no_zero_date".into())]);
    assert_eq!(ok.unwrap().unwrap(), Value::String("NO_ZERO_DATE".into()));
    let e = dispatch("resolveSqlMode", &[Value::String("ANSI".into())])
        .unwrap()
        .unwrap_err();
    assert_eq!(e.kind, "ApplyFailure");
    let boundary = dispatch("resolveSqlMode", &[]).unwrap().unwrap_err();
    assert_eq!(boundary.kind, "Error");
    assert!(dispatch("applySet", &[]).is_none());
}

const SCHEMA_VARIABLE_NAMES: [&str; 10] = SCHEMA_VARIABLES;

#[test]
fn schema_variables_are_refused_in_every_form() {
    for name in SCHEMA_VARIABLE_NAMES {
        let message = message_of(&mut fresh(), &format!("SET {name} = 1"));
        assert!(
            message.contains(name) && message.ends_with(RE_EXPORT),
            "{message}"
        );
    }
    for sql in [
        "SET SESSION default_storage_engine = MyISAM",
        "SET LOCAL default_storage_engine = MyISAM",
        "SET @@default_storage_engine = MyISAM",
        "SET @@session.default_storage_engine = MyISAM",
        "SET @@local.default_storage_engine = MyISAM",
        "SET Default_Storage_Engine = MyISAM",
        "SET NAMES utf8mb4, time_zone = '+00:00', sql_require_primary_key = ON",
        "SET @@session.innodb_strict_mode = OFF",
    ] {
        assert!(message_of(&mut fresh(), sql).contains(RE_EXPORT), "{sql}");
    }
}

#[test]
fn other_session_variables_are_ignored() {
    let mut st = fresh();
    set(
        &mut st,
        "SET time_zone = '+00:00', unique_checks = 0, autocommit = 1, @@session.sql_notes = 0, default_tmp_storage_engine = InnoDB, lc_time_names = 'ko_KR'",
    );
    assert!(st.fk_checks);
    assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
}

#[test]
fn non_schema_sets_are_ignored() {
    for sql in [
        "SET TRANSACTION ISOLATION LEVEL READ COMMITTED",
        "SET SESSION TRANSACTION ISOLATION LEVEL SERIALIZABLE",
        "SET GLOBAL TRANSACTION READ ONLY",
        "SET LOCAL TRANSACTION READ WRITE, ISOLATION LEVEL REPEATABLE READ",
        "set transaction isolation level read uncommitted",
        "SET PERSIST TRANSACTION ISOLATION LEVEL READ COMMITTED",
        "SET PERSIST_ONLY TRANSACTION READ ONLY",
        "SET ROLE ALL",
        "SET ROLE NONE",
        "SET ROLE DEFAULT",
        "SET ROLE 'r1', `r2`@'%'",
        "SET ROLE ALL EXCEPT 'r1'@'localhost'",
        "SET DEFAULT ROLE ALL TO 'u'@'%'",
        "SET DEFAULT ROLE NONE TO u, v@localhost",
        "SET DEFAULT ROLE r1, r2 TO CURRENT_USER()",
        "SET RESOURCE GROUP rg",
        "SET RESOURCE GROUP rg FOR 1, 2",
        "set resource group USR_default",
    ] {
        let mut st = fresh();
        set(&mut st, sql);
        assert_eq!(session(&st), session(&fresh()), "{sql}");
    }
}

#[test]
fn bare_non_schema_keywords_are_1064() {
    for sql in [
        "SET TRANSACTION",
        "SET GLOBAL TRANSACTION",
        "SET SESSION TRANSACTION",
        "set local transaction",
        "SET PERSIST TRANSACTION",
        "SET PERSIST_ONLY TRANSACTION",
        "SET ROLE",
        "SET DEFAULT ROLE",
        "SET RESOURCE GROUP",
    ] {
        let message = message_of(&mut fresh(), sql);
        assert!(message.contains("(MySQL 1064)"), "{message}");
        assert!(
            message.contains(&format!("{} 뒤에", sql.to_uppercase())),
            "{message}"
        );
    }
}

#[test]
fn non_assignment_sets_are_refused_with_readable_message() {
    for sql in ["SET autocommit 1", "SET @x 1"] {
        let message = message_of(&mut fresh(), sql);
        assert!(message.contains("'변수 = 값' 꼴이 아닌 SET 은 받지 않습니다"));
        assert!(!message.contains("':' 필요"));
        assert!(message.ends_with(RE_EXPORT), "{message}");
    }
    assert_eq!(
        message_of(&mut fresh(), "SET a := 1, b : 2"),
        format!("'변수 = 값' 꼴이 아닌 SET 은 받지 않습니다: SET b : 2 … — {RE_EXPORT}")
    );
    assert_eq!(
        message_of(&mut fresh(), "SET b :"),
        format!("'변수 = 값' 꼴이 아닌 SET 은 받지 않습니다: SET b : … — {RE_EXPORT}")
    );
}

#[test]
fn system_reads_and_user_variable_swaps_read_values_before_statement() {
    let mut st = fresh();
    set(
        &mut st,
        "SET FOREIGN_KEY_CHECKS = 0, @fk = @@FOREIGN_KEY_CHECKS",
    );
    assert!(!st.fk_checks);
    assert_eq!(st.saved.get("@fk"), Some(&known("1")));
    set(&mut st, "SET @a = 'x', @b = 'y'");
    set(&mut st, "SET @a = @b, @b = @a");
    assert_eq!(st.saved.get("@a"), Some(&known("y")));
    assert_eq!(st.saved.get("@b"), Some(&known("x")));
}

#[test]
fn integer_zero_and_false_are_empty_sql_mode() {
    for sql in [
        "SET sql_mode = 0",
        "SET SESSION sql_mode = 00",
        "SET @@sql_mode = 0",
        "SET sql_mode = FALSE",
        "SET SESSION sql_mode = false",
        "SET @@sql_mode = False",
    ] {
        let mut st = fresh();
        set(&mut st, sql);
        assert_eq!(st.sql_mode, "", "{sql}");
        assert_eq!(st.sql_mode_unknown, None);
    }
}

#[test]
fn other_numbers_and_true_are_refused_without_error_number() {
    let has_errno = |m: &str| {
        m.match_indices("(MySQL ").any(|(k, _)| {
            let rest = &m[k + "(MySQL ".len()..];
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            digits > 0 && rest.as_bytes().get(digits) == Some(&b')')
        })
    };
    for sql in [
        "SET sql_mode = 1",
        "SET sql_mode = 4",
        "SET sql_mode = 0.0",
        "SET sql_mode = 0x00",
        "SET @m = 0, @n = '5'\nSET sql_mode = @m",
        "SET @n = '5'\nSET sql_mode = @n",
        "SET sql_mode = TRUE",
        "SET sql_mode = true",
        "SET @f = FALSE\nSET sql_mode = @f",
        "SET @t = TRUE\nSET sql_mode = @t",
    ] {
        let mut st = fresh();
        let message = message_of(&mut st, sql);
        assert!(message.contains("숫자"), "{sql}: {message}");
        assert!(!has_errno(&message), "{sql}: {message}");
        assert!(message.ends_with(RE_EXPORT), "{message}");
        assert_eq!(st.sql_mode, DEFAULT_SQL_MODE);
    }
    assert_eq!(
        message_of(&mut fresh(), "SET sql_mode = TRUE"),
        format!(
            "SQL_MODE 를 TRUE(정수 1) 로 쓰면 MySQL 이 모드 비트로 읽습니다 — 0(빈 모드) 밖의 숫자는 받지 않습니다 — {RE_EXPORT}"
        )
    );
    assert_eq!(
        message_of(&mut fresh(), "SET @f = FALSE\nSET sql_mode = @f"),
        format!(
            "SQL_MODE 에 넣은 변수 값 FALSE(정수 0) 가 숫자입니다 — MySQL 은 정수면 모드 비트로 읽고 문자열이면 1231 로 거부하는데, 이 도구는 변수 값이 정수인지 따라가지 않습니다 — {RE_EXPORT}"
        )
    );
}

#[test]
fn quoted_zero_and_false_are_mode_names_1231() {
    for sql in ["SET sql_mode = '0'", "SET sql_mode = 'false'"] {
        assert!(
            message_of(&mut fresh(), sql).contains("(MySQL 1231)"),
            "{sql}"
        );
    }
}

fn timestamp_default(st: &State) -> Result<(), String> {
    let literal = DefaultSpec::String("2020-01-01 09:00:00".into());
    assert_utc_timestamp_default(st, "ts", "timestamp(3)", Some(&literal)).map_err(|e| e.message)
}

#[test]
fn utc_session_time_zone_accepts_timestamp_literals() {
    for zone in [
        "SET time_zone = '+00:00'",
        "SET time_zone = '+0:00'",
        "SET time_zone = '-00:00'",
        "SET time_zone = \"+00:00\"",
        "SET @@session.time_zone = 'UTC'",
        "SET LOCAL time_zone = 'gmt'",
        "SET time_zone = UTC",
        "SET NAMES utf8mb4, time_zone = '+00:00'",
        "SET time_zone = '+09:00'\nSET time_zone = '+00:00'",
    ] {
        let mut st = fresh();
        zone.split('\n').for_each(|one| set(&mut st, one));
        assert_eq!(timestamp_default(&st), Ok(()), "{zone}");
    }
}

#[test]
fn other_time_zones_refuse_timestamp_literals() {
    let server = format!(
        "TIMESTAMP 컬럼 `ts` 의 리터럴 기본값은 MySQL 이 세션 시간대에서 UTC 로 바꿔 저장하는데, 스크립트를 실행한 서버의 시간대를 알 수 없어 저장된 값을 정할 수 없습니다 — {RE_EXPORT}"
    );
    assert_eq!(timestamp_default(&fresh()), Err(server.clone()));
    for zone in [
        "SET time_zone = '+09:00'",
        "SET @@session.time_zone = 'SYSTEM'",
        "SET LOCAL TIME_ZONE = 'Asia/Seoul'",
        "SET time_zone = '+00:30'",
        "SET GLOBAL time_zone = '+00:00'",
        "SET time_zone = '+00:00'\nSET time_zone = DEFAULT",
        "SET @tz = '+00:00'\nSET time_zone = @tz",
    ] {
        let mut st = fresh();
        zone.split('\n').for_each(|one| set(&mut st, one));
        assert_eq!(timestamp_default(&st), Err(server.clone()), "{zone}");
    }
    let mut st = fresh();
    set(&mut st, "SET @@time_zone = @@time_zone");
    assert_eq!(
        timestamp_default(&st),
        Err(format!(
            "TIMESTAMP 컬럼 `ts` 의 리터럴 기본값은 MySQL 이 세션 시간대에서 UTC 로 바꿔 저장하는데, 앞의 `SET @@time_zone = @@time_zone` 문장이 세션 시간대를 알 수 없는 값으로 정해(시스템 변수 @@time_zone 의 값은 이 도구가 따라가지 않아 알 수 없습니다) 저장된 값을 정할 수 없습니다 — {RE_EXPORT}"
        ))
    );
}

#[test]
fn now_null_and_datetime_defaults_ignore_time_zone() {
    let st = fresh();
    let literal = DefaultSpec::String("2020-01-01 00:00:00".into());
    for (column_type, value) in [
        ("timestamp", Some(DefaultSpec::Now(Default::default()))),
        ("timestamp", Some(DefaultSpec::Null)),
        ("timestamp", None),
        ("datetime", Some(literal)),
    ] {
        assert!(assert_utc_timestamp_default(&st, "c", column_type, value.as_ref()).is_ok());
    }
}

#[test]
fn stored_call_in_server_assignment_forgets_saved_variables() {
    let routines: SchemaModel = serde_json::from_value(serde_json::json!({
        "name": "shop", "tables": [], "views": [],
        "routines": [{ "kind": "function", "name": "fn_one", "params": "", "characteristics": {}, "body": "RETURN 1" }]
    }))
    .unwrap();
    let mut st = initial_state(&routines, "shop", MYSQL_DEFAULTS.clone(), DEFAULT_SQL_MODE);
    set(&mut st, "SET @a = 'NO_ENGINE_SUBSTITUTION'");
    set(&mut st, "SET GLOBAL max_connections = fn_one(), @c = @a");
    assert_eq!(st.stored_call.as_deref(), Some("fn_one"));
    // @c 는 호출 뒤에 계산해 호출이 바꿨을 수 있는 @a 를 읽는다
    assert_eq!(
        st.saved.get("@c"),
        Some(&SessionValue::Unknown("사용자 변수 @c 에 앞의 `SET @c = @a` 문장이 알 수 없는 값을 넣었습니다 — 사용자 변수 @a 의 값을 알 수 없습니다 — 무시한 문장의 저장 함수 호출(`fn_one`)이 이 변수를 바꿨을 수 있습니다. 호출 전에 저장한 값이지만 저장 함수는 어느 사용자 변수든 바꿀 수 있어 그 값을 그대로 쓰지 않는데, 이 도구는 문장을 실행하지 않아 바뀐 값을 모릅니다".into()))
    );
    set(&mut st, "SET sql_mode = DEFAULT");
    assert_eq!(
        st.sql_mode_unknown.as_deref(),
        Some(
            "앞의 `SET sql_mode = DEFAULT` 문장이 세션 SQL_MODE 를 알 수 없는 값으로 정했습니다 — DEFAULT 는 세션 값을 전역 sql_mode 로 되돌리는데, 무시한 문장의 저장 함수 호출(`fn_one`)이 전역 sql_mode 를 바꿨을 수 있어 그 값을 알 수 없습니다"
        )
    );
}
