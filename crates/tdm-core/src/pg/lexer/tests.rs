use super::*;

fn kinds(sc: &Scan) -> Vec<(ItemKind, usize)> {
    sc.items.iter().map(|i| (i.kind, i.line)).collect()
}

#[test]
fn semicolon_inside_dollar_quote_does_not_split() {
    let sql =
        "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $function$ BEGIN x; END; $function$;";
    let sc = scan(sql);
    assert_eq!(sc.items.len(), 1);
    assert_eq!(sc.items[0].text, sql);
    assert!(!sc.cut && !sc.unterminated);
}

#[test]
fn splits_statements_and_top_level_comments() {
    let sc = scan("/* A */\nCREATE TABLE t (x int);\n\n/* B */\nSELECT 1;");
    use ItemKind::{Comment, Statement};
    assert_eq!(
        kinds(&sc),
        [(Comment, 1), (Statement, 2), (Comment, 4), (Statement, 5)]
    );
    assert_eq!(sc.items[1].text, "CREATE TABLE t (x int);");
}

#[test]
fn nested_block_comments() {
    let sc = scan("/* a /* b */ c */ SELECT 1;");
    assert_eq!(sc.items.len(), 2);
    assert_eq!(sc.items[0].kind, ItemKind::Comment);
    assert_eq!(sc.items[0].text, "/* a /* b */ c */");
}

#[test]
fn comment_inside_statement_stays_in_text() {
    let sc = scan("SELECT 1 -- x;\n;");
    assert_eq!(sc.items.len(), 1);
    assert_eq!(sc.items[0].text, "SELECT 1 -- x;\n;");
}

#[test]
fn e_string_backslash_quote() {
    let sc = scan("SELECT E'a\\'b;c';");
    assert_eq!(sc.items.len(), 1);
    assert!(!sc.unterminated);
}

#[test]
fn plain_string_backslash_is_literal() {
    // standard_conforming_strings = on: `\` 뒤의 `'` 가 문자열을 닫는다
    let sc = scan("SELECT 'a\\'; SELECT 2;");
    assert_eq!(sc.items.len(), 2);
}

#[test]
fn doubled_quotes() {
    assert_eq!(scan("SELECT 'a''b;';").items.len(), 1);
    assert_eq!(scan("SELECT \"x\"\"y;\";").items.len(), 1);
}

#[test]
fn reports_cut() {
    let sc = scan("SELECT 1;\nCREATE TABLE t (");
    assert!(sc.cut);
    assert_eq!(sc.items.len(), 2);
    assert_eq!(sc.items[1].text, "CREATE TABLE t (");
}

#[test]
fn reports_unterminated() {
    assert!(scan("SELECT 'abc").unterminated);
    assert!(scan("SELECT \"abc").unterminated);
    assert!(scan("SELECT $$abc").unterminated);
    assert!(scan("/* abc").unterminated);
}

#[test]
fn dollar_param_is_not_dollar_quote() {
    let sc = scan("SELECT $1, $2; SELECT 2;");
    assert_eq!(sc.items.len(), 2);
    assert!(!sc.unterminated);
}

#[test]
fn tokens_cover_whole_input_and_classify() {
    let s = "a::int >= 1.5e-3 -- c\n/* d */ \"Q\" 'x' $$y$$ f(x);";
    let toks = tokens(s);
    let rebuilt: String = toks.iter().map(|t| &s[t.start..t.end]).collect();
    assert_eq!(rebuilt, s);
    let seen: Vec<(TokenKind, &str)> = toks
        .iter()
        .filter(|t| t.kind != TokenKind::Space)
        .map(|t| (t.kind, &s[t.start..t.end]))
        .collect();
    use TokenKind::{Comment, DollarString, Number, Operator, QuotedIdent, Word};
    const STR: TokenKind = TokenKind::String;
    assert_eq!(
        &seen[..9],
        [
            (Word, "a"),
            (Operator, "::"),
            (Word, "int"),
            (Operator, ">="),
            (Number, "1.5e-3"),
            (Comment, "-- c"),
            (Comment, "/* d */"),
            (QuotedIdent, "\"Q\""),
            (STR, "'x'"),
        ]
    );
    assert_eq!(seen[9], (DollarString, "$$y$$"));
}

#[test]
fn split_top_level_respects_nesting() {
    let parts =
        split_top_level("a int, b numeric(12,2), CHECK ((x, y) > (1, 2)), c text DEFAULT 'a,b'");
    assert_eq!(
        parts,
        [
            "a int",
            "b numeric(12,2)",
            "CHECK ((x, y) > (1, 2))",
            "c text DEFAULT 'a,b'"
        ]
    );
    assert!(split_top_level("  ").is_empty());
}

