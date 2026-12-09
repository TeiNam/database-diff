//! delimiter-command.test.ts 의 내부 경우와 조사 §5.2 위험의 TS 탐침 값. applyScript 를 거치는 경우는 version_comment 의 하네스(test_support)로 돈다 —
//! ALTER 처리기가 더하는 컬럼은 다른 모듈의 것이라 견주지 않고 MySQL 이 실행하는 글과 만든 루틴, 거부를 본다.
//! 아래 표: 받는 스크립트의 실행하는 글은 /tmp/rust-core-t12/probe/gen.ts, 위험 값은 probe/risk.ts 가 TS 로 찍었다
use super::*;
use crate::apply::version_comment::test_support::{
    Failure, assert_executed, assert_fast, assert_probe, fill, rejected, routine_names,
};
use crate::parse_dump::split_for_apply;

const PRE: &str = "ALTER TABLE t ADD a INT;\n";
const POST: &str =
    "DELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n";

/// TS expectReExport: 문장 번호, 안내에 든 말, 'DELIMITER 줄', RE_EXPORT 로 끝나는지, 안내가 밝힌 줄
fn assert_blocked(f: &Failure, index: usize, line: usize, parts: &[&str]) {
    assert_eq!(f.index, index, "{f:?}");
    for part in parts {
        assert!(f.reason.contains(part), "{part:?} 가 없다: {f:?}");
    }
    assert!(f.reason.contains("DELIMITER 줄"), "{f:?}");
    assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
    let head = format!("앞 문장 뒤(줄 {line})의 ");
    assert!(f.reason.contains(&head), "{f:?}");
}

/// 받는 표의 스크립트마다 루틴 p 를 만든다 (TS outcome 의 '/ p')
fn assert_routine_p(table: &[(&str, &[&str])]) {
    for (script, _) in table {
        assert_eq!(routine_names(script), ["p"], "{script:?}");
    }
}

/// TS: DELIMITER 줄 앞의 실행 주석·힌트 — 8.0 클라이언트만 버퍼에 남긴다 (F1) › RE_EXPORT 로 거부하고 표지의 줄을 밝힌다 — %s
#[test]
fn rejects_marks_and_hints_before_a_delimiter_line() {
    for middle in [
        "/*!40101 */\nDELIMITER ;;\n;;\n",
        "/*+ x */\nDELIMITER ;;\n;;\n",
        "/*!99999 */\nDELIMITER ;;\n/*!99999 */;;\n",
        "/*!40101 */\nDELIMITER ;;\n-- x\n;;\n",
        "/*!40101 */\nDELIMITER $$\n$$\nDELIMITER ;;\n",
        "/*!99999 \nDELIMITER ;; */\n;;\n",
    ] {
        let f = rejected(&format!(
            "{PRE}{middle}CREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n"
        ));
        let part = if middle.starts_with("/*+") {
            "힌트 /*+"
        } else {
            "실행 주석 /*!"
        };
        assert_blocked(&f, 2, 2, &[part]);
    }
}

/// TS: DELIMITER 줄 앞의 블록 주석·줄 주석 — 8.4 클라이언트만 버퍼에 남긴다 (F2) › RE_EXPORT 로 거부하고 그 줄을 밝힌다 — %s
#[test]
fn rejects_comments_the_84_client_keeps() {
    const BLOCK: &str = "'*'·'/' 가 든 블록 주석";
    for (before, line, part) in [
        ("/* 프로시저 추가 */\n-- 작성자: 홍길동\n", 3, "줄 주석"),
        ("/* 2024/01/15 프로시저 추가 */\n", 2, BLOCK),
        ("/**\n * 등급 프로시저\n */\n", 2, BLOCK),
        ("/* a*b */\n", 2, BLOCK),
        ("/* x **/\n", 2, BLOCK),
        ("/* x/*/\n", 2, BLOCK),
        ("/*/ x */\n", 2, BLOCK),
        ("   \n-- y\n", 3, "줄 주석"),
        ("  -- y\n", 2, "줄 주석"),
        ("\t-- y\n", 2, "줄 주석"),
        ("/* a */ -- y\n", 2, "줄 주석"),
        ("/* x */\n# y\n", 3, "줄 주석"),
    ] {
        assert_blocked(&rejected(&format!("{PRE}{before}{POST}")), 2, line, &[part]);
    }
}

