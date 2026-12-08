//! apply/unknown-session.ts: 모르는 세션 값에 기대는 문장 (리뷰 10회차 Claude 참고 5). 값을 모르는 변수에서 정한 세션 SQL_MODE·FOREIGN_KEY_CHECKS·time_zone 은
//! 그 SET 에서 거부하지 않고 모르는 값으로 둔다 (session.ts). 여기서는 그 값에 기대는 뒤 문장을 거부한다. 안내에는 그 값을 모르게 만든 앞 문장을 밝힌다

use crate::apply::state::State;
use crate::apply::types::{RE_EXPORT, fail};
use crate::error::CoreError;
use crate::lexer::{Token, TokenType};

/// 루틴이 기억할 세션 SQL_MODE (루틴은 만들 때의 SQL_MODE 를 기억한다 — 리뷰 7회차 R7-2). 모르면 거부한다. routine: 안내에 쓰는 루틴 ('PROCEDURE `p`')
pub fn routine_sql_mode(st: &State, routine: &str) -> Result<String, CoreError> {
    match &st.sql_mode_unknown {
        Some(reason) => fail(format!(
            "{routine} 은(는) 만들 때의 세션 SQL_MODE 를 기억하는데 그 값을 알 수 없습니다 — {reason} — {RE_EXPORT}"
        )),
        None => Ok(st.sql_mode.clone()),
    }
}

/// TS `statement[t.s] === '"'`: 토큰의 바이트 위치로 본다 (따옴표는 ASCII 라 같은 글자다)
fn is_double_quoted(t: &Token, statement: &str) -> bool {
    t.t == TokenType::String && statement.as_bytes().get(t.bs) == Some(&b'"')
}

/// 세션 SQL_MODE 를 모르면 MySQL 이 모드에 따라 다르게 읽는 글이 든 문장(무시하는 문장도)을 받지 않는다: 백슬래시(NO_BACKSLASH_ESCAPES — 문자열의 값과 끝이 달라져
/// 문장 나누기도 어긋날 수 있다), 큰따옴표로 감싼 글(ANSI_QUOTES — 문자열인지 식별자인지가 달라진다). 작은따옴표 문자열·주석 속 큰따옴표는 두 모드에서 같게 읽힌다.
/// statement: 문장 원문, toks: 그 토큰
pub fn assert_mode_independent_text(
    st: &State,
    statement: &str,
    toks: &[Token],
) -> Result<(), CoreError> {
    let Some(reason) = &st.sql_mode_unknown else {
        return Ok(());
    };
    if statement.contains('\\') {
        return fail(format!(
            "세션 SQL_MODE 를 알 수 없어 NO_BACKSLASH_ESCAPES 가 켜졌는지 모르므로 백슬래시가 든 이 문장을 MySQL 과 같게 읽을 수 없습니다 — {reason} — {RE_EXPORT}"
        ));
    }
    if toks.iter().any(|t| is_double_quoted(t, statement)) {
        return fail(format!(
            "세션 SQL_MODE 를 알 수 없어 ANSI_QUOTES 가 켜졌는지 모르므로 큰따옴표(\")로 감싼 글을 문자열로 읽을지 식별자로 읽을지 정할 수 없습니다 — {reason} — {RE_EXPORT}"
        ));
    }
    Ok(())
}

/// DDL 의 REAL 타입은 REAL_AS_FLOAT 면 FLOAT, 아니면 DOUBLE 이다 — 세션 SQL_MODE 를 모르면 받지 않는다. REAL 은 예약어라 따옴표 없는 단어 REAL 은 타입이다
pub fn assert_known_real_type(st: &State, toks: &[Token]) -> Result<(), CoreError> {
    match &st.sql_mode_unknown {
        Some(reason)
            if toks
                .iter()
                .any(|t| t.t == TokenType::Word && t.v.to_uppercase() == "REAL") =>
        {
            fail(format!(
                "세션 SQL_MODE 를 알 수 없어 REAL_AS_FLOAT 가 켜졌는지 모르므로 REAL 타입을 FLOAT 로 읽을지 DOUBLE 로 읽을지 정할 수 없습니다 — {reason} — {RE_EXPORT}"
            ))
        }
        _ => Ok(()),
    }
}

/// FK 검사(FOREIGN_KEY_CHECKS=1)를 해야 하는가 — 켜져 있거나 모른다 (모르면 검사에 걸리는 문장을 fail_fk_check 가 거부한다)
pub fn checks_foreign_keys(st: &State) -> bool {
    st.fk_checks || st.fk_checks_unknown.is_some()
}

