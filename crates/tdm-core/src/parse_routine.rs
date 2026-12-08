//! parse-routine.ts: SHOW CREATE FUNCTION / PROCEDURE 출력 → Routine 모델 (DEFINER 는 비교 대상이 아니므로 버린다)
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::js::Pos;
use crate::lexer::{LexMode, TokenType, tokenize, tokenize_with};
use crate::model::{
    Routine, RoutineCharacteristics, RoutineDataAccess, RoutineKind, RoutineLanguage,
    RoutineSecurity,
};
use crate::normalize::normalize_body;

/// RETURNS 타입 뒤에 올 수 있는 수식어
const TYPE_MODIFIERS: &[&str] = &[
    "UNSIGNED",
    "SIGNED",
    "ZEROFILL",
    "BINARY",
    "ASCII",
    "UNICODE",
    "PRECISION",
    "VARYING",
];

pub fn parse_routine(ddl: &str, mode: &LexMode) -> Result<Routine, CoreError> {
    let h = routine_header(ddl, mode)?;
    let body = normalize_body(
        ddl.get(h.body_start.byte..).unwrap_or_default(),
        rules(mode),
    );
    Ok(Routine {
        kind: h.kind,
        name: h.name,
        params: h.params,
        returns: h.returns,
        characteristics: h.characteristics,
        body,
        sql_mode: None,
        parse_error: None,
        raw_ddl: None,
    })
}