#[test]
fn find_keyword_top_level_only() {
    let s = "x int CHECK (a DEFAULT) 'DEFAULT' \"DEFAULT\" default 5";
    assert_eq!(find_top_level_keyword(s, "DEFAULT"), s.rfind("default"));
    assert_eq!(find_top_level_keyword("a, b", "DEFAULTS"), None);
    assert_eq!(find_top_level_keyword("xdefault", "default"), None);
}

#[test]
fn read_ident_cases() {
    assert_eq!(read_ident("Foo_1 rest"), Some(("foo_1".into(), 5)));
    assert_eq!(read_ident("\"a\"\"b\".x"), Some(("a\"b".into(), 6)));
    assert_eq!(read_ident("\"abc"), None);
    assert_eq!(read_ident("(x"), None);
}

#[test]
fn read_qualified_quoted() {
    let s = "\"Sales\".\"Order \"\"X\"\"\"";
    assert_eq!(
        read_qualified(s),
        Some((Some("Sales".into()), "Order \"X\"".into(), s.len()))
    );
    assert_eq!(read_qualified("t (x)"), Some((None, "t".into(), 1)));
}

#[test]
fn quote_roundtrip() {
    assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
    assert_eq!(quote_literal("it's"), "'it''s'");
    assert_eq!(unquote_literal("'it''s'"), Some("it's".into()));
    assert_eq!(unquote_literal("E'a\\'b\\\\c\\n'"), Some("a'b\\c\n".into()));
    assert_eq!(unquote_literal("'a\\b'"), Some("a\\b".into()));
    assert_eq!(unquote_literal("'a' x"), None);
    assert_eq!(unquote_literal("E'\\x41'"), None);
}

fn collect_sql(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            collect_sql(&p, out);
        } else if p.extension().is_some_and(|x| x == "sql") {
            out.push(p);
        }
    }
}

#[test]
fn scans_all_pg_fixtures() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/pg");
    let mut files = Vec::new();
    collect_sql(&root, &mut files);
    assert!(!files.is_empty());
    for f in files {
        let sc = scan(&std::fs::read_to_string(&f).unwrap());
        assert!(!sc.cut && !sc.unterminated, "{}", f.display());
        for it in sc.items.iter().filter(|i| i.kind == ItemKind::Statement) {
            assert!(it.text.ends_with(';'), "{}: {}", f.display(), it.text);
        }
    }
}

fn texts(s: &str) -> Vec<&str> {
    tokens(s).iter().map(|t| &s[t.start..t.end]).collect()
}

fn has_backslash_token(s: &str) -> bool {
    texts(s).contains(&"\\")
}

#[test]
fn read_ident_folds_only_ascii() {
    assert_eq!(read_ident("ÄBC x"), Some(("Äbc".to_string(), 4)));
}

#[test]
fn backslash_outside_quotes_is_operator() {
    let s = "SELECT 1 \\gexec;";
    let t = tokens(s);
    let bs: Vec<_> = t.iter().filter(|t| &s[t.start..t.end] == "\\").collect();
    assert_eq!(bs.len(), 1);
    assert_eq!(bs[0].kind, TokenKind::Operator);
}

#[test]
fn backslash_inside_quoted_regions_is_not_a_token() {
    for s in [
        "'a\\'",
        "E'a\\'b'",
        "$$a\\b$$",
        "$f$a\\b$f$",
        "\"a\\b\"",
        "-- a\\b",
        "/* a\\b */",
    ] {
        assert!(!has_backslash_token(s), "{s}");
    }
}

#[test]
fn unterminated_tagged_dollar_and_e_string() {
    assert!(scan("$f$ x").unterminated);
    assert!(scan("E'abc").unterminated);
}

#[test]
fn trailing_line_comment_without_newline_is_comment_item() {
    let sc = scan("SELECT 1;\n-- 끝");
    assert_eq!(sc.items.len(), 2);
    assert_eq!(sc.items[1].kind, ItemKind::Comment);
    assert!(!sc.cut);
}

#[test]
fn multibyte_utf8_splits_and_roundtrips() {
    for s in ["COMMENT ON TABLE \"t\" IS '한글 설명';", "/* 한글 */"] {
        let sc = scan(s);
        assert!(!sc.items.is_empty() && !sc.cut && !sc.unterminated);
        assert_eq!(texts(s).concat(), s);
    }
}

