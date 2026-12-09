use axum::http::HeaderValue;

use super::*;

fn headers(pairs: &[(header::HeaderName, &[u8])]) -> HeaderMap {
    pairs
        .iter()
        .map(|(name, value)| (name.clone(), HeaderValue::from_bytes(value).unwrap()))
        .collect()
}

fn kind_of(content_type: &str) -> Result<BodyKind, BodyError> {
    body_kind(&headers(&[(header::CONTENT_TYPE, content_type.as_bytes())]))
}

/// content-length 가 있는 요청 (inject·브라우저와 같다)
fn read(kind: BodyKind, body: &[u8]) -> Result<Option<Parsed>, BodyError> {
    let length = body.len().to_string();
    parse_body(
        kind,
        &headers(&[(header::CONTENT_LENGTH, length.as_bytes())]),
        body,
    )
}

fn json(body: &str) -> Result<Json, BodyError> {
    read(BodyKind::Json, body.as_bytes()).map(|p| p.expect("JSON 본문").value)
}

fn string(s: &str) -> Json {
    Json::String(s.into())
}

/// 파서는 미디어 타입만 보고 고른다: 대소문자·매개변수·앞뒤 JS 공백을 무시하고, json·text·multipart 밖은 415 (실측).
/// 형식이 깨진 것(invalid)과 파서만 없는 것(unsupported)은 404 경로에서 다르다 (inject-404 실측)
#[test]
fn body_kind_follows_fastify_media_type() {
    use BodyKind::{Json, Multipart, Text};
    let unsupported = Err(BodyError::UnsupportedMediaType);
    let invalid = Err(BodyError::InvalidMediaType);
    for (content_type, expected) in [
        ("application/json", Ok(Json)),
        ("Application/JSON; charset=latin1", Ok(Json)),
        (" application/json ", Ok(Json)),
        ("\tapplication/json", Ok(Json)),
        ("\u{a0}application/json", Ok(Json)),
        ("application/json;", Ok(Json)),
        ("application/json ; x=1", Ok(Json)),
        ("application/json; ;;", Ok(Json)),
        ("application/json; charset=\"utf-8", Ok(Json)),
        ("TEXT/PLAIN", Ok(Text)),
        ("text/plain;charset=utf-8", Ok(Text)),
        ("multipart/form-data", Ok(Multipart)),
        ("Multipart/Form-Data; boundary=x", Ok(Multipart)),
        ("application/vnd.api+json", unsupported),
        ("application/xml", unsupported),
        ("application/jsonx", unsupported),
        ("text/html", unsupported),
        ("*/*", unsupported),
        ("foo", invalid),
        ("", invalid),
        ("undefined", invalid),
        ("/json", invalid),
        ("application/", invalid),
        ("application /json", invalid),
        ("application/ json", invalid),
        ("application/json x", invalid),
        ("application/json, text/plain", invalid),
        ("application/json/x", invalid),
        (";application/json", invalid),
        ("\u{85}application/json", invalid),
    ] {
        // 헤더 바이트는 latin1 로 읽는다 (Node 와 같다)
        let latin1: Vec<u8> = content_type.chars().map(|c| c as u8).collect();
        let got = body_kind(&headers(&[(header::CONTENT_TYPE, &latin1)]));
        assert_eq!(got, expected, "{content_type:?}");
    }
}

/// Content-Type 이 없으면 본문이 있을 때만 415 다 (handle-request.js isEmptyBody)
#[test]
fn missing_content_type_is_415_only_with_a_body() {
    assert_eq!(body_kind(&HeaderMap::new()), Ok(BodyKind::Empty));
    assert_eq!(
        body_kind(&headers(&[(header::CONTENT_LENGTH, b"0")])),
        Ok(BodyKind::Empty)
    );
    for with_body in [
        headers(&[(header::CONTENT_LENGTH, b"7")]),
        headers(&[(header::TRANSFER_ENCODING, b"chunked")]),
    ] {
        assert_eq!(body_kind(&with_body), Err(BodyError::UnsupportedMediaType));
    }
    assert_eq!(kind_of("application/json"), Ok(BodyKind::Json));
}

/// 라우트가 없는(404) 요청을 Task 6 이 따를 규칙대로 돌린다: (돌려받은 오류, (상태, connection: close)).
/// [`BodyError::skips_on_404`] 인 오류는 내지 않고 404 처리기로 간다. 본문이 있으면 content-length 를 붙인다 (inject 와 같다)
fn on_404(content_type: Option<&str>, body: &[u8]) -> (Option<BodyError>, (u16, bool)) {
    let length = body.len().to_string();
    let pairs: Vec<_> = [
        content_type.map(|ct| (header::CONTENT_TYPE, ct.as_bytes())),
        (!body.is_empty()).then_some((header::CONTENT_LENGTH, length.as_bytes())),
    ]
    .into_iter()
    .flatten()
    .collect();
    let headers = headers(&pairs);
    let error = body_kind(&headers)
        .and_then(|kind| parse_body(kind, &headers, body))
        .err();
    let response = match error {
        Some(e) if !e.skips_on_404() => (e.status().as_u16(), e.closes_connection()),
        _ => (404, false),
    };
    (error, response)
}

