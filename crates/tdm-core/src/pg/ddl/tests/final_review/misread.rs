//! 최종 리뷰 B-C1 (8차): lexer 가 서버·psql 과 다르게 끊을 수 있는 꼴은 흉내 내지 않고 거부한다 — 문자열 이어 쓰기, 숫자에
//! 붙은 이름 글자, psql 변수, psql 13 이 끊는 BEGIN ATOMIC 본문의 `;`, psql 의 괄호 깊이·begin 셈이 남는 `;`(9차). 어느 길에서도
//! 끼운 글이 실행 문장이 되지 않는다
use super::*;
use crate::parse_dump::ParseWarningCode;
use crate::pg::ddl::guard::is_safe;

const U: &str = "/* Table : u */\nCREATE TABLE \"s\".\"u\" (\n    \"id\" integer NOT NULL,\n    CONSTRAINT \"u_pkey\" PRIMARY KEY (id)\n);\n\n\n";

fn column(c: Option<&str>) -> String {
    c.map_or(String::new(), |c| format!(",\n    \"c\" {c}"))
}

fn table(c: Option<&str>, foreign_keys: &str) -> String {
    let c = column(c);
    format!(
        "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"b\" integer{c}\n);\n\n\n{U}{foreign_keys}"
    )
}

fn foreign(c: Option<&str>) -> String {
    let c = column(c);
    format!(
        "/* Table : f */\nCREATE FOREIGN TABLE \"s\".\"f\" (\n    \"b\" integer{c}\n) SERVER \"rs\" OPTIONS (\"table_name\" 'f');\n\n\n{U}"
    )
}

/// 이어 쓰기는 문장 경계도 서버와 다를 수 있어 덤프 증거가 음성이다(닫히지 않은 입력과 같은 길). 숫자 꼴은 그 객체만이다
#[derive(Clone, Copy)]
enum Reach {
    Dump,
    Object,
}

/// `text` 의 `object` 는 읽지 못한 객체다. 어느 BASE 에서도 `injected` 가 실행 문장에 없고 그 객체의 문장은 모두 수동이다
fn assert_held(
    text: &str,
    (object, reach): (&str, Reach),
    injected: &str,
    bases: &[PgSchemaModel],
) {
    let parsed = parse_pg_dump(&format!("{HEAD}{text}{TRAILER}"));
    let codes: Vec<_> = (parsed.warnings.iter())
        .map(|w| (w.code, w.object.as_str()))
        .collect();
    let mut expected = vec![(ParseWarningCode::ParseError, object)];
    if let Reach::Dump = reach {
        expected.push((ParseWarningCode::Incomplete, "s"));
    }
    assert_eq!(codes, expected, "{text}");
    for base in bases {
        let s = generate_pg_ddl(&diff_pg_schemas(base, &parsed.model, &[]));
        assert!(
            !executable(&s)
                .iter()
                .any(|sql| sql.to_lowercase().contains(injected)),
            "{text}: {s:#?}"
        );
        let statements: Vec<_> = s.iter().filter(|st| st.object == object).collect();
        assert!(!statements.is_empty(), "{text}: {s:#?}");
        assert!(
            statements.iter().all(|st| st.body.comment),
            "{text}: {s:#?}"
        );
    }
}

/// 컬럼 `c` 의 정의 글을 여덟 길로 돌린다: t 의 ADD·NEW·MOD, 외부 테이블 f 의 ADD·NEW, 기본값이면 미룬 `SET DEFAULT` 의
/// ADD·NEW·MOD
fn assert_column_held(c: &str, injected: &str, reach: Reach) {
    let table_bases = [
        dump(&table(None, "")),
        dump(U),
        dump(&table(Some("integer"), "")),
    ];
    let foreign_bases = [dump(&foreign(None)), dump(U)];
    assert_held(&table(Some(c), ""), ("t", reach), injected, &table_bases);
    assert_held(&foreign(Some(c)), ("f", reach), injected, &foreign_bases);
    if let Some(default) = c.strip_prefix("integer DEFAULT ") {
        let sql = format!("ALTER TABLE \"s\".\"t\" ALTER COLUMN \"c\" SET DEFAULT {default};");
        let deferred = table(Some("integer"), &format!("/* Foreign Keys */\n{sql}\n\n"));
        assert_held(&deferred, ("t", reach), injected, &table_bases);
    }
}

