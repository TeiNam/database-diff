//! 최종 리뷰 B-C1: 꾸민 원문의 조각 글(시퀀스 타입, 컬럼 타입·기본값·생성식)이 절·제약을 더하지 못한다
use super::*;

/// 최종 리뷰 B-C1 (4차): PG 시퀀스 타입은 smallint·integer·bigint 뿐이다. 그 밖의 `AS` 글(끼운 RESTART·OWNED BY 등)은 읽지 못한
/// 시퀀스(원문 그대로, ParseError)라 그 시퀀스의 DDL 이 모두 수동이 된다
#[test]
fn sequence_type_is_one_of_the_integer_types() {
    let sequence = |data_type: &str| {
        let sql = format!(
            "CREATE SEQUENCE \"s\".\"q\" AS {data_type} START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1;"
        );
        let body = format!("/* Extensions, Types, Sequences & Functions */\n{sql}\n\n");
        let parsed = parse_pg_dump(&dump(&body));
        (sql, parsed.model.sequences[0].clone(), codes(&parsed))
    };
    for data_type in [
        "integer RESTART WITH 1",
        "integer CYCLE OWNED BY \"s\".\"t\".\"b\"",
        "integer\tRESTART",
        "text",
    ] {
        let (sql, q, codes) = sequence(data_type);
        assert!(q.parse_error.is_some(), "{data_type:?}: {q:#?}");
        assert_eq!(q.raw_ddl.as_deref(), Some(sql.as_str()));
        let [(code, kind, name, _)] = codes.as_slice() else {
            panic!("{codes:?}")
        };
        assert_eq!(
            (*code, *kind, name.as_str()),
            (
                ParseWarningCode::ParseError,
                ParseWarningKind::Sequence,
                "q"
            )
        );
    }
    for data_type in ["smallint", "integer", "bigint"] {
        let (_, q, codes) = sequence(data_type);
        assert!(codes.is_empty(), "{codes:?}");
        assert_eq!(q.data_type.as_deref(), Some(data_type));
    }
}

