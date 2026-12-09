//! session.test.ts: GLOBAL·PERSIST 로 서버 값을 바꾼 뒤의 세션 (SET SESSION ... = DEFAULT 는 모른다, 다시 정한 값은 안다)
use super::*;

#[test]
fn server_scope_assignments_leave_session_alone() {
    for sql in [
        "SET GLOBAL foreign_key_checks = 0",
        "SET PERSIST foreign_key_checks = 0",
        "SET PERSIST_ONLY foreign_key_checks = 0",
        "SET @@global.foreign_key_checks = 0",
        "SET @@persist.foreign_key_checks = 0",
        "SET @@persist_only.sql_mode = 'ANSI_QUOTES'",
        "SET GLOBAL log_bin_trust_function_creators = 1",
        "SET GLOBAL sql_mode = REPLACE(@@sql_mode, 'NO_ZERO_DATE', '')",
        "SET GLOBAL default_storage_engine = MyISAM",
        "SET GLOBAL foreign_key_checks = 0, sql_mode = ''",
        "SET PERSIST max_connections = 10, @@session.foreign_key_checks = 0, GLOBAL sql_mode = ''",
    ] {
        let mut st = fresh();
        set(&mut st, sql);
        assert_eq!(st.sql_mode, DEFAULT_SQL_MODE, "{sql}");
        assert_eq!(
            st.fk_checks,
            !sql.contains("@@session.foreign_key_checks"),
            "{sql}"
        );
    }
}

#[test]
fn session_modifier_after_global_is_session_again() {
    let mut st = fresh();
    set(
        &mut st,
        "SET GLOBAL max_connections = 10, SESSION foreign_key_checks = 0, sql_mode = ''",
    );
    assert!(!st.fk_checks);
    assert_eq!(st.sql_mode, "");
}

const CHANGED: &str = "DEFAULT 는 세션 값을 전역 sql_mode 로 되돌리는데, 이 스크립트가 그 앞에서 전역(GLOBAL·PERSIST) sql_mode 를 바꿔 그 값을 알 수 없습니다";

fn state_with(sql: &str) -> State {
    let mut st = state(RELAXED);
    set(&mut st, sql);
    st
}

#[test]
fn session_default_after_server_change_is_unknown() {
    let server_changes = [
        "SET GLOBAL sql_mode = 'NO_ENGINE_SUBSTITUTION'",
        "SET GLOBAL sql_mode = DEFAULT",
        "SET PERSIST sql_mode = ''",
        "SET PERSIST_ONLY sql_mode = 'STRICT_TRANS_TABLES'",
        "SET @@global.sql_mode = 'NO_ENGINE_SUBSTITUTION'",
        "SET @@PERSIST.sql_mode = ''",
        "SET GLOBAL max_connections = 10, sql_mode = 'NO_ZERO_DATE'",
        "SET GLOBAL sql_mode = REPLACE(@@sql_mode, 'NO_ZERO_DATE', '')",
    ];
    let session_defaults = [
        "SET sql_mode = DEFAULT",
        "SET SESSION sql_mode = DEFAULT",
        "SET LOCAL sql_mode = default",
        "SET @@sql_mode = DEFAULT",
        "SET @@SESSION.sql_mode = DEFAULT",
        "SET NAMES utf8mb4, sql_mode = DEFAULT",
    ];
    for change in server_changes {
        for sql in session_defaults {
            let mut st = state_with(change);
            set(&mut st, sql);
            let unknown = st.sql_mode_unknown.unwrap_or_default();
            assert!(unknown.contains(CHANGED), "{change} / {sql}");
            assert!(unknown.contains("앞의 `SET "), "{change} / {sql}");
        }
    }
    for sql in [
        "SET GLOBAL sql_mode = 'NO_ENGINE_SUBSTITUTION', SESSION sql_mode = DEFAULT",
        "SET PERSIST sql_mode = '', @@session.sql_mode = DEFAULT",
        "SET @@global.sql_mode = '', SESSION sql_mode = DEFAULT",
    ] {
        let mut st = state(RELAXED);
        set(&mut st, sql);
        assert!(
            st.sql_mode_unknown.unwrap_or_default().contains(CHANGED),
            "{sql}"
        );
    }
}

#[test]
fn server_change_is_remembered_across_statements() {
    let mut st = state_with("SET GLOBAL sql_mode = 'NO_ENGINE_SUBSTITUTION'");
    set(&mut st, "SET sql_mode = 'NO_ZERO_DATE'");
    set(&mut st, "SET GLOBAL max_connections = 10");
    set(&mut st, "SET SESSION sql_mode = DEFAULT");
    assert!(
        st.sql_mode_unknown
            .as_deref()
            .unwrap_or_default()
            .contains(CHANGED)
    );
    set(&mut st, "SET sql_mode = 'NO_ZERO_DATE'");
    assert_eq!(st.sql_mode, "NO_ZERO_DATE");
    assert_eq!(st.sql_mode_unknown, None);
}

#[test]
fn default_before_server_change_returns_to_initial() {
    let mut st = state(RELAXED);
    set(&mut st, "SET sql_mode = 'NO_ZERO_DATE'");
    set(&mut st, "SET SESSION sql_mode = DEFAULT");
    assert_eq!(st.sql_mode, RELAXED);
    set(&mut st, "SET GLOBAL sql_mode = 'NO_ENGINE_SUBSTITUTION'");
    assert_eq!(st.sql_mode, RELAXED);
}

#[test]
fn direct_assignments_and_restores_after_server_change_are_known() {
    let mut st =
        state_with("SET @OLD_MODE = @@SQL_MODE, GLOBAL sql_mode = 'NO_ENGINE_SUBSTITUTION'");
    set(&mut st, "SET SESSION sql_mode = 'NO_ZERO_DATE'");
    assert_eq!(st.sql_mode, "NO_ZERO_DATE");
    set(&mut st, "SET sql_mode = @OLD_MODE");
    assert_eq!(st.sql_mode, RELAXED);
    set(&mut st, "SET GLOBAL sql_mode = DEFAULT");
    assert_eq!(st.sql_mode, RELAXED);
}

#[test]
fn session_default_after_other_server_changes_is_known() {
    for change in [
        "SET GLOBAL max_connections = 10",
        "SET PERSIST foreign_key_checks = 0",
        "SET @@global.default_storage_engine = MyISAM",
        "SET GLOBAL time_zone = '+00:00'",
        "SET SESSION sql_mode = 'NO_ZERO_DATE'",
        "SET GLOBAL max_connections = 10, SESSION sql_mode = DEFAULT",
    ] {
        let mut st = state_with(change);
        set(&mut st, "SET SESSION sql_mode = DEFAULT");
        assert_eq!(st.sql_mode, RELAXED, "{change}");
    }
}
