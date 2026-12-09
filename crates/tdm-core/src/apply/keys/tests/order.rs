//! keys.test.ts: sortIndexes — VIRTUAL 생성 컬럼·함수 인덱스, 문장 앞 키의 원래 순서 (TS 탐침 값, node 24 의 V8 TimSort)
use super::*;
use crate::apply::auto_index::IndexRename;

const COLUMNS: [&str; 10] = [
    "`id` int NOT NULL",
    "`a` int DEFAULT NULL",
    "`a_nn` int NOT NULL",
    "`b` varchar(20) DEFAULT NULL",
    "`b_nn` varchar(20) NOT NULL",
    "`v` int GENERATED ALWAYS AS ((`a` + 1)) VIRTUAL",
    "`vn` int GENERATED ALWAYS AS ((`a_nn` + 1)) VIRTUAL NOT NULL",
    "`v2` int GENERATED ALWAYS AS ((`a` + 3)) VIRTUAL",
    "`s` int GENERATED ALWAYS AS ((`a` + 2)) STORED",
    "`sn` int GENERATED ALWAYS AS ((`a_nn` + 2)) STORED NOT NULL",
];

/// 키를 선언한 순서(키 줄 순서)대로 모델을 읽는다
fn model_of(keys: &[&str]) -> Table {
    let lines: Vec<&str> = COLUMNS
        .iter()
        .copied()
        .chain(["PRIMARY KEY (`id`)"])
        .chain(keys.iter().copied())
        .collect();
    let ddl = format!(
        "CREATE TABLE `t` (\n  {}\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;",
        lines.join(",\n  ")
    );
    let parsed = parse_sql_dump(&td_export(&ddl)).unwrap();
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    parsed.model.tables[0].clone()
}

fn joined(r: Result<Vec<Index>, CoreError>) -> Result<String, String> {
    r.map(|list| names_of(&list).join(" "))
        .map_err(|e| e.message)
}

fn order_of(keys: &[&str]) -> Result<String, String> {
    joined(sort_indexes(&model_of(keys), None))
}

/// 문장 앞부터 있던 키만 든 목록 (TS `{ before: t, existing: new Set(t.indexes), renames: [] }`)
fn order_with_context(keys: &[&str]) -> Result<String, String> {
    let t = model_of(keys);
    let ctx = KeyOrderContext {
        before: &t,
        before_columns: &t.columns,
        existing: t.indexes.len(),
        renames: &[],
    };
    joined(sort_indexes(&t, Some(&ctx)))
}

