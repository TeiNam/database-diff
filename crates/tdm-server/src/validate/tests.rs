use serde_json::json;

use super::*;
use crate::json_body::parse_json;

type Pairs = Vec<(String, String)>;

fn pairs(list: &[(&str, &str)]) -> Pairs {
    list.iter()
        .map(|(path, message)| (path.to_string(), message.to_string()))
        .collect()
}

/// 값이 없으면(undefined) None 이다. 이슈는 (`path.join(".")`, 문구) 로 바꾼다
fn check_input(schema: &Schema, input: Option<&Json>) -> Result<Value, Pairs> {
    safe_parse(schema, input).map_err(|issues| {
        issues
            .into_iter()
            .map(|i| (i.path.join("."), i.message))
            .collect()
    })
}

/// JSON 텍스트를 읽어 검사한다
fn check(schema: &Schema, input: &str) -> Result<Value, Pairs> {
    let parsed = parse_json(input).expect("올바른 JSON");
    check_input(schema, Some(&parsed.value))
}

fn fails(schema: &Schema, input: &str) -> Pairs {
    check(schema, input).expect_err(input)
}

fn login_body() -> Schema {
    object([
        ("username", string().min(1).max(64)),
        ("password", string().min(1).max(256)),
    ])
}

fn is_uid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

const NAME_EMPTY: &str = "이름이 비어 있습니다";

fn name() -> Schema {
    string().trim().min(1).msg(NAME_EMPTY).max(128)
}

