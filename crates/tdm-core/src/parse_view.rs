//! parse-view.ts: SHOW CREATE VIEW 출력 → View 모델 (DEFINER 는 비교 대상이 아니므로 버린다)
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::js::{SPACE_CLASS, js_trim, js_trim_end, regex};
use crate::lexer::tokenize;
use crate::model::{Fidelity, View, ViewKind};
use crate::parse_table::one_of;
use crate::sql_safety::assert_expression;

/// `/\s+WITH\s+(?:(CASCADED|LOCAL)\s+)?CHECK\s+OPTION$/i` (`\s` 는 JS 공백, `/i` 는 ASCII, `$` 는 글 끝)
static CHECK_OPTION: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(
        r"(?i){s}+WITH{s}+(?:(CASCADED|LOCAL){s}+)?CHECK{s}+OPTION$"
    ))
});
const ALGORITHMS: &[(&str, &str)] = &[
    ("UNDEFINED", "UNDEFINED"),
    ("MERGE", "MERGE"),
    ("TEMPTABLE", "TEMPTABLE"),
];
const SECURITIES: &[(&str, &str)] = &[("DEFINER", "DEFINER"), ("INVOKER", "INVOKER")];

/// strict: 출처가 SHOW CREATE 가 아닌 텍스트(MD 의 View Create SQL 블록)라 본문의 주석도 거부한다.
/// 출처와 무관하게 본문·컬럼 목록에 문장 끝(;)·괄호 불균형·클라이언트 명령이 있으면 거부한다 (주입 방지, sql-safety)
pub fn parse_create_view(ddl: &str, strict: bool) -> Result<View, CoreError> {
    let toks = tokenize(ddl)?;
    let mut c = Cursor::new(&toks, ddl);
    c.expect_word(&["CREATE"])?;
    c.accept_word(&["OR", "REPLACE"]);
    let mut algorithm = None;
    let mut security = None;
    while !c.is_word(&["VIEW"]) {
        if c.accept_word(&["ALGORITHM"]) {
            c.expect_op("=")?;
            algorithm = Some(one_of(&mut c, ALGORITHMS)?.to_owned());
        } else if c.accept_word(&["DEFINER"]) {
            c.expect_op("=")?;
            c.next()?;
            if c.accept_op("@") {
                c.next()?;
            }
        } else if c.accept_word(&["SQL", "SECURITY"]) {
            security = Some(one_of(&mut c, SECURITIES)?.to_owned());
        } else {
            return Err(c.error("알 수 없는 뷰 옵션", None));
        }
    }
    c.expect_word(&["VIEW"])?;
    let name = c.ident()?.to_owned();
    let column_list = if c.is_op("(") {
        Some(c.paren_raw()?)
    } else {
        None
    };
    c.expect_word(&["AS"])?;
    let Some(start) = c.peek(0) else {
        return Err(c.error("뷰 본문 없음", None));
    };
    let rest = js_trim(ddl.get(start.bs..).unwrap_or_default());
    let mut body = js_trim_end(rest.strip_suffix(';').unwrap_or(rest));
    let mut check_option = None;
    if let Some(m) = CHECK_OPTION.captures(body) {
        let option = m.get(1).map_or("CASCADED", |g| g.as_str());
        check_option = Some(option.to_uppercase());
        body = body
            .get(..m.get(0).map_or(0, |g| g.start()))
            .unwrap_or_default();
    }
    if let Err(e) = check_view(column_list, body, strict) {
        // 값 검사 실패는 본문 첫 토큰 자리의 ParseError 로 낸다 (TS 와 같다)
        return Err(if e.kind == "UnsafeValueError" {
            c.error(&e.message, Some(start))
        } else {
            e
        });
    }
    Ok(View {
        kind: ViewKind::View,
        name,
        algorithm,
        security,
        check_option,
        column_list: column_list.map(str::to_owned),
        body: body.to_owned(),
        fidelity: Fidelity::Full,
        parse_error: None,
        raw_ddl: None,
    })
}