/// 최종 리뷰 B-C1 (5차): 컬럼 줄의 타입·기본값·생성식 글과 Foreign Keys 섹션의 미룬 기본값 글은 괄호·인용 밖에서 제약·절 낱말,
/// `,`, 맞지 않는 괄호를 쓸 수 없다 — 꾸민 원문이 ADD COLUMN·CREATE TABLE 에 제약을 더한다. 그런 테이블은 읽지 못한
/// 테이블(ParseError)이라 그 DDL 이 모두 수동이다
#[test]
fn column_fragments_cannot_add_clauses() {
    let table = |line: &str, foreign_keys: &str| {
        let body = format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    {line}\n);\n\n\n{foreign_keys}"
        );
        parse_pg_dump(&dump(&body))
    };
    let foreign_keys = |sql: &str| format!("/* Foreign Keys */\n{sql}\n\n");
    let assert_unread = |parsed: &PgParsedDump, case: &str| {
        assert!(parsed.model.tables[0].parse_error.is_some(), "{case}");
        let t = (ParseWarningCode::ParseError, ParseWarningKind::Table, "t");
        let codes = codes(parsed);
        assert!(
            (codes.iter()).any(|(code, kind, name, _)| (*code, *kind, name.as_str()) == t),
            "{case}: {codes:?}"
        );
    };
    for line in [
        // 타입 글: td-export 의 절 낱말은 대문자라 소문자 절은 타입 글에 남는다
        "\"c\" integer references s.u on delete cascade",
        "\"c\" integer check (false)",
        "\"c\" integer default 1",
        "\"c\" integer not null",
        "\"c\" integer null",
        "\"c\" integer constraint k unique",
        "\"c\" integer primary key",
        "\"c\" integer unique",
        "\"c\" integer exclude",
        "\"c\" integer generated always as identity",
        "\"c\" text collate \"C\"",
        "\"c\" integer using null",
        "\"c\" integer on delete cascade",
        "\"c\" integer cascade",
        // 기본값 글: 컬럼 줄 끝까지다
        "\"c\" integer DEFAULT 1 REFERENCES s.u ON DELETE CASCADE",
        "\"c\" integer DEFAULT 1 references s.u",
        "\"c\" integer DEFAULT 1 CHECK (false)",
        "\"c\" integer DEFAULT 1 CONSTRAINT \"k\" UNIQUE",
        "\"c\" integer DEFAULT 1 PRIMARY KEY",
        // `DEFAULT 1 GENERATED …` 는 PG 오류다(기본값과 identity·생성식은 함께 쓸 수 없다) — 6차부터 GENERATED 는 보지 않는다
        // 6차: 숫자 뒤 `.` 은 숫자 상수(`1.`)의 끝이라 그 뒤 낱말은 이름이 아니다
        "\"c\" integer DEFAULT 1. references s.u on delete cascade",
        "\"c\" integer DEFAULT 1.check (false)",
        "\"c\" integer DEFAULT 1./**/unique",
        "\"c\" integer DEFAULT 1. primary key",
        "\"c\" integer DEFAULT .5 check (true)",
        "\"c\" integer DEFAULT 1e5 references s.u",
        // 7차: 예약어는 `.` 뒤·숫자 뒤에서도 낱말이다 (PG16+ 는 밑줄 숫자 `1_0.` 을 숫자 상수 하나로 읽는다)
        "\"c\" integer DEFAULT 1_0. references s.u on delete cascade",
        "\"c\" integer DEFAULT 0_1. primary key",
        "\"c\" integer DEFAULT -1_0. check (true)",
        "\"c\" integer DEFAULT 1_0./**/unique",
        "\"c\" integer DEFAULT 1_0.--x\n    references s.u",
        "\"c\" integer DEFAULT 1. references s.u",
        "\"c\" integer DEFAULT s.references",
        "\"c\" s.check",
        // 생성식 글: 괄호 안 글의 맨 위
        "\"c\" integer GENERATED ALWAYS AS (a REFERENCES s.u) STORED",
        "\"c\" integer GENERATED ALWAYS AS (a check (false)) STORED",
        "\"c\" integer GENERATED ALWAYS AS (a, b) STORED",
        "\"c\" integer GENERATED ALWAYS AS (1. check (false)) STORED",
        "\"c\" integer GENERATED ALWAYS AS (1_0. check (false)) STORED",
    ] {
        assert_unread(&table(line, ""), line);
    }
    for sql in [
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1. references s.u on delete cascade;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1_0. references s.u on delete cascade;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT s.references;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1 REFERENCES s.u ON DELETE CASCADE;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1 UNIQUE;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1, DROP COLUMN \"a\";",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT (1;",
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1);",
        // 7차: 괄호는 종류까지 짝이 맞아야 한다 (psql 은 `(`·`)` 만 세어 문장을 나눈다)
        "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT (1];",
    ] {
        assert_unread(&table("\"b\" integer", &foreign_keys(sql)), sql);
    }
    // 원문 경로로는 컬럼 항목·생성식 괄호가 늘 짝이 맞고 항목 사이 `,` 에서 나뉘므로, 그 검사는 글로 직접 본다
    for text in [
        "integer, \"x\" integer",
        "integer)",
        "numeric(10",
        "a) STORED, \"x\" integer",
        "(1]",
        "([1)]",
    ] {
        assert!(
            relation::adds_clause(text, &relation::TYPE_CLAUSES),
            "{text}"
        );
        assert!(
            relation::adds_clause(text, &relation::EXPR_CLAUSES),
            "{text}"
        );
    }
    // 7차: 예약어(CHECK 등)는 `.` 뒤에서도 낱말이다 — td-export(quote_identifier)는 이름으로 쓴 예약어를 늘 인용한다
    for text in [
        "s.check",
        "\"s\" . check",
        "(x).check",
        "x[1].check",
        "1.check",
        "1. check",
        "1./**/check",
        "'a'.check",
        "1_0. check",
        "1_0./**/check",
    ] {
        assert!(
            relation::adds_clause(text, &relation::EXPR_CLAUSES),
            "{text}"
        );
    }
    // unreserved 낱말(EXCLUDE·GENERATED·CASCADE)은 한정 이름의 `.` 뒤에서 이름이다 — `.` 앞이 이름이나 `)`·`]` 일 때만이다
    for (text, adds) in [
        ("s.exclude", false),
        ("\"s\" . cascade", false),
        ("(x).generated", false),
        ("x[1].exclude", false),
        ("s.\"check\"", false),
        ("1.exclude", true),
        ("1./**/cascade", true),
        ("'a'.cascade", true),
    ] {
        assert_eq!(
            relation::adds_clause(text, &relation::TYPE_CLAUSES),
            adds,
            "{text}"
        );
    }
}

