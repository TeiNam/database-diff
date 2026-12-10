//! 최종 리뷰 수정의 시험: 글로 만든 덤프·조작한 모델로 끼운 문장, 충돌 매핑, 묶음, 알림, 타입 순서를 본다
use super::*;
use crate::parse_dump::ParseWarningCode;
use crate::pg::model::PgPartition;

/// 실행 문장(수동 확인이 아닌 것)의 SQL
fn executable(stmts: &[Statement]) -> Vec<&str> {
    (stmts.iter())
        .filter(|st| !st.body.comment)
        .map(|st| st.body.sql.as_str())
        .collect()
}

/// td-export 머리 (스키마 `s`)
const HEAD: &str = "/* Database : s */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\nSET search_path = '';\nSET check_function_bodies = false;\nCREATE SCHEMA IF NOT EXISTS \"s\";\n\n";
const TRAILER: &str = "/* PostgreSQL database dump complete */\n";

/// 머리 SET 다섯 줄 + 섹션들 + 끝 표시 (td-export 형식, complete)
fn dump(sections: &str) -> PgSchemaModel {
    unfinished_dump(&format!("{sections}{TRAILER}"))
}

/// 끝 표시가 없는 덤프 (증거 unknown)
fn unfinished_dump(sections: &str) -> PgSchemaModel {
    let parsed = parse_pg_dump(&format!("{HEAD}{sections}"));
    assert!(parsed.warnings.is_empty(), "{:#?}", parsed.warnings);
    parsed.model
}