/// 404 경로도 bodywith 메서드(OPTIONS 포함)면 파서를 고르고 읽는다 (Fastify 5.12.5 app.inject 실측, task-4-report.md §8)
/// - 형식이 깨진 Content-Type 은 404 에서도 415 다 (handle-request.js 의 isValid)
/// - 형식은 맞는데 파서가 없거나, Content-Type 없이 본문만 있으면 404 처리기로 간다 (content-type-parser.js run 의 is404)
/// - 파서가 있으면 읽는다: 빈 JSON 은 400 이고 연결을 닫는다
#[test]
fn not_found_requests_still_pick_a_parser() {
    use BodyError::{Invalid, InvalidMediaType, UnsupportedMediaType};
    // 1. POST /nope + `foo`·`""`·`application /json` → 415
    for content_type in ["foo", "", "application /json"] {
        assert_eq!(
            on_404(Some(content_type), b"{}"),
            (Some(InvalidMediaType), (415, false)),
            "{content_type:?}"
        );
    }
    // 2. POST /nope + `application/xml`, Content-Type 없이 본문만 → 404
    assert_eq!(
        on_404(Some("application/xml"), b"<a/>"),
        (Some(UnsupportedMediaType), (404, false))
    );
    assert_eq!(
        on_404(None, b"{}"),
        (Some(UnsupportedMediaType), (404, false))
    );
    // 3. OPTIONS /nope + `application/json` + 본문 없음 → 400 + connection: close
    assert_eq!(
        on_404(Some("application/json"), b""),
        (Some(Invalid), (400, true))
    );
    // 4. OPTIONS /nope + `foo` → 415
    assert_eq!(
        on_404(Some("foo"), b""),
        (Some(InvalidMediaType), (415, false))
    );
}

/// 파서 단계의 400·413 은 연결을 닫고, 415 는 닫지 않는다 (content-type-parser.js onDone, 실측)
#[test]
fn parser_errors_close_the_connection_except_415() {
    assert_eq!(
        [
            BodyError::Invalid,
            BodyError::TooLarge,
            BodyError::InvalidMediaType,
            BodyError::UnsupportedMediaType
        ]
        .map(|e| (e.status().as_u16(), e.closes_connection())),
        [(400, true), (413, true), (415, false), (415, false)]
    );
}

/// 앞 BOM 하나만 뗀다. 둘째 BOM·BOM 만 있는 본문은 깨진 JSON 이다 (H8)
#[test]
fn json_body_strips_one_leading_bom() {
    assert_eq!(
        json("\u{FEFF}{\"a\":1}"),
        Ok(Json::Object(vec![("a".into(), Json::Number(1.0))]))
    );
    for body in ["\u{FEFF}\u{FEFF}{}", "\u{FEFF}"] {
        assert_eq!(json(body), Err(BodyError::Invalid), "{body:?}");
    }
}

/// 빈 본문·JSON 문법 오류는 400 이다. 공백은 JSON 공백 4자만 받는다
#[test]
fn empty_or_broken_json_body_is_400() {
    for body in [
        "",
        "   ",
        "{\"a\":1} x",
        "{\"a\":\"\t\"}",
        "\u{b}{}",
        "\u{a0}{}",
        "{\"a\":1,}",
        "[1,]",
        "01",
        "1.",
        ".5",
        "-",
        "+1",
        "1e",
        "1e+",
        "tru",
        "nul",
        "\"\\x\"",
        "\"\\u12\"",
        "\"\\u12g4\"",
        "{\"a\" 1}",
        "{a:1}",
        "'a'",
        "[1 2]",
        "{\"a\":1 \"b\":2}",
        "[",
        "{",
        "{\"a\"",
        "\"abc",
        "[1]]",
        "NaN",
        "Infinity",
        "-Infinity",
        "0x10",
    ] {
        assert_eq!(json(body), Err(BodyError::Invalid), "{body:?}");
    }
    // 깊게 열기만 한 배열도 스택 없이 거부한다
    assert_eq!(json(&"[".repeat(1_000_000)), Err(BodyError::Invalid));
}

