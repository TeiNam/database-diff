//! statement-check.ts: 최종 단일 문장 검사 (주입 심층 방어, 스펙 4.6). 출처(MD·SQL 덤프·앱이 넘긴 모델)와 무관하게 실행 문장이
//! mysql 클라이언트에서 정확히 한 문장(루틴은 DELIMITER 래핑 그대로)으로 읽히는지 본다. 아니면 생성 단계에서 수동 확인(주석)으로 돌린다

use std::sync::LazyLock;

use regex_lite::Regex;

use crate::comment_scan::scan_gaps;
use crate::ddl_alter::StatementBody;
use crate::error::CoreError;
use crate::js::{js_trim, regex};
use crate::lexer::{LexMode, Token, TokenType, tokenize_with};
use crate::parse_dump::split_statements;
use crate::parse_routine::routine_header;
use crate::routine_body::is_single_routine_body;

/// MySQL 8.0·8.4 가 받는 sql_mode 이름 (조합 이름 포함)
const SQL_MODE_NAMES: [&str; 21] = [
    "ALLOW_INVALID_DATES",
    "ANSI_QUOTES",
    "ERROR_FOR_DIVISION_BY_ZERO",
    "HIGH_NOT_PRECEDENCE",
    "IGNORE_SPACE",
    "NO_AUTO_VALUE_ON_ZERO",
    "NO_BACKSLASH_ESCAPES",
    "NO_DIR_IN_CREATE",
    "NO_ENGINE_SUBSTITUTION",
    "NO_UNSIGNED_SUBTRACTION",
    "NO_ZERO_DATE",
    "NO_ZERO_IN_DATE",
    "ONLY_FULL_GROUP_BY",
    "PAD_CHAR_TO_FULL_LENGTH",
    "PIPES_AS_CONCAT",
    "REAL_AS_FLOAT",
    "STRICT_ALL_TABLES",
    "STRICT_TRANS_TABLES",
    "TIME_TRUNCATE_FRACTIONAL",
    "ANSI",
    "TRADITIONAL",
];

pub const UNSAFE_STATEMENT_REASON: &str = "생성 문장이 한 문장이 아님(입력 값 확인 필요)";
pub const UNSAFE_IDENTIFIER_REASON: &str = "이름에 실행 문장으로 내보내지 않는 글자(제어 문자·세미콜론·백슬래시·주석 표식)가 있음 — 이름을 확인한 뒤 직접 실행하세요";

/// 실행 문장을 읽는 모드 조합 (no_backslash_escapes, discard_versioned): 대상 세션의 NO_BACKSLASH_ESCAPES 유무(서버 sql_mode 를
/// 모른다)와 버전 주석을 실행하는 서버·건너뛰는 서버. 실행 문장은 모든 조합에서 한 문장이어야 한다 (12회차). TS MODES 순서다
const MODES: [(bool, bool); 4] = [(false, false), (false, true), (true, false), (true, true)];

/// lexer 의 LexMode 는 Clone 이 아니고 tokenize_with 가 값으로 가져가므로 쓸 때마다 새로 만든다 (Task 3 리뷰)
fn lex_mode(mode: (bool, bool)) -> LexMode<'static> {
    LexMode {
        no_backslash_escapes: mode.0,
        discard_versioned: mode.1,
        watch: None,
    }
}

fn modes_of(no_backslash_escapes: Option<bool>) -> impl Iterator<Item = (bool, bool)> {
    MODES
        .into_iter()
        .filter(move |m| no_backslash_escapes.is_none_or(|n| m.0 == n))
}

/// TS lex: 토큰으로 나눌 수 없으면(LexError — lexer 가 내는 유일한 오류) None
fn lex(src: &str, mode: (bool, bool)) -> Option<Vec<Token>> {
    tokenize_with(src, lex_mode(mode)).ok()
}

fn is_op(t: &Token, v: &str) -> bool {
    t.t == TokenType::Op && t.v == v
}

/// 토큰 밖의 제어 문자(탭·개행·CR·VT·FF 제외) `/[\x00-\x08\x0e-\x1f\x7f]/`: 서버와 mysql 클라이언트가 '--' 주석의 끝을 다르게 본다.
/// 모두 ASCII 라 바이트로 본다 (UTF-8 의 여러 바이트 글자는 0x80 이상이다). from > to 면 TS slice 처럼 빈 구간이다
fn has_gap_control(src: &str, from: usize, to: usize) -> bool {
    src.get(from..to)
        .unwrap_or_default()
        .bytes()
        .any(|b| matches!(b, 0x00..=0x08 | 0x0e..=0x1f | 0x7f))
}