/// 최종 리뷰 B-C1: PG `.tdm` 가져오기는 모델을 다시 파싱하지 않는다. 모델 글 칸(뷰 본문·컬럼 기본값·CHECK·타입 정의)에 끼운 여분의 문장은
/// 출력기가 그 객체에 내는 문장이 아니므로 그 객체의 문장 묶음 전체가 수동이다 — 어느 것도 실행 문장으로 `DROP TABLE` 을 내지 않는다
#[test]
fn injected_statements_in_model_text_never_execute() {
    let name = "view-change-recreates-dependents";
    let target = model(name, "target.sql");
    let views = (target.views.iter().cloned())
        .map(|v| match v.name.as_str() {
            "v1" => PgView {
                body: " SELECT 1 AS a;\nDROP TABLE s.t".to_owned(),
                ..v
            },
            _ => v,
        })
        .collect();
    let forged = PgSchemaModel { views, ..target };
    let stmts = generate_pg_ddl(&diff_pg_schemas(&model(name, "base.sql"), &forged, &[]));
    assert!(executable(&stmts).is_empty(), "{stmts:#?}");

    let base = dump("");
    let target = dump(
        "/* Extensions, Types, Sequences & Functions */\nCREATE TYPE \"s\".\"e\" AS ENUM ('a');\n\n/* Table : n */\nCREATE TABLE \"s\".\"n\" (\n    \"c\" integer DEFAULT 0\n);\nCOMMENT ON TABLE \"s\".\"n\" IS 'n';\n\n\n/* Table : k */\nCREATE TABLE \"s\".\"k\" (\n    \"c\" integer,\n    CONSTRAINT \"k_c_check\" CHECK ((c > 0))\n);\nCOMMENT ON TABLE \"s\".\"k\" IS 'k';\n\n\n",
    );
    let forge = |t: PgTable| match t.name.as_str() {
        "n" => {
            let columns = (t.columns.iter().cloned())
                .map(|c| PgColumn {
                    default: Some("0); DROP TABLE s.t; CREATE TABLE s.x (y int".to_owned()),
                    ..c
                })
                .collect();
            PgTable { columns, ..t }
        }
        _ => {
            let constraints = (t.constraints.iter().cloned())
                .map(|c| PgConstraint {
                    def: "CHECK ((c > 0)); DROP TABLE s.t; SELECT (1)".to_owned(),
                    ..c
                })
                .collect();
            PgTable { constraints, ..t }
        }
    };
    let types = (target.types.iter().cloned())
        .map(|t| PgType {
            def: format!("{}; DROP TABLE s.t", t.def),
            ..t
        })
        .collect();
    let forged = PgSchemaModel {
        tables: target.tables.iter().cloned().map(forge).collect(),
        types,
        ..target
    };
    let stmts = generate_pg_ddl(&diff_pg_schemas(&base, &forged, &[]));
    assert!(executable(&stmts).is_empty(), "{stmts:#?}");
    assert_eq!(stmts.len(), 5, "{stmts:#?}");
    // 끼운 문장이 든 문장은 안전 검사 사유, 같은 객체의 나머지는 묶음 사유다
    let reason = |sql: &str| {
        find(&stmts, sql)
            .body
            .sql
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    assert!(reason("DEFAULT 0); DROP TABLE").contains("안전하게 실행할 수 없는 글"));
    assert!(reason("COMMENT ON TABLE \"s\".\"n\"").contains("함께 실행해야 하는 묶음"));
}

/// 최종 리뷰 B-I1 (§8.4): 끝 표시가 있어도(complete) 이름 충돌·매핑 충돌로 무시된 컬럼 매핑의 테이블 문장은 수동이다 —
/// 사용자가 "a 는 b 로 갔다"고 한 값을 DROP COLUMN 이 지우지 않게 한다. 사유 글은 MySQL ddl_guard 와 같다
#[test]
fn ignored_rename_mapping_holds_its_table() {
    let stmts = statements("rename-conflict-holds-table");
    assert!(executable(&stmts).is_empty(), "{stmts:#?}");
    let t = find(&stmts, "ALTER TABLE \"s\".\"t\" DROP COLUMN \"a\"");
    assert!(t.evidence_hold.is_none(), "{t:#?}");
    assert!(
        (t.body.sql).starts_with(
            "-- [수동 확인 필요] t: 컬럼 rename 이름 충돌 — 값 대응을 확인해 직접 작성하세요"
        ),
        "{}",
        t.body.sql
    );
    assert_eq!(
        t.body.notes.as_deref(),
        Some(&["컬럼 rename a→b 이 다른 컬럼 이름과 겹쳐 적용하지 못했습니다".to_owned()][..])
    );
    for sql in ["DROP COLUMN \"c\"", "ADD COLUMN \"b\" integer"] {
        let u = find(&stmts, sql);
        assert!(
            (u.body.sql).starts_with("-- [수동 확인 필요] u: 컬럼 rename 매핑 충돌"),
            "{}",
            u.body.sql
        );
        assert_eq!(u.body.notes.as_ref().map(Vec::len), Some(2), "{u:#?}");
    }
}

/// 최종 리뷰 B-I2: 매핑으로 이름을 바꾼 인덱스의 정의(열·UNIQUE)가 다르면 4단계 RENAME 뒤 8단계에서 새 이름으로 지우고
/// TARGET 정의로 다시 만든다 (MySQL 과 같다). 지우기와 만들기는 한 묶음이다
#[test]
fn renamed_index_with_new_definition_is_recreated() {
    let s = statements("index-rename-redefined");
    assert!(position(&s, "RENAME TO \"ix_new\"") < position(&s, "DROP INDEX \"s\".\"ix_new\""));
    assert!(position(&s, "DROP INDEX \"s\".\"ix_new\"") < position(&s, "CREATE INDEX ix_new"));
    assert!(position(&s, "RENAME TO \"ux_b\"") < position(&s, "DROP INDEX \"s\".\"ux_b\""));
    assert!(position(&s, "DROP INDEX \"s\".\"ux_b\"") < position(&s, "CREATE UNIQUE INDEX ux_b"));
    assert!(executable(&s).len() == s.len(), "{s:#?}");
}

/// 최종 리뷰 B-M7: `'…'` 안에 `\` 가 든 실행 문장(정규식 CHECK 등)은 standard_conforming_strings = off 세션에서 문장 경계가 달라지므로
/// `SET standard_conforming_strings = on;` 머리를 붙여 실행 문장으로 둔다. 루틴 문장은 두 머리다. E'…'·달러 인용·주석 안의 `\` 는 머리가 없다
#[test]
fn backslash_in_standard_string_gets_scs_head() {
    let table = |check: &str| {
        format!("/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"code\" text{check}\n);\n\n\n")
    };
    let routine = |config: &str| {
        format!(
            "/* Extensions, Types, Sequences & Functions */\nCREATE OR REPLACE FUNCTION s.f()\n RETURNS text\n LANGUAGE sql\n{config}AS $function$ SELECT 'a\\b' $function$;\n\n"
        )
    };
    let base = dump(&format!("{}{}", routine(""), table("")));
    let target = dump(&format!(
        "{}{}",
        routine(" SET search_path TO 'a\\b'\n"),
        table(
            ",\n    CONSTRAINT \"t_code_check\" CHECK ((code ~ '^\\d+$'::text)),\n    CONSTRAINT \"t_e_check\" CHECK ((code <> E'\\\\x'::text))"
        )
    ));
    let stmts = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
    assert!(executable(&stmts).len() == stmts.len(), "{stmts:#?}");
    let check = find(&stmts, "t_code_check");
    assert_eq!(
        check.body.sql,
        "SET standard_conforming_strings = on;\nALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_code_check\" CHECK ((code ~ '^\\d+$'::text))"
    );
    assert!(
        find(&stmts, "t_e_check")
            .body
            .sql
            .starts_with("ALTER TABLE")
    );
    let f = find(&stmts, "CREATE OR REPLACE FUNCTION s.f()");
    assert!(
        f.body.sql.starts_with(
            "SET standard_conforming_strings = on;\nSET check_function_bodies = false;\nCREATE OR REPLACE FUNCTION"
        ),
        "{}",
        f.body.sql
    );
}

/// 최종 리뷰 B-M5b: 함수·프로시저를 지우고 다시 만들면 EXECUTE 권한이 처음 상태(PUBLIC 에 EXECUTE)로 돌아간다 — 뷰처럼 알린다
#[test]
fn routine_drop_and_create_warns_about_execute_privileges() {
    let s = statements("function-return-change-drops-first");
    let drop = find(&s, "DROP FUNCTION");
    let notes = drop.body.notes.clone().unwrap_or_default();
    assert!(
        notes.iter().any(|n| n.contains("EXECUTE 권한")),
        "{drop:#?}"
    );
}

fn renames(json: &str) -> Vec<RenameMapping> {
    serde_json::from_str(json).unwrap()
}

/// 최종 리뷰 B-M1: 4단계가 컬럼 이름을 먼저 바꾸므로 생성식을 다시 만드는 DROP COLUMN 은 TARGET 이름이다
#[test]
fn regenerated_column_drops_by_its_new_name() {
    let table = |name: &str, expr: &str| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    \"{name}\" integer GENERATED ALWAYS AS ({expr}) STORED\n);\n\n\n"
        ))
    };
    let mapping = renames(r#"[{"kind":"column","table":"t","from":"total","to":"sum"}]"#);
    let diff = diff_pg_schemas(
        &table("total", "(a * 2)"),
        &table("sum", "(a * 3)"),
        &mapping,
    );
    assert!(
        diff.ignored_renames.is_empty(),
        "{:?}",
        diff.ignored_renames
    );
    let s = generate_pg_ddl(&diff);
    let rename = position(&s, "RENAME COLUMN \"total\" TO \"sum\"");
    assert!(rename < position(&s, "DROP COLUMN \"sum\""), "{s:#?}");
    assert!(
        !(s.iter()).any(|st| st.body.sql.contains("DROP COLUMN \"total\"")),
        "{s:#?}"
    );
}

