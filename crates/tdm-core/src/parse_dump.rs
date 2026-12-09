//! parse-dump.ts: td-export SQL 파일 → SchemaModel. 문장 나누기·세션 SQL_MODE 추적은 split.rs
use std::sync::LazyLock;

use regex_lite::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{read_arg, to_json};
use crate::completeness::{Cut, SqlFacts, SqlTrail, is_create_table, sql_evidence};
use crate::error::CoreError;
use crate::js::{DOT_CLASS, NOT_SPACE_CLASS, SPACE_CLASS, regex};
use crate::lexer::{LexMode, TokenType, tokenize};
use crate::model::{
    EvidenceLevel, Fidelity, Routine, RoutineCharacteristics, RoutineKind, SchemaModel, Table,
    TableKind, UNIDENTIFIED_NAME, View, ViewKind,
};
use crate::normalize::{normalize_ddl, normalize_routine_ddl};
use crate::parse_routine::parse_routine;
use crate::parse_table::parse_create_table;
use crate::parse_view::parse_create_view;
use crate::print::{print_routine, print_table, print_view};

mod split;

use split::SET_RE;
pub use split::{
    ApplySplit, ApplyStatement, CommandLine, DumpScan, DumpStatement, Hint, LeadingNotes, LexNotes,
    NestedComment, StatementText, VersionMark, scan_dump, split_dump, split_for_apply,
    split_statements,
};

/// parse-error: 파싱 실패(rawDdl 만 보존), round-trip: 재출력이 원문과 다름, empty-schema: 객체 0개 (업로드 때 서버가 붙인다),
/// non-schema: 스키마 정의가 아닌 문장·구조, incomplete: 불완전하다는 증거, unverified: 완전·불완전 어느 증거도 없음 (서버가 붙인다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ParseWarningCode {
    ParseError,
    RoundTrip,
    EmptySchema,
    NonSchema,
    Incomplete,
    Unverified,
}

/// `ParseWarning.kind`. Sequence·Type·Extension 은 PostgreSQL 덤프만 낸다
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParseWarningKind {
    Table,
    View,
    Routine,
    Schema,
    Sequence,
    Type,
    Extension,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParseWarning {
    pub code: ParseWarningCode,
    pub kind: ParseWarningKind,
    pub object: String,
    pub line: f64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedDump {
    pub model: SchemaModel,
    pub warnings: Vec<ParseWarning>,
}

const NON_SCHEMA: &str =
    "스키마 정의가 아닌 문장입니다 (CREATE TABLE·VIEW·FUNCTION·PROCEDURE 만 받습니다)";
pub(crate) const ROUND_TRIP: &str =
    "왕복 불일치: 재출력한 DDL이 원문과 다릅니다. 원문 보기로 확인하세요";

// 정규식은 TS 원문을 regex-lite 로 옮긴다 (판정 11): `\s` 는 JS 공백, `\S` 는 그 밖, `.` 은 JS 줄 끝 밖, `[\s\S]` 는 아무 글자,
// `/i`·`\w`·`\b` 는 ASCII, `$` 는 글 끝이다

static VIEW_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (s, ns) = (SPACE_CLASS, NOT_SPACE_CLASS);
    regex(&format!(
        r"(?i)^CREATE{s}+(?:OR{s}+REPLACE{s}+)?(?:ALGORITHM{s}*={s}*\w+{s}+)?(?:DEFINER{s}*={s}*{ns}+{s}+)?(?:SQL{s}+SECURITY{s}+\w+{s}+)?VIEW\b"
    ))
});
static NAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)\b(?:TABLE|VIEW){s}+`((?:[^`]|``)+)`"))
});
static ROUTINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (s, ns) = (SPACE_CLASS, NOT_SPACE_CLASS);
    regex(&format!(
        r"(?i)^CREATE{s}+(?:DEFINER{s}*={s}*{ns}+{s}+)?(FUNCTION|PROCEDURE){s}+(?:`((?:[^`]|``)+)`|(\w+))"
    ))
});
/// td-export 0.1.52+: 루틴마다 'SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = '…'' 뒤에 루틴이 온다
static ROUTINE_SQL_MODE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(
        r"(?i)^SET{s}+@OLD_ROUTINE_SQL_MODE{s}*={s}*@@SQL_MODE{s}*,{s}*SQL_MODE{s}*={s}*'([^'\\]*)'{s}*$"
    ))
});
static DATABASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (s, dot) = (SPACE_CLASS, DOT_CLASS);
    regex(&format!(r"/\*{s}*Database{s}*:{s}*({dot}+?){s}*\*/"))
});
/// 덤프에 흔하지만 스키마 정의(만든 객체)를 바꾸지 않아 건너뛰는 문장: mysqldump 머리, 데이터 덤프(LOCK·INSERT·DISABLE KEYS), 트랜잭션.
/// 실행 주석으로 감싼 문장은 닫는 '*/' 가 끝에 남는다
static IGNORED_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (s, ns) = (SPACE_CLASS, NOT_SPACE_CLASS);
    regex(&format!(
        r"(?i)^(?:(?:CREATE|DROP){s}+(?:DATABASE|SCHEMA)\b|(?:UN)?LOCK{s}+TABLES?\b|INSERT\b|REPLACE\b|START{s}+TRANSACTION\b|BEGIN{s}*$|COMMIT{s}*$|ALTER{s}+TABLE{s}+{ns}+{s}+(?:DISABLE|ENABLE){s}+KEYS{s}*(?:\*/)?{s}*$)"
    ))
});
static USE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)^USE{s}+(?:`((?:[^`]|``)+)`|(\w+)){s}*$"))
});
/// mysqldump --add-drop-table·-R 가 CREATE 앞에 쓰는 DROP … IF EXISTS
static DROP_OBJECT_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(
        r"(?i)^DROP{s}+(TABLE|VIEW|FUNCTION|PROCEDURE){s}+(?:IF{s}+EXISTS{s}+)?((?s:.)+)$"
    ))
});
static NAME_PART_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?:`((?:[^`]|``)+)`|(\w+)){s}*(?:,|$)"))
});
static CREATE_WORD_RE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\bCREATE\b"));

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "parseSqlDump" => Some(parse_sql_dump_call(name, args)),
        _ => None,
    }
}