fn check_view(column_list: Option<&str>, body: &str, strict: bool) -> Result<(), CoreError> {
    if let Some(list) = column_list {
        assert_expression(list, "뷰 컬럼 목록", false)?;
    }
    assert_expression(body, "뷰 본문", !strict)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Fidelity, ViewKind};
    use crate::normalize::normalize_ddl;
    use crate::print::print_view;

    const FIXTURE: &str = include_str!("../../../packages/core/test/fixtures/view.sql");

    fn read(body: &str) -> (String, Option<String>) {
        let v = parse_create_view(&format!("CREATE VIEW `v` AS {body}"), false).unwrap();
        (v.body, v.check_option)
    }

    fn err(ddl: &str, strict: bool) -> String {
        let e = parse_create_view(ddl, strict).unwrap_err();
        assert_eq!(e.kind, "ParseError", "{ddl}");
        e.message
    }

    /// parse-dump.test.ts 'parseCreateView: 옵션과 본문을 나누고 DEFINER는 버린다'
    #[test]
    fn splits_options_and_body_and_drops_definer() {
        assert_eq!(
            parse_create_view(FIXTURE, false).unwrap(),
            View {
                kind: ViewKind::View,
                name: "v_daily".into(),
                algorithm: Some("UNDEFINED".into()),
                security: Some("DEFINER".into()),
                check_option: Some("CASCADED".into()),
                column_list: None,
                body: "select `o`.`id` AS `id` from `orders` `o`".into(),
                fidelity: Fidelity::Full,
                parse_error: None,
                raw_ddl: None,
            }
        );
    }

    /// print.test.ts '뷰: print(parse(x)) === normalize(x)'
    #[test]
    fn view_print_of_parse_is_normalized_source() {
        let view = parse_create_view(FIXTURE, false).unwrap();
        assert_eq!(print_view(&view, false), normalize_ddl(FIXTURE));
    }

    /// injection.test.ts '뷰 ALGORITHM·SQL SECURITY 문자열은 parseError'
    #[test]
    fn quoted_algorithm_and_security_are_parse_errors() {
        let inj = "DROP TABLE precious; -- ";
        for ddl in [
            format!("CREATE ALGORITHM='MERGE; {inj}' VIEW `v` AS select 1"),
            format!("CREATE SQL SECURITY 'DEFINER; {inj}' VIEW `v` AS select 1"),
        ] {
            assert!(parse_create_view(&ddl, false).is_err(), "{ddl}");
        }
    }

    /// 조사 §5.2 parse-view :7 `/\s+WITH\s+(?:(CASCADED|LOCAL)\s+)?CHECK\s+OPTION$/i`:
    /// `\s` 는 JS 공백(NBSP 포함·U+0085 제외), `/i` 는 ASCII 만 접고(İ·K 는 아니다), `$` 는 글 끝이다
    #[test]
    fn check_option_is_js_space_ascii_case_at_end() {
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            read("select 1 with local check option"),
            ("select 1".into(), some("LOCAL"))
        );
        assert_eq!(
            read("select 1\u{A0}WITH\u{A0}CHECK\u{A0}OPTION"),
            ("select 1".into(), some("CASCADED"))
        );
        assert_eq!(
            read("select 1 WITH CASCADED CHECK OPTION ;  "),
            ("select 1".into(), some("CASCADED"))
        );
        assert_eq!(
            read("select 'WITH CHECK OPTION' AS `x`  WITH LOCAL CHECK OPTION"),
            ("select 'WITH CHECK OPTION' AS `x`".into(), some("LOCAL"))
        );
        for body in [
            "select 1 \u{85}WITH CHECK OPTION",
            "select 1 W\u{130}TH CHECK OPTION",
            "select 1 WITH CHEC\u{212A} OPTION",
            "select 1 WITH CHECK OPTION x",
        ] {
            assert_eq!(read(body), (body.to_owned(), None), "{body:?}");
        }
    }

    /// 뷰 옵션: oneOf 는 Unicode 대문자로 견주고(ı → I), 목록 밖 값은 그 토큰 자리의 ParseError 다
    #[test]
    fn options_compare_unicode_uppercase() {
        let ddl =
            "CREATE DEFINER=CURRENT_USER SQL SECURITY ınvoker VIEW `v` (`a`, `b`) AS select 1, 2";
        let v = parse_create_view(ddl, false).unwrap();
        assert_eq!(
            (
                v.security.as_deref(),
                v.column_list.as_deref(),
                v.body.as_str()
            ),
            (Some("INVOKER"), Some("`a`, `b`"), "select 1, 2")
        );
        for ddl in [
            "CREATE OR REPLACE ALGORITHM = mergé VIEW `v` AS select 1",
            "CREATE ALGORITHM=ſimple VIEW `v` AS select 1",
        ] {
            assert_eq!(err(ddl, false), "UNDEFINED|MERGE|TEMPTABLE 필요 (줄 1)");
        }
    }

    /// 오류 문구 (TS 탐침 값): 본문·컬럼 목록의 UnsafeValueError 는 본문 첫 토큰 자리의 ParseError 다. strict 는 본문의 주석도 거부한다
    #[test]
    fn errors_name_the_body_start() {
        assert_eq!(
            err("CREATE FOO VIEW `v` AS select 1", false),
            "알 수 없는 뷰 옵션 (줄 1)"
        );
        assert_eq!(
            err("CREATE ALGORITHM=MERGE", false),
            "알 수 없는 뷰 옵션 (줄 끝)"
        );
        assert_eq!(err("CREATE VIEW `v` AS", false), "뷰 본문 없음 (줄 끝)");
        assert_eq!(
            err("CREATE VIEW `v` AS select 1 /* c */", true),
            "뷰 본문 값이 허용 형식이 아닙니다: \"select 1 /* c */\" (줄 1)"
        );
        assert_eq!(read("select 1 /* c */"), ("select 1 /* c */".into(), None));
        assert_eq!(
            err("CREATE VIEW `v` (`a`;`b`) AS\nselect 1", false),
            "뷰 컬럼 목록 값이 허용 형식이 아닙니다: \"`a`;`b`\" (줄 2)"
        );
        assert_eq!(
            err("CREATE VIEW `v` AS\n  select 1; drop table x", false),
            "뷰 본문 값이 허용 형식이 아닙니다: \"select 1; drop table x\" (줄 2)"
        );
    }
}