/// 최종 리뷰 B-M10a: 증거가 complete 가 아니라 이름이 다른 옛 PK·UNIQUE 의 DROP 이 수동이면 같은 테이블의 새 키 ADD 도 수동이다
/// (옛 PK 가 남은 채 새 PK 를 더하면 `multiple primary keys` 로 실패한다). complete 면 둘 다 실행 문장이다
#[test]
fn held_key_drop_holds_its_replacement() {
    let table = |key: &str| {
        format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer NOT NULL,\n    \"b\" integer NOT NULL,\n    {key}\n);\n\n\n"
        )
    };
    let pairs = [
        ("t_pkey", "PRIMARY KEY (a)", "t_pk", "PRIMARY KEY (a, b)"),
        ("uq_a", "UNIQUE (a)", "uq_ab", "UNIQUE (a, b)"),
    ];
    for (old, old_def, new, new_def) in pairs {
        let base = dump(&table(&format!("CONSTRAINT \"{old}\" {old_def}")));
        let key = table(&format!("CONSTRAINT \"{new}\" {new_def}"));
        let drop = format!("DROP CONSTRAINT \"{old}\"");
        let add = format!("ADD CONSTRAINT \"{new}\"");
        let held = generate_pg_ddl(&diff_pg_schemas(&base, &unfinished_dump(&key), &[]));
        for sql in [&drop, &add] {
            assert!(is_manual(find(&held, sql)), "{sql}: {held:#?}");
        }
        let complete = generate_pg_ddl(&diff_pg_schemas(&base, &dump(&key), &[]));
        assert_eq!(executable(&complete).len(), 2, "{complete:#?}");
    }
}

/// 최종 리뷰 B-M10b: 없어진 뷰의 DROP VIEW 가 수동이면 그 뷰가 읽는 테이블의 컬럼 타입 변경·컬럼 지우기도 수동이다
/// (뷰가 남아 있으면 PG 가 `used by a view or rule`·`other objects depend on it` 로 거부한다)
#[test]
fn held_view_drop_holds_column_changes_it_blocks() {
    let table =
        |columns: &str| format!("/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n{columns}\n);\n\n\n");
    let view = "/* Table : v */\nCREATE VIEW \"s\".\"v\" AS\n SELECT a,\n    b\n   FROM s.t;\n\n\n";
    let base = dump(&format!(
        "{}{view}",
        table("    \"a\" integer,\n    \"b\" integer")
    ));
    let retyped = table("    \"a\" bigint,\n    \"b\" integer");
    // 끝 표시가 없으면 DROP VIEW 가 증거 가드로 수동이다
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &unfinished_dump(&retyped), &[]));
    for sql in ["DROP VIEW \"s\".\"v\"", "TYPE bigint"] {
        assert!(is_manual(find(&s, sql)), "{sql}: {s:#?}");
    }
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &dump(&retyped), &[]));
    assert_eq!(executable(&s).len(), 2, "{s:#?}");
    // BASE 뷰를 다 읽지 못해 DROP VIEW 가 수동이면 complete 여도 DROP COLUMN 이 수동이다
    let unread = PgSchemaModel {
        views: (base.views.iter().cloned())
            .map(|v| PgView {
                parse_error: Some("x".to_owned()),
                raw_ddl: Some(format!("CREATE VIEW \"s\".\"v\" AS{};", v.body)),
                body: String::new(),
                ..v
            })
            .collect(),
        ..base.clone()
    };
    let narrowed = dump(&table("    \"a\" integer"));
    let s = generate_pg_ddl(&diff_pg_schemas(&unread, &narrowed, &[]));
    for sql in ["DROP VIEW \"s\".\"v\"", "DROP COLUMN \"b\""] {
        assert!(is_manual(find(&s, sql)), "{sql}: {s:#?}");
    }
}

