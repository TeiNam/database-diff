//! apply/print-dump.ts: 모델 → td-export 0.1.52 형식 SQL. 서버가 ALTER 적용 결과를 원문으로 저장한다 — parse_sql_dump 로 다시 읽으면 같은 모델이 나와야 한다

use std::collections::HashSet;
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::apply::types::fail;
use crate::error::CoreError;
use crate::js::regex;
use crate::model::{Routine, SchemaModel};
use crate::print::{print_routine, print_table, print_view};

const HEADER: [&str; 3] = [
    "SET NAMES utf8mb4;",
    "SET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;",
    "SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';",
];
const TRAILER: [&str; 2] = [
    "SET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;",
    "SET SQL_MODE = @OLD_SQL_MODE;",
];
const DELIMITERS: [&str; 3] = [";;", "$$", "//"];

/// TS UNSAFE_COMMENT `/\*\/|[\r\n]/`
fn unsafe_comment(name: &str) -> bool {
    name.contains("*/") || name.contains(['\r', '\n'])
}

/// 구분자 후보: 본문에 없고, 본문 바로 뒤에 붙여도 맨 끝에서만 나타나야 한다. 본문이 ';' 로 끝나면 뒤에 붙인 ';;' 가 한 글자 앞에서 시작하는 것으로 읽혀 문장 끝이 앞당겨진다.
/// 구분자가 ASCII 라 바이트 위치로 견줘도 TS indexOf(UTF-16)와 같다
fn fits_after(ddl: &str, delimiter: &str) -> bool {
    format!("{ddl}{delimiter}").find(delimiter) == Some(ddl.len())
}

/// 객체 머리 주석. 이름에 주석을 닫는 문자가 있으면 주석을 쓰지 않는다 (파서는 주석을 보지 않는다)
fn push_object(out: &mut Vec<String>, name: &str, ddl: &str) {
    out.push(String::new());
    if !unsafe_comment(name) {
        out.push(format!("/* Table : {name} */"));
    }
    out.push(terminate(ddl, ";"));
    out.push(String::new());
}

/// 문장 끝맺음(; 또는 구분자). 마지막 줄이 줄 주석(-- · #)으로 끝나면 바로 뒤에 붙인 끝맺음이 주석에 먹혀, 다시 읽을 때 뒤의 객체가 모두 이 문장에 딸려 간다.
/// 마지막 줄에 주석 표지가 있으면 새 줄에 둔다 (문자열 안의 표지에서도 새 줄이 들어가지만 공백만 바뀐다 — 파서가 문장을 trim 한다)
fn terminate(text: &str, end: &str) -> String {
    let last = text.rfind('\n').map_or(text, |i| &text[i + 1..]);
    if last.contains("--") || last.contains('#') {
        format!("{text}\n{end}")
    } else {
        format!("{text}{end}")
    }
}

/// 고르는 번호는 쓴 번호 수 + 1 을 넘지 않아 (1,000,000자 본문이면 일곱 자리 안) 앞부분은 아홉 자리까지만 센다
const MAX_NUMBER_DIGITS: usize = 9;
static NUMBERED: LazyLock<Regex> = LazyLock::new(|| regex(r"\$\$(\d+)"));

/// ;;·$$·// 가 모두 본문에 있으면 본문에 없는 '$$<번호>' 를 쓴다 (리뷰 1회차 M-6). '$$12' 가 있으면 '$$1' 도 본문 안에서 먼저 나오므로,
/// 본문의 '$$<숫자>' 마다 숫자의 앞부분을 모두 쓴 번호로 친다. 한 번 훑어 모으므로 본문 길이에 비례한다
fn numbered_delimiter(ddl: &str) -> String {
    let mut used = HashSet::new();
    for m in NUMBERED.captures_iter(ddl) {
        let digits = m.get(1).map_or("", |g| g.as_str());
        for k in 1..=digits.len().min(MAX_NUMBER_DIGITS) {
            used.insert(&digits[..k]);
        }
    }
    // 쓴 번호는 유한하므로 늘 찾는다
    (1u64..)
        .map(|n| format!("$${n}"))
        .find(|d| !used.contains(&d[2..]) && fits_after(ddl, d))
        .unwrap_or_default()
}

/// 객체 순서는 모델 그대로 둔다. parse_sql_dump 가 파일 순서를 지키므로 다시 읽으면 순서까지 같은 모델이 나온다
pub fn print_sql_dump(model: &SchemaModel) -> Result<String, CoreError> {
    if unsafe_comment(&model.name) {
        return fail(format!(
            "스키마 이름에 '*/'·줄바꿈이 있어 덤프 머리말을 쓸 수 없습니다: {}",
            model.name
        ));
    }
    let mut out = vec![format!("/* Database : {} */", model.name)];
    out.extend(HEADER.map(String::from));
    out.push(String::new());
    if !model.routines.is_empty() {
        out.push("/* Routines */".into());
        out.extend(model.routines.iter().flat_map(routine_block));
    }
    for t in &model.tables {
        push_object(&mut out, &t.name, &print_table(t, true));
    }
    for v in &model.views {
        push_object(&mut out, &v.name, &print_view(v, false));
    }
    out.push(String::new());
    out.extend(TRAILER.map(String::from));
    out.push(String::new());
    Ok(out.join("\n"))
}

