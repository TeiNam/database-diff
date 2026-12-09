//! parse-md.ts 테스트: 조사 §5.2 위험·판정 3·8 테스트. 기대값은 TS 탐침 출력이다 (TS 결과의 canonicalJson, 탐침은 커밋하지 않는다)
use serde::Serialize;
use serde_json::{Value, json};

use super::*;
use crate::api::call;
use crate::canonical::canonical_json;
use crate::model::Column;

/// 판정 3 의 V8 문구
const V8: &str = "Cannot read properties of undefined (reading 'length')";

const HEAD: [&str; 16] = [
    "shop ",
    "=============",
    "",
    "## Table List",
    "- [t ()](#t)",
    " ",
    "## t",
    "**Information**",
    "|Table type|Engine|Row format|Collate|Comment|",
    "|---|---|---|---|---|",
    "|BASE TABLE|InnoDB|Dynamic|utf8mb4_0900_ai_ci||",
    "",
    "**Columns**",
    "|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|",
    "|---|---|---|---|---|---|---|---|---|",
    "|id|int|NO||||PRI|||",
];
const INFO: [&str; 5] = [
    "**Information**",
    "|Table type|Engine|Row format|Collate|Comment|",
    "|---|---|---|---|---|",
    "|BASE TABLE|InnoDB|Dynamic|utf8mb4_0900_ai_ci||",
    "",
];
const COLS: [&str; 3] = [
    "**Columns**",
    "|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|",
    "|---|---|---|---|---|---|---|---|---|",
];

fn doc(lines: &[&str]) -> String {
    lines.join("\n")
}

/// 테이블 t 하나: 머리(제목·Table List·Information·Columns 머리·id 행) + 행 + 그 뒤 줄 + 끝 표식(' ')
fn md(rows: &[&str], after: &[&str]) -> String {
    let lines: Vec<&str> = HEAD
        .iter()
        .chain(rows)
        .chain(after)
        .chain(&["", " "])
        .copied()
        .collect();
    doc(&lines)
}

/// Columns 행 (Nullable NO, Charset·Collation·Key 빈 칸)
fn row(name: &str, ty: &str, def: &str, extra: &str, comment: &str) -> String {
    format!("|{name}|{ty}|NO|{def}||||{extra}|{comment}|")
}

fn assert_json<T: Serialize>(value: &T, want: &str) {
    let want: Value = serde_json::from_str(want).unwrap();
    assert_eq!(
        canonical_json(&serde_json::to_value(value).unwrap()),
        canonical_json(&want)
    );
}

fn warn(d: &ParsedDump) -> Vec<Value> {
    d.warnings
        .iter()
        .map(|w| json!([w.code, w.kind, w.object, w.line, w.message]))
        .collect()
}

fn tables(d: &ParsedDump) -> Vec<Value> {
    d.model
        .tables
        .iter()
        .map(|t| json!([t.name, t.parse_error]))
        .collect()
}

fn columns(d: &ParsedDump) -> &[Column] {
    d.model.tables.first().map_or(&[], |t| &t.columns)
}

/// 판정 3: 칸이 모자란 Columns 행은 TS 의 V8 TypeError 문구를 parseError·경고에 남긴다 (0.1.46+ 셀 나누기도 같다)
#[test]
fn short_columns_row_keeps_v8_message() {
    let escaped = row("n", "int", "0", "", "a \\* b");
    for text in [
        md(&["| a |"], &[]),
        md(&["|"], &[]),
        md(&[&escaped, "|  |"], &[]),
        md(&[&escaped, "|q|\u{3000}"], &[]),
    ] {
        let d = parse_md_dump(&text);
        let want = json!({"tables": [["t", V8]], "warn": [["parse-error", "table", "t", 7, V8]]});
        assert_json(
            &json!({"tables": tables(&d), "warn": warn(&d)}),
            &want.to_string(),
        );
    }
    // 앞 행의 오류가 먼저다
    let d = parse_md_dump(&md(&["|x|int(|NO||||||", "|y|"], &[]));
    assert_json(
        &json!({"tables": tables(&d), "warn": warn(&d)}),
        r#"{"tables":[["t","타입 값이 허용 형식이 아닙니다: \"int(\""]],"warn":[["parse-error","table","t",7,"타입 값이 허용 형식이 아닙니다: \"int(\""]]}"#,
    );
    // 0.1.46+ 셀 나누기의 끝 칸은 JS trim 으로 버린다: U+0085 는 공백이 아니라 타입 칸으로 남는다
    let d = parse_md_dump(&md(&[&escaped, "|q|\u{85}"], &[]));
    assert_json(
        &warn(&d),
        r#"[["parse-error","table","t",7,"타입 값이 허용 형식이 아닙니다: \"\u0085\""]]"#,
    );
    let d = parse_md_dump(&md(&[&escaped, "|q|int|NO|0|||||x\\|y<br>z\\\\|"], &[]));
    assert_json(
        &columns(&d)
            .iter()
            .map(|c| json!([c.name, c.comment]))
            .collect::<Vec<_>>(),
        r#"[["id",null],["n","a * b"],["q","x|y\nz\\"]]"#,
    );
}