/// TS: … › 앞 구분자와 같은 줄·스크립트 맨 앞도 같다 — %s
#[test]
fn rejects_comments_on_the_previous_delimiter_line_and_at_the_start() {
    for (head, index, line, part) in [
        (
            "ALTER TABLE t ADD a INT; /* a*b */\n",
            2,
            1,
            "'*'·'/' 가 든 블록 주석",
        ),
        ("ALTER TABLE t ADD a INT; /* x */ -- y\n", 2, 1, "줄 주석"),
        ("  -- y\n", 1, 1, "줄 주석"),
    ] {
        assert_blocked(&rejected(&format!("{head}{POST}")), index, line, &[part]);
    }
}

/// TS: 두 클라이언트가 모두 명령으로 읽는 DELIMITER 줄 › 받는다 — %s (넷 모두 a·b 와 루틴 p)
#[test]
fn accepts_delimiter_lines_both_clients_read() {
    assert_executed(DC_BOTH_READ);
    assert_routine_p(DC_BOTH_READ);
    assert_executed(DC_BOTH_READ_HEAD);
    assert_routine_p(DC_BOTH_READ_HEAD);
}

/// TS: mysql 클라이언트가 다르게 읽는 DELIMITER 인자 › RE_EXPORT 로 거부한다 — %s
#[test]
fn rejects_delimiter_arguments_the_client_reads_differently() {
    let d16 = "$".repeat(16);
    let d15 = "$".repeat(15);
    let tail = |end: &str| {
        format!("ALTER TABLE t ADD b INT{end}\nDELIMITER ;\nALTER TABLE t ADD c INT;\n")
    };
    let routine =
        "CREATE PROCEDURE p() BEGIN SELECT 1; END;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n";
    for (rest, part) in [
        (format!("DELIMITER {d16}\n{}", tail(&d15)), "15바이트"),
        (format!("DELIMITER {d16}\n{}", tail(&d16)), "15바이트"),
        (
            format!("DELIMITER 한글한글한글\n{}", tail("한글한글한")),
            "15바이트",
        ),
        (
            format!("DELIMITER $한글한글한\n{}", tail("$한글한글한")),
            "15바이트",
        ),
        (format!("DELIMITER;;\n{routine}"), "공백"),
        (format!("DELIMITER;; $$\n{}", tail("$$")), "공백"),
        (format!("DELIMITER\u{B};;\n{routine}"), "공백"),
        (format!("DELIMITER $\\$\n{}", tail("$$")), "백슬래시"),
        (format!("DELIMITER '$\\$'\n{}", tail("$\\$")), "백슬래시"),
        (
            format!("DELIMITER{}$$$$\n{}", " ".repeat(244), tail("$$")),
            "255바이트",
        ),
        (format!("DELIMITER ;; -- \\g\n{routine}"), "'\\g'"),
        (format!("del\u{131}miter ;;\n{routine}"), "첫 낱말"),
    ] {
        let f = rejected(&format!("{PRE}{rest}"));
        assert_eq!(f.index, 2, "{rest:?} → {f:?}");
        assert!(
            f.reason.starts_with("앞 문장 뒤(줄 2)의 DELIMITER 줄"),
            "{f:?}"
        );
        assert!(f.reason.contains(part), "{part:?} 가 없다: {f:?}");
        assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
    }
}

/// TS: … › 바꾼 구분자 뒤의 빈 DELIMITER 줄은 거부한다 (클라이언트는 오류를 내고 ;; 를 그대로 써 a·b·p)
#[test]
fn rejects_empty_delimiter_line_after_a_changed_delimiter() {
    let f = rejected(&format!(
        "{PRE}DELIMITER ;;\nDELIMITER\nCREATE PROCEDURE p() BEGIN SELECT 1; END;;\nDELIMITER ;\nALTER TABLE t ADD b INT;\n"
    ));
    assert_eq!(f.index, 2, "{f:?}");
    assert!(
        f.reason.contains("앞 문장 뒤(줄 3)의 DELIMITER 줄"),
        "{f:?}"
    );
    assert!(f.reason.contains("구분자가 없"), "{f:?}");
}

