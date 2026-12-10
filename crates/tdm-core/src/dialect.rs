//! 업로드 파일이 MySQL 인지 PostgreSQL 인지 알아본다 (PG 는 td-export 0.1.54+ SQL 만 받는다)
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dialect {
    Mysql,
    Postgresql,
}

impl Dialect {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mysql => "mysql",
            Self::Postgresql => "postgresql",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpKind {
    Mysql,
    Postgresql,
    PgLegacy,
    PgCrossSchema,
    PgMarkdown,
}

/// 2–5행 (1행은 `/* Database : … */`)
const PG_HEADER_TAIL: [&str; 4] = [
    "SET client_encoding = 'UTF8';",
    "SET standard_conforming_strings = on;",
    "SET search_path = '';",
    "SET check_function_bodies = false;",
];
const PG_TABLE_ROW: &str = "|BASE TABLE|";

/// 파일 이름과 내용으로 덤프 종류를 가른다. 줄 끝 `\r\n` 과 UTF-8 BOM 은 무시한다
pub fn sniff_dump(filename: &str, text: &str) -> DumpKind {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let base = filename.rsplit(['\\', '/']).next().unwrap_or(filename);
    if base.to_ascii_lowercase().ends_with(".md") {
        return if is_pg_markdown(base, text) {
            DumpKind::PgMarkdown
        } else {
            DumpKind::Mysql
        };
    }
    let mut lines = text.lines().map(|l| l.trim_end_matches('\r'));
    let first = lines.next().unwrap_or_default();
    if first.starts_with("/* Cross-schema : ") || first.starts_with("/* Cross-schema Foreign Keys")
    {
        return DumpKind::PgCrossSchema;
    }
    let tail: Vec<&str> = lines.take(PG_HEADER_TAIL.len()).collect();
    if first.starts_with("/* Database : ") && tail == PG_HEADER_TAIL {
        DumpKind::Postgresql
    } else if tail.first() == Some(&PG_HEADER_TAIL[0]) {
        DumpKind::PgLegacy
    } else {
        DumpKind::Mysql
    }
}

/// 본문이 먼저다: `BASE TABLE` 정보 행이 있으면 그 Engine 칸이 모두 비었을 때만 PG Markdown 이다. 그 행이 없을 때(뷰만 있는
/// 파일)만 파일 이름 마지막 `(…)` 의 `@` 를 본다 — `--source-label` 은 MySQL·PG 공통이라 라벨에 `@` 가 든 MySQL 파일도 있다
fn is_pg_markdown(base: &str, text: &str) -> bool {
    let mut engines = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| l.starts_with(PG_TABLE_ROW))
        .map(|l| l.split('|').nth(2).unwrap_or_default())
        .peekable();
    if engines.peek().is_some() {
        return engines.all(str::is_empty);
    }
    let base = base.to_ascii_lowercase();
    let label = base.rfind('(').and_then(|s| base[s..].strip_suffix(").md"));
    label.is_some_and(|l| l.contains('@'))
}

/// 서버가 400 으로 돌려줄 문구. 받을 수 있는 종류는 `None`
pub fn rejection(kind: DumpKind) -> Option<&'static str> {
    match kind {
        DumpKind::Mysql | DumpKind::Postgresql => None,
        DumpKind::PgLegacy => Some(
            "td-export 0.1.53 이하에서 내보낸 PostgreSQL 정의서입니다. td-export 0.1.54 이상으로 다시 내보내 올리세요",
        ),
        DumpKind::PgCrossSchema => Some(
            "다른 스키마를 참조하는 FK 파일(.cross-schema-fk.sql)은 올리지 않습니다. 스키마 파일만 올리세요 (다른 스키마 FK 는 비교하지 않습니다)",
        ),
        DumpKind::PgMarkdown => Some(
            "PostgreSQL 은 SQL 정의서(.sql)만 받습니다. Markdown 정의서에는 CHECK·타입·시퀀스·함수·파티션이 없어 DDL 을 만들 수 없습니다",
        ),
    }
}