const UNMARKED: &str =
    "MD 끝 표식이 없음 — 편집기가 줄 끝 공백을 지웠다면 원본을 올려 주세요 (마지막 섹션 t)";
const NO_STRUCTURE: &str =
    "td-export MD 구조(스키마 제목·## Table List)가 없습니다 — 스키마 정의서가 아닙니다";

/// 판정 8: 판정 경고의 line 은 split('\n') 의 줄 수다 (끝 개행이 있으면 빈 마지막 줄까지 센다)
#[test]
fn verdict_warning_line_is_split_line_count() {
    let body = doc(&[
        "shop",
        "",
        "## Table List",
        "- [t ()](#t)",
        "",
        "## t",
        INFO[0],
        INFO[1],
        INFO[2],
        INFO[3],
        "",
        COLS[0],
        COLS[1],
        COLS[2],
        "|id|int|NO||||PRI|||",
    ]);
    let cases = [
        (format!("{body}\n"), "incomplete", "shop", 16, UNMARKED),
        (body.clone(), "incomplete", "shop", 15, UNMARKED),
        (String::new(), "non-schema", "", 1, NO_STRUCTURE),
        ("x\r\ny\r\n".to_owned(), "non-schema", "x", 3, NO_STRUCTURE),
    ];
    for (text, code, object, line, message) in cases {
        let d = parse_md_dump(&text);
        assert_json(
            &warn(&d),
            &json!([[code, "schema", object, line, message]]).to_string(),
        );
    }
    // 탐침은 Columns 구분 줄 앞에서 자른 글에 '\n' 을 붙였다
    let cut = body
        .find(COLS[2])
        .and_then(|at| body.get(..at))
        .unwrap_or_default();
    let d = parse_md_dump(&format!("{cut}\n"));
    assert_json(
        &warn(&d),
        r#"[["non-schema","schema","shop",15,"Table List 가 비었거나 스키마 표(Columns 표)가 없습니다 — 스키마 정의서가 아닙니다"]]"#,
    );
    let d = parse_md_dump(&format!("{body}\n"));
    assert_json(
        &d.model.evidence,
        &json!({"level": "unknown", "objects": [], "reason": UNMARKED}).to_string(),
    );
}

/// parse-md.ts:289 lookbehind `(?<!\\)\|`: 이스케이프 파일(0.1.22+, indexDetails)에서만 '\|' 를 칸 안의 '|' 로 읽는다
#[test]
fn cell_split_skips_pipes_after_backslash() {
    let rows = [
        "|a|varchar(9)|YES|NULL|||||x\\|y|",
        "|b|int|YES|NULL|||||C:\\|",
        "|c|int|YES|NULL|||||a\\||b|",
        "|d|int|YES|NULL|||||p|q|r|",
    ];
    let comments = |index: &str| {
        let d = parse_md_dump(&md(&rows, &["**Index**", index]));
        columns(&d)
            .iter()
            .map(|c| json!([c.name, c.comment]))
            .collect::<Vec<_>>()
    };
    assert_json(
        &comments("- [Normal]ix(a DESC)"),
        r#"[["id",null],["a","x|y"],["b","C:\\"],["c","a||b"],["d","p|q|r"]]"#,
    );
    assert_json(
        &comments("- [Normal]ix(a)"),
        r#"[["id",null],["a","x\\|y"],["b","C:\\"],["c","a\\||b"],["d","p|q|r"]]"#,
    );
}

/// parse-md.ts:335 lookahead `(?=\s|$)`: Extra 속성 토큰 뒤는 JS 공백이나 끝이다. 토큰이 없으면 칸 전체로 판단한다 (`/i` 는 ASCII)
#[test]
fn extra_tokens_end_at_js_space_or_end() {
    let rows = [
        row("d1", "int", "", "auto_increment", ""),
        row(
            "d2",
            "int",
            "",
            "VIRTUAL GENERATED (`auto_increment` + 1)",
            "",
        ),
        row("d3", "int", "", "VIRTUAL GENERATEDx (`auto_increment`)", ""),
        row(
            "d4",
            "datetime",
            "CURRENT_TIMESTAMP",
            "DEFAULT_GENERATED on update CURRENT_TIMESTAMP\u{3000}INVISIBLE",
            "",
        ),
        row("d5", "int", "", "invisible\u{85}", ""),
        row("d6", "int", "", "xinvisible", ""),
        row("d7", "int", "", "İNVISIBLE", ""),
        row("d8", "int", "", "ſtored generated", ""),
        row("d9", "int", "", "  on update  x", ""),
    ];
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let d = parse_md_dump(&md(&rows, &[]));
    assert!(d.warnings.is_empty());
    assert_json(
        &columns(&d),
        r#"[{"autoIncrement":false,"invisible":false,"name":"id","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]},{"autoIncrement":true,"invisible":false,"name":"d1","nullable":false,"type":"int","unknown":["charset","collation","srid"]},{"autoIncrement":false,"generated":{"expr":"","stored":false},"invisible":false,"name":"d2","nullable":false,"type":"int","unknown":["charset","collation","srid","generated"]},{"autoIncrement":true,"generated":{"expr":"","stored":false},"invisible":false,"name":"d3","nullable":false,"type":"int","unknown":["charset","collation","srid","generated"]},{"autoIncrement":false,"default":"CURRENT_TIMESTAMP","invisible":true,"name":"d4","nullable":false,"onUpdate":"CURRENT_TIMESTAMP","type":"datetime","unknown":["charset","collation","srid"]},{"autoIncrement":false,"invisible":true,"name":"d5","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]},{"autoIncrement":false,"invisible":false,"name":"d6","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]},{"autoIncrement":false,"invisible":false,"name":"d7","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]},{"autoIncrement":false,"invisible":false,"name":"d8","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]},{"autoIncrement":false,"invisible":false,"name":"d9","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]}]"#,
    );
}