/// 토큰 앞이 그 줄의 공백뿐인가: TS `src.slice(src.lastIndexOf('\n', t.s - 1) + 1, t.s).trim() === ''`.
/// 맨 앞 토큰은 fromIndex -1 이 0 이 되지만 0번 글자가 토큰이라 '\n' 이 아니므로 줄의 시작은 0 이다 (조사 H15)
fn at_line_start(src: &str, at: usize) -> bool {
    let before = src.get(..at).unwrap_or_default();
    let line = before.rfind('\n').map_or(0, |i| i + 1);
    js_trim(&before[line..]).is_empty()
}

/// 토큰 사이 글자가 공백·평평한 주석뿐이고(allowComments 가 아니면 줄 주석(-- , #)은 안 된다 — 뒤에 붙는 ';' 나 다음 줄을
/// 가릴 수 있다), 백슬래시 명령('\\g' 등)·줄 맨 앞 DELIMITER 가 없다. 주석 규칙은 comment_scan
fn is_plain(src: &str, toks: &[Token], allow_comments: bool, mode: (bool, bool)) -> bool {
    let gaps = scan_gaps(src, toks, &lex_mode(mode));
    if !gaps.safe || gaps.other || (!allow_comments && gaps.line_comment) {
        return false;
    }
    let mut pos = 0;
    for t in toks {
        if has_gap_control(src, pos, t.bs) || is_op(t, "\\") {
            return false;
        }
        if t.t == TokenType::Word
            && t.v.eq_ignore_ascii_case("DELIMITER")
            && at_line_start(src, t.bs)
        {
            return false;
        }
        pos = t.be;
    }
    // TS 끝 표지 토큰 { t: 'op', v: '', s: src.length, e: src.length }: 마지막 토큰 뒤 글자만 본다 (바이트 경계는 src.len())
    !has_gap_control(src, pos, src.len())
}

/// 일반 문장: 모든 모드에서 sql 뒤에 붙일 ';' 가 유일한 ';' 이고 마지막 토큰이어야 한다 (주석이 가리면 안 된다)
fn is_single_plain(sql: &str) -> bool {
    let text = format!("{sql};");
    MODES.into_iter().all(|mode| {
        let Some(toks) = lex(&text, mode) else {
            return false;
        };
        if !is_plain(&text, &toks, false, mode) {
            return false;
        }
        let semis: Vec<usize> = (0..toks.len()).filter(|&i| is_op(&toks[i], ";")).collect();
        // TS `semis[0].s === sql.length && toks.at(-1) === semis[0]` (UTF-16 자리와 바이트 자리는 같은 글자를 가리킨다)
        matches!(semis.as_slice(), [i] if toks[*i].bs == sql.len() && *i + 1 == toks.len())
    })
}

const ROUTINE_OPEN: &str = "DELIMITER ;;\n";
const ROUTINE_CLOSE: &str = ";;\nDELIMITER ;";

/// TS `p.replace(/;$/, '')`
fn strip_semicolon(s: &str) -> &str {
    s.strip_suffix(';').unwrap_or(s)
}

/// 루틴: [SET SQL_MODE] DELIMITER ;; / CREATE …;; / DELIMITER ; [SET 복원]. mysql 클라이언트처럼 DELIMITER·SQL_MODE 를 따라 나눴을 때
/// CREATE 가 정확히 래핑한 본문 하나로 읽히고, 앞뒤 SET 말고 다른 문장이 없어야 한다. 본문은 서버 기준으로도 문장 하나여야 한다
/// (routine_body — `END; DROP …` 금지). 본문 안의 주석은 허용한다. 나누기의 LexError 는 TS 처럼 잡지 않는다
fn is_single_routine(sql: &str) -> Result<bool, CoreError> {
    let (Some(open), Some(close)) = (sql.find(ROUTINE_OPEN), sql.rfind(ROUTINE_CLOSE)) else {
        return Ok(false);
    };
    if close < open {
        return Ok(false);
    }
    let head = js_trim(&sql[..open]);
    let tail = js_trim(&sql[close + ROUTINE_CLOSE.len()..]);
    // 여는 표지와 닫는 표지가 겹치면 TS slice 처럼 빈 본문이다
    let body = js_trim(
        sql.get(open + ROUTINE_OPEN.len()..close)
            .unwrap_or_default(),
    );
    let parts = split_statements(sql)?;
    let expected: Vec<&str> = [head, body, tail]
        .into_iter()
        .filter(|p| !p.is_empty())
        .map(strip_semicolon)
        .collect();
    if parts.len() != expected.len() || parts.iter().zip(&expected).any(|(p, e)| p.ddl != *e) {
        return Ok(false);
    }
    let sets_ok = [head, tail]
        .into_iter()
        .filter(|p| !p.is_empty())
        .all(|s| s.starts_with("SET ") && is_single_plain(strip_semicolon(s)));
    if !sets_ok {
        return Ok(false);
    }
    Ok(modes_of(routine_session_mode(head)).all(|mode| is_single_routine_create(body, mode)))
}