/// 타입 오류는 받은 값의 종류를 적는다 (§8.1 의 string·object·array·record·number·boolean 줄)
#[test]
fn type_errors_name_the_received_kind() {
    let login = login_body();
    let object_error = |received: &str| {
        let message = format!("Invalid input: expected object, received {received}");
        pairs(&[("", message.as_str())])
    };
    assert_eq!(check_input(&login, None), Err(object_error("undefined")));
    for (input, received) in [("null", "null"), (r#""x""#, "string"), ("[]", "array")] {
        assert_eq!(fails(&login, input), object_error(received), "{input}");
    }
    assert_eq!(
        fails(&login, "{}"),
        pairs(&[
            (
                "username",
                "Invalid input: expected string, received undefined"
            ),
            (
                "password",
                "Invalid input: expected string, received undefined"
            ),
        ])
    );
    assert_eq!(
        fails(&login, r#"{"username":5,"password":null}"#),
        pairs(&[
            (
                "username",
                "Invalid input: expected string, received number"
            ),
            ("password", "Invalid input: expected string, received null"),
        ])
    );
    // JSON.parse 가 1e400 을 Infinity 로 읽는다 (H11)
    assert_eq!(
        fails(&login, r#"{"username":1e400,"password":-1e400}"#),
        pairs(&[
            (
                "username",
                "Invalid input: expected string, received Infinity"
            ),
            (
                "password",
                "Invalid input: expected string, received -Infinity"
            ),
        ])
    );
    let one = |message: &str| pairs(&[("", message)]);
    assert_eq!(
        fails(&array(string()), "null"),
        one("Invalid input: expected array, received null")
    );
    assert_eq!(
        fails(&record(string(), string()), "[]"),
        one("Invalid input: expected record, received array")
    );
    assert_eq!(
        fails(&number(), "1e400"),
        one("Invalid input: expected number, received Infinity")
    );
    assert_eq!(
        fails(&coerce_number(), "{}"),
        one("Invalid input: expected number, received NaN")
    );
    assert_eq!(
        fails(&boolean(), r#""yes""#),
        one("Invalid input: expected boolean, received string")
    );
    assert_eq!(check(&boolean(), "false"), Ok(json!(false)));
}

/// 타입이 틀려도 길이 검사는 `.length` 가 있는 값에 돈다. 객체의 `length` 키는 JS 비교로 본다 (H2, 실측)
#[test]
fn length_checks_run_on_anything_with_a_length() {
    let login = login_body();
    assert_eq!(
        fails(&login, r#"{"username":[],"password":[1,2]}"#),
        pairs(&[
            ("username", "Invalid input: expected string, received array"),
            ("username", "Too small: expected array to have >=1 items"),
            ("password", "Invalid input: expected string, received array"),
        ])
    );
    assert_eq!(
        fails(
            &login,
            r#"{"username":{"length":100},"password":{"length":"x"}}"#
        ),
        pairs(&[
            (
                "username",
                "Invalid input: expected string, received object"
            ),
            ("username", "Too big: expected unknown to be <=64"),
            (
                "password",
                "Invalid input: expected string, received object"
            ),
            ("password", "Too small: expected unknown to be >=1"),
            ("password", "Too big: expected unknown to be <=256"),
        ])
    );
    assert_eq!(
        fails(
            &login,
            r#"{"username":{"length":null},"password":{"length":[0]}}"#
        ),
        pairs(&[
            (
                "username",
                "Invalid input: expected string, received object"
            ),
            ("username", "Too small: expected unknown to be >=1"),
            (
                "password",
                "Invalid input: expected string, received object"
            ),
            ("password", "Too small: expected unknown to be >=1"),
        ])
    );
    // 정규식 검사에는 그런 규칙(when)이 없어 타입 오류 뒤에 돌지 않는다
    let username = string().regex(|s| s.len() >= 3, "/.{3}/").msg("사용자명");
    assert_eq!(
        fails(&username, "[]"),
        pairs(&[("", "Invalid input: expected string, received array")])
    );
    assert_eq!(fails(&username, r#""ab""#), pairs(&[("", "사용자명")]));
}

/// 문자열 길이는 코드 포인트로 센다 (H4). `<=N characters` 와 `>=1 characters` (§8.1)
#[test]
fn string_length_counts_code_points() {
    assert_eq!(
        check(&name(), &format!(r#""{}""#, "😀".repeat(128))).map(|_| ()),
        Ok(())
    );
    assert_eq!(
        fails(&name(), &format!(r#""{}""#, "😀".repeat(129))),
        pairs(&[("", "Too big: expected string to have <=128 characters")])
    );
    assert_eq!(
        fails(
            &login_body(),
            &format!(r#"{{"username":"{}","password":"p"}}"#, "a".repeat(65))
        ),
        pairs(&[(
            "username",
            "Too big: expected string to have <=64 characters"
        )])
    );
    assert_eq!(
        fails(&string().min(1), r#""""#),
        pairs(&[("", "Too small: expected string to have >=1 characters")])
    );
}

/// trim 은 JS 공백만 뗀다: U+FEFF 는 떼고 U+0085·U+180E·U+200B 는 남긴다 (H5)
#[test]
fn trim_uses_js_white_space() {
    assert_eq!(
        check(&string().trim(), r#""\ufeff\u180e\u200b\u0085 a \u3000 ""#),
        Ok(json!("\u{180E}\u{200B}\u{85} a"))
    );
    assert_eq!(fails(&name(), r#"" \ufeff ""#), pairs(&[("", NAME_EMPTY)]));
    assert_eq!(check(&name(), r#""\u0085""#), Ok(json!("\u{85}")));
    // trim 뒤의 길이로 잰다
    assert_eq!(
        check(&string().trim().max(3), r#""  abc  ""#),
        Ok(json!("abc"))
    );
}

/// `z.coerce.number()` 은 JS `Number(x)` 다. 던지면 원래 값을 둔다 (H3, 실측)
#[test]
fn coerce_number_is_js_number() {
    const GT0: &str = "Too small: expected number to be >0";
    const NAN: &str = "Invalid input: expected number, received NaN";
    const INT: &str = "Invalid input: expected int, received number";
    let id = coerce_number().int().positive();
    for (input, expected) in [
        (r#""0x10""#, Ok(16)),
        (r#"" 7 ""#, Ok(7)),
        (r#""0b1""#, Ok(1)),
        (r#""1e3""#, Ok(1000)),
        (r#""+1""#, Ok(1)),
        (r#"["5"]"#, Ok(5)),
        ("true", Ok(1)),
        ("[[[3]]]", Ok(3)),
        (r#""""#, Err(GT0)),
        ("null", Err(GT0)),
        ("false", Err(GT0)),
        ("[null]", Err(GT0)),
        (r#""-0""#, Err(GT0)),
        (r#""1.5""#, Err(INT)),
        (
            r#""9007199254740993""#,
            Err("Too big: expected int to be <=9007199254740991"),
        ),
        (
            r#""Infinity""#,
            Err("Invalid input: expected number, received Infinity"),
        ),
        (
            r#""-Infinity""#,
            Err("Invalid input: expected number, received -Infinity"),
        ),
        (
            "[1e400]",
            Err("Invalid input: expected number, received Infinity"),
        ),
        (r#"["1","2"]"#, Err(NAN)),
        ("{}", Err(NAN)),
        (r#"{"valueOf":1}"#, Err(NAN)),
        ("[{}]", Err(NAN)),
        (r#""1_0""#, Err(NAN)),
        (r#""١""#, Err(NAN)),
        // 호출할 수 없는 toString 이 있으면 Number() 가 TypeError 를 던지고, zod 는 원래 값으로 오류를 낸다
        (
            r#"{"toString":1}"#,
            Err("Invalid input: expected number, received object"),
        ),
        (
            r#"[{"toString":1}]"#,
            Err("Invalid input: expected number, received array"),
        ),
    ] {
        let got = check(&id, input);
        match expected {
            Ok(n) => assert_eq!(got, Ok(json!(n)), "{input}"),
            Err(message) => assert_eq!(got, Err(pairs(&[("", message)])), "{input}"),
        }
    }
    assert_eq!(check_input(&id, None), Err(pairs(&[("", NAN)])));
    // int 의 범위 이슈는 이어 가므로 positive 도 돈다
    assert_eq!(
        fails(&id, r#""-9007199254740993""#),
        pairs(&[
            ("", "Too small: expected int to be >=-9007199254740991"),
            ("", GT0),
        ])
    );
    // 아주 깊은 배열은 V8 에서 RangeError 가 난다 (zod 는 원래 값을 둔다)
    let nested = |depth: usize| format!("{}5{}", "[".repeat(depth), "]".repeat(depth));
    assert_eq!(check(&id, &nested(MAX_JOIN_DEPTH)), Ok(json!(5)));
    assert_eq!(
        fails(&id, &nested(MAX_JOIN_DEPTH + 1)),
        pairs(&[("", "Invalid input: expected number, received array")])
    );
}

/// int·positive·nonnegative 문구. `z.number()` 은 문자열을 바꾸지 않는다
#[test]
fn number_checks() {
    let count = number().int().nonnegative();
    assert_eq!(check(&count, "0"), Ok(json!(0)));
    assert_eq!(
        fails(&count, "-1"),
        pairs(&[("", "Too small: expected number to be >=0")])
    );
    // int 의 타입 오류는 멈춘다: 뒤의 nonnegative 는 돌지 않는다
    assert_eq!(
        fails(&count, "-0.5"),
        pairs(&[("", "Invalid input: expected int, received number")])
    );
    assert_eq!(
        fails(&count, r#""2""#),
        pairs(&[("", "Invalid input: expected number, received string")])
    );
}

/// 수의 `.min()`·`.max()` 는 값의 범위다 (zod gte·lte, 문구의 origin 은 number). 범위 이슈는 이어 간다
#[test]
fn number_min_max_bound_the_value() {
    let port = number().int().min(1).max(65535);
    for (input, value) in [("1", json!(1)), ("65535", json!(65535))] {
        assert_eq!(check(&port, input), Ok(value));
    }
    assert_eq!(
        fails(&port, "0"),
        pairs(&[("", "Too small: expected number to be >=1")])
    );
    assert_eq!(
        fails(&port, "65536"),
        pairs(&[("", "Too big: expected number to be <=65535")])
    );
    // int 의 범위 이슈 뒤에도 max 가 돈다. int 의 타입 오류는 멈춘다
    assert_eq!(
        fails(&port, "1e300"),
        pairs(&[
            ("", "Too big: expected int to be <=9007199254740991"),
            ("", "Too big: expected number to be <=65535"),
        ])
    );
    assert_eq!(
        fails(&port, "0.5"),
        pairs(&[("", "Invalid input: expected int, received number")])
    );
    assert_eq!(fails(&number().min(1).msg("M"), "0"), pairs(&[("", "M")]));
}

/// 열거값은 JSON 따옴표를 씌워 `|` 로 잇는다. 값이 하나면 literal 문구다 (§8.1)
#[test]
fn enum_and_literal_messages() {
    let role = enumeration(&["admin", "dba", "viewer"]);
    for input in [r#""root""#, "5"] {
        assert_eq!(
            fails(&role, input),
            pairs(&[(
                "",
                r#"Invalid option: expected one of "admin"|"dba"|"viewer""#
            )])
        );
    }
    assert_eq!(check(&role, r#""dba""#), Ok(json!("dba")));
    assert_eq!(
        fails(&literal("rename_set"), "5"),
        pairs(&[("", r#"Invalid input: expected "rename_set""#)])
    );
}

/// 배열이 상한을 넘으면 원소를 보지 않고 그 이슈 하나만 낸다. 원소 이슈는 인덱스를 경로로 쓴다 (§8.1 의 items 줄)
#[test]
fn array_limits_and_element_issues() {
    let meta = array(object([("filename", string())])).min(1).max(20);
    assert_eq!(
        fails(&meta, &format!("[{}5]", "5,".repeat(20))),
        pairs(&[("", "Too big: expected array to have <=20 items")])
    );
    assert_eq!(
        fails(&meta, "[]"),
        pairs(&[("", "Too small: expected array to have >=1 items")])
    );
    assert_eq!(
        fails(&meta, "[5,5]"),
        pairs(&[
            ("0", "Invalid input: expected object, received number"),
            ("1", "Invalid input: expected object, received number"),
        ])
    );
    // 문자열도 길이가 있다
    assert_eq!(
        fails(&meta, r#""""#),
        pairs(&[
            ("", "Invalid input: expected array, received string"),
            ("", "Too small: expected string to have >=1 characters"),
        ])
    );
    assert_eq!(
        fails(&meta, r#""abc""#),
        pairs(&[("", "Invalid input: expected array, received string")])
    );
    let ids = array(number().int().positive()).min(1).max(100);
    assert_eq!(
        fails(&ids, &format!("[{}1.5]", "1.5,".repeat(100))),
        pairs(&[("", "Too big: expected array to have <=100 items")])
    );
    assert_eq!(
        fails(&ids, r#"[1,1.5,-1,"2",1e400,9007199254740992]"#),
        pairs(&[
            ("1", "Invalid input: expected int, received number"),
            ("2", "Too small: expected number to be >0"),
            ("3", "Invalid input: expected number, received string"),
            ("4", "Invalid input: expected number, received Infinity"),
            ("5", "Too big: expected int to be <=9007199254740991"),
        ])
    );
    // 원소의 int 타입 오류(멈춤)는 배열의 길이 검사도 건너뛰게 한다. 다른 타입 오류는 그렇지 않다
    assert_eq!(
        fails(&array(number().int()).min(5), "[1.5]"),
        pairs(&[("0", "Invalid input: expected int, received number")])
    );
    assert_eq!(
        fails(&array(string()).min(5), "[1]"),
        pairs(&[
            ("0", "Invalid input: expected string, received number"),
            ("", "Too small: expected array to have >=5 items"),
        ])
    );
}

/// record 는 JS 키 순서로 돌고 `__proto__` 를 건너뛴다. 키가 틀리면 그 키를 경로로 `Invalid key in record` 다 (§8.1)
#[test]
fn record_follows_js_key_order() {
    let uid = "0123456789abcdef0123456789abcdef";
    let mode = enumeration(&["create", "append", "overwrite"]);
    let choices = record(
        string().regex(is_uid, "/^[0-9a-f]{32}$/"),
        object([
            ("mode", mode),
            ("name", name().optional()),
            ("confirmName", string().optional()),
        ]),
    );
    let input = format!(
        r#"{{"zz":{{"mode":"create"}},"5":{{"mode":"x"}},"{uid}":{{"mode":"bad","name":" "}},"__proto__":{{"mode":1}},"1":1}}"#
    );
    let (mode_path, name_path) = (format!("{uid}.mode"), format!("{uid}.name"));
    assert_eq!(
        fails(&choices, &input),
        pairs(&[
            ("1", "Invalid key in record"),
            ("5", "Invalid key in record"),
            ("zz", "Invalid key in record"),
            (
                mode_path.as_str(),
                r#"Invalid option: expected one of "create"|"append"|"overwrite""#
            ),
            (name_path.as_str(), NAME_EMPTY),
        ])
    );
    assert_eq!(
        check(
            &choices,
            &format!(r#"{{"{uid}":{{"mode":"create","name":" n ","confirmName":" c ","x":1}}}}"#)
        ),
        Ok(json!({uid: {"mode": "create", "name": "n", "confirmName": " c "}}))
    );
    // 정규식의 기본 문구
    assert_eq!(
        fails(&string().regex(is_uid, "/^[0-9a-f]{32}$/"), r#""x""#),
        pairs(&[("", "Invalid string: must match pattern /^[0-9a-f]{32}$/")])
    );
}

/// 객체의 refine 은 이어 가는 이슈(길이·범위) 뒤에는 돌고, 타입 오류 뒤에는 돌지 않는다 (H2)
#[test]
fn refine_runs_only_after_continuing_issues() {
    const NEED_TABLE: &str = "table 규칙";
    let rename = object([
        ("kind", enumeration(&["table", "column", "index"])),
        ("table", name().optional()),
        ("from", name()),
        ("to", name()),
    ])
    .refine(|r| (r.get("kind") == Some(&json!("table"))) == r.get("table").is_none())
    .msg(NEED_TABLE);
    let long = "a".repeat(129);
    assert_eq!(
        fails(
            &rename,
            &format!(r#"{{"kind":"column","from":"{long}","to":"b"}}"#)
        ),
        pairs(&[
            ("from", "Too big: expected string to have <=128 characters"),
            ("", NEED_TABLE),
        ])
    );
    // 이슈가 있어도 값은 남는다: table 이 길면 table 이 있는 것으로 본다
    assert_eq!(
        fails(
            &rename,
            &format!(r#"{{"kind":"column","table":"{long}","from":"a","to":"b"}}"#)
        ),
        pairs(&[("table", "Too big: expected string to have <=128 characters")])
    );
    assert_eq!(
        fails(&rename, r#"{"kind":"view","from":"a","to":"b"}"#),
        pairs(&[(
            "kind",
            r#"Invalid option: expected one of "table"|"column"|"index""#
        )])
    );
    assert_eq!(
        check(
            &rename,
            r#"{"kind":"table","from":" a ","to":"b","extra":1}"#
        ),
        Ok(json!({"kind": "table", "from": "a", "to": "b"}))
    );
    let patch = object([
        ("role", enumeration(&["admin", "dba", "viewer"]).optional()),
        ("disabled", boolean().optional()),
        ("password", string().min(10).msg("10자").max(256).optional()),
    ])
    .refine(|v| v.as_object().is_some_and(|o| !o.is_empty()))
    .msg("변경할 항목이 없습니다");
    for input in ["{}", r#"{"x":1}"#] {
        assert_eq!(
            fails(&patch, input),
            pairs(&[("", "변경할 항목이 없습니다")])
        );
    }
    assert_eq!(
        fails(&patch, r#"{"disabled":"x"}"#),
        pairs(&[(
            "disabled",
            "Invalid input: expected boolean, received string"
        )])
    );
    assert_eq!(
        fails(&patch, r#"{"password":"short"}"#),
        pairs(&[("password", "10자")])
    );
    // 문구 없는 refine 은 `Invalid input` 이다
    assert_eq!(
        fails(&object([]).refine(|_| false), "{}"),
        pairs(&[("", "Invalid input")])
    );
}

/// 문구는 검사의 문구 → 스키마의 문구(`z.string(M)`, `z.object(shape, M)`) → 기본 문구 순서다 (실측)
#[test]
fn messages_fall_back_from_check_to_schema() {
    const M: &str = "지문 문구";
    let fingerprint_number = || number().msg(M).int().msg(M).positive().msg(M);
    let fingerprint_text = |max: usize| string().msg(M).min(1).msg(M).max(max).msg(M);
    let base = object([
        ("schemaId", fingerprint_number()),
        ("versionNo", fingerprint_number()),
        ("modelHash", fingerprint_text(128)),
        ("uploadedAt", fingerprint_text(256)),
        ("databaseName", fingerprint_text(256)),
        ("schemaName", fingerprint_text(256)),
        ("latestVersionNo", fingerprint_number()),
    ])
    .msg(M);
    assert_eq!(fails(&base, r#""x""#), pairs(&[("", M)]));
    let input = format!(
        r#"{{"schemaId":1.5,"versionNo":1e400,"modelHash":"","uploadedAt":[],"databaseName":"{}","schemaName":5,"latestVersionNo":-1}}"#,
        "x".repeat(257)
    );
    assert_eq!(
        fails(&base, &input),
        pairs(&[
            ("schemaId", M),
            ("versionNo", M),
            ("modelHash", M),
            ("uploadedAt", M),
            ("uploadedAt", M),
            ("databaseName", M),
            ("schemaName", M),
            ("latestVersionNo", M),
        ])
    );
    // 검사에 문구가 없으면 스키마의 문구를 쓴다
    assert_eq!(
        fails(&string().msg("M").min(3), r#""a""#),
        pairs(&[("", "M")])
    );
}

/// optional 은 키가 없을 때만, nullable 은 null 만 받는다. 모르는 키는 버린다 (§2.7)
#[test]
fn optional_nullable_and_unknown_keys() {
    let charset = || {
        string()
            .regex(
                |s| {
                    (1..=64).contains(&s.len())
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                },
                r"/^\w{1,64}$/",
            )
            .msg("문자셋 문구")
    };
    let alter = object([
        ("script", string().min(1).msg("스크립트가 비어 있습니다")),
        ("filename", string().min(1).max(255).optional()),
        ("note", string().trim().max(500).optional()),
        ("dryRun", boolean().optional()),
        (
            "defaults",
            object([
                ("charset", charset().optional()),
                ("collation", charset().optional()),
            ])
            .optional(),
        ),
        (
            "expectedBase",
            object([("schemaId", number())]).msg("지문").optional(),
        ),
    ]);
    assert_eq!(
        fails(
            &alter,
            r#"{"script":"","dryRun":"yes","defaults":{"charset":"utf8-mb4","collation":[]},"expectedBase":null,"filename":null}"#
        ),
        pairs(&[
            ("script", "스크립트가 비어 있습니다"),
            ("filename", "Invalid input: expected string, received null"),
            ("dryRun", "Invalid input: expected boolean, received string"),
            ("defaults.charset", "문자셋 문구"),
            (
                "defaults.collation",
                "Invalid input: expected string, received array"
            ),
            ("expectedBase", "지문"),
        ])
    );
    assert_eq!(
        check(&alter, r#"{"script":"x","note":" n ","defaults":{},"x":1}"#),
        Ok(json!({"script": "x", "note": "n", "defaults": {}}))
    );
    let note = string().nullable();
    assert_eq!(check(&note, "null"), Ok(Value::Null));
    assert_eq!(
        fails(&note, "5"),
        pairs(&[("", "Invalid input: expected string, received number")])
    );
    assert_eq!(check_input(&string().optional(), None), Ok(Value::Null));
}

/// discriminatedUnion: 고르는 키의 값으로 옵션을 고른다 (format.ts MappingRefSchema)
#[test]
fn discriminated_union_picks_by_key() {
    let union = discriminated_union(
        "kind",
        [
            object([("kind", literal("rename_set")), ("base", string())]),
            object([
                ("kind", literal("migration_pair")),
                ("n", number().int().nonnegative()),
            ]),
        ],
    );
    let no_match = pairs(&[(
        "kind",
        "Invalid discriminator value. Expected 'rename_set' | 'migration_pair'",
    )]);
    for input in [r#"{"kind":"x"}"#, "{}", r#"{"kind":5}"#] {
        assert_eq!(fails(&union, input), no_match, "{input}");
    }
    assert_eq!(
        fails(&union, "[]"),
        pairs(&[("", "Invalid input: expected object, received array")])
    );
    assert_eq!(
        check(&union, r#"{"kind":"migration_pair","n":0,"x":1}"#),
        Ok(json!({"kind": "migration_pair", "n": 0}))
    );
    assert_eq!(
        fails(&union, r#"{"kind":"migration_pair","n":-1}"#),
        pairs(&[("n", "Too small: expected number to be >=0")])
    );
}

/// extend 는 같은 키를 그 자리에서 바꾸고 새 키를 뒤에 붙인다
#[test]
fn extend_replaces_and_appends_keys() {
    let schema =
        object([("a", string()), ("b", string())]).extend([("a", number()), ("c", boolean())]);
    assert_eq!(
        fails(&schema, r#"{"a":"s","b":1,"c":"x"}"#),
        pairs(&[
            ("a", "Invalid input: expected number, received string"),
            ("b", "Invalid input: expected string, received number"),
            ("c", "Invalid input: expected boolean, received string"),
        ])
    );
}

/// 라우트의 `Schema.parse` 는 400 `{error, details:[{path, message}]}` 이다 (app.ts handleError)
#[test]
fn parse_failure_is_400_with_details() {
    let parsed = parse_json(r#"{"username":[{}],"password":"x"}"#).unwrap();
    let err = parse(&login_body(), Some(&parsed.value)).unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(err.message, INVALID_INPUT_MESSAGE);
    assert_eq!(
        Value::Object(err.extra),
        json!({"details": [{"path": "username", "message": "Invalid input: expected string, received array"}]})
    );
    let ok = parse_json(r#"{"username":"a","password":"b"}"#).unwrap();
    assert_eq!(
        parse(&login_body(), Some(&ok.value)),
        Ok(json!({"username": "a", "password": "b"}))
    );
}

/// JS `String(JSON.parse(text))` (Node 26 에서 확인한 값). 호출할 수 없는 own toString 은 TypeError 라 None 이다
#[test]
fn js_string_matches_node_string_conversion() {
    for (text, expected) in [
        ("null", Some("null")),
        ("true", Some("true")),
        ("-0", Some("0")),
        ("1e21", Some("1e+21")),
        ("\"a\"", Some("a")),
        ("[1,null,[2,\"x\"],{}]", Some("1,,2,x,[object Object]")),
        ("{\"a\":1}", Some("[object Object]")),
        ("{\"toString\":1}", None),
        ("[{\"toString\":1}]", None),
    ] {
        let parsed = parse_json(text).expect("올바른 JSON");
        assert_eq!(js_string(&parsed.value).as_deref(), expected, "{text}");
    }
}
