//! 받은 .tdm 의 스키마를 같은 user_version 의 정상 내보내기 스키마와 맞춘다. 스키마의 식(CHECK·생성 열·부분 인덱스 WHERE·식 인덱스)은
//! integrity_check·migrate·행 읽기 때 평가되므로, 그 전에 스키마만 보고 기준에 없는 것은 모두 거부한다.
//! SQL 원문은 SQLite 토크나이저(sqlite3GetToken)와 같은 자리에서 잘라 비교한다: 공백·주석은 버리고, 이름·키워드는 ASCII 소문자로,
//! 문자열은 그대로 본다. 따옴표 이름은 따옴표 없는 이름과 따로 본다(키워드인지 알 수 없어서다).
//! SQLite 가 다르게 자를 수 있는 것(변수, 모르는 글자, 닫히지 않은 문자열)은 토큰으로 만들지 않아 다른 스키마가 된다
use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use rusqlite::Connection;

use crate::db::connection::{DbError, migrate};

use super::export::FILE_TABLES;
use super::schema_file::{ReadFail, SchemaFile, SchemaRow};

/// 통계 표 하나의 행 상한. SQLite 는 스키마를 읽을 때 sqlite_stat4 행 수만큼 메모리를 잡는다.
/// ANALYZE 는 인덱스마다 24행까지 남기고 지금 인덱스는 27개라 정상 파일은 약 650행 이하다
const MAX_STAT_ROWS: usize = 4096;
/// 통계 표 하나의 payload 바이트 상한. SQLite 는 sqlite_stat4 의 sample 을 연결이 닫힐 때까지 메모리에 둔다.
/// 정상 sample 은 인덱스 키 하나라 650행이면 대개 수백 KB 이하다
const MAX_STAT_BYTES: u64 = 16 * 1024 * 1024;
/// SQLite 가 ANALYZE 로 만드는 통계 표. 내보낸 파일에 있을 수도 없을 수도 있다
const STAT_TABLES: [(&str, &str); 2] = [
    ("sqlite_stat1", "CREATE TABLE sqlite_stat1(tbl,idx,stat)"),
    (
        "sqlite_stat4",
        "CREATE TABLE sqlite_stat4(tbl,idx,neq,nlt,ndlt,sample)",
    ),
];
/// SQLite 연산자·구두점. 긴 것부터 맞춘다
const SYMBOLS: [&str; 26] = [
    "->>", "->", "||", "<=", "<>", "<<", ">=", ">>", "==", "!=", "(", ")", ",", ";", "+", "-", "*",
    "/", "%", "&", "~", "|", "<", ">", "=", ".",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    Same,
    /// 뷰·트리거·가상 테이블
    Forbidden,
    Different,
}

/// user_version 이 version 인 정상 내보내기의 스키마 (마이그레이션 + 파일 전용 표). None 이면 최신
pub(super) fn reference_db(version: Option<u32>) -> Result<Connection, DbError> {
    let conn = Connection::open_in_memory()?;
    migrate(&conn, version)?;
    conn.execute_batch(FILE_TABLES)?;
    Ok(conn)
}

pub(super) fn reference_rows(version: u32) -> Result<Vec<SchemaRow>, DbError> {
    Ok(schema_rows(&reference_db(Some(version))?)?)
}

/// SQLite 가 읽은 스키마 행. 받은 파일의 연결에서는 이 질의가 스키마 읽기를 일으킨다
pub(super) fn schema_rows(conn: &Connection) -> rusqlite::Result<Vec<SchemaRow>> {
    let mut stmt = conn.prepare("SELECT type, name, tbl_name, rootpage, sql FROM sqlite_schema")?;
    let rows = stmt.query_map([], |row| {
        Ok(SchemaRow {
            kind: row.get(0)?,
            name: row.get(1)?,
            table: row.get(2)?,
            root: row.get(3)?,
            sql: row.get(4)?,
        })
    })?;
    rows.collect()
}

