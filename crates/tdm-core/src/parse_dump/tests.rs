//! parse-dump.ts 테스트: 옮긴 TS 테스트(문장 나누기·splitForApply)와 조사 §5.2 위험 테스트. 기대값은 TS 탐침 출력이다
use serde::Serialize;
use serde_json::Value;

use super::*;
use crate::api::call;
use crate::canonical::canonical_json;
use crate::js::{Pos, byte_to_utf16};
use crate::model::RoutineKind;

const NON_SCHEMA: &str =
    "스키마 정의가 아닌 문장입니다 (CREATE TABLE·VIEW·FUNCTION·PROCEDURE 만 받습니다)";
const ROUND_TRIP: &str = "왕복 불일치: 재출력한 DDL이 원문과 다릅니다. 원문 보기로 확인하세요";
const TABLE: &str = "CREATE TABLE `t` (\n  `a` int\n);\n";

type Warn<'a> = (ParseWarningCode, ParseWarningKind, &'a str, f64, &'a str);

fn st(ddl: &str, line: usize) -> StatementText {
    StatementText {
        ddl: ddl.to_owned(),
        line,
    }
}

fn ddls(text: &str) -> Vec<String> {
    split_statements(text)
        .unwrap()
        .into_iter()
        .map(|s| s.ddl)
        .collect()
}

fn p(utf16: usize, byte: usize) -> Pos {
    Pos { utf16, byte }
}

/// ASCII 원문의 자리 (UTF-16 자리 = 바이트 자리)
fn a(at: usize) -> Pos {
    p(at, at)
}

fn dump(body: &str) -> ParsedDump {
    parse_sql_dump(&format!("/* Database : s */\n{body}")).unwrap()
}

fn tables(d: &ParsedDump) -> Vec<(&str, Option<&str>)> {
    d.model
        .tables
        .iter()
        .map(|t| (t.name.as_str(), t.parse_error.as_deref()))
        .collect()
}

fn warnings(d: &ParsedDump) -> Vec<Warn<'_>> {
    d.warnings
        .iter()
        .map(|w| {
            (
                w.code,
                w.kind,
                w.object.as_str(),
                w.line,
                w.message.as_str(),
            )
        })
        .collect()
}

fn non_schema(lines: &[f64]) -> Vec<Warn<'static>> {
    lines
        .iter()
        .map(|&line| {
            (
                ParseWarningCode::NonSchema,
                ParseWarningKind::Schema,
                "s",
                line,
                NON_SCHEMA,
            )
        })
        .collect()
}

/// 값의 JSON 이 TS 탐침의 JSON 과 같은지 (키 순서와 수 표기 5·5.0 은 canonical_json 으로 맞춘다)
fn assert_json<T: Serialize>(value: &T, want: &str) {
    let want: Value = serde_json::from_str(want).unwrap();
    assert_eq!(
        canonical_json(&serde_json::to_value(value).unwrap()),
        canonical_json(&want)
    );
}

/// parse-dump.test.ts 'splitStatements: 문자열 안의 ;는 무시하고 앞쪽 주석은 제외한다'
#[test]
fn ignores_semicolons_in_strings_and_leading_comments() {
    let text = "/* Database : s */\n/* Table : a */\nCREATE TABLE `a` (`x` int COMMENT 'a;b');\n\n/* Table : b */\nCREATE TABLE `b` (`y` int);\n";
    assert_eq!(
        split_statements(text).unwrap(),
        [
            st("CREATE TABLE `a` (`x` int COMMENT 'a;b')", 3),
            st("CREATE TABLE `b` (`y` int)", 6)
        ]
    );
}

/// routine.test.ts 'DELIMITER ;; 구간은 ;; 로 끝을 찾고, 문자열 안 ;; 와 본문 안 ; 는 무시하고, DELIMITER ; 로 돌아온다'
#[test]
fn delimiter_section_ends_at_its_delimiter_and_returns() {
    let text = "SET @x = 1;\nDELIMITER ;;\nCREATE PROCEDURE `p`()\nBEGIN SELECT 'a;;b'; SELECT 2; END;;\nDELIMITER ;\nCREATE TABLE `t` (`a` int);\n";
    assert_eq!(
        split_statements(text).unwrap(),
        [
            st("SET @x = 1", 1),
            st(
                "CREATE PROCEDURE `p`()\nBEGIN SELECT 'a;;b'; SELECT 2; END",
                3
            ),
            st("CREATE TABLE `t` (`a` int)", 6),
        ]
    );
}