/// `/SQL_MODE = '([^'\\]*)';$/` (`$` 는 끝에서만 맞는다)
static SESSION_MODE: LazyLock<Regex> = LazyLock::new(|| regex(r"SQL_MODE = '([^'\\]*)';$"));

/// 본문을 읽는 NO_BACKSLASH_ESCAPES: 머리 SET 의 SQL_MODE 가 서버가 받는 이름뿐일 때만 그 모드다. SET 이 없거나, 모르는 이름이 섞여
/// SET 이 실패할 수 있으면(--force 로 이어 실행하면 세션 모드로 읽는다) 두 모드 모두로 본다 (None)
fn routine_session_mode(head: &str) -> Option<bool> {
    let value = SESSION_MODE.captures(head)?.get(1)?.as_str();
    let names: Vec<String> = value
        .split(',')
        .filter(|n| !n.is_empty())
        .map(str::to_uppercase)
        .collect();
    if !names.iter().all(|n| SQL_MODE_NAMES.contains(&n.as_str())) {
        return None;
    }
    Some(names.iter().any(|n| n == "NO_BACKSLASH_ESCAPES"))
}

fn is_single_routine_create(body: &str, mode: (bool, bool)) -> bool {
    let Some(toks) = lex(body, mode) else {
        return false;
    };
    if !is_plain(body, &toks, true, mode) {
        return false;
    }
    // TS 는 routineHeader 의 어떤 오류든 잡아 false 다 (statement-check.ts:106)
    let Ok(header) = routine_header(body, &lex_mode(mode)) else {
        return false;
    };
    let rest: Vec<Token> = toks
        .into_iter()
        .filter(|t| t.bs >= header.body_start.byte)
        .collect();
    // 래핑 구분자 ';;' 가 본문 토큰으로 나오면 클라이언트가 거기서 끊는다
    if rest
        .windows(2)
        .any(|w| is_op(&w[0], ";") && is_op(&w[1], ";") && w[1].bs == w[0].be)
    {
        return false;
    }
    is_single_routine_body(&rest)
}

/// 보수적 이름 규칙 `/[\x00-\x1f\x7f;\\#]|\/\*|\*\/|--/` (심층 방어, 12회차): 백틱 안의 이름이라도 제어 문자(줄바꿈 포함 — 줄 맨 앞
/// delimiter 도 여기서 막힌다)·';'(래핑 구분자 ';;' 포함)·백슬래시·주석 표식이 있으면 실행 문장으로 내보내지 않는다
fn is_unsafe_identifier(name: &str) -> bool {
    name.chars()
        .any(|c| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}' | ';' | '\\' | '#'))
        || ["/*", "*/", "--"].iter().any(|mark| name.contains(mark))
}

/// 문장 안의 모든 인용 식별자가 보수적 이름 규칙을 지키는가. 모드마다 읽어(문자열 경계가 모드마다 다르다) 읽히는 모든 모드에서 본다
pub fn has_safe_identifiers(st: &StatementBody) -> bool {
    if st.comment {
        return true;
    }
    MODES.into_iter().all(|mode| {
        lex(&st.sql, mode)
            .unwrap_or_default()
            .iter()
            .all(|t| t.t != TokenType::Ident || !is_unsafe_identifier(&t.v))
    })
}