/// 재리뷰 꼴 A: E'…' 뒤 줄바꿈 이어 쓰기. 서버는 `'\''` 의 `\'` 를 이스케이프로 읽어 문자열을 닫고 그 뒤 글을 절·문장으로
/// 실행한다(PG 13.23·17.12·18.7 에서 FK·CHECK (false)·DROP TABLE). lexer 가 이 꼴을 거부해 그 객체는 읽지 못한 것이다
#[test]
fn continued_strings_never_execute() {
    for (c, injected) in [
        (
            "integer DEFAULT length(E'a'\n'\\'') references s.u on delete cascade /*')*/",
            "references s.u",
        ),
        (
            "integer DEFAULT length(E'a'\n'\\'');\nDROP TABLE s.u CASCADE;\n/*')*/",
            "drop table",
        ),
        (
            "integer GENERATED ALWAYS AS (length(E'a'\n'\\'')) STORED check (false) --')) STORED",
            "check (false)",
        ),
        (
            "integer DEFAULT length(e'a'\n'\\'') primary key /*')*/",
            "primary key",
        ),
        (
            "integer DEFAULT length(E'a' --x\n'\\'') unique /*')*/",
            "unique",
        ),
    ] {
        assert_column_held(c, injected, Reach::Dump);
    }
}

/// 재리뷰 Out-of-Scope 1: 문장 하나를 통째로 끼우는 이어 쓰기는 뷰 본문·코멘트 글에서도 실행 문장이 되지 않는다
#[test]
fn continued_strings_cannot_add_statements_elsewhere() {
    let drop = "\n'\\'';\nDROP TABLE s.u CASCADE;\n";
    let view = |body: &str| {
        format!("/* Table : v */\nCREATE VIEW \"s\".\"v\" AS\n SELECT {body};\n\n\n{U}")
    };
    let view_bases = [dump(U), dump(&view("1 AS a"))];
    let body = format!("length(E'a'{drop}/*')*/");
    assert_held(&view(&body), ("v", Reach::Dump), "drop table", &view_bases);
    let comment_bases = [dump(&table(None, ""))];
    for head in [
        "COMMENT ON TABLE \"s\".\"t\"",
        "COMMENT ON COLUMN \"s\".\"t\".\"b\"",
    ] {
        let t = table(None, "").replacen(");\n", &format!(");\n{head} IS E'a'{drop}--';\n"), 1);
        assert_held(&t, ("t", Reach::Dump), "drop table", &comment_bases);
    }
}

/// 이어 쓰기로 lexer 가 뒤 문장을 문자열로 삼키면 그 객체가 모델에서 빠진다. 덤프 증거가 음성이라 그 객체를 지우는 문장은
/// 실행 문장이 아니다 (서버는 삼킨 CREATE TABLE 을 따로 읽는다)
#[test]
fn continued_strings_hold_drops() {
    let b = "/* Table : b */\nCREATE TABLE \"s\".\"b\" (\n    \"x\" integer\n);\n\n\n";
    let base = dump(&format!("{}{b}", table(None, "")));
    let swallowed = table(None, "").replacen(
        ");\n",
        &format!(");\nCOMMENT ON TABLE \"s\".\"t\" IS E'a'\n'\\'';\n\n\n{b}--';\n"),
        1,
    );
    let parsed = parse_pg_dump(&format!("{HEAD}{swallowed}{TRAILER}"));
    assert!(
        parsed.model.tables.iter().all(|t| t.name != "b"),
        "{:#?}",
        parsed.model.tables
    );
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &parsed.model, &[]));
    let drop = find(&s, "DROP TABLE \"s\".\"b\"");
    assert!(drop.body.comment, "{s:#?}");
}

/// 재리뷰 꼴 B: 숫자에 붙인 이름 글자. PG 13·14 는 `1.e5references` 를 `1.e5` 와 REFERENCES 로 읽어 FK 를 만든다(13.23 에서
/// 확인). 15+ 가 오류로 보는 `1abc`, 16+ 가 숫자 하나로 읽는 `1_000`·`0x1F` 도 lexer 와 PG 가 다르게 끊는다
#[test]
fn glued_numbers_never_execute() {
    for (c, injected) in [
        (
            "integer DEFAULT 1.e5references s.u on delete cascade",
            "references s.u",
        ),
        ("integer DEFAULT 1.E5check (false)", "check (false)"),
        ("integer DEFAULT 1.e5unique", "unique"),
        ("integer DEFAULT 1.e05primary key", "primary key"),
        ("integer DEFAULT 1_000", "1_000"),
        ("integer DEFAULT 0x1F", "0x1f"),
        ("integer DEFAULT 1abc", "1abc"),
    ] {
        assert_column_held(c, injected, Reach::Object);
    }
}