/// routine.test.ts '주석 안의 구분자와 다른 구분자($$)도 처리한다'
#[test]
fn delimiter_in_comment_and_other_delimiter() {
    let text = "DELIMITER $$\nCREATE PROCEDURE `p`() BEGIN /* $$ */ SELECT 1; END $$\ndelimiter ;\nSELECT 2;\n";
    assert_eq!(
        ddls(text),
        [
            "CREATE PROCEDURE `p`() BEGIN /* $$ */ SELECT 1; END",
            "SELECT 2"
        ]
    );
}

/// routine.test.ts 'DELIMITER 인자는 mysql 클라이언트처럼 읽는다: %s' (6가지)
#[test]
fn delimiter_argument_is_read_like_mysql_client() {
    for (line, delimiter) in [
        ("DELIMITER $$ -- 프로시저 시작", "$$"),
        ("DELIMITER $$ # 프로시저", "$$"),
        ("DELIMITER '$$'", "$$"),
        ("DELIMITER \"//\" -- c", "//"),
        ("DELIMITER `@@`", "@@"),
        ("DELIMITER $$\r", "$$"),
    ] {
        let text = format!(
            "{line}\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND{delimiter}\nDELIMITER ;\nALTER TABLE member ADD COLUMN nick VARCHAR(20);\nDROP TABLE orders;\n"
        );
        assert_eq!(
            ddls(&text),
            [
                "CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND",
                "ALTER TABLE member ADD COLUMN nick VARCHAR(20)",
                "DROP TABLE orders"
            ],
            "{line:?}"
        );
    }
}

/// routine.test.ts '주석 표지가 든 구분자 %j 는 찾지 못해 끝나지 않은 문장 하나로 남는다'
#[test]
fn delimiter_with_comment_marker_is_never_found() {
    for delimiter in ["$$#x", "$$\t--"] {
        let text = format!(
            "DELIMITER {delimiter}\nCREATE PROCEDURE p() BEGIN SELECT 1; END{delimiter}\nDELIMITER ;\nDROP TABLE orders;\n"
        );
        let terminated: Vec<bool> = split_dump(&text)
            .unwrap()
            .iter()
            .map(|s| s.terminated)
            .collect();
        assert_eq!(terminated, [false], "{delimiter:?}");
    }
}

/// routine.test.ts '단어에 붙은 구분자(END$$)도 문장 끝으로 본다'
#[test]
fn delimiter_attached_to_word_ends_statement() {
    let text = "DELIMITER $$\nCREATE PROCEDURE `p`()\nBEGIN SELECT 1; END$$\nDELIMITER ;\nCREATE TABLE `t` (\n  `a` int\n);\n";
    assert_eq!(
        ddls(text),
        [
            "CREATE PROCEDURE `p`()\nBEGIN SELECT 1; END",
            "CREATE TABLE `t` (\n  `a` int\n)"
        ]
    );
    let d = parse_sql_dump(text).unwrap();
    assert_eq!(
        (d.model.routines.len(), d.model.tables.len(), d.warnings),
        (1, 1, vec![])
    );
}

/// version-comment.test.ts 'splitForApply 는 splitDump 와 같은 문장에 원문 자리와 실행 주석 표지를 더하고, 마지막 문장 뒤의 표지는 따로 둔다'
#[test]
fn split_for_apply_adds_offsets_and_marks() {
    let text = "-- 머리\n/*!40101 SET NAMES utf8 */;\n/*!99999 ALTER TABLE t ADD x INT */;\nALTER TABLE t ADD y INT /*!90000 , ADD z INT */;\n/*!99999 */;";
    let ApplySplit {
        statements,
        trailing,
    } = split_for_apply(text).unwrap();
    let texts: Vec<StatementText> = statements
        .iter()
        .map(|s| st(&s.statement.ddl, s.statement.line))
        .collect();
    assert_eq!(texts, split_statements(text).unwrap());
    let head = |at: Pos| &text[at.byte..at.byte + 3];
    let seen: Vec<(&str, Vec<(&str, &str)>)> = statements
        .iter()
        .map(|s| {
            let marks = s.notes.marks.iter().map(|m| (head(m.at), &*m.digits));
            (head(s.offset), marks.collect())
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("SET", vec![("/*!", "40101")]),
            ("ALT", vec![("/*!", "99999")]),
            ("ALT", vec![("/*!", "90000")]),
        ]
    );
    // 원문에 비 ASCII('머리')가 있어 UTF-16 자리와 바이트 자리가 다르다
    let at = |byte: usize| Pos {
        utf16: byte_to_utf16(text, byte),
        byte,
    };
    assert_eq!(
        trailing,
        LexNotes {
            marks: vec![VersionMark {
                at: at(text.rfind("/*!").unwrap()),
                digits: "99999".into()
            }],
            closes: vec![at(text.rfind("*/").unwrap())],
            ..LexNotes::default()
        }
    );
    // 렉서가 실행 주석을 닫은 '*/' 와 문장 없이 끝난 덩어리의 구분자 (리뷰 13회차): 따옴표 안의 '*/' 는 닫지 않는다
    let quoted = "/*!99999 */;\n;\n/*!40101 ALTER TABLE t COMMENT '*/' */;";
    let s = &split_for_apply(quoted).unwrap().statements[0];
    let first = quoted.find(';').unwrap();
    let second = first + 1 + quoted[first + 1..].find(';').unwrap();
    assert_eq!(s.notes.closes, [a(quoted.rfind("*/").unwrap())]);
    assert_eq!(s.leading.notes.closes, [a(quoted.find("*/").unwrap())]);
    assert_eq!(s.leading.ends, [a(first), a(second)]);
}