/// 최종 리뷰 B-M11: relkind·partitionBy 수동 알림이 나온 테이블은 다른 문장(새 하위 파티션 등)도 수동이다
/// (일반 테이블에 `PARTITION OF` 를 하면 `is not partitioned` 로 실패한다)
#[test]
fn table_level_manual_change_holds_the_whole_table() {
    let table = "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" integer NOT NULL,\n    \"d\" date NOT NULL\n)";
    let base = dump(&format!("{table};\n\n\n"));
    let target = dump(&format!(
        "{table} PARTITION BY RANGE (d);\nCREATE TABLE \"s\".\"t_1\" PARTITION OF \"s\".\"t\" FOR VALUES FROM ('2026-01-01') TO ('2026-02-01');\nCREATE INDEX ix_t_d ON s.t USING btree (d);\n\n\n"
    ));
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
    assert!(executable(&s).is_empty(), "{s:#?}");
    for sql in ["PARTITION OF \"s\".\"t\"", "CREATE INDEX ix_t_d"] {
        assert!(is_manual(find(&s, sql)), "{sql}: {s:#?}");
    }
}

/// 최종 리뷰 B-M13: 생성 컬럼이 쓰는 컬럼의 타입 변경은 PG 가 `used by a generated column` 로 거부하므로 수동이다 (같은 타입 변경 묶음도)
#[test]
fn retype_of_column_used_by_generated_column_is_manual() {
    let table = |ty: &str| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" {ty} DEFAULT 0,\n    \"g\" bigint GENERATED ALWAYS AS ((a * 2)) STORED\n);\n\n\n"
        ))
    };
    let s = generate_pg_ddl(&diff_pg_schemas(&table("integer"), &table("bigint"), &[]));
    assert!(executable(&s).is_empty(), "{s:#?}");
    let st = find(&s, "TYPE bigint");
    assert!(st.body.sql.contains("생성 컬럼이 쓰는 컬럼이라"), "{st:#?}");
}

/// 최종 리뷰 B-M9: DEFAULT 없는 NOT NULL 컬럼 더하기(identity·생성 컬럼 아님)에는 행이 있는 테이블에서 실패한다는 알림을 단다
#[test]
fn not_null_column_without_default_warns() {
    let table = |extra: &str| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" integer NOT NULL{extra}\n);\n\n\n"
        ))
    };
    let target = table(concat!(
        ",\n    \"a\" integer NOT NULL",
        ",\n    \"b\" integer NOT NULL DEFAULT 0",
        ",\n    \"c\" bigint NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_c_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1)",
        ",\n    \"d\" integer NOT NULL GENERATED ALWAYS AS ((id * 2)) STORED",
        ",\n    \"e\" integer"
    ));
    let s = generate_pg_ddl(&diff_pg_schemas(&table(""), &target, &[]));
    let notes = |column: &str| {
        find(&s, &format!("ADD COLUMN \"{column}\""))
            .body
            .notes
            .clone()
    };
    let warned = notes("a").unwrap_or_default();
    assert!(
        warned.iter().any(|n| n.contains("행이 있는 테이블")),
        "{warned:?}"
    );
    for column in ["b", "c", "d", "e"] {
        assert_eq!(notes(column), None, "{column}");
    }
}

/// 최종 리뷰 B-M8: numeric scale·시간 정밀도가 줄면 값이 조용히 반올림된다는 알림을 단다. 늘리기와 길이 typmod 좁히기(대입 캐스트가
/// 오류로 멈춘다)에는 달지 않는다
#[test]
fn narrowing_scale_or_precision_warns_about_rounding() {
    let pairs = [
        ("numeric(12,2)", "numeric(12,0)", true),
        ("numeric", "numeric(10,2)", true),
        ("numeric(12,2)[]", "numeric(12,1)[]", true),
        (
            "timestamp(6) without time zone",
            "timestamp(0) without time zone",
            true,
        ),
        ("time with time zone", "time(3) with time zone", true),
        ("interval", "interval(0)", true),
        ("numeric(12,0)", "numeric(12,2)", false),
        ("numeric(12,2)", "numeric(8,2)", false),
        (
            "timestamp(0) without time zone",
            "timestamp without time zone",
            false,
        ),
        ("character varying(20)", "character varying(10)", false),
    ];
    let table = |types: Vec<&str>| {
        let columns: Vec<String> = (types.iter().enumerate())
            .map(|(i, ty)| format!("    \"c{i}\" {ty}"))
            .collect();
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n{}\n);\n\n\n",
            columns.join(",\n")
        ))
    };
    let base = table(pairs.iter().map(|p| p.0).collect());
    let target = table(pairs.iter().map(|p| p.1).collect());
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
    for (i, (from, to, rounds)) in pairs.iter().enumerate() {
        let st = find(&s, &format!("ALTER COLUMN \"c{i}\" TYPE"));
        let notes = st.body.notes.clone().unwrap_or_default();
        let warned = notes.iter().any(|n| n.contains("반올림"));
        assert_eq!(warned, *rounds, "{from} → {to}: {notes:?}");
    }
}