#[test]
fn begin_atomic_body_is_one_statement() {
    // pg_get_functiondef 의 SQL 표준 본문 (PG14+). 본문 안 `;`·CASE … END 에서 끊지 않는다
    let routine = "CREATE OR REPLACE FUNCTION s.f(a integer)\n RETURNS integer\n LANGUAGE sql\nBEGIN ATOMIC\n SELECT CASE WHEN (a > 0) THEN 1 ELSE 0 END AS c;\n SELECT (a + 1);\nEND;";
    let procedure = "CREATE OR REPLACE PROCEDURE s.p()\n LANGUAGE sql\nBEGIN ATOMIC\n INSERT INTO s.t VALUES (1);\nEND;";
    let sc = scan(&format!("{routine}\n{procedure}\nSELECT 1;"));
    let statements: Vec<&str> = sc.items.iter().map(|i| i.text.as_str()).collect();
    assert_eq!(statements, [routine, procedure, "SELECT 1;"]);
    assert!(!sc.cut && !sc.unterminated);
    // 함수 이름·인자·본문의 `begin` 단어는 BEGIN ATOMIC 이 아니다
    for sql in [
        "CREATE OR REPLACE FUNCTION s.begin(begin integer)\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT 1 $function$;",
        "CREATE OR REPLACE FUNCTION s.g()\n RETURNS integer\n LANGUAGE sql\nBEGIN ATOMIC\n SELECT begin FROM s.t;\nEND;",
    ] {
        let sc = scan(&format!("{sql}\nSELECT 1;"));
        assert_eq!(sc.items.len(), 2, "{sql}");
        assert_eq!(sc.items[0].text, sql);
    }
    // 함수가 아닌 문장의 BEGIN 은 세지 않는다
    assert_eq!(scan("BEGIN ATOMIC; SELECT 1;").items.len(), 2);
    // 닫히지 않은 BEGIN ATOMIC 은 끊긴 문장이다
    assert!(scan("CREATE OR REPLACE FUNCTION s.f()\n RETURNS integer\n LANGUAGE sql\nBEGIN ATOMIC\n SELECT 1;").cut);
}

/// PG·psql 의 `--` 주석은 `\r` 에서도 끝난다 (`non_newline [^\n\r]`)
#[test]
fn line_comment_ends_at_carriage_return() {
    let sc = scan("SELECT 1 -- x\r; SELECT 2;");
    assert_eq!(sc.items.len(), 2, "{:?}", sc.items);
    assert!(!sc.cut);
    let text = "-- a\rb";
    let kinds: Vec<(TokenKind, &str)> = (tokens(text).into_iter())
        .map(|t| (t.kind, &text[t.start..t.end]))
        .collect();
    assert_eq!(kinds[0], (TokenKind::Comment, "-- a"));
}

/// 최종 리뷰 A-C1: PG·psql 의 달러 인용 태그는 0x80 이상 바이트도 받는다 (`dolq_start [A-Za-z\200-\377_]`,
/// `dolq_cont [A-Za-z\200-\377_0-9]`). 태그 글자 집합이 좁으면 가드가 psql 과 다른 인용 경계로 문장을 센다
#[test]
fn non_ascii_dollar_tag_is_one_dollar_string() {
    for (text, tag) in [("$é$ ' ; $é$", "$é$"), ("$_한1$x$_한1$", "$_한1$")] {
        let kinds: Vec<(TokenKind, &str)> = (tokens(text).into_iter())
            .map(|t| (t.kind, &text[t.start..t.end]))
            .collect();
        assert_eq!(kinds, [(TokenKind::DollarString, text)], "{tag}");
    }
    let sc = scan("SELECT $é$ ' $é$; DROP TABLE s.t; -- '");
    assert_eq!(sc.items.len(), 3, "{:?}", sc.items);
    assert_eq!(sc.items[1].text, "DROP TABLE s.t;");
}

/// 8차: 문자열 뒤에 줄바꿈이 든 공백·주석과 `'` 가 오면 서버는 앞 문자열로 이어 읽는다(scan.l `quotecontinue` — 이은 조각도
/// 앞 조각의 상태라 E'…' 이면 `\'` 가 산다). psql 은 줄을 넘겨 잇지 않고(`case xqs`) 이 lexer 도 잇지 않는다. 흉내 내지 않고
/// 문자열 종류를 가리지 않고 거부한다. `\r` 도 줄바꿈이고, PG17+ 는 `\v` 도 공백이다
#[test]
fn string_continuation_is_unsafe() {
    for text in [
        "length(E'a'\n'\\'') references s.u /*')*/",
        "length(e'a'\n'b')",
        "'a'\n'b'",
        "E'a' --x\n'b'",
        "'a'\r'b'",
        "'a'\x0b\n'b'",
        "'a' /* c */\n'b'",
        "B'01'\n'1'",
        "U&'a'\n'b'",
    ] {
        assert!(has_unsafe_form(text), "{text:?}");
    }
    // 같은 줄의 두 문자열(서버도 잇지 않는다), 쉼표 뒤, 줄 뒤의 E'…'(새 문자열), 문자열 하나
    for text in ["'a' 'b'", "'a',\n'b'", "'a'\nE'b'", "E'a\\'b'\n", "'a'\n"] {
        assert!(!has_unsafe_form(text), "{text:?}");
    }
}