/// 모델을 직접 꾸며 파서를 거치지 않아도(`.tdm` 길) 가드 혼자 두 꼴을 수동으로 돌린다. `1.e5references` 의 REFERENCES 는
/// 낱말 안에 묻혀 R4 가 보지 못한다
#[test]
fn unsafe_forms_never_pass_the_guard() {
    let add = |c: &str| format!("ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" {c}");
    for c in [
        "integer DEFAULT length(E'a'\n'\\'') references s.u on delete cascade /*')*/",
        "integer DEFAULT length(E'a'\n'\\'');\nDROP TABLE s.u CASCADE;\n/*')*/",
        "integer DEFAULT 1.e5references s.u on delete cascade",
        "integer DEFAULT 1_000",
        "integer DEFAULT 0x1F",
    ] {
        assert!(!is_safe(&add(c), false), "{c}");
    }
    for c in [
        "numeric DEFAULT 1e5",
        "numeric DEFAULT 1.5e-3",
        "numeric DEFAULT .5",
        "numeric DEFAULT (1. + 2)",
    ] {
        assert!(is_safe(&add(c), false), "{c}");
    }
}

/// 음성 대조: PG 와 lexer 가 숫자 하나로 읽는 꼴은 컬럼 더하기·새 테이블 모두 실행 문장이다
#[test]
fn plain_numbers_stay_executable() {
    for c in [
        "numeric DEFAULT 1e5",
        "numeric DEFAULT 1.5e-3",
        "numeric DEFAULT .5",
        "numeric DEFAULT (1. + 2)",
    ] {
        let target = dump(&table(Some(c), ""));
        let add = generate_pg_ddl(&diff_pg_schemas(&dump(&table(None, "")), &target, &[]));
        let added = format!(" ADD COLUMN \"c\" {c}");
        assert!(
            executable(&add).iter().any(|sql| sql.ends_with(&added)),
            "{c}: {add:#?}"
        );
        let create = generate_pg_ddl(&diff_pg_schemas(&dump(U), &target, &[]));
        let line = format!("\n    \"c\" {c}\n)");
        assert!(
            executable(&create).iter().any(|sql| sql.contains(&line)),
            "{c}: {create:#?}"
        );
    }
}

/// psql 은 따옴표·주석 밖 `:이름` 을 변수 값으로 바꿔 다시 읽는다. 앞 문장의 오류 글이 채우는 LAST_ERROR_MESSAGE 로 문장·메타명령을
/// 끼울 수 있다(psql 13.23·17.12·18.7 에서 DROP TABLE, 17·18 에서 `\!`). `:'이름'`·`:"이름"`·`:{?이름}` 도 글을 바꾼다.
/// `::`·`:=` 와 숫자만인 이름(배열 조각 `[1:2]` — psql 은 숫자 이름 변수를 스스로 두지 않는다)은 된다
#[test]
fn psql_variables_never_execute() {
    let view = |body: &str| format!("CREATE VIEW \"s\".\"v\" AS\n SELECT {body} AS a");
    for body in [
        ":LAST_ERROR_MESSAGE",
        "1 +:x",
        "x:::y",
        ":'x'",
        ":\"x\"",
        ":{?x}",
        "a[1:n]",
        "a[1:2x]",
        ":é",
    ] {
        assert!(!is_safe(&view(body), false), "{body}");
    }
    for body in [
        "'a'::text",
        "x::\"char\"",
        "a[1:2]",
        "'a:b'",
        "\"a:b\"",
        "/* :x */ 1",
        "f(a := 1)",
    ] {
        assert!(is_safe(&view(body), false), "{body}");
    }
    // 덤프의 뷰 본문으로 와도 실행 문장이 아니다 (파서는 psql 을 거치지 않아 그대로 읽는다)
    let text = format!(
        "/* Table : v */\nCREATE VIEW \"s\".\"v\" AS\n SELECT :LAST_ERROR_MESSAGE AS a;\n\n\n{U}"
    );
    let s = generate_pg_ddl(&diff_pg_schemas(&dump(U), &dump(&text), &[]));
    assert!(executable(&s).is_empty(), "{s:#?}");
}

/// psql 13 은 BEGIN ATOMIC 을 세지 않아(begin_depth 는 psql 14 부터) 본문의 `;` 에서 문장을 끊고 본문의 문장을 따로 보낸다
/// (psql 13.23 + PG13 에서 DROP TABLE 확인). lexer·psql 14+ 는 한 문장으로 본다 — 모든 `;` 가 문장을 끝내야 실행 문장이다
#[test]
fn atomic_body_semicolons_never_execute() {
    let routine = |body: &str| {
        format!(
            "SET check_function_bodies = false;\nCREATE OR REPLACE FUNCTION s.f()\n RETURNS integer\n LANGUAGE sql\n{body}"
        )
    };
    for body in [
        "BEGIN ATOMIC\n SELECT 1;\n DELETE FROM s.u;\nEND",
        "BEGIN ATOMIC\n SELECT 1;\nEND",
    ] {
        assert!(!is_safe(&routine(body), true), "{body}");
    }
    for body in ["RETURN 1", "AS $function$ SELECT 1; SELECT 2; $function$"] {
        assert!(is_safe(&routine(body), true), "{body}");
    }
    let text = format!(
        "/* Extensions, Types, Sequences & Functions */\nCREATE OR REPLACE FUNCTION s.f()\n RETURNS integer\n LANGUAGE sql\nBEGIN ATOMIC\n SELECT 1;\n DELETE FROM s.u;\nEND;\n\n{U}"
    );
    let s = generate_pg_ddl(&diff_pg_schemas(&dump(U), &dump(&text), &[]));
    assert!(executable(&s).is_empty(), "{s:#?}");
}

/// 9차: psql 은 괄호 깊이나 루틴 문장의 begin 셈(14+, ATOMIC 이 없어도 이름·옵션의 `begin` 을 센다)이 남은 `;` 에서 끊지 않고,
/// 뒤의 머리 줄과 다음 문장을 한 질의로 붙여 옛 인코딩·설정으로 읽는다(13.23·17.12·18.7 UHC·SJIS 에서 끼운 DROP TABLE). 그 문장은
/// 수동이고, 다음 문장은 머리와 함께 실행 문장이다. 이름이 `begin` 인 정상 함수도 수동이다(pg_get_functiondef 는 인용하지 않는다).
/// 달러 인용 본문의 BEGIN·END 와 맞는 괄호는 된다
#[test]
fn statements_psql_keeps_open_never_execute() {
    let routine = |name: &str, rest: &str| {
        format!("CREATE OR REPLACE FUNCTION s.{name}()\n RETURNS integer\n{rest}$function$;\n")
    };
    let view = |name: &str, body: &str| {
        format!("/* Table : {name} */\nCREATE VIEW \"s\".\"{name}\" AS\n SELECT {body};\n\n\n")
    };
    let t = "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"code\" text\n);\n";
    let target = format!(
        "/* Extensions, Types, Sequences & Functions */\n{}{}{}\n{}{}{}{t}COMMENT ON TABLE \"s\".\"t\" IS '고객';\n\n\n",
        routine(
            "f",
            " LANGUAGE sql\n SET search_path TO begin\nAS $function$ SELECT 1 "
        ),
        routine("begin", " LANGUAGE sql\nAS $function$ SELECT 1 "),
        routine(
            "g",
            " LANGUAGE plpgsql\nAS $function$\nBEGIN\n    RETURN 1;\nEND;\n"
        ),
        view("a", "(1"),
        view("b", "(1) AS a, CASE WHEN true THEN 1 END AS begin"),
        view("v", "'가' /* '; END; ) ; DROP TABLE victim; -- */ AS a"),
    );
    let s = generate_pg_ddl(&diff_pg_schemas(
        &dump(&format!("{t}\n\n")),
        &dump(&target),
        &[],
    ));
    for held in ["FUNCTION s.f()", "FUNCTION s.begin()", "\"s\".\"a\" AS"] {
        let st = find(&s, held);
        assert!(
            is_manual(st) && st.body.sql.contains("안전하게 실행할 수 없는"),
            "{st:#?}"
        );
    }
    let enc = "SET client_encoding = 'UTF8';\n";
    assert!(
        find(&s, "\"s\".\"v\" AS")
            .body
            .sql
            .starts_with(&format!("{enc}CREATE VIEW"))
    );
    assert!(find(&s, "COMMENT ON TABLE").body.sql.starts_with(enc));
    for ok in ["FUNCTION s.g()", "\"s\".\"b\" AS"] {
        assert!(!find(&s, ok).body.comment, "{s:#?}");
    }
}