/// 최종 리뷰 B-C1 (5차) 음성 대조: format_type 의 정상 타입 글과 pg_get_expr 의 정상 기본값·생성식 글은 그대로 읽힌다
#[test]
fn legitimate_column_fragments_stay_readable() {
    let table = |line: &str, foreign_keys: &str| {
        let body = format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    {line}\n);\n\n\n{foreign_keys}"
        );
        parse_pg_dump(&dump(&body))
    };
    for (data_type, default) in [
        ("character varying(20)", None),
        ("numeric(10,2)", None),
        ("timestamp(3) with time zone", None),
        ("time without time zone", None),
        ("interval day to second(3)", None),
        ("interval year to month", None),
        ("integer[]", None),
        ("\"s\".\"my type\"", None),
        ("bit varying(5)", None),
        ("double precision", None),
        ("public.geometry(Point,4326)", None),
        // 한정 이름의 `.` 뒤 낱말은 이름이다 (인용하지 않는 비예약어)
        ("s.cascade", None),
        ("bigint", Some("nextval('s.q'::regclass)")),
        ("integer", Some("NULL::integer")),
        ("integer[]", Some("ARRAY[1, 2]")),
        ("jsonb", Some("'{}'::jsonb")),
        ("boolean", Some("NOT false")),
        ("timestamp with time zone", Some("CURRENT_TIMESTAMP")),
        ("text", Some("('a'::text || 'b'::text)")),
        ("text", Some("'a'::text COLLATE \"C\"")),
        ("text", Some("'references, check'::text")),
        // 6차: 비예약어 EXCLUDE·GENERATED 는 한정 이름 뒤나 기본값에 인용 없이 온다
        ("s.exclude", Some("s.exclude()")),
        ("s.generated", Some("s.generated()")),
        // 7차: 이름으로 쓴 예약어는 인용되어 온다
        ("\"s\".\"unique\"", Some("s.\"check\"()")),
    ] {
        let line = match default {
            Some(d) => format!("\"c\" {data_type} DEFAULT {d}"),
            None => format!("\"c\" {data_type}"),
        };
        let parsed = table(&line, "");
        assert!(parsed.warnings.is_empty(), "{line}: {:?}", codes(&parsed));
        let c = &parsed.model.tables[0].columns[1];
        assert_eq!(
            (c.r#type.as_str(), c.default.as_deref()),
            (data_type, default)
        );
    }
    // 6차: pg_get_expr 는 비예약어 컬럼 이름 generated·exclude 를 인용 없이 낸다 (CASE 는 여러 줄이다)
    for line in [
        "\"c\" integer GENERATED ALWAYS AS (((a + 1) * 2)) STORED",
        "\"generated\" boolean,\n    \"g\" boolean GENERATED ALWAYS AS (generated) STORED",
        "\"exclude\" boolean,\n    \"g\" integer GENERATED ALWAYS AS (CASE\n    WHEN exclude THEN 1\n    ELSE 0\nEND) STORED",
    ] {
        let parsed = table(line, "");
        assert!(parsed.warnings.is_empty(), "{line}: {:?}", codes(&parsed));
    }
    let deferred = "/* Foreign Keys */\nALTER TABLE \"s\".\"t\" ALTER COLUMN \"c\" SET DEFAULT nextval('s.q'::regclass);\n\n";
    let parsed = table("\"c\" bigint", deferred);
    assert!(parsed.warnings.is_empty(), "{:?}", codes(&parsed));
    let c = &parsed.model.tables[0].columns[1];
    assert_eq!(c.default.as_deref(), Some("nextval('s.q'::regclass)"));
}