/// FK 검사에 걸리는 문장 (부모 없는 FK 1824, 다른 테이블이 참조하는 테이블 삭제 3730): 검사가 켜져 있으면 refusal(MySQL 오류 번호를 단 안내)로 거부하고, 꺼져 있으면 받는다.
/// 모르면 켜져 있었는지 알 수 없어 MySQL 오류 번호 대신 RE_EXPORT 로 거부한다. topic: 걸린 문장을 가리키는 주어 ('참조하는 테이블 `x` 이 없는 FK 는')
pub fn fail_fk_check(st: &State, topic: &str, refusal: &str) -> Result<(), CoreError> {
    if let Some(reason) = &st.fk_checks_unknown {
        return fail(format!(
            "{topic} FOREIGN_KEY_CHECKS 가 켜져 있으면 MySQL 이 거부하고 꺼져 있으면 받는데, 세션 FOREIGN_KEY_CHECKS 를 알 수 없습니다 — {reason} — {RE_EXPORT}"
        ));
    }
    if st.fk_checks { fail(refusal) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::state::test_support::empty_state;
    use crate::lexer::tokenize;

    fn mode_check(st: &State, statement: &str) -> Result<(), CoreError> {
        let toks = tokenize(statement).unwrap();
        assert_mode_independent_text(st, statement, &toks)
    }

    #[test]
    fn routine_sql_mode_needs_a_known_mode() {
        let mut st = empty_state();
        assert_eq!(routine_sql_mode(&st, "PROCEDURE `p`").unwrap(), st.sql_mode);
        st.sql_mode_unknown = Some("`SET sql_mode = @m` 이 모르는 값".into());
        assert_eq!(
            routine_sql_mode(&st, "PROCEDURE `p`").unwrap_err().message,
            format!(
                "PROCEDURE `p` 은(는) 만들 때의 세션 SQL_MODE 를 기억하는데 그 값을 알 수 없습니다 — `SET sql_mode = @m` 이 모르는 값 — {RE_EXPORT}"
            )
        );
    }

    #[test]
    fn mode_dependent_text_is_refused_only_while_the_mode_is_unknown() {
        let mut st = empty_state();
        assert!(mode_check(&st, r#"ALTER TABLE t COMMENT "a\n""#).is_ok());
        st.sql_mode_unknown = Some("까닭".into());
        assert_eq!(
            mode_check(&st, r"ALTER TABLE t COMMENT 'a\n'")
                .unwrap_err()
                .message,
            format!(
                "세션 SQL_MODE 를 알 수 없어 NO_BACKSLASH_ESCAPES 가 켜졌는지 모르므로 백슬래시가 든 이 문장을 MySQL 과 같게 읽을 수 없습니다 — 까닭 — {RE_EXPORT}"
            )
        );
        let quoted = format!(
            "세션 SQL_MODE 를 알 수 없어 ANSI_QUOTES 가 켜졌는지 모르므로 큰따옴표(\")로 감싼 글을 문자열로 읽을지 식별자로 읽을지 정할 수 없습니다 — 까닭 — {RE_EXPORT}"
        );
        assert_eq!(
            mode_check(&st, r#"ALTER TABLE t COMMENT "a""#)
                .unwrap_err()
                .message,
            quoted
        );
        // 위험: 자리는 바이트로 본다 — 앞에 한글이 있어도 큰따옴표 문자열을 찾는다
        assert_eq!(
            mode_check(&st, r#"ALTER TABLE `가나` COMMENT "a""#)
                .unwrap_err()
                .message,
            quoted
        );
        // 작은따옴표 문자열·주석·백틱 속 큰따옴표는 두 모드에서 같게 읽힌다
        assert!(mode_check(&st, r#"ALTER TABLE `가"` COMMENT 'say "hi"' /* "x" */"#).is_ok());
    }

    #[test]
    fn real_type_needs_a_known_mode() {
        let mut st = empty_state();
        let toks = tokenize("ALTER TABLE t ADD c REAL").unwrap();
        assert!(assert_known_real_type(&st, &toks).is_ok());
        st.sql_mode_unknown = Some("까닭".into());
        assert_eq!(
            assert_known_real_type(&st, &toks).unwrap_err().message,
            format!(
                "세션 SQL_MODE 를 알 수 없어 REAL_AS_FLOAT 가 켜졌는지 모르므로 REAL 타입을 FLOAT 로 읽을지 DOUBLE 로 읽을지 정할 수 없습니다 — 까닭 — {RE_EXPORT}"
            )
        );
        assert!(
            assert_known_real_type(&st, &tokenize("ALTER TABLE t ADD c real").unwrap()).is_err()
        );
        assert!(
            assert_known_real_type(&st, &tokenize("ALTER TABLE t ADD `real` INT").unwrap()).is_ok()
        );
    }

    #[test]
    fn foreign_key_checks() {
        let mut st = empty_state();
        assert!(checks_foreign_keys(&st));
        assert_eq!(
            fail_fk_check(&st, "주어는", "거부 (MySQL 1824)")
                .unwrap_err()
                .message,
            "거부 (MySQL 1824)"
        );
        st.fk_checks = false;
        assert!(!checks_foreign_keys(&st));
        assert!(fail_fk_check(&st, "주어는", "거부").is_ok());
        st.fk_checks_unknown = Some("까닭".into());
        assert!(checks_foreign_keys(&st));
        assert_eq!(
            fail_fk_check(&st, "참조하는 테이블 `x` 이 없는 FK 는", "거부")
                .unwrap_err()
                .message,
            format!(
                "참조하는 테이블 `x` 이 없는 FK 는 FOREIGN_KEY_CHECKS 가 켜져 있으면 MySQL 이 거부하고 꺼져 있으면 받는데, 세션 FOREIGN_KEY_CHECKS 를 알 수 없습니다 — 까닭 — {RE_EXPORT}"
            )
        );
    }
}