/// 선언 순서 → MySQL 8.0.46·8.4.11 이 찍은 순서
#[test]
fn sort_indexes_matches_mysql_order() {
    let cases: [(&[&str], &str); 22] = [
        (
            &[
                "KEY `kv` (`v`)",
                "KEY `ka` (`a`)",
                "UNIQUE KEY `uv` (`v`)",
                "UNIQUE KEY `ua` (`a`)",
                "UNIQUE KEY `uvn` (`vn`)",
                "UNIQUE KEY `uan` (`a_nn`)",
                "KEY `kva` (`v`,`a`)",
                "KEY `kav` (`a`,`v`)",
                "FULLTEXT KEY `ft` (`b`)",
                "KEY `ks` (`s`)",
                "KEY `kz` (`a_nn`)",
            ],
            "PRIMARY uan uvn ua uv ka ks kz kv kva kav ft",
        ),
        // VIRTUAL 이 든 키(혼합 포함)는 뒤로
        (
            &[
                "KEY `kv` (`v`)",
                "KEY `ka` (`a`)",
                "KEY `kva` (`v`,`a`)",
                "KEY `kav` (`a`,`v`)",
                "KEY `ks` (`s`)",
                "KEY `kz` (`a_nn`)",
            ],
            "PRIMARY ka ks kz kv kva kav",
        ),
        // VIRTUAL 끼리는 선언 순서
        (
            &["KEY `kv2` (`v2`)", "KEY `kv` (`v`)", "KEY `ka` (`a`)"],
            "PRIMARY ka kv2 kv",
        ),
        // STORED 는 일반 컬럼
        (
            &["KEY `kv` (`v`)", "KEY `ks` (`s`)", "KEY `ka` (`a`)"],
            "PRIMARY ks ka kv",
        ),
        // FULLTEXT 가 VIRTUAL 보다 뒤
        (
            &["KEY `kv` (`v`)", "FULLTEXT KEY `ft` (`b`)"],
            "PRIMARY kv ft",
        ),
        (
            &[
                "FULLTEXT KEY `ft` (`b`)",
                "KEY `kv` (`v`)",
                "KEY `ka` (`a`)",
            ],
            "PRIMARY ka kv ft",
        ),
        // UNIQUE 는 VIRTUAL 이어도 일반 인덱스보다 앞
        (
            &["KEY `ka` (`a`)", "UNIQUE KEY `uv` (`v`)"],
            "PRIMARY uv ka",
        ),
        (
            &["KEY `kv` (`v`)", "UNIQUE KEY `ua` (`a`)"],
            "PRIMARY ua kv",
        ),
        // NULL 허용 UNIQUE 안에서 VIRTUAL 이 뒤
        (
            &["UNIQUE KEY `uv` (`v`)", "UNIQUE KEY `ua` (`a`)"],
            "PRIMARY ua uv",
        ),
        // NOT NULL 이 VIRTUAL 보다 먼저 비교된다
        (
            &["UNIQUE KEY `uvn` (`vn`)", "UNIQUE KEY `ua` (`a`)"],
            "PRIMARY uvn ua",
        ),
        (
            &[
                "UNIQUE KEY `uvn` (`vn`)",
                "UNIQUE KEY `usn` (`sn`)",
                "UNIQUE KEY `uan` (`a_nn`)",
            ],
            "PRIMARY usn uan uvn",
        ),
        // 혼합 키 (VIRTUAL 파트가 앞이든 뒤든)
        (
            &["UNIQUE KEY `uva` (`v`,`a`)", "UNIQUE KEY `ua` (`a`)"],
            "PRIMARY ua uva",
        ),
        (
            &["UNIQUE KEY `uav` (`a`,`v`)", "UNIQUE KEY `ua` (`a`)"],
            "PRIMARY ua uav",
        ),
        // prefix(길이) 가 VIRTUAL 보다 먼저 비교된다: 길이 있는 키는 VIRTUAL 키보다도 뒤
        (
            &[
                "UNIQUE KEY `upb` (`b_nn`(5))",
                "UNIQUE KEY `uvn` (`vn`)",
                "UNIQUE KEY `uan` (`a_nn`)",
            ],
            "PRIMARY uan uvn upb",
        ),
        (
            &[
                "UNIQUE KEY `uvn` (`vn`)",
                "UNIQUE KEY `upb` (`b_nn`(5))",
                "UNIQUE KEY `uan` (`a_nn`)",
            ],
            "PRIMARY uan uvn upb",
        ),
        (
            &[
                "UNIQUE KEY `upb2` (`b`(5))",
                "UNIQUE KEY `uv` (`v`)",
                "UNIQUE KEY `ua` (`a`)",
            ],
            "PRIMARY ua uv upb2",
        ),
        // 함수 인덱스는 VIRTUAL 키와 같다
        (
            &["KEY `kf` (((`a` + 1)))", "KEY `ka` (`a`)", "KEY `kv` (`v`)"],
            "PRIMARY ka kf kv",
        ),
        (
            &["KEY `ka` (`a`)", "KEY `kv` (`v`)", "KEY `kf` (((`a` + 1)))"],
            "PRIMARY ka kv kf",
        ),
        (
            &[
                "KEY `kfa` (((`a` + 1)),`a`)",
                "KEY `kaf` (`a`,((`a` + 1)))",
                "KEY `ka` (`a`)",
            ],
            "PRIMARY ka kfa kaf",
        ),
        (
            &[
                "FULLTEXT KEY `ft` (`b`)",
                "KEY `kf` (((`a` + 1)))",
                "KEY `ka` (`a`)",
            ],
            "PRIMARY ka kf ft",
        ),
        // 함수 UNIQUE 의 NULL 허용을 몰라도 순서가 하나로 정해지는 경우
        (
            &[
                "UNIQUE KEY `uvn` (`vn`)",
                "UNIQUE KEY `ufn` (((`a_nn` + 1)))",
            ],
            "PRIMARY uvn ufn",
        ),
        (
            &[
                "UNIQUE KEY `ufa` (((`a_nn` + 1)),`a`)",
                "UNIQUE KEY `uan` (`a_nn`)",
                "UNIQUE KEY `uv` (`v`)",
            ],
            "PRIMARY uan ufa uv",
        ),
    ];
    for (keys, expected) in cases {
        assert_eq!(order_of(keys).as_deref(), Ok(expected), "{keys:?}");
    }
}