/// JSON.parse 와 같은 값: 최상위 원시값, 이스케이프, U+2028 날 글자, 앞뒤 JSON 공백
#[test]
fn json_values_follow_json_parse() {
    assert_eq!(json("\"str\""), Ok(string("str")));
    assert_eq!(json("null"), Ok(Json::Null));
    assert_eq!(
        json(" \t\r\n[true,false]\n "),
        Ok(Json::Array(vec![Json::Bool(true), Json::Bool(false)]))
    );
    assert_eq!(
        json(r#""\"\\\/\b\f\n\r\t\u0000\u00e9\u00E9\ud83d\ude00""#),
        Ok(string("\"\\/\u{8}\u{c}\n\r\t\u{0}éé😀"))
    );
    assert_eq!(json("\"\u{2028}é😀\""), Ok(string("\u{2028}é😀")));
    assert_eq!(
        json(r#"{"a":[{},[],{"b":[1,{"c":null}]}]}"#),
        Ok(Json::Object(vec![(
            "a".into(),
            Json::Array(vec![
                Json::Object(vec![]),
                Json::Array(vec![]),
                Json::Object(vec![(
                    "b".into(),
                    Json::Array(vec![
                        Json::Number(1.0),
                        Json::Object(vec![("c".into(), Json::Null)])
                    ])
                )])
            ])
        )]))
    );
}

/// 수는 JS double 이다: `1e400` 은 Infinity, 2^53+1 은 반올림된다 (H11)
#[test]
fn numbers_are_js_doubles() {
    let value = json(
        "[1e400,-1e400,1e-400,-0,9007199254740993,123456789012345678901234567890,0.1,1E2,1e+2,-1.5e-3]",
    )
    .unwrap();
    let Json::Array(items) = &value else {
        panic!("배열")
    };
    let numbers: Vec<f64> = items
        .iter()
        .map(|v| match v {
            Json::Number(x) => *x,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        numbers,
        [
            f64::INFINITY,
            f64::NEG_INFINITY,
            0.0,
            -0.0,
            9007199254740992.0,
            1.2345678901234568e29,
            0.1,
            100.0,
            100.0,
            -0.0015
        ]
    );
    assert!(numbers[3].is_sign_negative());
}

/// 겹친 키는 마지막 값이 처음 자리에 남고, 배열 인덱스 같은 키가 수 순서로 먼저 온다 (JS 객체 키 순서, H10)
#[test]
fn duplicate_keys_keep_js_object_order() {
    assert_eq!(
        json(r#"{"b":1,"1":2,"a":3,"b":4,"0":5,"01":6,"4294967295":7,"4294967294":8}"#),
        Ok(Json::Object(vec![
            ("0".into(), Json::Number(5.0)),
            ("1".into(), Json::Number(2.0)),
            ("4294967294".into(), Json::Number(8.0)),
            ("b".into(), Json::Number(4.0)),
            ("a".into(), Json::Number(3.0)),
            ("01".into(), Json::Number(6.0)),
            ("4294967295".into(), Json::Number(7.0)),
        ]))
    );
}

/// 어느 깊이든 `__proto__` 키와 객체 값에 `prototype` 이 있는 `constructor` 키는 400 이다 (secure-json-parse, H12)
#[test]
fn prototype_keys_are_400() {
    for body in [
        r#"{"__proto__":1}"#,
        r#"{"a":{"__proto__":1}}"#,
        r#"{"a":[{"\u005f_proto__":1}]}"#,
        r#"{"constructor":{"prototype":null}}"#,
        r#"[[{"x":{"constructor":{"a":1,"prototype":{}}}}]]"#,
    ] {
        assert_eq!(json(body), Err(BodyError::Invalid), "{body}");
    }
    for body in [
        r#"{"constructor":[1]}"#,
        r#"{"constructor":"x","prototype":1}"#,
        r#"{"constructor":{"x":1}}"#,
        r#"{"a":"__proto__"}"#,
        r#"{"__proto__x":1}"#,
    ] {
        assert!(json(body).is_ok(), "{body}");
    }
}

/// 문법 오류와 `__proto__` 가 짝 없는 서로게이트보다 먼저다. 서로게이트만 있으면 읽고 표시만 한다 (정찰 §2.1)
#[test]
fn syntax_and_prototype_errors_win_over_lone_surrogates() {
    for body in [r#"{"a":"\ud800",}"#, r#"{"a":"\ud800","__proto__":1}"#] {
        assert_eq!(json(body), Err(BodyError::Invalid), "{body}");
    }
    let parsed = read(BodyKind::Json, br#"{"a":"\ud800"}"#).unwrap().unwrap();
    assert!(parsed.has_lone_surrogate);
    assert_eq!(parsed.value.get("a"), Some(&string("\u{FFFD}")));
    assert!(
        !read(BodyKind::Json, br#"{"a":"\ud83d\ude00"}"#)
            .unwrap()
            .unwrap()
            .has_lone_surrogate
    );
}

/// text/plain 은 BOM 을 남긴 문자열이다. 빈 본문은 빈 문자열이다
#[test]
fn text_plain_is_kept_as_a_string() {
    for body in ["\u{FEFF}hello", ""] {
        let parsed = read(BodyKind::Text, body.as_bytes()).unwrap().unwrap();
        assert_eq!(parsed.value, string(body));
        assert!(!parsed.has_lone_surrogate);
    }
}

/// 잘못된 UTF-8 은 U+FFFD 로 바꿔 읽고, 바꾼 길이가 content-length 와 다르면 400 이다 (H9, 실측)
#[test]
fn invalid_utf8_is_400_when_the_length_changes() {
    let body = |bad: &[u8]| [&b"{\"a\":\""[..], bad, b"\"}"].concat();
    assert_eq!(
        read(BodyKind::Json, &body(&[0xff])).map(|_| ()),
        Err(BodyError::Invalid)
    );
    assert_eq!(
        read(BodyKind::Json, &body(&[0xe2, 0x82])).map(|_| ()),
        Err(BodyError::Invalid)
    );
    // 4바이트 글자의 앞 3바이트는 U+FFFD(3바이트) 하나가 되어 길이가 같다
    assert_eq!(
        read(BodyKind::Json, &body(&[0xf0, 0x9f, 0x98]))
            .unwrap()
            .unwrap()
            .value
            .get("a"),
        Some(&string("\u{FFFD}"))
    );
    assert_eq!(
        read(BodyKind::Text, b"a\xf0\x9f\x98")
            .unwrap()
            .unwrap()
            .value,
        string("a\u{FFFD}")
    );
    // content-length 없이(chunked) 오면 바꾼 채 받는다
    let chunked = headers(&[(header::TRANSFER_ENCODING, b"chunked")]);
    assert_eq!(
        parse_body(BodyKind::Json, &chunked, &body(&[0xff]))
            .unwrap()
            .unwrap()
            .value
            .get("a"),
        Some(&string("\u{FFFD}"))
    );
}

/// 본문이 없거나 multipart 면 JSON 본문은 undefined 다 (multipart 는 라우트가 따로 읽는다)
#[test]
fn empty_and_multipart_bodies_are_undefined() {
    assert!(matches!(read(BodyKind::Empty, b""), Ok(None)));
    assert!(matches!(read(BodyKind::Multipart, b"--x--"), Ok(None)));
}

/// `parse_json` 은 JSON.parse 다: 본문 파서와 달리 BOM 을 떼지 않고 `__proto__` 키도 받는다 (multipart 필드)
#[test]
fn parse_json_is_plain_json_parse() {
    assert_eq!(parse_json("\u{FEFF}[]").map(|_| ()), Err(SyntaxError));
    let parsed = parse_json(r#"{"__proto__":1e400}"#).unwrap();
    assert_eq!(
        parsed.value.get("__proto__"),
        Some(&Json::Number(f64::INFINITY))
    );
    assert_eq!(Json::Null.get("a"), None);
}

/// 1M 깊이로 닫힌 본문을 HTTP 셸이 하는 순서대로(읽기 → 서로게이트 검사 → zod → 버리기) 보내도 스택을 넘지 않는다
#[test]
fn million_deep_body_goes_through_the_pipeline_without_stack() {
    let depth = 1_000_000;
    let body = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let parsed = read(BodyKind::Json, body.as_bytes())
        .unwrap()
        .expect("본문");
    let value = crate::well_formed::assert_well_formed(parsed).unwrap();
    let schema = crate::validate::object([("username", crate::validate::string())]);
    assert!(crate::validate::safe_parse(&schema, Some(&value)).is_err());
    // 깊은 값끼리 비교하고 찍어도 된다
    let same = json(&body).unwrap();
    assert!(value == same);
    let shown = format!("{value:?}");
    assert!(shown.len() < 1000, "{}", shown.len());
    drop((value, same));
}

/// Debug 는 derive 와 같은 모양이고, 깊은 곳은 `…` 로 줄인다
#[test]
fn debug_looks_like_derive_and_cuts_deep_values() {
    let value = json(r#"{"a":[1,"x",null,true],"b":{}}"#).unwrap();
    assert_eq!(
        format!("{value:?}"),
        r#"Object([("a", Array([Number(1.0), String("x"), Null, Bool(true)])), ("b", Object([]))])"#
    );
    let deep = json(&format!("{}{}", "[".repeat(40), "]".repeat(40))).unwrap();
    let shown = format!("{deep:?}");
    assert_eq!(shown.matches("Array(").count(), DEBUG_DEPTH);
    assert!(shown.contains('…'), "{shown}");
    assert_ne!(json("[1]").unwrap(), json("[2]").unwrap());
    assert_ne!(json(r#"{"a":1}"#).unwrap(), json(r#"{"b":1}"#).unwrap());
}