/// version-comment.test.ts 'splitForApply 는 DELIMITER 줄의 인자 뒤 실행 주석을 mysql 클라이언트처럼 버린다'
#[test]
fn split_for_apply_drops_marks_after_delimiter_argument() {
    let text =
        "DELIMITER ;; /*!40101 /* z */ */ /*!99999 w\nSELECT 1 /* v */;;\nDELIMITER ; /*!40101 */";
    let ApplySplit {
        statements,
        trailing,
    } = split_for_apply(text).unwrap();
    let s = &statements[0];
    for notes in [&s.leading.notes, &s.notes] {
        assert!(notes.marks.is_empty() && notes.closes.is_empty() && notes.nested.is_empty());
    }
    assert!(trailing.marks.is_empty() && trailing.closes.is_empty());
}

/// version-comment.test.ts 'splitForApply 는 실행 주석 안에서 연 일반 주석과 그 표지를 알린다'
#[test]
fn split_for_apply_reports_nested_comments_and_hints() {
    let text = "ALTER TABLE t ADD a INT /*!40101 , ADD b INT /* x */ /*+ h */ /*!99999 /* w */ */ */ /* y */;";
    let s = &split_for_apply(text).unwrap().statements[0];
    let mark = |digits: &str| VersionMark {
        at: a(text.find(&format!("/*!{digits}")).unwrap()),
        digits: digits.into(),
    };
    assert_eq!(
        s.notes.nested,
        [
            NestedComment {
                at: a(text.find("/* x").unwrap()),
                mark: mark("40101")
            },
            NestedComment {
                at: a(text.find("/* w").unwrap()),
                mark: mark("99999")
            },
        ]
    );
    // 힌트는 그때의 구분자와 함께 따로 알린다 (여러 줄 힌트를 본다, 리뷰 15회차 F4)
    assert_eq!(
        s.notes.hints,
        [Hint {
            at: a(text.find("/*+").unwrap()),
            delimiter: ";".into()
        }]
    );
}

/// splitForApply 의 자리는 UTF-16·바이트 두 가지다 (비 ASCII 머리 뒤의 DELIMITER 줄·표지·마지막 문장 뒤)
#[test]
fn split_for_apply_positions_after_non_ascii() {
    let text = "-- 머리 😀\nDELIMITER ;;\n/*!50001 CREATE VIEW `v` AS select 1 */;;\nDELIMITER ;\n/*!99999 */;";
    let ApplySplit {
        statements,
        trailing,
    } = split_for_apply(text).unwrap();
    let s = &statements[0];
    assert_eq!(
        (
            s.statement.ddl.as_str(),
            s.statement.line,
            s.offset,
            s.statement.terminated
        ),
        ("CREATE VIEW `v` AS select 1 */", 3, p(31, 37), true)
    );
    assert_eq!(
        s.notes.marks,
        [VersionMark {
            at: p(22, 28),
            digits: "50001".into()
        }]
    );
    assert_eq!(s.notes.closes, [p(59, 65)]);
    assert_eq!(
        s.leading.commands,
        [CommandLine {
            from: a(0),
            at: p(9, 15),
            end: p(21, 27),
            delimiter: ";;".into(),
            previous: ";".into()
        }]
    );
    assert_eq!(
        trailing,
        LexNotes {
            marks: vec![VersionMark {
                at: p(76, 82),
                digits: "99999".into()
            }],
            closes: vec![p(85, 91)],
            ..LexNotes::default()
        }
    );
}