pub fn is_single_statement(st: &StatementBody) -> Result<bool, CoreError> {
    if st.comment {
        return Ok(true);
    }
    if st.delimited == Some(true) {
        is_single_routine(&st.sql)
    } else {
        Ok(is_single_plain(&st.sql))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(sql: &str) -> StatementBody {
        StatementBody {
            sql: sql.to_owned(),
            comment: false,
            notes: None,
            delimited: None,
        }
    }

    fn delimited(sql: &str) -> StatementBody {
        StatementBody {
            delimited: Some(true),
            ..plain(sql)
        }
    }

    fn single(st: &StatementBody) -> bool {
        is_single_statement(st).unwrap()
    }

    /// client-boundary.test 의 routine·proc
    fn routine(create: &str, mode: Option<&str>) -> String {
        let head =
            mode.map(|m| format!("SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = '{m}';"));
        let tail = mode.map(|_| "SET SQL_MODE = @OLD_ROUTINE_SQL_MODE;".to_owned());
        let wrapped = [
            "DELIMITER ;;".to_owned(),
            format!("{create};;"),
            "DELIMITER ;".to_owned(),
        ];
        head.into_iter()
            .chain(wrapped)
            .chain(tail)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn proc(body: &str) -> String {
        format!("CREATE DEFINER=`root`@`localhost` PROCEDURE `p`()\n{body}")
    }

    /// client-boundary.test '1. 주석 안의 /*': 한 문장이 아니다
    #[test]
    fn comment_opened_inside_comment_is_not_single() {
        for sql in [
            "CREATE TABLE `t` (`id` int /* a /* b */)",
            "CREATE TABLE `t` (`id` int /* a /*! b */)",
            "CREATE VIEW `v` AS select /*+ /* */ 1 AS `a`",
            "CREATE TABLE `t` (`id` int /*!80000 /* x */ */)",
            "CREATE TABLE `t` (`id` int /*!80000 /*!80000 NULL */ */)",
        ] {
            assert!(!single(&plain(sql)), "{sql}");
        }
    }

    /// client-boundary.test '닫힌 블록 주석·버전 주석·hint 는 그대로 통과한다'
    #[test]
    fn closed_comments_pass() {
        for sql in [
            "CREATE TABLE `t` (`id` int /* x */)",
            "CREATE TABLE `t` (`id` int) /*!50100 PARTITION BY HASH (`id`) */",
            "CREATE VIEW `v` AS select /*+ BKA(`t1`@`select#1`) */ 1 AS `a`",
        ] {
            assert!(single(&plain(sql)), "{sql}");
        }
    }

    /// client-boundary.test '2. 높은 버전 주석으로 감춘 ; 는 한 문장이 아니다'·'두 모드에서 같게 읽히는 백슬래시 문자열은 통과한다'
    #[test]
    fn every_mode_must_read_one_statement() {
        assert!(!single(&plain(
            "CREATE VIEW `v` AS select 1 /*!99999 ' */ AS a; DROP TABLE precious; -- ' */"
        )));
        assert!(single(&plain(
            "CREATE VIEW `v` AS select 'C:\\\\temp' AS `a`"
        )));
    }

    /// client-boundary.test '3. 블록 주석·줄 주석 안의 백슬래시는 클라이언트 명령이 아니다 (통과)'
    #[test]
    fn backslash_in_block_comment_passes() {
        assert!(single(&plain(
            "CREATE VIEW `v` AS select /* \\! x */ 1 AS `a`"
        )));
    }

    /// client-boundary.test "6. 루틴 본문의 래핑 구분자 ';;' (문자열·주석 밖): 수동 확인, 문자열·주석 안이면 실행"
    #[test]
    fn routine_wrapping_delimiter_in_body() {
        let single_routine = |body: &str| {
            single(&delimited(&routine(
                &proc(body),
                Some("STRICT_TRANS_TABLES"),
            )))
        };
        assert!(!single_routine("BEGIN\n  SELECT 1;;\nEND"));
        assert!(single_routine("BEGIN\n  SELECT ';;';\nEND"));
        assert!(single_routine("BEGIN\n  /* ;; */ SELECT 1;\nEND"));
        assert!(single_routine("BEGIN\n  SELECT 1;\nEND"));
    }

    /// 조사 H15: `lastIndexOf('\n', t.s - 1)` 는 fromIndex -1 을 0 으로 본다. 맨 앞·줄바꿈 바로 뒤(앞 공백만)의 DELIMITER 는 줄 맨 앞이다
    /// (TS 탐침 /tmp/rust-core-t10/probe/risk.out delim)
    #[test]
    fn delimiter_word_at_line_start() {
        let cases = [
            ("DELIMITER x", false),
            ("\nDELIMITER x", false),
            ("x\nDELIMITER", false),
            ("SELECT 1 AS DELIMITER", true),
            ("SELECT 1\n  delimiter", false),
            ("SELECT '가'\n DELIMITER", false),
            ("SELECT 1 /* x */ DELIMITER", true),
            ("SELECT 1\n/* x */ DELIMITER", true),
            ("가 DELIMITER", true),
        ];
        for (sql, expected) in cases {
            assert_eq!(single(&plain(sql)), expected, "{sql:?}");
        }
    }

    /// 조사 §5.2 UNSAFE_IDENTIFIER `/[\x00-\x1f\x7f;\\#]|\/\*|\*\/|--/`: 제어 문자·';'·'\'·'#'·주석 표식만 막는다.
    /// 비 ASCII·U+0085(NEL)·'-'·'/'·'*' 하나는 통과한다 (TS 탐침 risk.out ident)
    #[test]
    fn unsafe_identifier_rule() {
        let cases = [
            ("한글 이름", true),
            ("a\u{1}b", false),
            ("a\u{7f}", false),
            ("a\u{85}b", true),
            ("a--b", false),
            ("a-b", true),
            ("a/b", true),
            ("a*b", true),
            ("a*/b", false),
            ("a/*b", false),
            ("a#b", false),
            ("a;b", false),
            ("a\\b", false),
            ("😀", true),
            ("a b", true),
        ];
        for (name, expected) in cases {
            let st = plain(&format!("CREATE TABLE `{name}` (`id` int)"));
            assert_eq!(has_safe_identifiers(&st), expected, "{name:?}");
        }
        assert!(has_safe_identifiers(&StatementBody {
            comment: true,
            ..plain("-- `a;b`")
        }));
    }

    /// statement-check.ts:106 의 catch: 루틴 머리를 읽지 못하면 한 문장이 아니다. splitStatements 의 LexError 는 그대로 올린다
    /// (TS 탐침 risk.out routine)
    #[test]
    fn routine_header_failure_and_split_lex_error() {
        assert!(!single(&delimited(
            "DELIMITER ;;\nCREATE TABLE x (id int);;\nDELIMITER ;"
        )));
        assert!(!single(&delimited("DELIMITER ;;\nDELIMITER ;")));
        let unclosed = [
            (
                "DELIMITER ;;\nCREATE PROCEDURE `p`() SELECT 'x;;\nDELIMITER ;",
                "닫히지 않은 따옴표 (위치 43)",
            ),
            (
                "DELIMITER ;;\nCREATE PROCEDURE `p`() SELECT 1 /* x;;\nDELIMITER ;",
                "닫히지 않은 주석 (위치 45)",
            ),
        ];
        for (sql, message) in unclosed {
            let err = is_single_statement(&delimited(sql)).unwrap_err();
            assert_eq!((err.kind, err.message.as_str()), ("LexError", message));
        }
        // 머리 SET 의 모드 이름은 대소문자를 무시한다: NO_BACKSLASH_ESCAPES 로만 읽으면 'a\' 가 문자열 하나다
        let nbe = "SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'no_backslash_escapes';\nDELIMITER ;;\nCREATE PROCEDURE `p`()\nBEGIN\n  SELECT 'a\\';\nEND;;\nDELIMITER ;\nSET SQL_MODE = @OLD_SQL_MODE;";
        assert!(single(&delimited(nbe)));
    }

    /// routineSessionMode: SQL_MODE 가 서버가 받는 이름뿐일 때만 그 모드다 (대소문자 무시). 모르는 이름·백슬래시가 있으면 두 모드
    #[test]
    fn routine_session_mode_reads_known_names() {
        let head = |mode: &str| format!("SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = '{mode}';");
        assert_eq!(
            routine_session_mode(&head("NO_BACKSLASH_ESCAPES")),
            Some(true)
        );
        assert_eq!(
            routine_session_mode(&head("no_backslash_escapes,ANSI")),
            Some(true)
        );
        assert_eq!(
            routine_session_mode(&head("STRICT_TRANS_TABLES")),
            Some(false)
        );
        assert_eq!(routine_session_mode(&head("")), Some(false));
        assert_eq!(
            routine_session_mode(&head("STRICT_TRANS_TABLES,BOGUS_MODE")),
            None
        );
        assert_eq!(routine_session_mode(&head("a\\b")), None);
        assert_eq!(routine_session_mode(""), None);
    }
}