/// SQLite 가 이 파일의 스키마를 읽기 전에 부른다: 파일 바이트에서 스키마를 읽어 기준과 맞추고, 통계 표의 행 수·바이트를 본다.
/// 읽을 수 없는 모양은 다른 스키마로 본다
pub(super) fn judge_file(path: &Path, reference: &[SchemaRow]) -> io::Result<Verdict> {
    match judge_bytes(path, reference) {
        Ok(verdict) => Ok(verdict),
        Err(ReadFail::Malformed) => Ok(Verdict::Different),
        Err(ReadFail::Io(err)) => Err(err),
    }
}

fn judge_bytes(path: &Path, reference: &[SchemaRow]) -> Result<Verdict, ReadFail> {
    let mut file = SchemaFile::open(path)?;
    let verdict = judge(&file.rows, reference);
    if verdict == Verdict::Same {
        let roots = file
            .rows
            .iter()
            .filter(|row| is_stat(row))
            .map(|row| row.root.ok_or(ReadFail::Malformed))
            .collect::<Result<Vec<_>, _>>()?;
        for root in roots {
            file.check_size(root, MAX_STAT_ROWS, MAX_STAT_BYTES)?;
        }
    }
    Ok(verdict)
}

/// 파일 스키마가 기준과 같은지. 통계 표는 SQLite 가 만든 모양 그대로면 하나씩 더 있어도 된다
pub(super) fn judge(file: &[SchemaRow], reference: &[SchemaRow]) -> Verdict {
    if file.iter().any(is_forbidden) {
        return Verdict::Forbidden;
    }
    match (normal_rows(file), normal_rows(reference)) {
        (Some(file), Some(reference)) if same_rows(&file, &reference) => Verdict::Same,
        _ => Verdict::Different,
    }
}

/// 비교용 행: name·tbl_name 은 ASCII 소문자(SQLite 이름은 대소문자를 가리지 않는다), type 은 그대로, sql 은 토큰
type NormalRow = (String, String, String, Option<Vec<Token>>);

fn normal_rows(rows: &[SchemaRow]) -> Option<Vec<NormalRow>> {
    rows.iter().map(normal).collect()
}

fn normal(row: &SchemaRow) -> Option<NormalRow> {
    let lower = |field: &Option<String>| field.as_deref().map(str::to_ascii_lowercase);
    let sql = match &row.sql {
        Some(sql) => Some(tokens(sql)?),
        None => None,
    };
    Some((
        // SQLite 는 type 을 늘 소문자로 쓰고 읽을 때는 대소문자 없이 맞춘다. 다른 꼴은 내보내기가 만들지 않는다
        row.kind.clone()?,
        lower(&row.name)?,
        lower(&row.table)?,
        sql,
    ))
}

fn same_rows(file: &[NormalRow], reference: &[NormalRow]) -> bool {
    let stats = normal_rows(&stat_rows()).unwrap_or_default();
    let (found, mut rest): (Vec<&NormalRow>, Vec<&NormalRow>) =
        file.iter().partition(|row| stats.contains(*row));
    let mut expected: Vec<&NormalRow> = reference
        .iter()
        .filter(|row| !stats.contains(*row))
        .collect();
    rest.sort();
    expected.sort();
    found.iter().collect::<BTreeSet<_>>().len() == found.len() && rest == expected
}

fn stat_rows() -> Vec<SchemaRow> {
    STAT_TABLES
        .iter()
        .map(|(name, sql)| SchemaRow {
            kind: Some("table".to_owned()),
            name: Some((*name).to_owned()),
            table: Some((*name).to_owned()),
            root: None,
            sql: Some((*sql).to_owned()),
        })
        .collect()
}

fn is_stat(row: &SchemaRow) -> bool {
    let name = row.name.as_deref().unwrap_or_default();
    STAT_TABLES
        .iter()
        .any(|(stat, _)| name.eq_ignore_ascii_case(stat))
}