fn parse_sql_dump_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let text: String = read_arg(name, args.first().unwrap_or(&Value::Null))?;
    to_json(name, &parse_sql_dump(&text)?)
}

pub fn parse_sql_dump(text: &str) -> Result<ParsedDump, CoreError> {
    let clean = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    // TS 는 exec·test 로 두 번 찾지만 결과가 같아 한 번만 찾는다 (못 찾으면 원문 전체를 훑는다)
    let database = DATABASE_RE.captures(clean);
    let name = database
        .as_ref()
        .and_then(|m| m.get(1))
        .map_or("", |g| g.as_str());
    let mut p = DumpParse {
        model: SchemaModel {
            name: name.to_owned(),
            tables: Vec::new(),
            views: Vec::new(),
            routines: Vec::new(),
            routines_unknown: None,
            evidence: None,
        },
        warnings: Vec::new(),
        trail: SqlTrail::default(),
        non_schema_lines: Vec::new(),
        cut: None,
        sql_mode: None,
        use_db: None,
    };
    let DumpScan {
        statements,
        truncated,
    } = scan_dump(clean)?;
    for statement in statements {
        p.read(statement)?;
    }
    Ok(p.finish(database.is_some(), truncated))
}

/// parseSqlDump 의 상태 (문장 순서대로 읽는다)
struct DumpParse {
    model: SchemaModel,
    warnings: Vec<ParseWarning>,
    trail: SqlTrail,
    non_schema_lines: Vec<usize>,
    cut: Option<Cut>,
    /// 다음 루틴에 붙일 SQL_MODE
    sql_mode: Option<String>,
    /// 처음 USE 한 DB — 다른 DB 로 USE 하면 여러 DB 를 담은 덤프라 받지 않는다
    use_db: Option<String>,
}