/// 최종 리뷰 B-M6: identity 시퀀스 이름만 다르면(따로 만든 두 DB) 사유가 "읽지 못함" 이 아니라 이름이 다르다는 것이다.
/// 한쪽에 시퀀스 글이 없으면(괄호 없는 identity) 이름을 모르므로 "읽지 못함" 이고 빈 이름 알림을 달지 않는다 (재리뷰 Minor 3)
#[test]
fn identity_sequence_rename_says_names_differ() {
    let column = |identity: &str| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" bigint NOT NULL GENERATED ALWAYS AS IDENTITY{identity}\n);\n\n\n"
        ))
    };
    let table = |seq: &str| {
        column(&format!(
            " (SEQUENCE NAME \"s\".\"{seq}\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1)"
        ))
    };
    let s = generate_pg_ddl(&diff_pg_schemas(&column(""), &table("t_id_seq"), &[]));
    let [st] = s.as_slice() else { panic!("{s:#?}") };
    assert!(
        (st.body.sql).contains("identity 시퀀스 이름·옵션 글을 읽지 못해"),
        "{st:#?}"
    );
    let notes = st.body.notes.clone().unwrap_or_default();
    assert!(!notes.iter().any(|n| n.starts_with("시퀀스")), "{notes:?}");

    let s = generate_pg_ddl(&diff_pg_schemas(
        &table("a_id_seq"),
        &table("t_id_seq"),
        &[],
    ));
    let [st] = s.as_slice() else { panic!("{s:#?}") };
    assert!(is_manual(st), "{st:#?}");
    assert!(
        st.body
            .sql
            .contains("identity 시퀀스 이름이 BASE 와 다릅니다"),
        "{st:#?}"
    );
    let notes = st.body.notes.clone().unwrap_or_default();
    assert!(
        notes.contains(&"시퀀스 \"s\".\"a_id_seq\" → \"s\".\"t_id_seq\"".to_owned()),
        "{notes:?}"
    );
}

/// 타입 섹션 하나 (CREATE 문장들)
fn types_section(statements: &[&str]) -> String {
    format!(
        "/* Extensions, Types, Sequences & Functions */\n{}\n\n",
        statements.join("\n")
    )
}

/// 최종 리뷰 C-M1·B-M3a: 같은 스키마 타입끼리 참조(composite 속성·배열 원소·domain 기반·range subtype)가 있으면 새 타입은 쓰이는
/// 쪽을 먼저 만들고(서버는 PG 객체를 처음 저장한 순서로 넘긴다), 없어진 타입은 쓰는 쪽을 먼저 지운다
#[test]
fn types_follow_their_dependencies() {
    let b = "CREATE TYPE \"s\".\"b\" AS (\"x\" s.c, \"y\" s.d[]);";
    let d = "CREATE DOMAIN \"s\".\"d\" AS s.e;";
    let r = "CREATE TYPE \"s\".\"r\" AS RANGE (SUBTYPE = s.d2, MULTIRANGE_TYPE_NAME = \"s\".\"r_multirange\");";
    let c = "CREATE TYPE \"s\".\"c\" AS ENUM ('k');";
    let e = "CREATE TYPE \"s\".\"e\" AS ENUM ('k');";
    let d2 = "CREATE DOMAIN \"s\".\"d2\" AS integer;";
    let none = dump("");
    let scrambled = dump(&types_section(&[b, d, r, c, e, d2]));
    let s = generate_pg_ddl(&diff_pg_schemas(&none, &scrambled, &[]));
    let made = |name: &str| position(&s, &format!("\"s\".\"{name}\" AS"));
    for (used, user) in [("c", "b"), ("d", "b"), ("e", "d"), ("d2", "r")] {
        assert!(made(used) < made(user), "{used} → {user}: {s:#?}");
    }
    let ordered = dump(&types_section(&[c, e, d, d2, r, b]));
    let s = generate_pg_ddl(&diff_pg_schemas(&ordered, &none, &[]));
    let dropped = |name: &str| position(&s, &format!(" \"s\".\"{name}\""));
    for (used, user) in [("c", "b"), ("d", "b"), ("e", "d"), ("d2", "r")] {
        assert!(dropped(user) < dropped(used), "{user} → {used}: {s:#?}");
    }
}