/// 정규식의 `.` 은 JS 줄 끝(\r·U+2028·U+2029)을 넘지 않고 `\s` 는 그 글자를 공백으로 본다: 제목·Table List·인덱스 줄
#[test]
fn dot_does_not_cross_js_line_terminators() {
    let lines: Vec<&str> = [
        "shop",
        "",
        "## Table List",
        "- [T\u{2028}X ()](#t\u{2028}x)",
        "- [Tt (설명)](#tt)\u{2029}",
        " ",
        "## tt\u{2028}",
    ]
    .into_iter()
    .chain(INFO)
    .chain(COLS)
    .chain([
        "|id|int|NO||||PRI|||",
        "",
        "**Index**",
        "- [Normal]ix(id)\r ",
        " ",
        "## a\u{2028}b",
        "## \u{2028}",
        "##  ",
        "**Information**",
        " ",
    ])
    .collect();
    let d = parse_md_dump(&doc(&lines));
    let raw: Vec<Value> = d
        .model
        .tables
        .iter()
        .map(|t| json!([t.name, t.parse_error, t.raw_ddl]))
        .collect();
    assert_json(
        &raw,
        r#"[["Tt","인덱스 형식 오류: - [Normal]ix(id)\r ","**Information**\n|Table type|Engine|Row format|Collate|Comment|\n|---|---|---|---|---|\n|BASE TABLE|InnoDB|Dynamic|utf8mb4_0900_ai_ci||\n\n**Columns**\n|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|\n|---|---|---|---|---|---|---|---|---|\n|id|int|NO||||PRI|||\n\n**Index**\n- [Normal]ix(id)\r \n \n## a\u2028b\n## \u2028"],[" ","Information 표 없음","**Information**\n "]]"#,
    );
    assert_json(
        &warn(&d),
        r#"[["parse-error","table","Tt",7,"인덱스 형식 오류: - [Normal]ix(id)\r "],["parse-error","table"," ",23,"Information 표 없음"],["incomplete","schema","shop",25,"스키마 표(Columns 표 머리글 + 1행 이상)가 없는 섹션이 있습니다 ( )"]]"#,
    );
    assert_json(
        &d.model.evidence,
        r#"{"level":"incomplete","objects":[" "],"reason":"스키마 표(Columns 표 머리글 + 1행 이상)가 없는 섹션이 있습니다 ( )"}"#,
    );
}