/// 문장의 줄은 시작 토큰의 줄이다 (CRLF 의 '\n' 만 센다)
#[test]
fn statement_lines_count_line_feeds() {
    assert_eq!(
        split_statements("a;\r\nb;\n\n  c\n;d").unwrap(),
        [st("a", 1), st("b", 2), st("c", 4), st("d", 5)]
    );
}

/// 조사 §5.2 parse-dump :34 DATABASE_RE: `.` 은 JS 줄 끝 4자(U+2028 포함)를 넘지 않고, `\s` 는 JS 공백(NBSP 포함·U+0085 제외)이다. 맨 앞 BOM 은 뗀다
#[test]
fn database_name_uses_js_dot_and_space() {
    for (text, name) in [
        ("/* Database : a\u{2028}b */\n/* Database : c */", "c"),
        ("/* Database : 한글 db */", "한글 db"),
        ("/*Database:x*/", "x"),
        ("/* Database :  */", " "),
        ("/*\u{A0}Database\u{A0}:\u{A0}x\u{A0}*/", "x"),
        ("/* Database : x\u{85}*/", "x\u{85}"),
        ("\u{FEFF}/* Database : s */", "s"),
    ] {
        assert_eq!(parse_sql_dump(text).unwrap().model.name, name, "{text:?}");
    }
}

/// 조사 §5.2 parse-dump :340 afterCommand: DELIMITER 단어 뒤 줄 끝까지의 ASCII 밖 JS 공백을 알린다 (U+0085 는 아니다)
#[test]
fn delimiter_line_reports_non_ascii_js_spaces() {
    let text =
        "DELIMITER $$ \u{A0}\u{3000}\u{85}x\nCREATE PROCEDURE p() BEGIN END$$\nDELIMITER ;\n";
    let ApplySplit {
        statements,
        trailing,
    } = split_for_apply(text).unwrap();
    let s = &statements[0];
    assert_eq!(
        (s.statement.ddl.as_str(), s.offset),
        ("CREATE PROCEDURE p() BEGIN END", p(18, 22))
    );
    assert!(s.notes.spaces.is_empty());
    assert_eq!(s.leading.notes.spaces, [p(13, 13), p(14, 15)]);
    assert_eq!(
        s.leading.commands,
        [CommandLine {
            from: a(0),
            at: a(0),
            end: p(17, 21),
            delimiter: "$$".into(),
            previous: ";".into()
        }]
    );
    assert_eq!(trailing, LexNotes::default());
}

/// 조사 §5.2 parse-dump :355·:356 isDelimiterCommand: 단어는 Unicode 대문자로 견주고(ı → I), 줄 처음까지 JS 공백만 있어야 한다
#[test]
fn delimiter_command_is_unicode_uppercase_at_line_start() {
    let tail = ";;\nSELECT 1;;\nDELIMITER ;\nSELECT 2;";
    let two = [st("SELECT 1", 2), st("SELECT 2", 4)];
    assert_eq!(split_statements(&format!("delımıter {tail}")).unwrap(), two);
    assert_eq!(
        split_statements(&format!("\u{A0}DELIMITER {tail}")).unwrap(),
        two
    );
    assert_eq!(
        split_statements(&format!("\u{85}DELIMITER {tail}")).unwrap(),
        [
            st("\u{85}DELIMITER", 1),
            st("SELECT 1", 2),
            st("SELECT 2", 4)
        ]
    );
    assert_eq!(
        split_statements("SELECT 0; DELIMITER ;;\nSELECT 1;;\nSELECT 2;").unwrap(),
        [
            st("SELECT 0", 1),
            st("DELIMITER", 1),
            st("SELECT 1", 2),
            st("SELECT 2", 3)
        ]
    );
}

/// 조사 §5.2 parse-dump :347 delimiterArg: 앞 JS 공백(U+3000 포함)을 건너뛰고, 따옴표면 짝 따옴표 앞까지(없으면 줄 끝까지),
/// 아니면 첫 ' ' 앞까지다 (탭·NBSP 는 인자를 끝내지 않는다). 인자가 비면 ';'
#[test]
fn delimiter_argument_edges() {
    let read = |line: &str| -> Vec<(String, usize, bool)> {
        let text = format!("{line}\nSELECT 1$$\nSELECT 2;\n");
        let stmts = split_dump(&text).unwrap();
        stmts
            .into_iter()
            .map(|s| (s.ddl, s.line, s.terminated))
            .collect()
    };
    let found = vec![
        ("SELECT 1".to_owned(), 2, true),
        ("SELECT 2;".to_owned(), 3, false),
    ];
    for line in ["DELIMITER \u{3000}$$", "DELIMITER $$\r", "DELIMITER '$$"] {
        assert_eq!(read(line), found, "{line:?}");
    }
    for line in ["DELIMITER\t$$\t--", "DELIMITER $$\u{A0}x"] {
        assert_eq!(
            read(line),
            [("SELECT 1$$\nSELECT 2;".to_owned(), 2, false)],
            "{line:?}"
        );
    }
    for line in ["DELIMITER ''", "DELIMITER"] {
        assert_eq!(
            read(line),
            [("SELECT 1$$\nSELECT 2".to_owned(), 2, true)],
            "{line:?}"
        );
    }
}