/// 최종 리뷰 B-C1 (하위 파티션): 새 하위 파티션의 경계 글에 끼운 문장은 PARTITION OF 문장 안에 남아 수동이고, 같은 하위 파티션의
/// 다른 문장(코멘트 등)도 한 묶음이라 수동이다
#[test]
fn injected_partition_bound_holds_the_new_partition() {
    let table = |parts: &str| {
        dump(&format!(
            "/* Table : ev */\nCREATE TABLE \"s\".\"ev\" (\n    \"id\" integer NOT NULL,\n    \"ts\" date NOT NULL\n) PARTITION BY RANGE (ts);\n{parts}\n\n"
        ))
    };
    let one = "CREATE TABLE \"s\".\"ev_1\" PARTITION OF \"s\".\"ev\" FOR VALUES FROM ('2026-01-01') TO ('2026-02-01');";
    let two = "CREATE TABLE \"s\".\"ev_2\" PARTITION OF \"s\".\"ev\" FOR VALUES FROM ('2026-02-01') TO ('2026-03-01');\nCOMMENT ON TABLE \"s\".\"ev_2\" IS '2월';";
    let target = table(&format!("{one}\n{two}"));
    let tables = (target.tables.iter().cloned())
        .map(|t| {
            let partitions = (t.partitions.iter().cloned())
                .map(|p| match p.name.as_str() {
                    "ev_2" => PgPartition {
                        bound: format!("{}; DROP TABLE s.t; --", p.bound),
                        ..p
                    },
                    _ => p,
                })
                .collect();
            PgTable { partitions, ..t }
        })
        .collect();
    let forged = PgSchemaModel { tables, ..target };
    let s = generate_pg_ddl(&diff_pg_schemas(&table(one), &forged, &[]));
    assert!(executable(&s).is_empty(), "{s:#?}");
    assert!(
        is_manual(find(&s, "COMMENT ON TABLE \"s\".\"ev_2\"")),
        "{s:#?}"
    );
}

/// 최종 리뷰 B-C1 (3차): 원문을 꾸민 덤프는 업로드와 `.tdm` 대조를 모두 지난다. 파서가 원문 그대로 둔 글(Foreign Keys 섹션의 CHECK·FK·
/// 미룬 기본값, 컬럼 타입)로 끼운 ALTER 절은 가드가 수동으로 돌린다 (R1 `,`, R2 USING). identity 옵션 글은 아래 4차 시험이 본다
#[test]
fn crafted_dump_clauses_never_execute() {
    let identity = "GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1)";
    let tables = |identity: &str, a: &str| {
        format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" integer NOT NULL {identity},\n    \"a\" {a},\n    \"b\" integer\n);\n\n\n/* Table : u */\nCREATE TABLE \"s\".\"u\" (\n    \"id\" integer NOT NULL,\n    CONSTRAINT \"u_pkey\" PRIMARY KEY (id)\n);\n\n\n"
        )
    };
    let base = dump(&tables(identity, "bigint"));
    let foreign_keys = |line: &str| format!("/* Foreign Keys */\n{line}\n\n");
    let crafted = [
        foreign_keys(
            "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_c\" CHECK (true), DROP COLUMN \"a\" CASCADE;",
        ),
        foreign_keys(
            "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_fk\" FOREIGN KEY (id) REFERENCES s.u(id), DROP COLUMN \"a\";",
        ),
    ]
    .map(|fk| dump(&format!("{}{fk}", tables(identity, "bigint"))));
    // 미룬 기본값의 `, DROP COLUMN` 과 타입 글의 `using null` 은 5차부터 파서가 막는다 (crafted_column_fragments_never_execute)
    for target in crafted {
        let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
        let run = executable(&s);
        let injected = ["DROP COLUMN \"a\""];
        assert!(
            !run.iter()
                .any(|sql| injected.iter().any(|i| sql.contains(i))),
            "{s:#?}"
        );
        let held = (s.iter()).find(|st| injected.iter().any(|i| st.body.sql.contains(i)));
        let first = held.and_then(|st| st.body.sql.lines().next());
        assert_eq!(
            first,
            Some("-- [수동 확인 필요] 안전하게 실행할 수 없는 글이 들어 있습니다"),
            "{s:#?}"
        );
    }
}