/// TS: … › 받는다 — %s (두 클라이언트 모두 문장 나누기와 같게 읽는다)
#[test]
fn accepts_delimiter_arguments_read_alike() {
    assert_executed(DC_ARG_ACCEPTED);
    for (script, _) in DC_ARG_ACCEPTED {
        let want: &[&str] = if script.contains("CREATE PROCEDURE") {
            &["p"]
        } else {
            &[]
        };
        assert_eq!(routine_names(script), want, "{script:?}");
    }
}

/// 조사 §5.2 (delimiter-command): 줄 맨 앞(0번)의 DELIMITER(lastIndexOf('\n', -1)), JS 공백(/\s/), 대소문자(/^delimiter$/i 는 ASCII 만),
/// 구분자의 UTF-8 바이트 수(대리 쌍은 4바이트), 줄 주석의 끝('--' 만 있는 줄·제어 문자), 대리 쌍 뒤의 줄
#[test]
fn matches_ts_probe_on_lines_spaces_case_and_bytes() {
    assert_probe(DC_RISK);
}

/// 조사 §5.2 (delimiter-command :72): 안내의 번호는 /^\d*/ 로 앞 32자리까지만 보인다 — 문장 앞 덩어리의 긴 번호는 leadingSkippedComments 가 먼저 거부해
/// 바로 부른다. TS 탐침 값 (probe/values.ts dc_long_mark_direct)
#[test]
fn blocked_mark_shows_at_most_32_digits() {
    let text = "ALTER TABLE t ADD a INT;\n/*!1234567890123456789012345678901234567890 */\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;";
    let split = split_for_apply(text).unwrap();
    let e = assert_commands_read_by_both(text, &split.statements[1].leading.commands).unwrap_err();
    assert_eq!(e.kind, "ApplyFailure");
    assert_eq!(
        e.message,
        "앞 문장 뒤(줄 2)의 실행 주석 /*!12345678901234567890123456789012 뒤에 구분자 없이 둔 DELIMITER 줄은 mysql 클라이언트의 판에 따라 명령으로 읽지 않습니다 — 8.0 클라이언트는 실행 주석·힌트를 지우지 않고 버퍼에 남겨 DELIMITER 줄을 문장으로 보내 1064 이고, 8.4 클라이언트는 그 앞이 공백과 블록 주석('*'·'/' 가 없는 것)뿐이면 주석을 버리고 명령으로 읽습니다 (주석 뒤에 ';' 를 두어 주세요) — td-export 로 다시 뽑아 올려 주세요"
    );
}

/// 조사 §5.2 (delimiter-command :36): JS 공백(NBSP·U+2028·U+FEFF)은 버퍼의 공백이다 (assertLeadingSpaces 가 따로 거부한다). U+0085 는 JS 공백이 아니라
/// 문장 나누기가 그 줄을 문장의 글로 읽는다. TS 탐침 값 (probe/values.ts dc_space_*)
#[test]
fn js_spaces_before_a_delimiter_line_are_buffer_spaces() {
    for space in ['\u{A0}', '\u{2028}', '\u{FEFF}'] {
        let text = format!(
            "ALTER TABLE t ADD a INT;\n{space}\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;"
        );
        let split = split_for_apply(&text).unwrap();
        let commands = &split.statements[1].leading.commands;
        let seen: Vec<_> = commands
            .iter()
            .map(|c| (c.from.utf16, c.at.utf16, c.end.utf16, c.delimiter.as_str()))
            .collect();
        assert_eq!(seen, [(24, 27, 39, ";;")], "{space:?}");
        assert_eq!(commands[0].previous, ";");
        assert_eq!(assert_commands_read_by_both(&text, commands), Ok(()));
    }
    let text = "ALTER TABLE t ADD a INT;\n\u{85}\nDELIMITER ;;\nCREATE PROCEDURE p() SELECT 1;;\nDELIMITER ;";
    let split = split_for_apply(text).unwrap();
    let ddls: Vec<&str> = split
        .statements
        .iter()
        .map(|s| s.statement.ddl.as_str())
        .collect();
    assert_eq!(
        ddls,
        [
            "ALTER TABLE t ADD a INT",
            "\u{85}\nDELIMITER",
            "CREATE PROCEDURE p() SELECT 1"
        ]
    );
    assert!(
        split
            .statements
            .iter()
            .all(|s| s.leading.commands.is_empty())
    );
}