/// SessionMode: '@v = @@[SESSION.]SQL_MODE' 는 저장(이름은 소문자), 'SQL_MODE = '…'' 는 설정, '= @v' 는 복원(없으면 '')이다.
/// NO_BACKSLASH_ESCAPES 는 ASCII 대소문자를 무시하고 찾는다. 같은 문장에서 저장은 설정보다 먼저 본다
#[test]
fn session_sql_mode_is_tracked() {
    let text = "SET @m = @@SESSION.SQL_MODE, SQL_MODE = 'ANSI,no_backslash_escapes';\nSELECT 'a\\';\nSET SQL_MODE = @M;\nSELECT 'b\\'';\nSET SESSION sql_mode = @nope;\nSELECT 1;";
    let stmts = split_dump(text).unwrap();
    let modes: Vec<(&str, bool)> = stmts
        .iter()
        .map(|s| (s.ddl.as_str(), s.no_backslash_escapes))
        .collect();
    assert_eq!(
        modes,
        [
            (
                "SET @m = @@SESSION.SQL_MODE, SQL_MODE = 'ANSI,no_backslash_escapes'",
                false
            ),
            ("SELECT 'a\\'", true),
            ("SET SQL_MODE = @M", true),
            ("SELECT 'b\\''", false),
            ("SET SESSION sql_mode = @nope", false),
            ("SELECT 1", false),
        ]
    );
    // @a 는 바꾸기 전 값('')이라 복원 뒤 'b\' 는 닫히지 않는다. splitDump 는 LexError 로 실패한다
    let e = split_dump(
        "SET sql_mode='NO_BACKSLASH_ESCAPES', @a = @@sql_mode;\nSELECT 'a\\';\nSET sql_mode = @a;\nSELECT 'b\\';",
    )
    .unwrap_err();
    assert_eq!(
        (e.kind, e.message.as_str()),
        ("LexError", "닫히지 않은 따옴표 (위치 93)")
    );
}

/// 조사 §5.2 parse-dump SET_RE·FIRST_WORD_RE: `\s` 는 JS 공백(NBSP 뒤도 SET 이다), `/i`·`\w` 는 ASCII 다 (ſet 은 첫 단어가 없다).
/// U+0085 가 붙은 SET 은 첫 단어로 스키마 문장이 되어 파싱에 실패한다
#[test]
fn set_statement_uses_js_space_and_ascii_words() {
    let d = dump(&format!("SET\u{A0}FOREIGN_KEY_CHECKS=0;\n{TABLE}"));
    assert_eq!((tables(&d), warnings(&d)), (vec![("t", None)], vec![]));
    let d = dump(&format!("SET\u{85}X=1;\n{TABLE}"));
    assert_eq!(
        tables(&d),
        [(UNIDENTIFIED_NAME, Some("CREATE 필요 (줄 1)")), ("t", None)]
    );
    assert_eq!(
        warnings(&d),
        [(
            ParseWarningCode::ParseError,
            ParseWarningKind::Table,
            UNIDENTIFIED_NAME,
            2.0,
            "CREATE 필요 (줄 1)"
        )]
    );
    let d = dump(&format!("ſet x=1;\n{TABLE}"));
    assert_eq!(
        (tables(&d), warnings(&d)),
        (vec![("t", None)], non_schema(&[2.0]))
    );
    let reason = d.model.evidence.as_ref().and_then(|e| e.reason.as_deref());
    assert_eq!(reason, Some("스키마 정의가 아닌 문장이 있습니다 (줄 2)"));
}