/// td-export 0.1.52 의 루틴 블록: SQL_MODE 저장·설정 → DELIMITER → CREATE → 복원
fn routine_block(r: &Routine) -> Vec<String> {
    let ddl = print_routine(r, false);
    let delimiter = DELIMITERS
        .iter()
        .find(|d| fits_after(&ddl, d))
        .map_or_else(|| numbered_delimiter(&ddl), |d| (*d).to_owned());
    let mode = r
        .sql_mode
        .as_ref()
        .map(|m| format!("SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = '{m}';"));
    let restore = mode
        .is_some()
        .then(|| "SET SQL_MODE = @OLD_ROUTINE_SQL_MODE;".to_owned());
    mode.into_iter()
        .chain([
            format!("DELIMITER {delimiter}"),
            terminate(&ddl, &delimiter),
            "DELIMITER ;".into(),
        ])
        .chain(restore)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    // TS printSqlDump 로 뽑은 기대값 (모델 JSON → 출력)
    const MIXED_MODEL: &str = r##"{"name":"shop","tables":[{"kind":"table","name":"t","columns":[{"name":"id","type":"int","nullable":false,"invisible":false,"autoIncrement":false}],"indexes":[],"foreignKeys":[],"checks":[],"options":[{"key":"ENGINE","value":"InnoDB"}],"fidelity":"full"},{"kind":"table","name":"a*/b","columns":[{"name":"id","type":"int","nullable":false,"invisible":false,"autoIncrement":false}],"indexes":[],"foreignKeys":[],"checks":[],"options":[{"key":"ENGINE","value":"InnoDB"}],"fidelity":"full"},{"kind":"table","name":"c\nd","columns":[{"name":"id","type":"int","nullable":false,"invisible":false,"autoIncrement":false}],"indexes":[],"foreignKeys":[],"checks":[],"options":[{"key":"ENGINE","value":"InnoDB"}],"fidelity":"full"}],"views":[{"kind":"view","name":"v","body":"select 1 AS `x`","fidelity":"full"},{"kind":"view","name":"w\r","body":"select 1 AS `x`","fidelity":"full"}],"routines":[{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT 1; END","sqlMode":""},{"kind":"function","name":"f","params":"x int","returns":"int","characteristics":{"deterministic":true},"body":"RETURN x","sqlMode":"STRICT_TRANS_TABLES"}]}"##;
    const MIXED_DUMP: &str = "/* Database : shop */\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\n/* Routines */\nSET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = '';\nDELIMITER ;;\nCREATE PROCEDURE `p`()\nBEGIN SELECT 1; END;;\nDELIMITER ;\nSET SQL_MODE = @OLD_ROUTINE_SQL_MODE;\nSET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = 'STRICT_TRANS_TABLES';\nDELIMITER ;;\nCREATE FUNCTION `f`(x int) RETURNS int\n    DETERMINISTIC\nRETURN x;;\nDELIMITER ;\nSET SQL_MODE = @OLD_ROUTINE_SQL_MODE;\n\n/* Table : t */\nCREATE TABLE `t` (\n  `id` int NOT NULL\n) ENGINE=InnoDB;\n\n\nCREATE TABLE `a*/b` (\n  `id` int NOT NULL\n) ENGINE=InnoDB;\n\n\nCREATE TABLE `c\nd` (\n  `id` int NOT NULL\n) ENGINE=InnoDB;\n\n\n/* Table : v */\nCREATE VIEW `v` AS select 1 AS `x`;\n\n\nCREATE VIEW `w\r` AS select 1 AS `x`;\n\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n";
    const DELIMITERS_MODEL: &str = r##"{"name":"s","tables":[],"views":[],"routines":[{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT ';;'; END"},{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT ';;', '$$'; END"},{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT ';;', '$$', '//'; END"},{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT ';;', '$$', '//', '$$12'; END"},{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT 1; END;"},{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT 1; END -- tail"},{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT 1; END # tail"},{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT ';;', '$$', '//', '$$1', '$$2'; END$"},{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"BEGIN SELECT ';;', '$$', '//'; END$$"}]}"##;
    const DELIMITERS_DUMP: &str = "/* Database : s */\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\n/* Routines */\nDELIMITER $$\nCREATE PROCEDURE `p`()\nBEGIN SELECT ';;'; END$$\nDELIMITER ;\nDELIMITER //\nCREATE PROCEDURE `p`()\nBEGIN SELECT ';;', '$$'; END//\nDELIMITER ;\nDELIMITER $$1\nCREATE PROCEDURE `p`()\nBEGIN SELECT ';;', '$$', '//'; END$$1\nDELIMITER ;\nDELIMITER $$2\nCREATE PROCEDURE `p`()\nBEGIN SELECT ';;', '$$', '//', '$$12'; END$$2\nDELIMITER ;\nDELIMITER $$\nCREATE PROCEDURE `p`()\nBEGIN SELECT 1; END;$$\nDELIMITER ;\nDELIMITER ;;\nCREATE PROCEDURE `p`()\nBEGIN SELECT 1; END -- tail\n;;\nDELIMITER ;\nDELIMITER ;;\nCREATE PROCEDURE `p`()\nBEGIN SELECT 1; END # tail\n;;\nDELIMITER ;\nDELIMITER $$3\nCREATE PROCEDURE `p`()\nBEGIN SELECT ';;', '$$', '//', '$$1', '$$2'; END$$$3\nDELIMITER ;\nDELIMITER $$1\nCREATE PROCEDURE `p`()\nBEGIN SELECT ';;', '$$', '//'; END$$$$1\nDELIMITER ;\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n";
    const FAILED_MODEL: &str = r##"{"name":"s","tables":[{"kind":"table","name":"broken","columns":[{"name":"id","type":"int","nullable":false,"invisible":false,"autoIncrement":false}],"indexes":[],"foreignKeys":[],"checks":[],"options":[{"key":"ENGINE","value":"InnoDB"}],"fidelity":"full","parseError":"x","rawDdl":"CREATE TABLE `broken` (`id` int, ???) -- note"}],"views":[{"kind":"view","name":"bv","body":"select 1 AS `x`","fidelity":"full","parseError":"x","rawDdl":"CREATE VIEW `bv` AS select ??? # note\n"}],"routines":[]}"##;
    const FAILED_DUMP: &str = "/* Database : s */\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\n\n/* Table : broken */\nCREATE TABLE `broken` (`id` int, ???) -- note\n;\n\n\n/* Table : bv */\nCREATE VIEW `bv` AS select ??? # note\n;\n\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n";

    fn model(json: &str) -> SchemaModel {
        serde_json::from_str(json).unwrap()
    }

    fn routines(bodies: &[&str]) -> SchemaModel {
        let routines: Vec<_> = bodies
            .iter()
            .map(|body| serde_json::json!({ "kind": "procedure", "name": "p", "params": "", "characteristics": {}, "body": body }))
            .collect();
        serde_json::from_value(
            serde_json::json!({ "name": "s", "tables": [], "views": [], "routines": routines }),
        )
        .unwrap()
    }

    #[test]
    fn prints_header_objects_and_trailer_like_ts() {
        assert_eq!(
            print_sql_dump(&model(
                r#"{"name":"shop","tables":[],"views":[],"routines":[]}"#
            ))
            .unwrap(),
            "/* Database : shop */\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n"
        );
        // 루틴 SQL_MODE 저장·복원(빈 문자열 포함), 이름에 '*/'·줄바꿈이 있는 객체는 머리 주석만 뺀다
        assert_eq!(print_sql_dump(&model(MIXED_MODEL)).unwrap(), MIXED_DUMP);
        // 원문이 줄 주석으로 끝나면 끝맺음을 새 줄에 둔다
        assert_eq!(print_sql_dump(&model(FAILED_MODEL)).unwrap(), FAILED_DUMP);
    }

    /// 위험(fitsAfter·`$$<번호>`): ;; → $$ → // → 본문에 없는 $$1 …, 끝이 구분자의 첫 글자면 다음 후보
    #[test]
    fn picks_a_delimiter_the_body_does_not_contain() {
        assert_eq!(
            print_sql_dump(&model(DELIMITERS_MODEL)).unwrap(),
            DELIMITERS_DUMP
        );
    }

    #[test]
    fn refuses_schema_names_that_break_the_header() {
        for name in ["a*/b", "a\nb", "a\r"] {
            let m = SchemaModel {
                name: name.into(),
                ..routines(&[])
            };
            let e = print_sql_dump(&m).unwrap_err();
            assert_eq!(e.kind, "ApplyFailure");
            assert_eq!(
                e.message,
                format!("스키마 이름에 '*/'·줄바꿈이 있어 덤프 머리말을 쓸 수 없습니다: {name}")
            );
        }
    }

    /// print-dump.test.ts: 번호 구분자를 찾는 데 드는 시간이 본문 길이에 비례한다 ($$1 … $$N 이 든 본문)
    #[test]
    fn numbered_delimiter_search_is_linear() {
        let count = 20_000;
        let numbers: Vec<String> = (1..=count).map(|i| format!("'$${i}'")).collect();
        let body = format!("BEGIN SELECT ';;', '$$', '//', {}; END", numbers.join(", "));
        let started = Instant::now();
        let text = print_sql_dump(&routines(&[&body])).unwrap();
        assert!(started.elapsed().as_millis() < 1000);
        assert!(text.contains(&format!("DELIMITER $${}\n", count + 1)));
        // 아홉 자리 넘는 숫자는 앞 아홉 자리까지만 센다 (고르는 번호는 쓴 번호 수 + 1 을 넘지 않는다)
        let text = print_sql_dump(&routines(&[
            "BEGIN SELECT ';;', '$$', '//', '$$12345678901234'; END",
        ]))
        .unwrap();
        assert!(text.contains("DELIMITER $$2\n"));
    }
}