/// 8차: 숫자 상수에 바로(또는 `.` 하나 뒤에) 붙은 이름 글자는 PG 판마다 끊는 자리가 다르다 — 13·14 는 `1.e5references` 를 `1.e5`
/// 와 REFERENCES 로 읽고, 15+ 는 `1abc` 를 오류로, 16+ 는 `1_000`·`0x1F` 를 숫자 하나로 읽는다. lexer 는 숫자와 낱말로 나누므로
/// 거부한다. PG 와 lexer 가 같게 읽는 꼴(`1e5`, `1.5e-3`, `.5`, `1.` 뒤 공백, `$1.f`)은 된다
#[test]
fn number_glued_to_a_name_is_unsafe() {
    for text in [
        "1abc",
        "1.e5references",
        "1.E5check (false)",
        "1.e05primary key",
        "1_000",
        "0x1F",
        "0b101",
        "0o17",
        ".5e",
        "1e",
        "1.5abc",
        "$1abc",
        "1é",
    ] {
        assert!(has_unsafe_form(text), "{text}");
    }
    for text in [
        "1e5", "1.5e-3", ".5", "1. + 2", "1.", "x1", "t1.c2", "$1", "$1.f", "1::text", "(1)",
        "1,2", "'1abc'", "\"1abc\"", "1$$x$$",
    ] {
        assert!(!has_unsafe_form(text), "{text}");
    }
}

/// 9차: psql 은 괄호 깊이와 루틴 문장의 begin 셈(14+)이 0 일 때만 `;` 에서 끊는다. 남는 `;` 와 지나친 `)` 를 찾는다.
/// 인용·주석·달러 인용 안, 괄호 안, 루틴이 아닌 문장의 이름은 세지 않는다
#[test]
fn psql_keeps_statements_open() {
    let routine = |rest: &str| format!("CREATE OR REPLACE FUNCTION s.f() RETURNS integer {rest};");
    for text in [
        "SELECT (1;".to_owned(),
        "SELECT 1);".to_owned(),
        "SELECT (1));(".to_owned(),
        routine("LANGUAGE sql SET search_path TO begin AS $f$ SELECT 1 $f$"),
        "CREATE OR REPLACE FUNCTION s.begin() RETURNS integer LANGUAGE sql AS $f$ SELECT 1 $f$;"
            .to_owned(),
        "CREATE FUNCTION f() RETURNS integer LANGUAGE sql BEGIN ATOMIC SELECT 1; END;".to_owned(),
        "create procedure p() Begin ;".to_owned(),
        routine("SET a TO begin, case AS $f$ $f$ end"),
        "SET check_function_bodies = false;\nCREATE OR REPLACE PROCEDURE s.p() SET a TO begin;"
            .to_owned(),
    ] {
        assert!(psql_holds_open(&text), "{text}");
    }
    for text in [
        "SELECT (1), a[1:2], ']' AS \"(\";".to_owned(),
        "SELECT ')' /* ( */ -- (\n;".to_owned(),
        routine("LANGUAGE plpgsql AS $function$ BEGIN RETURN 1; END $function$"),
        routine("LANGUAGE sql AS 'BEGIN'"),
        routine("LANGUAGE sql RETURN CASE WHEN true THEN 1 END"),
        "CREATE OR REPLACE FUNCTION s.f(begin integer) RETURNS TABLE(case integer) LANGUAGE sql AS $$ $$;".to_owned(),
        "CREATE OR REPLACE FUNCTION s.\"begin\"() RETURNS integer LANGUAGE sql AS $$ $$;".to_owned(),
        "CREATE OR REPLACE FUNCTION s.f() RETURNS integer LANGUAGE sql SET a TO begin_x AS $$ $$;".to_owned(),
        "CREATE VIEW \"s\".\"v\" AS SELECT 1 AS begin;".to_owned(),
        "COMMENT ON FUNCTION s.begin() IS 'x';".to_owned(),
        "SET check_function_bodies = false;\nCREATE OR REPLACE FUNCTION s.f() SET a TO begin, x, end;".to_owned(),
    ] {
        assert!(!psql_holds_open(&text), "{text}");
    }
}