/// 조사 §5.2 (delimiter-command :99): lastIndexOf('\n', c.at - 1) — 원문 맨 앞의 DELIMITER 와 공백만 앞선 DELIMITER 의 줄도 그 줄 처음부터 읽는다.
/// TS 탐침 값 (probe/values.ts dc_line_start·dc_line_indented)
#[test]
fn reads_delimiter_lines_from_the_start_of_the_script() {
    const BACKSLASH: &str = "앞 문장 뒤(줄 1)의 DELIMITER 줄은 mysql 클라이언트가 다르게 읽습니다 — 구분자의 따옴표 밖 백슬래시는 지우고, 남은 백슬래시는 오류로 거부해 구분자를 바꾸지 않습니다 — td-export 로 다시 뽑아 올려 주세요";
    for text in [
        "DELIMITER  $\\$\nSELECT 1$$\nDELIMITER ;",
        " \tDELIMITER $\\$\nSELECT 1$$\nDELIMITER ;",
    ] {
        let split = split_for_apply(text).unwrap();
        let e = assert_client_delimiters(text, &split.statements[0].leading.commands).unwrap_err();
        assert_eq!(e.message, BACKSLASH, "{text:?}");
    }
}

/// TS apply-performance-statements (COMMAND_CASES 의 DELIMITER 줄): 줄마다 앞 경계 뒤부터 그 줄 앞까지만 훑는다 — 3 초 안에 (리뷰 15회차 F1·F2, 판정 12)
#[test]
fn buffers_before_delimiter_lines_stay_linear() {
    assert_fast(
        &fill(
            |_| "/* 메모 */\nDELIMITER ;;".into(),
            "\n",
            "",
            "\nALTER TABLE member ADD a INT;;",
        ),
        None,
    );
    assert_fast(
        &fill(
            |_| "/* 메모 */".into(),
            " ",
            "ALTER TABLE member ADD a INT;\n",
            "\nDELIMITER ;;\nALTER TABLE member ADD b INT;;",
        ),
        None,
    );
}

mod ts_values;
use ts_values::*;

/// 최종 리뷰 F-3: 자리가 어긋난 DELIMITER 줄(문장 나누기의 불변식이 깨진 경우 — 문장 나누기는 만들지 않는다)은 막는 것이 없다고 보지 않고 거부한다 (fail closed).
/// 여러 바이트 글자 가운데서 시작하는 줄과 원문 끝을 넘는 줄. 닫지 않은 블록 주석의 끝(end)이 없는 경우는 block_kind 가 먼저 거부해 닿지 않는다
#[test]
fn misplaced_command_lines_fail_closed() {
    let pos = |byte: usize| Pos { utf16: 0, byte };
    let line = |from: usize, at: usize| CommandLine {
        from: pos(from),
        at: pos(at),
        end: pos(at),
        delimiter: ";;".into(),
        previous: ";".into(),
    };
    // '가' 는 3 바이트라 1 은 글자 가운데다
    let script = "가 \nDELIMITER ;;\n";
    assert_eq!(first_blocker(script, &line(1, 5)), Some((1, Kind::Other)));
    assert_eq!(
        first_blocker(script, &line(40, 50)),
        Some((40, Kind::Other))
    );
    // 공백뿐이어도 원문 끝을 넘는 줄은 끝에서 거부한다. 바른 자리면 막는 것이 없다
    assert_eq!(first_blocker("  ", &line(0, 10)), Some((2, Kind::Other)));
    assert_eq!(first_blocker("  ", &line(0, 2)), None);
    // 거부 안내는 어긋난 자리에서도 만든다
    assert!(blocked_reason(script, 1, Kind::Other).ends_with(RE_EXPORT));
    assert!(blocked_reason(script, 40, Kind::Other).ends_with(RE_EXPORT));
}