/// USE_RE·isIgnored: 덤프 머리의 DB(없으면 처음 USE 한 DB)와 같은 DB 의 USE 만 건너뛴다. `\w` 는 ASCII 다
#[test]
fn use_statements_follow_the_first_database() {
    let d = dump(&format!("USE `한글`;\nUSE `한글`;\n{TABLE}USE 한글;\n"));
    assert_eq!(warnings(&d), non_schema(&[2.0, 3.0, 7.0]));
    let d = parse_sql_dump(&format!("USE `a`;\n{TABLE}USE `b`;\n")).unwrap();
    assert_eq!(
        warnings(&d),
        [(
            ParseWarningCode::NonSchema,
            ParseWarningKind::Schema,
            "",
            5.0,
            NON_SCHEMA
        )]
    );
    let d = parse_sql_dump("/* Database : s */\nUSE `s`;\nUSE `x`;\n").unwrap();
    assert_eq!(warnings(&d), non_schema(&[3.0]));
}

/// DROP_OBJECT_RE·NAME_PART_RE: 아직 만들지 않은 객체의 DROP 만 건너뛴다 (스키마 한정 이름은 마지막 부분, 루틴 이름은 소문자로 견준다)
#[test]
fn drop_statements_before_create_are_ignored() {
    let d = dump(
        "DROP TABLE IF EXISTS `a`, `db`.`b`;\nDROP VIEW IF EXISTS `v`;\nCREATE TABLE `a` (\n  `x` int\n);\nDROP TABLE IF EXISTS `a`;\nDROP TABLE IF EXISTS 한글;\n",
    );
    assert_eq!(
        (tables(&d), warnings(&d)),
        (vec![("a", None)], non_schema(&[7.0, 8.0]))
    );
    let d = dump(
        "DROP FUNCTION IF EXISTS `F`;\nDELIMITER ;;\nCREATE FUNCTION `f`() RETURNS int RETURN 1;;\nDELIMITER ;\nDROP FUNCTION IF EXISTS `F`;\nDROP PROCEDURE IF EXISTS `f`;\n",
    );
    let mut want = vec![(
        ParseWarningCode::RoundTrip,
        ParseWarningKind::Routine,
        "f",
        4.0,
        ROUND_TRIP,
    )];
    want.extend(non_schema(&[6.0]));
    assert_eq!(warnings(&d), want);
}

/// 조사 §5.2 parse-dump :406·:467: 파싱 실패는 모든 core 오류를 잡아 문구를 경고와 실패 객체에 남긴다.
/// LexError 의 위치는 문장 안 UTF-16 자리다 (NO_BACKSLASH_ESCAPES 로 나눈 문장을 기본 규칙으로 다시 읽는다)
#[test]
fn every_core_error_becomes_a_parse_error_warning() {
    let d = dump(
        "SET SQL_MODE='NO_BACKSLASH_ESCAPES';\nCREATE TABLE `한😀` (\n  `a` int COMMENT 'x\\'\n);\n",
    );
    assert_json(
        &d.model.tables,
        r#"[{"kind":"table","columns":[],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"name":"한😀","fidelity":"full","parseError":"닫히지 않은 따옴표 (위치 39)","rawDdl":"CREATE TABLE `한😀` (\n  `a` int COMMENT 'x\\'\n)"}]"#,
    );
    assert_eq!(
        warnings(&d),
        [(
            ParseWarningCode::ParseError,
            ParseWarningKind::Table,
            "한😀",
            3.0,
            "닫히지 않은 따옴표 (위치 39)"
        )]
    );
    let d = dump(
        "SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_BACKSLASH_ESCAPES';\nDELIMITER ;;\nCREATE PROCEDURE `p`() COMMENT 'C:\\' SELECT 1;;\nDELIMITER ;\nSET SQL_MODE = @OLD_ROUTINE_SQL_MODE;\n",
    );
    assert_json(
        &d.model.routines,
        r#"[{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"","parseError":"닫히지 않은 따옴표 (위치 0)","rawDdl":"CREATE PROCEDURE `p`() COMMENT 'C:\\' SELECT 1","sqlMode":"NO_BACKSLASH_ESCAPES"}]"#,
    );
    assert_eq!(
        warnings(&d),
        [(
            ParseWarningCode::ParseError,
            ParseWarningKind::Routine,
            "p",
            4.0,
            "닫히지 않은 따옴표 (위치 0)"
        )]
    );
    let d = dump("CREATE TABLE 2024_sales (\n  `a` int\n);\n");
    let digit = "식별자 필요 — 숫자로 시작하는 이름(2024_sales)은 백틱(`)으로 감싸 주세요 (줄 1)";
    assert_eq!(tables(&d), [(UNIDENTIFIED_NAME, Some(digit))]);
    let d = dump("CREATE ALGORITHM=UNDEFINED VIEW `v``w` AS;\n");
    assert_json(
        &d.model.views,
        r#"[{"kind":"view","body":"","name":"v`w","fidelity":"full","parseError":"뷰 본문 없음 (줄 끝)","rawDdl":"CREATE ALGORITHM=UNDEFINED VIEW `v``w` AS"}]"#,
    );
    let d = dump("CREATE DEFINER=`a`@`b` PROCEDURE p_x( SELECT 1;\n");
    assert_json(
        &d.model.routines,
        r#"[{"kind":"procedure","name":"p_x","params":"","characteristics":{},"body":"","parseError":"예상치 못한 끝 (줄 끝)","rawDdl":"CREATE PROCEDURE p_x( SELECT 1"}]"#,
    );
}