/// 최종 리뷰 B-C1 (6차): 하위 파티션 경계 글은 `DEFAULT`·`FOR VALUES IN (…)`·`FOR VALUES FROM (…) TO (…)`·`FOR VALUES WITH (…)`
/// 꼴만 받는다(대소문자·공백은 가리지 않고 괄호 짝이 맞아야 한다). 경계 앞의 컬럼·제약 목록 `(…)` 이나 경계 뒤에 붙은 절이
/// 있으면 부모 테이블을 읽지 못한 것(ParseError)으로 둔다. td-export 는 경계 뒤에 ` PARTITION BY …`·` SERVER …` 만 낸다
#[test]
fn partition_bounds_are_for_values_or_default() {
    let parent = "CREATE TABLE \"s\".\"ev\" (\n    \"id\" integer NOT NULL,\n    \"ts\" date NOT NULL\n) PARTITION BY RANGE (ts);";
    let parse = |child: &str| parse_pg_dump(&dump(&block("ev", &[parent, child])));
    let child =
        |tail: &str| format!("CREATE TABLE \"s\".\"ev_2\" PARTITION OF \"s\".\"ev\" {tail};");
    let range = "FOR VALUES FROM ('2026-02-01') TO ('2026-03-01')";
    let crafted = [
        child(&format!(
            "(\"id\" WITH OPTIONS REFERENCES s.u ON DELETE CASCADE, CONSTRAINT \"x\" CHECK (false)) {range}"
        )),
        format!(
            "CREATE FOREIGN TABLE \"s\".\"ev_f\" PARTITION OF \"s\".\"ev\" (\"id\" WITH OPTIONS REFERENCES s.u) {range} SERVER \"rs\";"
        ),
        child(&format!("{range} (\"id\" WITH OPTIONS REFERENCES s.u)")),
        child(&format!("{range}, CONSTRAINT \"x\" CHECK (false)")),
        child(&format!("{range} WITH (fillfactor = 10)")),
        child(&format!("{range} partition by range (id)")),
        child("DEFAULT TABLESPACE pg_default"),
        child("FOR VALUES FROM (('2026-02-01') TO ('2026-03-01')"),
        child("FOR VALUES FROM ('2026-02-01')) TO ('2026-03-01')"),
        child("FOR VALUES IN ('a') TO ('b')"),
        child("FOR VALUES"),
        child("VALUES IN (1)"),
        // 7차: 괄호는 종류까지 짝이 맞아야 한다 (psql 은 `(`·`)` 만 세어 문장을 나눈다)
        child("FOR VALUES IN (2]"),
        child("FOR VALUES IN (2 [) , CONSTRAINT \"x\" CHECK (false) ]"),
    ];
    for statement in crafted {
        let parsed = parse(&statement);
        assert!(parsed.model.tables[0].parse_error.is_some(), "{statement}");
        let codes: Vec<_> = (codes(&parsed).into_iter())
            .map(|(code, kind, name, _)| (code, kind, name))
            .collect();
        let ev = (ParseWarningCode::ParseError, ParseWarningKind::Table);
        assert_eq!(codes, [(ev.0, ev.1, "ev".to_owned())], "{statement}");
    }
    for (tail, bound) in [
        (
            "FOR VALUES FROM (MINVALUE, MINVALUE) TO ('2026-01-01', MAXVALUE)",
            "FOR VALUES FROM (MINVALUE, MINVALUE) TO ('2026-01-01', MAXVALUE)",
        ),
        ("FOR VALUES IN ('a', NULL)", "FOR VALUES IN ('a', NULL)"),
        (
            "FOR VALUES WITH (modulus 4, remainder 0)",
            "FOR VALUES WITH (modulus 4, remainder 0)",
        ),
        ("DEFAULT", "DEFAULT"),
        (
            "for values from ('2026-01-01') to ('2026-02-01')",
            "for values from ('2026-01-01') to ('2026-02-01')",
        ),
        ("FOR  VALUES\tIN ( 1 )", "FOR  VALUES\tIN ( 1 )"),
        (
            "FOR VALUES IN ('x') PARTITION BY LIST (id)",
            "FOR VALUES IN ('x')",
        ),
    ] {
        let parsed = parse(&child(tail));
        assert!(parsed.warnings.is_empty(), "{tail}: {:?}", codes(&parsed));
        assert_eq!(parsed.model.tables[0].partitions[0].bound, bound);
    }
}