/// 최종 리뷰 B-C1 (5차): 꾸민 원문의 컬럼 타입·기본값·생성식 글(미룬 기본값 포함)이 제약·절을 더하면 그 테이블은 읽지 못한
/// 테이블이다 — 컬럼 더하기(있는 테이블)와 새 테이블 어느 쪽에서도 그 테이블 문장은 모두 수동이고 끼운 글이 실행 문장에 없다
#[test]
fn crafted_column_fragments_never_execute() {
    let u = "/* Table : u */\nCREATE TABLE \"s\".\"u\" (\n    \"id\" integer NOT NULL,\n    CONSTRAINT \"u_pkey\" PRIMARY KEY (id)\n);\n\n\n";
    let t = |a: &str, c: Option<&str>, foreign_keys: &str| {
        let c = c.map_or(String::new(), |c| format!(",\n    \"c\" {c}"));
        format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" {a},\n    \"b\" integer{c}\n);\n\n\n{u}{foreign_keys}"
        )
    };
    let foreign_keys = |sql: &str| format!("/* Foreign Keys */\n{sql}\n\n");
    let bases = [dump(&t("bigint", None, "")), dump(u)];
    let crafted = [
        (
            t(
                "bigint",
                Some("integer references s.u on delete cascade"),
                "",
            ),
            "references s.u",
        ),
        (
            t("bigint", Some("integer check (false)"), ""),
            "check (false)",
        ),
        (
            t(
                "bigint",
                Some("integer DEFAULT 1 REFERENCES s.u ON DELETE CASCADE"),
                "",
            ),
            "references s.u",
        ),
        (
            t("bigint", Some("integer DEFAULT 1 CHECK (false)"), ""),
            "check (false)",
        ),
        (
            t(
                "bigint",
                Some("integer GENERATED ALWAYS AS (b REFERENCES s.u) STORED"),
                "",
            ),
            "references s.u",
        ),
        (
            t(
                "bigint",
                Some("integer"),
                &foreign_keys(
                    "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"c\" SET DEFAULT 1 REFERENCES s.u ON DELETE CASCADE;",
                ),
            ),
            "references s.u",
        ),
        // 3차 시험에서 옮긴 두 경우 (가드가 막던 것을 이제 파서가 먼저 막는다)
        (
            t(
                "bigint",
                None,
                &foreign_keys(
                    "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"b\" SET DEFAULT 1, DROP COLUMN \"a\";",
                ),
            ),
            "drop column \"a\"",
        ),
        (t("integer using null", None, ""), "using null"),
    ];
    for (text, injected) in crafted {
        let parsed = parse_pg_dump(&format!("{HEAD}{text}{TRAILER}"));
        let codes: Vec<_> = (parsed.warnings.iter())
            .map(|w| (w.code, w.object.as_str()))
            .collect();
        assert_eq!(codes, [(ParseWarningCode::ParseError, "t")], "{text}");
        for base in &bases {
            let s = generate_pg_ddl(&diff_pg_schemas(base, &parsed.model, &[]));
            let run = executable(&s);
            assert!(
                !run.iter().any(|sql| sql.to_lowercase().contains(injected)),
                "{text}: {s:#?}"
            );
            let t_statements: Vec<_> = s.iter().filter(|st| st.object == "t").collect();
            assert!(!t_statements.is_empty(), "{text}: {s:#?}");
            assert!(
                t_statements.iter().all(|st| st.body.comment),
                "{text}: {s:#?}"
            );
        }
    }
}

/// 최종 리뷰 B-C1 (5차) 음성 대조: 정상 타입·기본값·생성식·이름 있는 NOT NULL 컬럼은 컬럼 더하기와 새 테이블 모두 실행 문장이다
#[test]
fn legitimate_column_fragments_stay_executable() {
    let t = |c: Option<&str>| {
        let c = c.map_or(String::new(), |c| format!(",\n    \"c\" {c}"));
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    \"b\" integer{c}\n);\n\n\n"
        ))
    };
    for c in [
        "character varying(20) DEFAULT 'none'::character varying",
        "timestamp(3) with time zone DEFAULT CURRENT_TIMESTAMP",
        "interval day to second(3)",
        "integer[] DEFAULT ARRAY[1, 2]",
        "boolean DEFAULT NOT false",
        "integer DEFAULT NULL::integer",
        "integer GENERATED ALWAYS AS ((a + b)) STORED",
        "integer CONSTRAINT \"t_c_not_null\" NOT NULL DEFAULT 0",
    ] {
        let target = t(Some(c));
        let add = generate_pg_ddl(&diff_pg_schemas(&t(None), &target, &[]));
        let column = format!("ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" {c}");
        assert!(executable(&add).contains(&column.as_str()), "{c}: {add:#?}");
        let create = generate_pg_ddl(&diff_pg_schemas(&dump(""), &target, &[]));
        let line = format!("\n    \"c\" {c}\n)");
        assert!(
            (executable(&create).iter()).any(|sql| sql.ends_with(&line)),
            "{c}: {create:#?}"
        );
    }
}

/// 실행 문장 가운데 생성기가 여기서 내지 않는 RESTART·OWNED BY 가 든 것 (대소문자 무시)
fn restarts_or_owners(stmts: &[Statement]) -> Vec<&str> {
    (executable(stmts).into_iter())
        .filter(|sql| {
            let upper = sql.to_ascii_uppercase();
            upper.contains("RESTART") || upper.contains("OWNED")
        })
        .collect()
}

/// 수동 문장의 사유 (첫 줄 `-- [수동 확인 필요] {사유}`)
fn reasons(stmts: &[Statement]) -> Vec<&str> {
    (stmts.iter())
        .filter(|st| st.body.comment)
        .filter_map(|st| st.body.sql.lines().next()?.strip_prefix(MANUAL_HEAD))
        .collect()
}

