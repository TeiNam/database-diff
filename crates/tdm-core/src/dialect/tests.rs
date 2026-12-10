use super::*;
use std::fs;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn files(dir: PathBuf) -> Vec<(String, String)> {
    let mut out: Vec<_> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{dir:?}: {e}"))
        .map(|e| {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(&p).unwrap())
        })
        .collect();
    out.sort();
    out
}

fn pg17_public_md() -> String {
    let dir = root().join("testdata/pg/td-export-0.1.59/pg17/v1");
    files(dir)
        .into_iter()
        .find(|(n, _)| n.starts_with("public(") && n.ends_with(".md"))
        .unwrap()
        .1
}

#[test]
fn sniffs_every_pg_fixture() {
    let mut count = 0;
    for pg in ["pg13", "pg17", "pg18"] {
        for v in ["v1", "v2"] {
            let dir = root().join("testdata/pg/td-export-0.1.59").join(pg).join(v);
            for (name, text) in files(dir) {
                let expected = if name.ends_with(".cross-schema-fk.sql") {
                    DumpKind::PgCrossSchema
                } else if name.ends_with(".sql") {
                    DumpKind::Postgresql
                } else {
                    DumpKind::PgMarkdown
                };
                assert_eq!(sniff_dump(&name, &text), expected, "{name}");
                count += 1;
            }
        }
    }
    assert!(count >= 30, "fixtures: {count}");
}

#[test]
fn mysql_fixtures_stay_mysql() {
    let dir = root().join("packages/core/test/fixtures/td-export-0152");
    let all = files(dir);
    assert!(!all.is_empty());
    for (name, text) in all {
        if name.ends_with(".sql") || name.ends_with(".md") {
            assert_eq!(sniff_dump(&name, &text), DumpKind::Mysql, "{name}");
        }
    }
}

#[test]
fn legacy_pg_header_is_rejected() {
    let text = "/* Database : s */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\nSET search_path = '';\nCREATE SCHEMA IF NOT EXISTS \"s\";\n";
    let kind = sniff_dump("s(h@d).sql", text);
    assert_eq!(kind, DumpKind::PgLegacy);
    assert_eq!(
        rejection(kind),
        Some(
            "td-export 0.1.53 이하에서 내보낸 PostgreSQL 정의서입니다. td-export 0.1.54 이상으로 다시 내보내 올리세요"
        )
    );
}

#[test]
fn pg_markdown_without_at_is_detected_by_engine_cells() {
    assert_eq!(
        sniff_dump("public(prod-main).md", &pg17_public_md()),
        DumpKind::PgMarkdown
    );
}

#[test]
fn crlf_and_bom_are_ignored() {
    let sql = "\u{FEFF}/* Database : s */\r\nSET client_encoding = 'UTF8';\r\nSET standard_conforming_strings = on;\r\nSET search_path = '';\r\nSET check_function_bodies = false;\r\n";
    assert_eq!(sniff_dump("s.sql", sql), DumpKind::Postgresql);
}

#[test]
fn rejection_is_none_for_accepted_kinds() {
    assert_eq!(rejection(DumpKind::Mysql), None);
    assert_eq!(rejection(DumpKind::Postgresql), None);
    assert!(rejection(DumpKind::PgCrossSchema).is_some());
    assert!(rejection(DumpKind::PgMarkdown).is_some());
}

fn mysql_md() -> String {
    fs::read_to_string(root().join("packages/core/test/fixtures/td-export-0152/shop.md")).unwrap()
}

/// 최종 리뷰 A-I1: `--source-label` 은 MySQL·PG 공통이라 라벨에 `@` 가 든 MySQL Markdown 도 있다.
/// BASE TABLE 정보 행이 있으면 Engine 칸만 보고, 그 행이 없을 때만 파일 이름의 `@` 를 본다
#[test]
fn markdown_body_decides_before_filename_label() {
    let md = mysql_md();
    assert!(md.contains("|BASE TABLE|InnoDB|"));
    for name in [
        "app(ops@prod).md",
        "app(OPS@PROD).MD",
        "shop(db.internal@app).md",
    ] {
        assert_eq!(sniff_dump(name, &md), DumpKind::Mysql, "{name}");
    }
    // 정보 행이 없으면(뷰만 있는 파일) 파일 이름 라벨의 `@` 로 가른다 — `).md` 는 대소문자를 가리지 않는다
    let views_only = "# v\n\n|VIEW||||\n";
    assert_eq!(
        sniff_dump("public(h@d).md", views_only),
        DumpKind::PgMarkdown
    );
    assert_eq!(
        sniff_dump("public(h@d).MD", views_only),
        DumpKind::PgMarkdown
    );
    assert_eq!(sniff_dump("public(prod).md", views_only), DumpKind::Mysql);
    assert_eq!(
        sniff_dump("public(h@d).md", &pg17_public_md()),
        DumpKind::PgMarkdown
    );
}