/// `\b` 4곳(NO_DEFAULT_TYPES·BINARY_TYPE·QUOTED_TYPE·invisible)은 ASCII 단어 경계다
#[test]
fn word_boundaries_are_ascii() {
    let rows = [
        row("b1", "binary(2)", "0x61", "", ""),
        row("b2", "binaryx", "'0x61'", "", ""),
        row("b3", "varbinary(4)", "'0X6A'", "", ""),
        row("t1", "geometrycollection", "", "", ""),
        row("t2", "tinytext", "", "", ""),
        row("t3", "textx", "", "", ""),
        row("i1", "int", "", "invisible_x", ""),
        row("i2", "int", "", "a-invisible", ""),
    ];
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let d = parse_md_dump(&md(&rows, &[]));
    let got: Vec<Value> = columns(&d)
        .iter()
        .map(|c| json!([c.name, c.default, c.unknown, c.invisible]))
        .collect();
    assert_json(
        &got,
        r#"[["id",null,["charset","collation","srid"],false],["b1",null,["charset","collation","srid","default"],false],["b2","'0x61'",["charset","collation","srid"],false],["b3",null,["charset","collation","srid","default"],false],["t1",null,["charset","collation","srid"],false],["t2",null,["charset","collation","srid"],false],["t3",null,["charset","collation","srid"],false],["i1",null,["charset","collation","srid"],false],["i2",null,["charset","collation","srid"],true]]"#,
    );
    // QUOTED_TYPE: 따옴표 타입의 맨몸 Default 만 0.1.20 이하의 증거다 ('charx' 는 아니다)
    for (ty, want) in [
        ("char(1)", r#"[["id",null],["q","'Y'"],["r","'''Y'''"]]"#),
        ("charx", r#"[["id",null],["q","'Y'"],["r","'Y'"]]"#),
        ("set('a')", r#"[["id",null],["q","'Y'"],["r","'''Y'''"]]"#),
    ] {
        let (q, r) = (
            row("q", ty, "Y", "", ""),
            row("r", "varchar(5)", "'Y'", "", ""),
        );
        let d = parse_md_dump(&md(&[&q, &r], &[]));
        let got: Vec<Value> = columns(&d)
            .iter()
            .map(|c| json!([c.name, c.default]))
            .collect();
        assert_json(&got, want);
    }
}

/// trim 9곳은 JS 공백(U+FEFF·U+3000·NBSP 포함, U+0085 제외)을 뗀다: 모델 이름, 표 이어짐 줄, 키 파트, FK 컬럼·참조 동작, 맨몸 Default 판별의 타입
#[test]
fn trims_use_js_space() {
    let lines: Vec<&str> = [
        "\u{FEFF}\u{3000}shop\u{A0}",
        "",
        "## Table List",
        "- [t ()](#t)",
        "- [u ()](#u)",
        " ",
        "## t",
    ]
    .into_iter()
    .chain(INFO)
    .chain(COLS)
    .chain([
        "|a|int|NO||||PRI|||",
        "|b|int|NO|||||| x|",
        "\u{85}",
        "|c|int|NO|||||| y|",
        "\u{3000}",
        "|z|int|NO||||||",
        "**Index**",
        "- [Unique]u1(a,\u{3000} b DESC)",
        "**Constraint**",
        "- fk FOREIGN KEY (a,\u{3000}b,\u{85}c) Reference p.q ON DELETE \u{3000}set\u{A0}null\u{FEFF} ON UPDATE no action",
        "",
        " ",
        "## u",
    ])
    .chain(INFO)
    .chain(COLS)
    .chain([
        "|w|\u{3000}varchar(5)|NO|ready||||||",
        "|v|varchar(5)|NO|'Y'||||||",
        "",
        " ",
    ])
    .collect();
    let text = doc(&lines);
    let d = parse_md_dump(&text);
    assert_eq!(d.model.name, "shop");
    assert!(d.warnings.is_empty());
    assert_json(
        &d.model.tables,
        r#"[{"checks":[],"columns":[{"autoIncrement":false,"invisible":false,"name":"a","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]},{"autoIncrement":false,"comment":" x|\n\u0085","invisible":false,"name":"b","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]},{"autoIncrement":false,"comment":" y","invisible":false,"name":"c","nullable":false,"type":"int","unknown":["charset","collation","srid","default"]}],"comparableOptions":["ENGINE","COLLATE","COMMENT"],"fidelity":"partial","foreignKeys":[{"columns":["a","b","\u0085c"],"name":"fk","onDelete":"SET NULL","onUpdate":"NO ACTION","refColumns":["q"],"refTable":"p"}],"indexes":[{"invisible":false,"kind":"PRIMARY","name":"PRIMARY","parts":[{"column":"a","desc":false}],"unknown":["partOrder","partDetails","using","comment","invisible"]},{"invisible":false,"kind":"UNIQUE","name":"u1","parts":[{"column":"a","desc":false},{"column":"b","desc":true}],"unknown":["using","parser","comment","invisible"]}],"kind":"table","name":"t","options":[{"key":"ENGINE","value":"InnoDB"},{"key":"COLLATE","value":"utf8mb4_0900_ai_ci"}],"unknown":["checks","partition"]},{"checks":[],"columns":[{"autoIncrement":false,"default":"'ready'","invisible":false,"name":"w","nullable":false,"type":"varchar(5)","unknown":["charset","collation","srid"]},{"autoIncrement":false,"default":"'''Y'''","invisible":false,"name":"v","nullable":false,"type":"varchar(5)","unknown":["charset","collation","srid"]}],"comparableOptions":["ENGINE","COLLATE","COMMENT"],"fidelity":"partial","foreignKeys":[],"indexes":[],"kind":"table","name":"u","options":[{"key":"ENGINE","value":"InnoDB"},{"key":"COLLATE","value":"utf8mb4_0900_ai_ci"}],"unknown":["checks","partition"]}]"#,
    );
    let nel = text.replacen("\u{FEFF}\u{3000}shop", "\u{85}shop", 1);
    assert_eq!(parse_md_dump(&nel).model.name, "\u{85}shop");
}

/// slice 14곳은 UTF-16 단위다: 점 없는 참조의 slice(0, -1) 은 마지막 코드 단위를 떼고, 대리 쌍을 가르면 남은 반쪽은 U+FFFD 다 (판정 5)
#[test]
fn slices_count_utf16_units() {
    let fk = |r: &str| {
        let line =
            format!("- fk FOREIGN KEY (id) Reference {r} ON DELETE CASCADE ON UPDATE CASCADE");
        let d = parse_md_dump(&md(&[], &["**Constraint**", &line]));
        let t = d.model.tables.first().cloned();
        json!([
            t.as_ref().map(|t| &t.foreign_keys),
            t.and_then(|t| t.parse_error)
        ])
    };
    let cascade = r#""onDelete":"CASCADE","onUpdate":"CASCADE""#;
    for (r, want) in [
        ("users", r#""refTable":"user","refColumns":["users"]"#),
        (
            "사용자\u{1F600}",
            r#""refTable":"사용자\ufffd","refColumns":["사용자😀"]"#,
        ),
        (
            "s.t.c",
            r#""refSchema":"s","refTable":"t","refColumns":["c"]"#,
        ),
        (".t.c", r#""refTable":".t","refColumns":["c"]"#),
        ("p(a, b)", r#""refTable":"p","refColumns":["a","b"]"#),
        (
            "x.p(a)",
            r#""refSchema":"x","refTable":"p","refColumns":["a"]"#,
        ),
        ("😀", r#""refTable":"\ufffd","refColumns":["😀"]"#),
    ] {
        let want = format!(r#"[[{{"name":"fk","columns":["id"],{want},{cascade}}}],null]"#);
        assert_json(&fk(r), &want);
    }
    // listedName: 앵커(소문자)와 맞는 ' (' 앞부분, 없으면 첫 ' (' 앞 (비 ASCII 이름)
    let mut lines = vec![
        "shop",
        "",
        "## Table List",
        "- [주문 Items (설명 (괄호))](#주문 items)",
        "- [Ab (x) (y)](#ab (x))",
        "- [Q (c)](#none)",
        " ",
    ];
    for heading in ["## 주문 items", "## ab (x)", "## none"] {
        lines.push(heading);
        lines.extend(INFO);
        lines.extend(COLS);
        lines.extend(["|id|int|NO||||PRI|||", "", " "]);
    }
    let d = parse_md_dump(&doc(&lines));
    let names: Vec<&str> = d.model.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["주문 Items", "Ab (x)", "Q"]);
    // 키 파트의 ' DESC' 떼기: 디코드한 파트가 'DESC' 뿐이면 slice(0, -5) 는 빈 문자열이다
    let d = parse_md_dump(&md(
        &[],
        &[
            "**Index**",
            "- [Normal]ix1(\\ DESC)",
            "- [Normal]ix2(id DESC,id(3) DESC,lower(`id`) DESC)",
        ],
    ));
    let parts: Vec<Value> = d
        .model
        .tables
        .iter()
        .flat_map(|t| &t.indexes)
        .map(|i| json!([i.name, i.parts]))
        .collect();
    assert_json(
        &parts,
        r#"[["PRIMARY",[{"column":"id","desc":false}]],["ix1",[{"desc":true,"expr":""}]],["ix2",[{"column":"id","desc":true},{"column":"id","desc":true,"length":3},{"desc":true,"expr":"lower(`id`)"}]]]"#,
    );
    // 코드 블록 울타리: 여는 줄에서 'sql' 을 뗀 백틱 줄로 닫는다 (````sql 은 ``` 로 닫히지 않는다)
    let view = doc(&[
        "shop",
        "",
        "## Table List",
        "- [v ()](#v)",
        " ",
        "## v",
        "**Information**",
        "|Table type|Charset|Collation|",
        "|---|---|---|",
        "|VIEW|utf8mb4|utf8mb4_0900_ai_ci|",
        "",
        "**View Create SQL**",
        "````sql",
        "CREATE ALGORITHM=UNDEFINED DEFINER=`a`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1 AS `x`",
        "```",
        "from dual",
        "````",
        "",
        " ",
    ]);
    assert_json(
        &parse_md_dump(&view).model.views,
        r#"[{"body":"","fidelity":"partial","kind":"view","name":"v","parseError":"닫히지 않은 따옴표 (위치 92)","rawDdl":"**Information**\n|Table type|Charset|Collation|\n|---|---|---|\n|VIEW|utf8mb4|utf8mb4_0900_ai_ci|\n\n**View Create SQL**\n````sql\nCREATE ALGORITHM=UNDEFINED DEFINER=`a`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1 AS `x`\n```\nfrom dual\n````\n\n "}]"#,
    );
}

/// 일반 Error 7곳(parse-md.ts:210-511)은 catch 에서 parse-error 경고와 실패 객체가 된다 (문구는 e.message)
#[test]
fn plain_errors_become_parse_errors() {
    let names = ["e1", "e2", "e3", "e4", "e5", "e6", "e7"];
    let listed: Vec<String> = names.iter().map(|n| format!("- [{n} ()](#{n})")).collect();
    let mut lines: Vec<&str> = vec!["shop", "", "## Table List"];
    lines.extend(listed.iter().map(String::as_str));
    lines.push(" ");
    let table = |rest: &[&'static str]| -> Vec<&'static str> {
        INFO.into_iter()
            .chain(COLS)
            .chain(["|id|int|NO||||PRI|||", ""])
            .chain(rest.iter().copied())
            .collect()
    };
    let bodies: [Vec<&str>; 7] = [
        vec!["**Columns**"],
        vec![
            "**Information**",
            "|Table type|Engine|Row format|Collate|Comment|",
            "|---|---|---|---|---|",
            "",
        ],
        INFO.to_vec(),
        table(&["**Index**", "- [Normal]ix"]),
        table(&["**Constraint**", "- fk FOREIGN KEY id"]),
        table(&[
            "**Constraint**",
            "- fk FOREIGN KEY (id) Reference p.id ON DELETE CASCADE NOW ON UPDATE NOPE",
        ]),
        vec![
            "**Information**",
            "|Table type|Charset|Collation|",
            "|---|---|---|",
            "|VIEW|utf8mb4|x|",
            "",
            "**View Create SQL**",
            "```",
            "CREATE VIEW `e7` AS select 1",
            "```",
        ],
    ];
    let headings: Vec<String> = names.iter().map(|n| format!("## {n}")).collect();
    for (heading, body) in headings.iter().zip(&bodies) {
        lines.push(heading);
        lines.extend(body);
        lines.push(" ");
    }
    let d = parse_md_dump(&doc(&lines));
    assert_json(
        &warn(&d),
        r#"[["parse-error","table","e1",12,"Information 표 없음"],["parse-error","table","e2",15,"Information 행 없음"],["parse-error","table","e3",21,"Columns 표 없음"],["parse-error","table","e4",28,"인덱스 형식 오류: - [Normal]ix"],["parse-error","table","e5",42,"FK 형식 오류: - fk FOREIGN KEY id"],["parse-error","table","e6",56,"FK 참조 동작이 허용 형식이 아닙니다: \"CASCADE NOW\""],["parse-error","view","e7",70,"View Create SQL 블록 없음"],["incomplete","schema","shop",80,"스키마 표(Columns 표 머리글 + 1행 이상)가 없는 섹션이 있습니다 (e1, e2, e3)"]]"#,
    );
    assert_json(
        &d.model.views,
        r#"[{"body":"","fidelity":"partial","kind":"view","name":"e7","parseError":"View Create SQL 블록 없음","rawDdl":"**Information**\n|Table type|Charset|Collation|\n|---|---|---|\n|VIEW|utf8mb4|x|\n\n**View Create SQL**\n```\nCREATE VIEW `e7` AS select 1\n```\n "}]"#,
    );
    assert_eq!(d.model.tables.len(), 6);
    assert!(
        d.model
            .tables
            .iter()
            .all(|t| t.columns.is_empty() && t.comparable_options.is_none() && t.unknown.is_none())
    );
}

/// parse-md.ts:471 `JSON.stringify(text.trim())`: 참조 동작 문구는 JS JSON 이스케이프다. 단어는 JS 공백으로 나누고 Unicode 대문자로 견준다
#[test]
fn ref_action_message_is_json_stringified() {
    let fk = |action: &str| {
        let line =
            format!("- fk FOREIGN KEY (id) Reference p.id ON DELETE {action} ON UPDATE CASCADE");
        warn(&parse_md_dump(&md(&[], &["**Constraint**", &line])))
    };
    assert_json(
        &fk("\u{3000}\"삭제\"\t\u{1}\\x\u{A0}"),
        r#"[["parse-error","table","t",7,"FK 참조 동작이 허용 형식이 아닙니다: \"\\\"삭제\\\"\\t\\u0001\\\\x\""]]"#,
    );
    assert_json(
        &fk(" "),
        r#"[["parse-error","table","t",7,"FK 참조 동작이 허용 형식이 아닙니다: \"\""]]"#,
    );
    // 같은 이름의 줄은 합친다: 컬럼은 합집합, 참조 컬럼은 앞 줄에 없는 것만 (한 줄 안의 중복은 남는다)
    let d = parse_md_dump(&md(
        &[],
        &[
            "**Constraint**",
            "- fk FOREIGN KEY (id) Reference p.id ON DELETE ſet\u{3000}default ON UPDATE no  action",
            "- fk FOREIGN KEY (id) Reference p.id2 ON DELETE ſet\u{3000}default ON UPDATE no  action",
            "- fk2 FOREIGN KEY (id, id) Reference p(a, a) ON DELETE restrict ON UPDATE cascade",
            "- fk2 FOREIGN KEY (id) Reference p(b, b) ON DELETE restrict ON UPDATE cascade",
        ],
    ));
    assert_json(
        &d.model.tables.first().map(|t| &t.foreign_keys),
        r#"[{"columns":["id"],"name":"fk","onDelete":"SET DEFAULT","onUpdate":"NO ACTION","refColumns":["id","id2"],"refTable":"p"},{"columns":["id"],"name":"fk2","onDelete":"RESTRICT","onUpdate":"CASCADE","refColumns":["a","a","b","b"],"refTable":"p"}]"#,
    );
}

/// MD_OPTION_KEYS(parse-md.ts:14): 읽은 테이블마다 같은 비교 옵션 키를 싣는다. 실패 객체에는 없다. 빈 Information 칸은 옵션을 만들지 않는다
#[test]
fn md_tables_carry_option_keys() {
    let mut lines = vec![
        "shop",
        "",
        "## Table List",
        "- [a ()](#a)",
        "- [b ()](#b)",
        "- [c ()](#c)",
        " ",
        "## a",
    ];
    lines.extend(INFO);
    lines.extend(COLS);
    lines.extend(["|id|int|NO||||PRI|||", "", " ", "## b"]);
    lines.extend([INFO[0], INFO[1], INFO[2], "||||||", ""]);
    lines.extend(COLS);
    lines.extend(["|id|int|NO||||PRI|||", "", " ", "## c"]);
    lines.extend([
        INFO[0],
        INFO[1],
        INFO[2],
        "|BASE TABLE|Inno DB|Dynamic|utf8mb4_0900_ai_ci|주문 '메모'|",
        "",
    ]);
    lines.extend(COLS);
    lines.extend(["|id|int|NO||||PRI|||", "", " "]);
    let d = parse_md_dump(&doc(&lines));
    let got: Vec<Value> = d
        .model
        .tables
        .iter()
        .map(|t| json!([t.name, t.comparable_options, t.options, t.parse_error]))
        .collect();
    assert_json(
        &got,
        r#"[["a",["ENGINE","COLLATE","COMMENT"],[{"key":"ENGINE","value":"InnoDB"},{"key":"COLLATE","value":"utf8mb4_0900_ai_ci"}],null],["b",["ENGINE","COLLATE","COMMENT"],[],null],["c",null,[],"Engine 값이 허용 형식이 아닙니다: \"Inno DB\""]]"#,
    );
}

/// parse-md.ts:369 catch: 따옴표 Default 를 토큰으로 못 나누면(닫히지 않은 따옴표) 식 규칙(assertExpression)이 판단한다
#[test]
fn requote_falls_back_to_expression_rules() {
    let cases = [
        (
            "'a''",
            r#"{"cols":[],"err":"Default 값이 허용 형식이 아닙니다: \"'a''\""}"#,
        ),
        (
            "'a' 'b'",
            r#"{"cols":[["id",null,["charset","collation","srid"]],["c","'a' 'b'",["charset","collation","srid"]],["k","'Y'",["charset","collation","srid"]]],"err":null}"#,
        ),
        (
            "'it''s'",
            r#"{"cols":[["id",null,["charset","collation","srid"]],["c","'it''s'",["charset","collation","srid"]],["k","'Y'",["charset","collation","srid"]]],"err":null}"#,
        ),
        (
            "'x' -- '",
            r#"{"cols":[],"err":"Default 값이 허용 형식이 아닙니다: \"'x' -- '\""}"#,
        ),
        (
            "'a\\nb'",
            r#"{"cols":[["id",null,["charset","collation","srid"]],["c","'a\\nb'",["charset","collation","srid"]],["k","'Y'",["charset","collation","srid"]]],"err":null}"#,
        ),
        (
            "'a\\'",
            r#"{"cols":[],"err":"Default 값이 허용 형식이 아닙니다: \"'a\\\\'\""}"#,
        ),
    ];
    for (def, want) in cases {
        let (c, k) = (
            row("c", "varchar(9)", def, "", ""),
            row("k", "varchar(5)", "'Y'", "", ""),
        );
        let d = parse_md_dump(&md(&[&c, &k], &[]));
        let t = d.model.tables.first();
        let cols: Vec<Value> = columns(&d)
            .iter()
            .map(|c| json!([c.name, c.default, c.unknown]))
            .collect();
        assert_json(
            &json!({"cols": cols, "err": t.and_then(|t| t.parse_error.as_deref())}),
            want,
        );
    }
}

/// 테이블·뷰·증거 전체 (TS 결과 그대로)
#[test]
fn reads_table_view_and_evidence() {
    let text = doc(&[
        "shop ",
        "=============",
        "",
        "## Table List",
        "- [Orders (주문)](#orders)",
        "- [v_sales ()](#v_sales)",
        " ",
        "## orders",
        "**Information**",
        "|Table type|Engine|Row format|Collate|Comment|",
        "|---|---|---|---|---|",
        "|BASE TABLE|InnoDB|Dynamic|utf8mb4_0900_ai_ci|주문|",
        "",
        COLS[0],
        COLS[1],
        COLS[2],
        "|id|bigint unsigned|NO||||PRI|auto_increment|주문 ID|",
        "|status|varchar(10)|NO|ready||||||",
        "|user_id|bigint|YES|||||||",
        "|memo|text|YES|||||| a|b 메모|",
        "|ts|datetime(3)|NO|CURRENT_TIMESTAMP(3)||||DEFAULT_GENERATED on update CURRENT_TIMESTAMP(3)||",
        "|uid|varchar(36)|NO|uuid()||||DEFAULT_GENERATED||",
        "|flag|bit(1)|NO|b'0'||||||",
        "|vc|int|YES|||||VIRTUAL GENERATED (`id` + 1)||",
        "|rem|varchar(9)|YES|||||| line1",
        "line2|",
        "",
        "**Index**",
        "- [Unique]uk_status(status,user_id)",
        "- [Normal]ix_user(user_id)",
        "",
        "**Constraint**",
        "- fk_user FOREIGN KEY (user_id) Reference users.id ON DELETE CASCADE ON UPDATE NO ACTION",
        " ",
        "## v_sales",
        "**Information**",
        "|Table type|Charset|Collation|",
        "|---|---|---|",
        "|VIEW|utf8mb4|utf8mb4_0900_ai_ci|",
        "",
        "**View Create SQL**",
        "```sql",
        "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v_sales` AS select `orders`.`id` AS `id` from `orders`",
        "```",
        " ",
    ]);
    assert_json(
        &parse_md_dump(&text),
        r#"{"model":{"evidence":{"level":"complete","objects":[]},"name":"shop","routines":[],"routinesUnknown":true,"tables":[{"checks":[],"columns":[{"autoIncrement":true,"comment":"주문 ID","invisible":false,"name":"id","nullable":false,"type":"bigint unsigned","unknown":["charset","collation","srid"]},{"autoIncrement":false,"default":"'ready'","invisible":false,"name":"status","nullable":false,"type":"varchar(10)","unknown":["charset","collation","srid"]},{"autoIncrement":false,"invisible":false,"name":"user_id","nullable":true,"type":"bigint","unknown":["charset","collation","srid","default"]},{"autoIncrement":false,"comment":" a|b 메모","invisible":false,"name":"memo","nullable":true,"type":"text","unknown":["charset","collation","srid"]},{"autoIncrement":false,"default":"CURRENT_TIMESTAMP(3)","invisible":false,"name":"ts","nullable":false,"onUpdate":"CURRENT_TIMESTAMP(3)","type":"datetime(3)","unknown":["charset","collation","srid"]},{"autoIncrement":false,"default":"(uuid())","invisible":false,"name":"uid","nullable":false,"type":"varchar(36)","unknown":["charset","collation","srid"]},{"autoIncrement":false,"default":"b'0'","invisible":false,"name":"flag","nullable":false,"type":"bit(1)","unknown":["charset","collation","srid"]},{"autoIncrement":false,"generated":{"expr":"","stored":false},"invisible":false,"name":"vc","nullable":true,"type":"int","unknown":["charset","collation","srid","generated"]},{"autoIncrement":false,"comment":" line1\nline2","invisible":false,"name":"rem","nullable":true,"type":"varchar(9)","unknown":["charset","collation","srid","default"]}],"comparableOptions":["ENGINE","COLLATE","COMMENT"],"fidelity":"partial","foreignKeys":[{"columns":["user_id"],"name":"fk_user","onDelete":"CASCADE","onUpdate":"NO ACTION","refColumns":["id"],"refTable":"users"}],"indexes":[{"invisible":false,"kind":"PRIMARY","name":"PRIMARY","parts":[{"column":"id","desc":false}],"unknown":["partOrder","partDetails","using","comment","invisible"]},{"invisible":false,"kind":"UNIQUE","name":"uk_status","parts":[{"column":"status","desc":false},{"column":"user_id","desc":false}],"unknown":["partDetails","using","parser","comment","invisible"]},{"invisible":false,"kind":"INDEX","name":"ix_user","parts":[{"column":"user_id","desc":false}],"unknown":["partDetails","using","parser","comment","invisible","kind"]}],"kind":"table","name":"Orders","options":[{"key":"ENGINE","value":"InnoDB"},{"key":"COLLATE","value":"utf8mb4_0900_ai_ci"},{"key":"COMMENT","value":"'주문'"}],"unknown":["checks","partition"]}],"views":[{"algorithm":"UNDEFINED","body":"select `orders`.`id` AS `id` from `orders`","fidelity":"full","kind":"view","name":"v_sales","security":"DEFINER"}]},"warnings":[]}"#,
    );
}

#[test]
fn dispatch_reads_one_string() {
    let ok: Value = serde_json::from_str(&call("parseMdDump", r#"["x\n"]"#)).unwrap();
    assert_eq!(ok["ok"]["model"]["name"], "x");
    assert_eq!(ok["ok"]["model"]["routinesUnknown"], true);
    assert_eq!(ok["ok"]["warnings"][0]["code"], "non-schema");
    let err: Value = serde_json::from_str(&call("parseMdDump", "[1]")).unwrap();
    assert_eq!(err["err"]["kind"], "Error");
    let message = err["err"]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with("core 인자 JSON 을 읽을 수 없습니다: parseMdDump"),
        "{message}"
    );
}