impl DumpParse {
    fn read(&mut self, s: DumpStatement) -> Result<(), CoreError> {
        let DumpStatement {
            ddl,
            line,
            no_backslash_escapes,
            terminated,
        } = s;
        if !terminated {
            self.cut = Some(Cut {
                line,
                object: object_name_of(&ddl),
            });
        }
        if SET_RE.is_match(&ddl) && !has_create_token(&ddl)? {
            self.trail.set(&ddl, line);
            if let Some(mode) = ROUTINE_SQL_MODE_RE.captures(&ddl).and_then(|m| m.get(1)) {
                self.sql_mode = Some(mode.as_str().to_owned());
            }
            return Ok(());
        }
        if is_ignored(&ddl, &self.model, self.use_db.as_deref()) {
            if let Some(db) = use_name(&ddl) {
                self.use_db = Some(db);
            }
            return Ok(());
        }
        // 허용 목록 밖 문장(ALTER·SHOW·SELECT·만든 뒤의 DROP·CREATE INDEX 등)은 스키마 정의가 아니다. 'SHOW CREATE TABLE a' 처럼
        // CREATE 토큰이 있어도 첫 단어로 판정한다. ';' 가 빠져 SET 뒤에 붙은 CREATE 는 parse-error 로만 남긴다 (아래 파싱)
        if !is_schema_statement(&ddl) {
            self.non_schema_lines.push(line);
            let schema = &self.model.name;
            self.warnings.push(warning(
                ParseWarningCode::NonSchema,
                ParseWarningKind::Schema,
                schema,
                line,
                NON_SCHEMA,
            ));
            return Ok(());
        }
        self.trail.schema();
        if let Some(m) = ROUTINE_RE.captures(&ddl) {
            let sql_mode = self.sql_mode.take();
            let routine = self.routine(&ddl, line, &m, sql_mode, no_backslash_escapes);
            self.model.routines.push(routine);
            return Ok(());
        }
        self.table_or_view(&ddl, line);
        Ok(())
    }

    /// 루틴 하나. 실패하면 이름·종류만 정규식으로 얻고 원문을 남긴다
    fn routine(
        &mut self,
        ddl: &str,
        line: usize,
        m: &Captures,
        sql_mode: Option<String>,
        nbe: bool,
    ) -> Routine {
        let normalized = normalize_routine_ddl(ddl, string_rules(nbe));
        match parse_routine(ddl, &string_rules(nbe)) {
            Ok(parsed) => {
                let mut r = Routine { sql_mode, ..parsed };
                let printed = print_routine(&r, false);
                r.raw_ddl = self.round_trip(
                    &printed,
                    normalized,
                    ParseWarningKind::Routine,
                    &r.name,
                    line,
                );
                r
            }
            Err(e) => {
                let name = quoted_or_word(m, 2, 3);
                self.warnings.push(warning(
                    ParseWarningCode::ParseError,
                    ParseWarningKind::Routine,
                    &name,
                    line,
                    &e.message,
                ));
                let is_function = m
                    .get(1)
                    .is_some_and(|g| g.as_str().eq_ignore_ascii_case("FUNCTION"));
                Routine {
                    kind: if is_function {
                        RoutineKind::Function
                    } else {
                        RoutineKind::Procedure
                    },
                    name,
                    params: String::new(),
                    returns: None,
                    characteristics: RoutineCharacteristics::default(),
                    body: String::new(),
                    sql_mode,
                    parse_error: Some(e.message),
                    raw_ddl: Some(normalized),
                }
            }
        }
    }