/// checkRoundTrip: 재출력이 정규화한 원문과 다르면 round-trip 경고와 rawDdl 을 남긴다 (같으면 그대로)
#[test]
fn round_trip_mismatch_keeps_raw_ddl() {
    let d = dump("CREATE TABLE `t` (\n  `a` int    NOT NULL\n);\nCREATE VIEW `v` AS select  1;\n");
    assert_json(
        &d.model,
        r#"{"name":"s","tables":[{"kind":"table","name":"t","columns":[{"name":"a","type":"int","nullable":false,"invisible":false,"autoIncrement":false}],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"fidelity":"full","rawDdl":"CREATE TABLE `t` (\n  `a` int    NOT NULL\n)"}],"views":[{"kind":"view","name":"v","body":"select  1","fidelity":"full"}],"routines":[],"evidence":{"level":"unknown","reason":"td-export 헤더 SET(@OLD_…)·트레일러가 없습니다 (td-export 0.1.15 형식 등) — 파일 끝을 확인할 수 없어 삭제 문장은 수동 확인입니다","objects":[]}}"#,
    );
    assert_eq!(
        warnings(&d),
        [(
            ParseWarningCode::RoundTrip,
            ParseWarningKind::Table,
            "t",
            2.0,
            ROUND_TRIP
        )]
    );
}

/// 루틴 앞 SET @OLD_ROUTINE_SQL_MODE 의 SQL_MODE 는 다음 루틴 하나에만 붙는다
#[test]
fn routine_sql_mode_attaches_to_next_routine() {
    let d = dump(
        "SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = 'ANSI';\nDELIMITER ;;\nCREATE DEFINER=`root`@`%` PROCEDURE `p`()\n    NO SQL\nSELECT 1;;\nDELIMITER ;\nSET SQL_MODE = @OLD_ROUTINE_SQL_MODE;\n",
    );
    assert_json(
        &d,
        r#"{"model":{"name":"s","tables":[],"views":[],"routines":[{"kind":"procedure","name":"p","params":"","characteristics":{"dataAccess":"NO SQL"},"body":"SELECT 1","sqlMode":"ANSI"}],"evidence":{"level":"unknown","reason":"td-export 헤더 SET(@OLD_…)·트레일러가 없습니다 (td-export 0.1.15 형식 등) — 파일 끝을 확인할 수 없어 삭제 문장은 수동 확인입니다","objects":[]}},"warnings":[]}"#,
    );
    let d = dump(
        "SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = 'ANSI';\nDELIMITER ;;\nCREATE FUNCTION `f`() RETURNS int RETURN 1;;\nDELIMITER ;\nSET SQL_MODE = @OLD_ROUTINE_SQL_MODE;\nDELIMITER ;;\nCREATE FUNCTION `g`() RETURNS int RETURN 2;;\nDELIMITER ;\n",
    );
    let modes: Vec<(&str, Option<&str>)> = d
        .model
        .routines
        .iter()
        .map(|r| (r.name.as_str(), r.sql_mode.as_deref()))
        .collect();
    assert_eq!(modes, [("f", Some("ANSI")), ("g", None)]);
    assert_eq!(d.model.routines[1].kind, RoutineKind::Function);
}