fn null_guess_refusal(a: &str, b: &str) -> String {
    format!(
        "UNIQUE 키 `{a}`·`{b}` 의 순서가 함수 식의 NULL 허용 여부에 달려 MySQL 과 같은 키 순서를 정할 수 없습니다 (식의 NULL 허용은 짐작하지 않습니다) — {RE_EXPORT}"
    )
}

/// 새 키끼리 함수 UNIQUE 의 NULL 허용에 따라 순서가 갈리면 RE_EXPORT 로 거부한다
#[test]
fn sort_indexes_refuses_orders_that_depend_on_expression_nullability() {
    let cases: [&[&str]; 4] = [
        &[
            "UNIQUE KEY `uf` (((`a` + 1)))",
            "UNIQUE KEY `ua` (`a`)",
            "UNIQUE KEY `uan` (`a_nn`)",
        ],
        &[
            "UNIQUE KEY `ufn` (((`a_nn` + 1)))",
            "UNIQUE KEY `uvn` (`vn`)",
            "UNIQUE KEY `uan` (`a_nn`)",
        ],
        &[
            "UNIQUE KEY `ufn` (((`a_nn` + 1)))",
            "UNIQUE KEY `uv` (`v`)",
            "UNIQUE KEY `ua` (`a`)",
        ],
        &[
            "UNIQUE KEY `ufn` (((`a_nn` + 1)))",
            "UNIQUE KEY `uvn` (`vn`)",
        ],
    ];
    for keys in cases {
        let message = order_of(keys).unwrap_err();
        assert!(
            message.contains("NULL 허용") && message.ends_with(RE_EXPORT),
            "{keys:?}: {message}"
        );
    }
    // 처음 걸린 쌍: 모르는 값이 든 키를 모든 키와 선언 순서로 먼저 견준다
    assert_eq!(order_of(cases[0]), Err(null_guess_refusal("uf", "ua")));
}

/// 이미 MySQL 순서인 목록은 그대로 두고, 입력 테이블은 바꾸지 않는다
#[test]
fn sort_indexes_keeps_mysql_ordered_lists() {
    let keys = [
        "UNIQUE KEY `uan` (`a_nn`)",
        "UNIQUE KEY `uvn` (`vn`)",
        "KEY `ka` (`a`)",
        "KEY `kv` (`v`)",
        "FULLTEXT KEY `ft` (`b`)",
    ];
    assert_eq!(order_of(&keys).as_deref(), Ok("PRIMARY uan uvn ka kv ft"));
    let reversed: Vec<&str> = keys.iter().rev().copied().collect();
    assert_eq!(
        order_of(&reversed).as_deref(),
        Ok("PRIMARY uan uvn ka kv ft")
    );
    let t = model_of(&reversed);
    let before: Vec<String> = t.indexes.iter().map(|i| i.name.clone()).collect();
    sort_indexes(&t, None).unwrap();
    assert_eq!(
        t.indexes.iter().map(|i| i.name.clone()).collect::<Vec<_>>(),
        before
    );
}

/// ua·ub 는 NULL 허용을 모르는 함수 UNIQUE 라 서로 견주면 결과가 갈린다. 문장 앞부터 있던 키면 원래 순서를 지키는데, 그 규칙은 전순서가 아니어서
/// (원래 순서로 ua < ub, ub < uc 인데 순위로는 uc < ua) 결과가 정렬 알고리즘에 달린다 — node 24 의 V8 TimSort 와 같은 결과 (TS 탐침 값)
const CYCLE: [&str; 4] = [
    "UNIQUE KEY `ua` (((`a_nn` + 1)),`b_nn`(5))",
    "UNIQUE KEY `ux` (`a_nn`)",
    "UNIQUE KEY `ub` (((`a_nn` + 1)))",
    "UNIQUE KEY `uc` (`vn`)",
];

fn with_fulltext(keys: &[&str], count: usize) -> Vec<String> {
    let mut all: Vec<String> = keys.iter().map(|k| (*k).to_owned()).collect();
    all.extend((1..=count).map(|k| format!("FULLTEXT KEY `ft{k}` (`b`)")));
    all
}

fn refs(keys: &[String]) -> Vec<&str> {
    keys.iter().map(String::as_str).collect()
}