/// 뷰·트리거·가상 테이블. 가상 테이블은 type 이 'table' 이라 SQL 로 본다
fn is_forbidden(row: &SchemaRow) -> bool {
    let kind = row.kind.as_deref().unwrap_or_default();
    let is_virtual = row.sql.as_deref().and_then(tokens).is_some_and(|sql| {
        sql.starts_with(&[
            Token::Word("create".to_owned()),
            Token::Word("virtual".to_owned()),
        ])
    });
    kind.eq_ignore_ascii_case("view") || kind.eq_ignore_ascii_case("trigger") || is_virtual
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Token {
    /// 따옴표 없는 이름·키워드 (ASCII 소문자)
    Word(String),
    /// "…"·[…]·`…` 이름 (ASCII 소문자)
    Quoted(String),
    /// '…' 문자열 (그대로)
    Text(String),
    /// x'…' (소문자)
    Blob(String),
    /// 수 (소문자)
    Number(String),
    Symbol(&'static str),
}

/// SQL 을 SQLite 와 같은 자리에서 자른 토큰 (공백·주석 빼고). 같게 자른다고 확신할 수 없으면 None
fn tokens(sql: &str) -> Option<Vec<Token>> {
    let bytes = sql.as_bytes();
    if bytes.contains(&0) {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(rest) = bytes.get(at..).filter(|rest| !rest.is_empty()) {
        let (token, len) = next_token(rest)?;
        out.extend(token);
        at += len;
    }
    Some(out)
}

/// 토큰 하나와 그 바이트 길이(1 이상). 공백·주석은 토큰이 없다
fn next_token(z: &[u8]) -> Option<(Option<Token>, usize)> {
    let at = |i: usize| z.get(i).copied().unwrap_or(0);
    match at(0) {
        b' ' | b'\t' | b'\n' | 0x0c | b'\r' => Some((None, 1)),
        b'-' if at(1) == b'-' => {
            Some((None, z.iter().position(|&c| c == b'\n').unwrap_or(z.len())))
        }
        // `/*` 뒤에 글자가 없으면 SQLite 는 `/` 와 `*` 로 본다. 닫히지 않은 주석은 끝까지다
        b'/' if at(1) == b'*' && z.len() > 2 => {
            let end = z.get(2..)?.windows(2).position(|w| w == b"*/");
            Some((None, end.map_or(z.len(), |end| end + 4)))
        }
        b'\'' => quoted(z).map(|(text, len)| (Some(Token::Text(text)), len)),
        b'"' | b'`' => {
            quoted(z).map(|(name, len)| (Some(Token::Quoted(name.to_ascii_lowercase())), len))
        }
        b'[' => {
            let end = z.iter().position(|&c| c == b']')?;
            let name = std::str::from_utf8(z.get(1..end)?).ok()?;
            Some((Some(Token::Quoted(name.to_ascii_lowercase())), end + 1))
        }
        b'x' | b'X' if at(1) == b'\'' => blob(z),
        b'0'..=b'9' => number(z),
        b'.' if at(1).is_ascii_digit() => number(z),
        c if c.is_ascii_alphabetic() || c == b'_' => {
            let len = z.iter().take_while(|&&c| is_id_char(c)).count();
            let word = std::str::from_utf8(z.get(..len)?).ok()?;
            Some((Some(Token::Word(word.to_ascii_lowercase())), len))
        }
        _ => SYMBOLS
            .iter()
            .copied()
            .find(|symbol| z.starts_with(symbol.as_bytes()))
            .map(|symbol| (Some(Token::Symbol(symbol)), symbol.len())),
    }
}

/// SQLite 의 IdChar: 영숫자, `_`, `$`, ASCII 밖 바이트
fn is_id_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// '…'·"…"·`…`: 겹친 구분자는 구분자 하나다. 닫히지 않으면 None (SQLite 도 잘못된 토큰으로 본다)
fn quoted(z: &[u8]) -> Option<(String, usize)> {
    let delimiter = *z.first()?;
    let mut content = Vec::new();
    let mut i = 1;
    loop {
        let c = *z.get(i)?;
        if c == delimiter {
            if z.get(i + 1) != Some(&delimiter) {
                return Some((String::from_utf8(content).ok()?, i + 1));
            }
            i += 1;
        }
        content.push(c);
        i += 1;
    }
}

/// x'…': 16진 숫자가 짝수 개여야 한다
fn blob(z: &[u8]) -> Option<(Option<Token>, usize)> {
    let digits = z
        .get(2..)?
        .iter()
        .take_while(|c| c.is_ascii_hexdigit())
        .count();
    if z.get(2 + digits) != Some(&b'\'') || digits % 2 != 0 {
        return None;
    }
    let hex = std::str::from_utf8(z.get(2..2 + digits)?).ok()?;
    Some((Some(Token::Blob(hex.to_ascii_lowercase())), digits + 3))
}

/// 수: 16진, 소수점, 지수, `_` 자리 구분. 바로 뒤에 이름 글자가 붙으면 SQLite 는 잘못된 토큰으로 본다
fn number(z: &[u8]) -> Option<(Option<Token>, usize)> {
    let at = |i: usize| z.get(i).copied().unwrap_or(0);
    let run = |from: usize, is_digit: fn(&u8) -> bool| {
        from + z.get(from..).map_or(0, |rest| {
            rest.iter()
                .take_while(|&c| is_digit(c) || *c == b'_')
                .count()
        })
    };
    let end = if at(0) == b'0' && matches!(at(1), b'x' | b'X') && at(2).is_ascii_hexdigit() {
        run(3, u8::is_ascii_hexdigit)
    } else {
        let int = run(0, u8::is_ascii_digit);
        let frac = if at(int) == b'.' {
            run(int + 1, u8::is_ascii_digit)
        } else {
            int
        };
        let signed = matches!(at(frac + 1), b'+' | b'-') && at(frac + 2).is_ascii_digit();
        if matches!(at(frac), b'e' | b'E') && (at(frac + 1).is_ascii_digit() || signed) {
            run(frac + 2, u8::is_ascii_digit)
        } else {
            frac
        }
    };
    if is_id_char(at(end)) {
        return None;
    }
    let text = std::str::from_utf8(z.get(..end)?).ok()?;
    Some((Some(Token::Number(text.to_ascii_lowercase())), end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connection::latest_migration_version;
    use tempfile::TempDir;

    fn same(a: &str, b: &str) -> bool {
        let a = tokens(a);
        a.is_some() && a == tokens(b)
    }

    #[test]
    fn tokens_ignore_whitespace_comments_and_keyword_case() {
        assert!(same(
            "CREATE TABLE t (a TEXT NOT NULL, b INT DEFAULT 0) STRICT",
            "create  table T(\n a text -- 설명\n not /* ) */ null,b\tint default 0)strict"
        ));
        assert!(same("a /* 닫히지 않은 주석", "A"));
    }

    #[test]
    fn tokens_keep_what_changes_meaning() {
        for (a, b) in [
            ("CHECK (a = 'x')", "CHECK (a = 'X')"),
            ("DEFAULT 'a'", "DEFAULT \"a\""),
            ("CREATE TABLE t (a)", "CREATE TABLE \"t\" (a)"),
            ("x'00'", "x '00'"),
            ("a - -1", "a --1"),
            ("1", "01"),
            ("a->>b", "a->b"),
            ("a/*", "a/"),
        ] {
            assert!(!same(a, b), "{a} / {b}");
        }
    }

    #[test]
    fn tokens_cut_where_sqlite_cuts() {
        let word = |w: &str| Token::Word(w.to_owned());
        let quoted = |w: &str| Token::Quoted(w.to_owned());
        let number = |n: &str| Token::Number(n.to_owned());
        assert_eq!(
            tokens("'it''s' \"A\"\"b\" [x\"Y] `q`"),
            Some(vec![
                Token::Text("it's".to_owned()),
                quoted("a\"b"),
                quoted("x\"y"),
                quoted("q")
            ])
        );
        assert_eq!(
            tokens("1.5E+3 .5 0X1f 1_000 1.2.3 X'aB'"),
            Some(vec![
                number("1.5e+3"),
                number(".5"),
                number("0x1f"),
                number("1_000"),
                number("1.2"),
                number(".3"),
                Token::Blob("ab".to_owned())
            ])
        );
        assert_eq!(
            tokens("a$b/*"),
            Some(vec![word("a$b"), Token::Symbol("/"), Token::Symbol("*")])
        );
    }

    #[test]
    fn tokens_refuse_what_sqlite_may_cut_otherwise() {
        for sql in [
            "'open",
            "\"open",
            "[open",
            "x'0'",
            "x'0g'",
            "?1",
            ":a",
            "@a",
            "$a",
            "#a",
            "!",
            "1a",
            "1e",
            "a\u{0}b",
            "a\u{b}b",
            "\u{feff}a",
            "é",
        ] {
            assert_eq!(tokens(sql), None, "{sql:?}");
        }
    }

    /// 버전마다 기준으로 만든 파일(통계 표, 페이지 512B)은 같은 스키마이고, 바이트에서 읽은 행이 SQLite 가 읽은 행과 같다
    #[test]
    fn files_built_like_each_reference_version_are_the_same_schema() {
        let dir = TempDir::new().unwrap();
        for version in 0..=latest_migration_version() {
            let path = dir.path().join(format!("v{version}.db"));
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA page_size = 512").unwrap();
            migrate(&conn, Some(version)).unwrap();
            conn.execute_batch(FILE_TABLES).unwrap();
            conn.execute_batch("ANALYZE").unwrap();
            let loaded = schema_rows(&conn).unwrap();
            conn.close().unwrap();
            let reference = reference_rows(version).unwrap();
            assert!(
                normal_rows(&reference).is_some(),
                "v{version} 기준이 토큰으로 바뀌어야 한다"
            );
            assert_eq!(SchemaFile::open(&path).unwrap().rows, loaded, "v{version}");
            assert_eq!(
                judge_file(&path, &reference).unwrap(),
                Verdict::Same,
                "v{version}"
            );
            assert_eq!(judge(&loaded, &reference), Verdict::Same, "v{version}");
        }
    }

    #[test]
    fn judge_allows_each_stat_table_once_and_nothing_else() {
        let reference = reference_rows(latest_migration_version()).unwrap();
        let with_stats = [reference.clone(), stat_rows()].concat();
        assert_eq!(judge(&with_stats, &reference), Verdict::Same);
        let stat_twice = [with_stats.clone(), stat_rows().split_off(1)].concat();
        assert_eq!(judge(&stat_twice, &reference), Verdict::Different);
        assert_eq!(judge(&reference[1..], &reference), Verdict::Different);
        let view = SchemaRow {
            kind: Some("VIEW".to_owned()),
            name: Some("v".to_owned()),
            table: Some("v".to_owned()),
            root: Some(0),
            sql: Some("CREATE VIEW v AS SELECT 1".to_owned()),
        };
        assert_eq!(
            judge(&[reference.clone(), vec![view]].concat(), &reference),
            Verdict::Forbidden
        );
        let fts = SchemaRow {
            kind: Some("table".to_owned()),
            sql: Some("create /* */ VIRTUAL TABLE f USING fts5(a)".to_owned()),
            ..stat_rows().remove(0)
        };
        assert_eq!(
            judge(&[reference.clone(), vec![fts]].concat(), &reference),
            Verdict::Forbidden
        );
    }
}