/// 끊긴 파일: 구분자 없는 마지막 문장(cut)·문자열 안에서 끝난 파일(truncated)은 incomplete 경고를 붙인다. 헤더·트레일러가 있으면 complete
#[test]
fn evidence_and_incomplete_warning() {
    assert_json(
        &dump("CREATE TABLE `t` (\n  `a` int\n);\nCREATE FUNCTION `f`() RETURNS int RETURN 1"),
        r#"{"model":{"name":"s","tables":[{"kind":"table","name":"t","columns":[{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false}],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"fidelity":"full"}],"views":[],"routines":[{"kind":"function","name":"f","params":"","returns":"int","characteristics":{},"body":"RETURN 1","rawDdl":"CREATE FUNCTION `f`() RETURNS int RETURN 1"}],"evidence":{"level":"incomplete","reason":"파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 5) — 파일이 잘렸을 수 있습니다","objects":["f"]}},"warnings":[{"code":"round-trip","kind":"routine","object":"f","line":5,"message":"왕복 불일치: 재출력한 DDL이 원문과 다릅니다. 원문 보기로 확인하세요"},{"code":"incomplete","kind":"schema","object":"s","line":5,"message":"파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 5) — 파일이 잘렸을 수 있습니다"}]}"#,
    );
    assert_json(
        &dump("CREATE TABLE `t` (\n  `a` int COMMENT 'x\n"),
        r#"{"model":{"name":"s","tables":[{"kind":"table","columns":[],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"name":"t","fidelity":"full","parseError":"닫히지 않은 따옴표 (위치 37)","rawDdl":"CREATE TABLE `t` (\n  `a` int COMMENT 'x"}],"views":[],"routines":[],"evidence":{"level":"incomplete","reason":"파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 2) — 파일이 잘렸을 수 있습니다","objects":["t"]}},"warnings":[{"code":"parse-error","kind":"table","object":"t","line":2,"message":"닫히지 않은 따옴표 (위치 37)"},{"code":"incomplete","kind":"schema","object":"s","line":2,"message":"파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 2) — 파일이 잘렸을 수 있습니다"}]}"#,
    );
    assert_json(
        &dump("CREATE TABLE t (\n  a int"),
        r#"{"model":{"name":"s","tables":[{"kind":"table","columns":[],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"name":"(unknown)","fidelity":"full","parseError":"예상치 못한 끝 (줄 끝)","rawDdl":"CREATE TABLE t (\n  a int"}],"views":[],"routines":[],"evidence":{"level":"incomplete","reason":"파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 2) — 파일이 잘렸을 수 있습니다","objects":[]}},"warnings":[{"code":"parse-error","kind":"table","object":"(unknown)","line":2,"message":"예상치 못한 끝 (줄 끝)"},{"code":"incomplete","kind":"schema","object":"s","line":2,"message":"파일 끝의 문장이 구분자 없이 끊겼습니다 (줄 2) — 파일이 잘렸을 수 있습니다"}]}"#,
    );
    assert_json(
        &parse_sql_dump("/* Database : s */\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nCREATE TABLE `t` (\n  `a` int\n);\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\n").unwrap(),
        r#"{"model":{"name":"s","tables":[{"kind":"table","name":"t","columns":[{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false}],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"fidelity":"full"}],"views":[],"routines":[],"evidence":{"level":"complete","objects":[]}},"warnings":[]}"#,
    );
}

/// 경계: 인자 하나(문자열)를 읽는다. 타입이 다르면 경계 오류다 (판정 2)
#[test]
fn dispatch_reads_one_string() {
    let ok: Value = serde_json::from_str(&call(
        "parseSqlDump",
        r#"["/* Database : s */\nCREATE TABLE `t` (\n  `a` int\n);\n"]"#,
    ))
    .unwrap();
    assert_eq!(ok["ok"]["model"]["name"], "s");
    assert_eq!(ok["ok"]["model"]["tables"][0]["name"], "t");
    let err: Value = serde_json::from_str(&call("parseSqlDump", "[1]")).unwrap();
    assert_eq!(err["err"]["kind"], "Error");
    let message = err["err"]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with("core 인자 JSON 을 읽을 수 없습니다: parseSqlDump"),
        "{message}"
    );
}

/// 판정 4: 숫자가 아닌 SRID·KEY_BLOCK_SIZE·PARTITIONS 는 Rust 안에서 NaN 이고, 경계 출력에서는 키가 남은 채 null 이다
/// (types-roundtrip.test.ts 의 NaN 경우와 같은 입력)
#[test]
fn non_numeric_stored_numbers_are_null_at_the_boundary() {
    let sql = "/* Table : t */\nCREATE TABLE `t` (\n  `id` int NOT NULL,\n  `g` point NOT NULL /*!80003 SRID abc */,\n  KEY `ix` (`id`) KEY_BLOCK_SIZE=abc\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci\n/*!50100 PARTITION BY HASH (`id`)\nPARTITIONS abc */;\n";
    let args = serde_json::to_string(&[sql]).unwrap();
    let out: Value = serde_json::from_str(&call("parseSqlDump", &args)).unwrap();
    let table = &out["ok"]["model"]["tables"][0];
    let fields = [
        (&table["columns"][1], "srid"),
        (&table["indexes"][0], "keyBlockSize"),
        (&table["partition"], "count"),
    ];
    for (object, key) in fields {
        assert_eq!(object.get(key), Some(&Value::Null), "{key}: {object}");
    }
}