#[test]
fn sort_indexes_follows_v8_timsort_for_existing_keys() {
    assert_eq!(
        order_with_context(&CYCLE).as_deref(),
        Ok("PRIMARY ux uc ua ub")
    );
    let padded = with_fulltext(&CYCLE, 3);
    assert_eq!(
        order_with_context(&refs(&padded)).as_deref(),
        Ok("PRIMARY ux uc ua ub ft1 ft2 ft3")
    );
    // n = 4: node 24 은 n < 8 도 TimSort 다 (node 26 은 BinaryInsertionSort 하나로 'PRIMARY uc ua ub')
    let run = [CYCLE[0], CYCLE[2], CYCLE[3]];
    assert_eq!(order_with_context(&run).as_deref(), Ok("PRIMARY ua ub uc"));
    let run_padded = with_fulltext(&run, 4);
    assert_eq!(
        order_with_context(&refs(&run_padded)).as_deref(),
        Ok("PRIMARY ua ub uc ft1 ft2 ft3 ft4")
    );
}

/// 문장 앞 정보가 없으면(CREATE TABLE) 모든 키가 새 키라 같은 목록을 거부한다
#[test]
fn sort_indexes_refuses_the_cycle_for_new_keys() {
    let run = [CYCLE[0], CYCLE[2], CYCLE[3]];
    let padded = with_fulltext(&CYCLE, 3);
    let run_padded = with_fulltext(&run, 4);
    for keys in [
        CYCLE.to_vec(),
        run.to_vec(),
        refs(&padded),
        refs(&run_padded),
    ] {
        assert_eq!(
            order_of(&keys),
            Err(null_guess_refusal("ua", "ub")),
            "{keys:?}"
        );
    }
}

fn renamed_ub() -> (Table, Table) {
    let before = model_of(&[
        "UNIQUE KEY `ub` (((`a_nn` + 1)))",
        "UNIQUE KEY `uvn` (`vn`)",
    ]);
    let indexes = before
        .indexes
        .iter()
        .map(|i| match i.name == "ub" {
            true => Index {
                name: "uz".into(),
                ..i.clone()
            },
            false => i.clone(),
        })
        .collect();
    let t = Table {
        indexes,
        ..before.clone()
    };
    (before, t)
}

fn rename(old: &str, to: &str) -> IndexRename {
    IndexRename {
        old: old.to_owned(),
        to: to.to_owned(),
    }
}

/// 이름을 바꾼 키: RENAME INDEX 를 거꾸로 따라가 문장 앞 정의를 찾는다. 못 찾으면 원래 순서를 지킬 근거가 없다
#[test]
fn sort_indexes_follows_renames_back() {
    let (before, t) = renamed_ub();
    let renames = [rename("ub", "uq"), rename("uq", "uz")];
    let ctx = KeyOrderContext {
        before: &before,
        before_columns: &before.columns,
        existing: t.indexes.len(),
        renames: &renames,
    };
    assert_eq!(
        joined(sort_indexes(&t, Some(&ctx))).as_deref(),
        Ok("PRIMARY uz uvn")
    );
    let missing = KeyOrderContext {
        renames: &[],
        ..ctx
    };
    assert_eq!(
        joined(sort_indexes(&t, Some(&missing))),
        Err(null_guess_refusal("uz", "uvn"))
    );
}

/// 식이 쓰는 컬럼의 정의가 바뀌면 순서가 그대로가 아니다
#[test]
fn sort_indexes_refuses_when_expression_columns_changed() {
    let (before, _) = renamed_ub();
    let t = retype(&before, "a_nn", "bigint");
    let ctx = KeyOrderContext {
        before: &before,
        before_columns: &before.columns,
        existing: t.indexes.len(),
        renames: &[],
    };
    assert_eq!(
        joined(sort_indexes(&t, Some(&ctx))),
        Err(null_guess_refusal("ub", "uvn"))
    );
}

/// 문장이 더한 키(existing 뒤)는 문장 앞 정의가 있어도 새 키다
#[test]
fn sort_indexes_treats_keys_after_existing_as_new() {
    let (before, _) = renamed_ub();
    let ctx = KeyOrderContext {
        before: &before,
        before_columns: &before.columns,
        existing: 1,
        renames: &[],
    };
    assert_eq!(
        joined(sort_indexes(&before, Some(&ctx))),
        Err(null_guess_refusal("ub", "uvn"))
    );
}