/// 최종 리뷰 B-C1 (4차): 꾸민 원문의 identity 옵션 글(탭·줄바꿈으로 나눈 RESTART, 정수 뒤에 붙인 글)은 경고 없이 읽힌다. 생성기는
/// 그 글을 td-export 꼴로 읽지 못하면 그 문장을 수동으로 둔다 — 옵션 바꾸기(SET)·identity 더하기·컬럼 더하기·새 테이블 어느 길도
/// 실행 문장에 RESTART 가 없다
#[test]
fn crafted_identity_options_never_execute() {
    const IDENTITY_REASON: &str =
        "identity 시퀀스 이름·옵션 글을 읽지 못해 자동으로 만들지 않습니다";
    let legit = "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1";
    let table = |columns: &[&str]| {
        dump(&format!(
            "/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    {}\n);\n\n\n",
            columns.join(",\n    ")
        ))
    };
    let id = |options: &str| {
        format!(
            "\"id\" integer NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" {options})"
        )
    };
    let b = "\"b\" integer";
    for forged in [
        legit.replace("INCREMENT BY 1", "INCREMENT BY 2\tRESTART\tWITH\t1"),
        legit.replace("INCREMENT BY 1", "INCREMENT BY 2\nRESTART\n1"),
        legit.replace("CACHE 1", "CACHE 2\tRESTART"),
        legit.replace("INCREMENT BY 1", "INCREMENT BY 2,DROP\"a\""),
    ] {
        let target = table(&[&id(&forged), b]);
        // BASE: 옵션만 다르다(SET) · identity 가 없다(ADD GENERATED) · 컬럼이 없다(ADD COLUMN) · 테이블이 없다(CREATE TABLE)
        for base in [
            table(&[&id(legit), b]),
            table(&["\"id\" integer NOT NULL", b]),
            table(&[b]),
            dump(""),
        ] {
            let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
            let run = executable(&s);
            let injected = ["RESTART", "DROP\"a\""];
            assert!(
                !run.iter()
                    .any(|sql| injected.iter().any(|i| sql.contains(i))),
                "{forged:?}: {s:#?}"
            );
            assert!(reasons(&s).contains(&IDENTITY_REASON), "{forged:?}: {s:#?}");
        }
    }
}

/// 최종 리뷰 B-C1 (4차): 꾸민 원문의 시퀀스 `AS` 타입 글(RESTART, OWNED BY)은 이름을 아는 읽기 실패다 — 업로드는 받고 그 시퀀스의
/// 문장은 모두 수동이다. 실행 문장에 RESTART·OWNED BY 가 없고, TARGET 이 컬럼 b 를 지우는 문장은 그대로 실행 문장이다
/// (b 가 q2 를 가진다는 것은 꾸민 글뿐이라 PG 가 q2 를 함께 지우지 않는다)
#[test]
fn crafted_sequence_types_never_execute() {
    let numbers = "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1";
    let text = |types: [&str; 3], columns: &str| {
        let sequences: Vec<String> = (["q", "q2", "q3"].into_iter().zip(types))
            .map(|(name, t)| format!("CREATE SEQUENCE \"s\".\"{name}\" AS {t} {numbers};"))
            .collect();
        format!(
            "{HEAD}/* Extensions, Types, Sequences & Functions */\n{}\n\n/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    {columns}\n);\n\n\n{TRAILER}",
            sequences.join("\n")
        )
    };
    let base = parse_pg_dump(&text(["integer"; 3], "\"a\" integer,\n    \"b\" integer"));
    assert!(base.warnings.is_empty(), "{:#?}", base.warnings);
    let forged = [
        "integer RESTART WITH 1",
        "integer CYCLE OWNED BY \"s\".\"t\".\"b\"",
        "integer\nRESTART\nWITH\n1",
    ];
    let target = parse_pg_dump(&text(forged, "\"a\" integer"));
    let unread: Vec<(ParseWarningCode, &str)> = (target.warnings.iter())
        .map(|w| (w.code, w.object.as_str()))
        .collect();
    let parse_error = ParseWarningCode::ParseError;
    assert_eq!(
        unread,
        [(parse_error, "q"), (parse_error, "q2"), (parse_error, "q3")]
    );
    let s = generate_pg_ddl(&diff_pg_schemas(&base.model, &target.model, &[]));
    assert!(restarts_or_owners(&s).is_empty(), "{s:#?}");
    assert!(!is_manual(find(&s, "DROP COLUMN \"b\"")), "{s:#?}");
    for q in ["q", "q2", "q3"] {
        let st = find(&s, &format!("SEQUENCE \"s\".\"{q}\""));
        assert!(is_manual(st), "{st:#?}");
    }
}

/// 최종 리뷰 B-C1 (4차) 음성 대조: td-export 꼴의 identity·시퀀스 옵션 변경(음수 값, CYCLE, 타입)은 그대로 실행 문장이다
#[test]
fn legitimate_identity_and_sequence_options_stay_executable() {
    let schema = |data_type: &str, increment: &str, options: &str| {
        dump(&format!(
            "/* Extensions, Types, Sequences & Functions */\nCREATE SEQUENCE \"s\".\"q\" AS {data_type} START WITH 1 INCREMENT BY {increment} MINVALUE 1 MAXVALUE 2147483647 CACHE 1;\n\n/* Table : t */\nCREATE TABLE \"s\".\"t\" (\n    \"id\" integer NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" {options})\n);\n\n\n"
        ))
    };
    let base = schema(
        "integer",
        "1",
        "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1",
    );
    let target = schema(
        "bigint",
        "-1",
        "START WITH 1 INCREMENT BY 5 MINVALUE -10 MAXVALUE 2147483647 CACHE 1 CYCLE",
    );
    let s = generate_pg_ddl(&diff_pg_schemas(&base, &target, &[]));
    assert_eq!(
        executable(&s),
        [
            "ALTER SEQUENCE \"s\".\"q\" AS bigint INCREMENT BY -1",
            "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"id\" SET INCREMENT BY 5 SET MINVALUE -10 SET CYCLE",
        ],
        "{s:#?}"
    );
}