/// mode 의 문자열 규칙만 옮긴다.
/// shortcut: watch 는 넘기지 않는다 (TS 호출자는 모두 noBackslashEscapes 만 넘긴다), watch 를 넘기는 호출자가 생기면 LexMode 를 값으로 받는다
fn rules(mode: &LexMode) -> LexMode<'static> {
    LexMode {
        no_backslash_escapes: mode.no_backslash_escapes,
        discard_versioned: mode.discard_versioned,
        watch: None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutineHeader {
    pub kind: RoutineKind,
    pub name: String,
    pub params: String,
    pub returns: Option<String>,
    pub characteristics: RoutineCharacteristics,
    /// 본문 첫 토큰의 원문 자리 (TS bodyStart 는 UTF-16 자리)
    pub body_start: Pos,
}

/// CREATE … FUNCTION|PROCEDURE 이름(인자) [RETURNS 타입] [특성…] 까지 읽는다. 본문은 그다음 토큰부터다 (서버 문법과 같다)
pub fn routine_header(ddl: &str, mode: &LexMode) -> Result<RoutineHeader, CoreError> {
    let toks = tokenize_with(ddl, rules(mode))?;
    let mut c = Cursor::new(&toks, ddl);
    c.expect_word(&["CREATE"])?;
    if c.accept_word(&["DEFINER"]) {
        skip_definer(&mut c)?;
    }
    let kind = if c.accept_word(&["FUNCTION"]) {
        RoutineKind::Function
    } else if c.accept_word(&["PROCEDURE"]) {
        RoutineKind::Procedure
    } else {
        return Err(c.error("FUNCTION 또는 PROCEDURE 필요", None));
    };
    let name = c.ident()?.to_owned();
    let params = c.paren_raw()?.to_owned();
    let returns = match kind {
        RoutineKind::Function => Some(returns_type(&mut c)?),
        RoutineKind::Procedure => None,
    };
    let characteristics = read_characteristics(&mut c)?;
    let Some(start) = c.peek(0) else {
        return Err(c.error("루틴 본문 없음", None));
    };
    Ok(RoutineHeader {
        kind,
        name,
        params,
        returns,
        characteristics,
        body_start: Pos {
            utf16: start.s,
            byte: start.bs,
        },
    })
}

/// DEFINER = `user`@`host` | CURRENT_USER[()]
fn skip_definer(c: &mut Cursor) -> Result<(), CoreError> {
    c.expect_op("=")?;
    c.next()?;
    if c.accept_op("@") {
        c.next()?;
    } else if c.is_op("(") {
        c.paren_raw()?;
    }
    Ok(())
}

/// RETURNS 타입 원문: 타입 이름, (길이), 수식어, CHARSET/CHARACTER SET x, COLLATE x
fn returns_type(c: &mut Cursor) -> Result<String, CoreError> {
    c.expect_word(&["RETURNS"])?;
    let first = c.next()?;
    if first.t != TokenType::Word {
        return Err(c.error("RETURNS 타입 필요", Some(first)));
    }
    let mut last = first;
    loop {
        if c.is_op("(") {
            c.next()?;
            last = c.close_paren()?;
        } else if c.is_word(&["CHARACTER", "SET"]) {
            c.i += 2;
            last = c.next()?;
        } else if c.is_word(&["CHARSET"]) || c.is_word(&["COLLATE"]) {
            c.i += 1;
            last = c.next()?;
        } else if c.peek(0).is_some_and(|t| {
            t.t == TokenType::Word && TYPE_MODIFIERS.contains(&t.v.to_uppercase().as_str())
        }) {
            last = c.next()?;
        } else {
            break;
        }
    }
    Ok(c.src.get(first.bs..last.be).unwrap_or_default().to_owned())
}

/// SHOW CREATE 는 특성 COMMENT 를 SQL_MODE 와 무관하게 일반 escaping 으로 낸다 (NO_BACKSLASH_ESCAPES 루틴도 'C:\\new' —
/// 8.4 실측). 그 모드로 토큰을 나눴어도 문자열 원문을 일반 규칙으로 다시 읽는다 (경계는 같다: \ 는 \\, ' 는 '' 로만 나온다)
fn show_create_string(c: &mut Cursor) -> Result<String, CoreError> {
    let at = c.i;
    let value = c.string()?;
    let tok = &c.toks[at]; // string() 이 이 토큰을 읽었다
    let plain = tokenize(c.src.get(tok.bs..tok.be).unwrap_or_default())?;
    Ok(match plain.first() {
        Some(p) if p.t == TokenType::String => p.v.clone(),
        _ => value.to_owned(),
    })
}

/// 특성은 순서와 무관하게 여러 번 올 수 있다. 특성 키워드가 아닌 첫 토큰부터 본문이다
fn read_characteristics(c: &mut Cursor) -> Result<RoutineCharacteristics, CoreError> {
    let mut ch = RoutineCharacteristics::default();
    loop {
        if c.accept_word(&["COMMENT"]) {
            ch.comment = Some(show_create_string(c)?);
        } else if c.accept_word(&["LANGUAGE", "SQL"]) {
            ch.language = Some(RoutineLanguage::Sql);
        } else if c.accept_word(&["NOT", "DETERMINISTIC"]) {
            ch.deterministic = Some(false);
        } else if c.accept_word(&["DETERMINISTIC"]) {
            ch.deterministic = Some(true);
        } else if c.accept_word(&["CONTAINS", "SQL"]) {
            ch.data_access = Some(RoutineDataAccess::ContainsSql);
        } else if c.accept_word(&["NO", "SQL"]) {
            ch.data_access = Some(RoutineDataAccess::NoSql);
        } else if c.accept_word(&["READS", "SQL", "DATA"]) {
            ch.data_access = Some(RoutineDataAccess::ReadsSqlData);
        } else if c.accept_word(&["MODIFIES", "SQL", "DATA"]) {
            ch.data_access = Some(RoutineDataAccess::ModifiesSqlData);
        } else if c.accept_word(&["SQL", "SECURITY", "DEFINER"]) {
            ch.security = Some(RoutineSecurity::Definer);
        } else if c.accept_word(&["SQL", "SECURITY", "INVOKER"]) {
            ch.security = Some(RoutineSecurity::Invoker);
        } else {
            return Ok(ch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{RoutineDataAccess, RoutineLanguage, RoutineSecurity};
    use crate::normalize::normalize_ddl;
    use crate::print::print_routine;

    /// routine.test.ts 의 TAX·MARK_PAID
    const TAX: &str = "CREATE DEFINER=`root`@`localhost` FUNCTION `tax`(a decimal(10,2)) RETURNS decimal(10,2)\n    DETERMINISTIC\n    COMMENT '세금 10%'\nBEGIN RETURN a * 0.1; END";
    const MARK_PAID: &str = "CREATE DEFINER=`root`@`localhost` PROCEDURE `mark_paid`(IN p_id int)\n    MODIFIES SQL DATA\nBEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END";

    fn parse(ddl: &str) -> Routine {
        parse_routine(ddl, &LexMode::default()).unwrap()
    }

    fn err(ddl: &str) -> (&'static str, String) {
        let e = parse_routine(ddl, &LexMode::default()).unwrap_err();
        (e.kind, e.message)
    }

    /// routine.test.ts '함수: 파라미터·RETURNS·특성·본문을 나누고 DEFINER는 버린다'
    #[test]
    fn function_splits_params_returns_characteristics_and_body() {
        assert_eq!(
            parse(TAX),
            Routine {
                kind: RoutineKind::Function,
                name: "tax".into(),
                params: "a decimal(10,2)".into(),
                returns: Some("decimal(10,2)".into()),
                characteristics: RoutineCharacteristics {
                    deterministic: Some(true),
                    comment: Some("세금 10%".into()),
                    ..RoutineCharacteristics::default()
                },
                body: "BEGIN RETURN a * 0.1; END".into(),
                sql_mode: None,
                parse_error: None,
                raw_ddl: None,
            }
        );
    }

    /// routine.test.ts '프로시저: 모든 특성(순서 무관)을 읽는다'
    #[test]
    fn procedure_reads_every_characteristic_in_any_order() {
        let r = parse(
            "CREATE PROCEDURE p2(INOUT x int, IN y varchar(5) charset latin1) LANGUAGE SQL NOT DETERMINISTIC SQL SECURITY INVOKER READS SQL DATA COMMENT 'it''s' SELECT x",
        );
        assert_eq!(
            r,
            Routine {
                kind: RoutineKind::Procedure,
                name: "p2".into(),
                params: "INOUT x int, IN y varchar(5) charset latin1".into(),
                returns: None,
                characteristics: RoutineCharacteristics {
                    deterministic: Some(false),
                    data_access: Some(RoutineDataAccess::ReadsSqlData),
                    security: Some(RoutineSecurity::Invoker),
                    comment: Some("it's".into()),
                    language: Some(RoutineLanguage::Sql),
                },
                body: "SELECT x".into(),
                sql_mode: None,
                parse_error: None,
                raw_ddl: None,
            }
        );
    }

    /// routine.test.ts 'RETURNS 의 문자셋·콜레이션까지 타입으로 본다'
    #[test]
    fn returns_type_includes_charset_and_collation() {
        let r = parse(
            "CREATE FUNCTION `f`() RETURNS varchar(20) CHARSET utf8mb4 COLLATE utf8mb4_bin\n    NO SQL\nRETURN 'a'",
        );
        assert_eq!(
            (
                r.returns.as_deref(),
                r.characteristics.data_access,
                r.body.as_str()
            ),
            (
                Some("varchar(20) CHARSET utf8mb4 COLLATE utf8mb4_bin"),
                Some(RoutineDataAccess::NoSql),
                "RETURN 'a'"
            )
        );
    }

    /// routine.test.ts '본문이 없으면 오류'
    #[test]
    fn missing_body_is_an_error() {
        let (_, message) = err("CREATE PROCEDURE `p`() COMMENT 'x'");
        assert!(message.contains("본문"), "{message}");
    }

    /// routine.test.ts printRoutine 'SHOW CREATE 형식으로 다시 찍는다 (DEFINER 없이) — 왕복'
    #[test]
    fn print_of_parse_is_normalized_source() {
        for ddl in [TAX, MARK_PAID] {
            assert_eq!(print_routine(&parse(ddl), false), normalize_ddl(ddl));
        }
    }

    /// routine.test.ts '특성 순서: 데이터 접근, DETERMINISTIC, SQL SECURITY INVOKER, COMMENT (기본값은 찍지 않는다)'
    #[test]
    fn prints_characteristics_in_show_create_order() {
        let r = parse(
            "CREATE PROCEDURE `p`() COMMENT 'c' SQL SECURITY INVOKER DETERMINISTIC READS SQL DATA SELECT 1",
        );
        assert_eq!(
            print_routine(&r, false),
            "CREATE PROCEDURE `p`()\n    READS SQL DATA\n    DETERMINISTIC\n    SQL SECURITY INVOKER\n    COMMENT 'c'\nSELECT 1"
        );
        let r = parse(
            "CREATE PROCEDURE `p`() SQL SECURITY DEFINER NOT DETERMINISTIC LANGUAGE SQL SELECT 1",
        );
        assert_eq!(print_routine(&r, false), "CREATE PROCEDURE `p`()\nSELECT 1");
    }

    /// 조사 §5.2 parse-routine toUpperCase: RETURNS 뒤 수식어는 Unicode 대문자로 견주고(ſ → S), 타입은 원문 그대로 자른다
    #[test]
    fn returns_modifiers_compare_unicode_uppercase() {
        let r = parse("CREATE FUNCTION `f`() RETURNS int unſigned zerofill DETERMINISTIC RETURN 1");
        assert_eq!(
            (
                r.returns.as_deref(),
                r.characteristics.deterministic,
                r.body.as_str()
            ),
            (Some("int unſigned zerofill"), Some(true), "RETURN 1")
        );
        let r = parse(
            "CREATE FUNCTION f(a int) RETURNS char(3) CHARACTER SET latin1 COLLATE latin1_bin NO SQL RETURN a",
        );
        assert_eq!(
            r.returns.as_deref(),
            Some("char(3) CHARACTER SET latin1 COLLATE latin1_bin")
        );
    }

    /// 조사 §5.2 parse-routine slice 3곳: 본문 시작은 UTF-16 자리(TS bodyStart)와 바이트 자리다 (비 ASCII 이름·주석 뒤)
    #[test]
    fn body_start_is_utf16_and_byte_position() {
        let ddl = "CREATE PROCEDURE `프로시저😀`() COMMENT '설명' SELECT '한'";
        let h = routine_header(ddl, &LexMode::default()).unwrap();
        assert_eq!(
            (
                h.name.as_str(),
                h.characteristics.comment.as_deref(),
                h.body_start
            ),
            (
                "프로시저😀",
                Some("설명"),
                Pos {
                    utf16: 41,
                    byte: 55
                }
            )
        );
        let r = parse("CREATE PROCEDURE `프로시저😀`() COMMENT '설명'\n  SELECT '한'  \n");
        assert_eq!(r.body, "SELECT '한'");
    }

    /// SHOW CREATE 의 특성 COMMENT 는 NO_BACKSLASH_ESCAPES 로 나눴어도 일반 규칙으로 다시 읽는다. 다시 읽지 못하면 LexError 다
    #[test]
    fn comment_is_reread_with_default_escapes() {
        let nbe = LexMode {
            no_backslash_escapes: true,
            ..LexMode::default()
        };
        let r = parse_routine("CREATE PROCEDURE `p`() COMMENT 'C:\\\\new' SELECT 1", &nbe).unwrap();
        assert_eq!(r.characteristics.comment.as_deref(), Some("C:\\new"));
        let e = parse_routine("CREATE PROCEDURE `p`() COMMENT 'C:\\' SELECT 1", &nbe).unwrap_err();
        assert_eq!(
            (e.kind, e.message.as_str()),
            ("LexError", "닫히지 않은 따옴표 (위치 0)")
        );
    }

    /// 머리 읽기와 오류 문구 (TS 탐침 값)
    #[test]
    fn header_forms_and_errors() {
        let r = parse("CREATE DEFINER=CURRENT_USER() PROCEDURE p() SELECT 1");
        assert_eq!((r.name.as_str(), r.body.as_str()), ("p", "SELECT 1"));
        let r = parse(
            "CREATE PROCEDURE p() CONTAINS SQL MODIFIES SQL DATA SQL SECURITY DEFINER BEGIN END",
        );
        assert_eq!(
            (
                r.characteristics.data_access,
                r.characteristics.security,
                r.body.as_str()
            ),
            (
                Some(RoutineDataAccess::ModifiesSqlData),
                Some(RoutineSecurity::Definer),
                "BEGIN END"
            )
        );
        for (ddl, message) in [
            ("CREATE TRIGGER t", "FUNCTION 또는 PROCEDURE 필요 (줄 1)"),
            (
                "CREATE FUNCTION f() RETURNS (int) RETURN 1",
                "RETURNS 타입 필요 (줄 1)",
            ),
            ("CREATE FUNCTION f() RETURNS", "예상치 못한 끝 (줄 끝)"),
            (
                "CREATE PROCEDURE `p`() COMMENT 'x'",
                "루틴 본문 없음 (줄 끝)",
            ),
        ] {
            assert_eq!(err(ddl), ("ParseError", message.to_owned()), "{ddl}");
        }
    }
}