/// 최종 리뷰 B-C1 (6차) 조각 목록: 꼴을 좁힌 칸(COLLATE 이름, identity 절, 외부 테이블·컬럼 OPTIONS 괄호, 뷰 WITH 괄호)은 제자리
/// 밖에 글이 붙으면 그 객체를 읽지 못한 것(ParseError)으로 둔다. 루틴 DROP 의 인자는 이름 뒤 괄호 하나에서만 읽는다
#[test]
fn narrowed_fragments_cannot_leave_their_place() {
    let t = |line: &str| {
        let sql = format!("CREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    {line}\n);");
        block("t", &[&sql])
    };
    let f = |tail: &str, statements: &str| {
        let sql = format!(
            "CREATE FOREIGN TABLE \"s\".\"f\" (\n    \"c\" integer\n) SERVER \"rs\" {tail};"
        );
        block("f", &[&sql, statements])
    };
    let column_options = |extra: &str| {
        format!(
            "ALTER FOREIGN TABLE \"s\".\"f\" ALTER COLUMN \"c\" OPTIONS (\"column_name\" 'c'){extra};"
        )
    };
    let view = |extra: &str| {
        let sql =
            format!("CREATE VIEW \"s\".\"v\" WITH (security_barrier=true){extra} AS\n SELECT 1;");
        block("v", &[&sql])
    };
    let options = "OPTIONS (\"table_name\" 'f')";
    let table = ParseWarningKind::Table;
    // (제자리 밖 글을 붙인 원문, 붙이기 전 원문, 읽지 못하는 객체)
    let cases = [
        (
            t("\"c\" text COLLATE \"C\" REFERENCES s.u"),
            t("\"c\" text COLLATE \"C\""),
            (table, "t"),
        ),
        (
            t("\"c\" bigint GENERATED ALWAYS AS IDENTITY REFERENCES s.u"),
            t("\"c\" bigint GENERATED ALWAYS AS IDENTITY"),
            (table, "t"),
        ),
        (
            f(&format!("{options} WITH (fillfactor = 10)"), ""),
            f(options, ""),
            (table, "f"),
        ),
        (
            f(options, &column_options(", DROP COLUMN \"c\"")),
            f(options, &column_options("")),
            (table, "f"),
        ),
        (
            view(" TABLESPACE pg_default"),
            view(""),
            (ParseWarningKind::View, "v"),
        ),
    ];
    for (crafted, legitimate, (kind, name)) in cases {
        let parsed = parse_pg_dump(&dump(&legitimate));
        assert!(
            parsed.warnings.is_empty(),
            "{legitimate}: {:?}",
            codes(&parsed)
        );
        let codes: Vec<_> = (codes(&parse_pg_dump(&dump(&crafted))).into_iter())
            .map(|(code, kind, name, _)| (code, kind, name))
            .collect();
        assert_eq!(
            codes,
            [(ParseWarningCode::ParseError, kind, name.to_owned())],
            "{crafted}"
        );
    }
    // 루틴 머리 `s.p(…)` 뒤의 글은 인자가 아니다 — DROP 은 `"s"."p"(integer)` 만 쓴다 (본문 전체는 TARGET 정의다)
    let procedure = "CREATE OR REPLACE PROCEDURE s.p(a integer), s.q(b integer)\n LANGUAGE sql\nAS $procedure$ SELECT 1 $procedure$;";
    let parsed = parse_pg_dump(&dump(&format!(
        "/* Extensions, Types, Sequences & Functions */\n{procedure}\n\n"
    )));
    assert_eq!(names(&parsed.model.routines, |r| &r.name), ["p(integer)"]);
}