    /// 테이블·뷰 하나. 실패(모든 core 오류)하면 이름만 정규식으로 얻고 오류 문구와 원문을 남긴다
    fn table_or_view(&mut self, ddl: &str, line: usize) {
        let is_view = VIEW_RE.is_match(ddl);
        let parsed = if is_view {
            self.view(ddl, line)
        } else {
            self.table(ddl, line)
        };
        let Err(e) = parsed else { return };
        let object = NAME_RE
            .captures(ddl)
            .and_then(|m| m.get(1))
            .map_or_else(|| UNIDENTIFIED_NAME.to_owned(), |g| unquote(g.as_str()));
        let kind = if is_view {
            ParseWarningKind::View
        } else {
            ParseWarningKind::Table
        };
        self.warnings.push(warning(
            ParseWarningCode::ParseError,
            kind,
            &object,
            line,
            &e.message,
        ));
        let (parse_error, raw_ddl) = (Some(e.message), Some(normalize_ddl(ddl)));
        if is_view {
            self.model.views.push(View {
                kind: ViewKind::View,
                name: object,
                algorithm: None,
                security: None,
                check_option: None,
                column_list: None,
                body: String::new(),
                fidelity: Fidelity::Full,
                parse_error,
                raw_ddl,
            });
        } else {
            self.model.tables.push(Table {
                kind: TableKind::Table,
                name: object,
                columns: Vec::new(),
                indexes: Vec::new(),
                foreign_keys: Vec::new(),
                checks: Vec::new(),
                options: Vec::new(),
                partition: None,
                fidelity: Fidelity::Full,
                unknown: None,
                comparable_options: None,
                parse_error,
                raw_ddl,
            });
        }
    }

    fn view(&mut self, ddl: &str, line: usize) -> Result<(), CoreError> {
        let mut view = parse_create_view(ddl, false)?;
        let printed = print_view(&view, false);
        view.raw_ddl = self.round_trip(
            &printed,
            normalize_ddl(ddl),
            ParseWarningKind::View,
            &view.name,
            line,
        );
        self.model.views.push(view);
        Ok(())
    }

    fn table(&mut self, ddl: &str, line: usize) -> Result<(), CoreError> {
        let mut table = parse_create_table(ddl)?;
        let printed = print_table(&table, true);
        table.raw_ddl = self.round_trip(
            &printed,
            normalize_ddl(ddl),
            ParseWarningKind::Table,
            &table.name,
            line,
        );
        self.model.tables.push(table);
        Ok(())
    }

    /// 재출력 결과가 원문과 다르면 경고하고, 화면에서 원문을 볼 수 있도록 남길 rawDdl 을 돌려준다
    fn round_trip(
        &mut self,
        printed: &str,
        normalized: String,
        kind: ParseWarningKind,
        name: &str,
        line: usize,
    ) -> Option<String> {
        if printed == normalized {
            return None;
        }
        self.warnings.push(warning(
            ParseWarningCode::RoundTrip,
            kind,
            name,
            line,
            ROUND_TRIP,
        ));
        Some(normalized)
    }

    fn finish(self, named: bool, truncated: bool) -> ParsedDump {
        let DumpParse {
            mut model,
            mut warnings,
            trail,
            non_schema_lines,
            cut,
            ..
        } = self;
        let line = cut.as_ref().map_or(1, |c| c.line);
        let has_non_schema = !non_schema_lines.is_empty();
        let evidence = sql_evidence(&SqlFacts {
            named,
            non_schema_lines,
            cut,
            truncated,
            trail,
        });
        // unknown(증거 없음)의 unverified 경고는 업로드 때 서버가 붙인다 (empty-schema 처럼)
        if evidence.level == EvidenceLevel::Incomplete && !has_non_schema {
            let reason = evidence.reason.as_deref().unwrap_or_default();
            warnings.push(warning(
                ParseWarningCode::Incomplete,
                ParseWarningKind::Schema,
                &model.name,
                line,
                reason,
            ));
        }
        model.evidence = Some(evidence);
        ParsedDump { model, warnings }
    }
}

pub(crate) fn warning(
    code: ParseWarningCode,
    kind: ParseWarningKind,
    object: &str,
    line: usize,
    message: &str,
) -> ParseWarning {
    ParseWarning {
        code,
        kind,
        object: object.to_owned(),
        line: line as f64,
        message: message.to_owned(),
    }
}

/// 문장을 읽을 때의 문자열 규칙 (NO_BACKSLASH_ESCAPES 만)
pub(crate) fn string_rules(no_backslash_escapes: bool) -> LexMode<'static> {
    LexMode {
        no_backslash_escapes,
        ..LexMode::default()
    }
}

