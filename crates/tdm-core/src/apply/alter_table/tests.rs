//! alter-table.ts 의 내부 경우. 절을 적용하는 경우는 TS 테스트가 applyScript('../src')로 그림자 모드에서 견주고, apply/tests.rs 의 TS 값 표도 본다
use super::*;
use crate::lexer::tokenize;

fn kept(src: &str) -> Vec<String> {
    let toks = tokenize(src).unwrap();
    without_algorithm_lock(&toks)
        .iter()
        .map(|t| t.v.clone())
        .collect()
}

/// 끝에서부터 ALGORITHM [=] x·LOCK [=] x 를 차례로 뗀다 (대소문자 무시). 가운데의 것은 남는다
#[test]
fn without_algorithm_lock_strips_trailing_options() {
    assert_eq!(kept("(a) ALGORITHM INPLACE LOCK = NONE"), ["(", "a", ")"]);
    assert_eq!(kept("lock=default algorithm=copy"), Vec::<String>::new());
    assert_eq!(kept("(a) COMMENT 'x'"), ["(", "a", ")", "COMMENT", "x"]);
    assert_eq!(
        kept("ALGORITHM = COPY (a)"),
        ["ALGORITHM", "=", "COPY", "(", "a", ")"]
    );
    // 값이 없는 'ALGORITHM =' 도 키와 한 토큰으로 뗀다 (TS 와 같다)
    assert_eq!(kept("(a) ALGORITHM ="), ["(", "a", ")"]);
}

/// JS /^(ALGORITHM|LOCK)$/i 는 ASCII 로만 접는다: 점 없는 ı·켈빈 기호(U+212A)는 그 단어가 아니다 (Cursor::is_word 는 toUpperCase 로 접는다)
#[test]
fn without_algorithm_lock_folds_ascii_only() {
    assert_eq!(kept("ALGORıTHM=INPLACE"), ["ALGORıTHM", "=", "INPLACE"]);
    assert_eq!(kept("LOC\u{212A}=NONE"), ["LOC\u{212A}", "=", "NONE"]);
}

/// 컬럼 절이 없는 문장은 문장 앞 컬럼을 옮겨 쓴다 (apply_clauses·check_keys). 컬럼은 그대로 남고, PRIMARY KEY 가 NOT NULL 로 바꾼 컬럼은 문장 앞에 NULL 허용이었으므로
/// 그 컬럼의 SET NULL FK 는 1830 이다 (TS alter-table.test.ts › SET NULL FK 컬럼은 NOT NULL 이 될 수 없다)
#[test]
fn statements_without_column_clauses_read_the_columns_before() {
    use crate::apply::apply_script;
    use crate::apply::types::{ApplyOptions, ApplyResult};
    use crate::apply::version_comment::test_support::td_export;
    use crate::parse_dump::parse_sql_dump;
    const PARENT: &str = "CREATE TABLE `parent` (\n  `id` int unsigned NOT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";
    const CHILD: &str = "CREATE TABLE `child` (\n  `id` int NOT NULL,\n  `pid` int unsigned DEFAULT NULL,\n  PRIMARY KEY (`id`),\n  KEY `pid` (`pid`),\n  CONSTRAINT `child_ibfk_1` FOREIGN KEY (`pid`) REFERENCES `parent` (`id`) ON DELETE SET NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";
    let model = parse_sql_dump(&td_export(&format!("{PARENT}\n\n{CHILD}")))
        .unwrap()
        .model;
    let opts = ApplyOptions {
        schema_name: "shop".into(),
        defaults: None,
        sql_mode: None,
    };
    let run = |script: &str| apply_script(&model, script, &opts).unwrap();
    let ApplyResult::Ok { model: after, .. } = run("ALTER TABLE child COMMENT 'c';") else {
        panic!("COMMENT 를 받지 않았다");
    };
    assert_eq!(after.tables[1].columns, model.tables[1].columns);
    let ApplyResult::Err { error, .. } =
        run("ALTER TABLE child DROP PRIMARY KEY, ADD PRIMARY KEY (pid);")
    else {
        panic!("PRIMARY KEY (pid) 를 받았다");
    };
    assert!(error.reason.contains("(MySQL 1830)"), "{}", error.reason);
    // 손으로 고친 덤프: NULL 허용 PRIMARY KEY 컬럼은 컬럼 절이 없는 문장에서도 NOT NULL 이 된다 (TS 도 1830)
    const HAND: &str = "CREATE TABLE `child` (\n  `pid` int unsigned DEFAULT NULL,\n  PRIMARY KEY (`pid`),\n  CONSTRAINT `child_ibfk_1` FOREIGN KEY (`pid`) REFERENCES `parent` (`id`) ON DELETE SET NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";
    let hand = parse_sql_dump(&td_export(&format!("{PARENT}\n\n{HAND}")))
        .unwrap()
        .model;
    let ApplyResult::Err { error, .. } =
        apply_script(&hand, "ALTER TABLE child COMMENT 'c';", &opts).unwrap()
    else {
        panic!("NULL 허용 PRIMARY KEY 컬럼의 SET NULL FK 를 받았다");
    };
    assert!(error.reason.contains("(MySQL 1830)"), "{}", error.reason);
}