/// td-export 가 내는 스키마 문장: CREATE TABLE·VIEW·FUNCTION·PROCEDURE 와, ';' 가 빠져 SET·CREATE 뒤에 다른 CREATE 가 붙은 문장
/// (그 문장은 파싱 실패로 남는다). 첫 단어(`/^(\w+)/`, ASCII)가 SET 인 문장은 CREATE 토큰이 있을 때만 여기 온다
fn is_schema_statement(ddl: &str) -> bool {
    let len = ddl
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    let first = &ddl[..len];
    if first.eq_ignore_ascii_case("SET") {
        return true;
    }
    first.eq_ignore_ascii_case("CREATE")
        && (is_create_table(ddl) || VIEW_RE.is_match(ddl) || ROUTINE_RE.is_match(ddl))
}

/// USE 문장의 DB 이름
fn use_name(ddl: &str) -> Option<String> {
    USE_RE.captures(ddl).map(|m| quoted_or_word(&m, 1, 2))
}

/// 건너뛰는 문장인가: IGNORED_RE, 처음 DB(또는 덤프 머리의 DB)와 같은 DB 의 USE, 아직 만들지 않은 객체의 DROP. 만든 뒤에 지우는 DROP 은 정의를 바꾼다
fn is_ignored(ddl: &str, model: &SchemaModel, use_db: Option<&str>) -> bool {
    if IGNORED_RE.is_match(ddl) {
        return true;
    }
    if let Some(db) = use_name(ddl) {
        let first = use_db.unwrap_or(if model.name.is_empty() {
            &db
        } else {
            &model.name
        });
        return first == db;
    }
    let Some(drop) = DROP_OBJECT_RE.captures(ddl) else {
        return false;
    };
    let kind = drop.get(1).map_or("", |g| g.as_str()).to_uppercase();
    let list = drop.get(2).map_or("", |g| g.as_str());
    list.split(',')
        .map(last_name_part)
        .all(|name| !name.is_empty() && !created(model, &kind, &name))
}

/// 이름 목록 한 부분의 마지막 이름 (스키마 한정 이름이면 객체 이름). 없으면 ''
fn last_name_part(part: &str) -> String {
    NAME_PART_RE
        .captures_iter(part)
        .last()
        .map_or_else(String::new, |m| quoted_or_word(&m, 1, 2))
}

/// 이미 만든 객체인가 (루틴 이름은 Unicode 소문자로 견준다)
fn created(model: &SchemaModel, kind: &str, name: &str) -> bool {
    match kind {
        "TABLE" => model.tables.iter().any(|t| t.name == name),
        "VIEW" => model.views.iter().any(|v| v.name == name),
        _ => {
            let kind = if kind == "FUNCTION" {
                RoutineKind::Function
            } else {
                RoutineKind::Procedure
            };
            let name = name.to_lowercase();
            model
                .routines
                .iter()
                .any(|r| r.kind == kind && r.name.to_lowercase() == name)
        }
    }
}

/// 끊긴 문장의 객체 이름 (테이블·뷰·루틴). 알 수 없으면 None
fn object_name_of(ddl: &str) -> Option<String> {
    if let Some(m) = ROUTINE_RE.captures(ddl) {
        return Some(quoted_or_word(&m, 2, 3));
    }
    NAME_RE
        .captures(ddl)
        .and_then(|m| m.get(1))
        .map(|g| unquote(g.as_str()))
}

/// 백틱 이름 묶음(`` 는 ` 로) 또는 단어 묶음
fn quoted_or_word(m: &Captures, quoted: usize, word: usize) -> String {
    match m.get(quoted) {
        Some(g) => unquote(g.as_str()),
        None => m
            .get(word)
            .map_or_else(String::new, |g| g.as_str().to_owned()),
    }
}

fn unquote(name: &str) -> String {
    name.replace("``", "`")
}

/// 문자열·주석 밖의 CREATE 토큰. 끊긴 마지막 문장은 토큰으로 못 나눌 수 있어, 그때는 원문에 CREATE 가 있는지로 본다
fn has_create_token(ddl: &str) -> Result<bool, CoreError> {
    match tokenize(ddl) {
        Ok(toks) => Ok(toks
            .iter()
            .any(|t| t.t == TokenType::Word && t.v.to_uppercase() == "CREATE")),
        Err(e) if e.kind == "LexError" => Ok(CREATE_WORD_RE.is_match(ddl)),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests;
