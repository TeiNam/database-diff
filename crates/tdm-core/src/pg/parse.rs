//! td-export 0.1.54+ PostgreSQL `.sql` → PG 모델·경고·완전성 증거.
//! 문장을 머리 키워드로 가르고, 객체마다 딸린 원문 문장을 파일 순서로 모은 뒤 끝에서 출력기 결과와 바이트 비교한다.
//! 같으면 모델이 원문을 그대로 나타낸다는 뜻이고, 다르면 RoundTrip 경고와 함께 원문을 rawDdl 로 남긴다.
//! td-export 는 키워드를 대문자·빈칸 하나로 쓰고 이름을 늘 `"스키마"."이름"` 으로 한정하므로 그 모양만 받는다
use std::collections::{HashMap, HashSet};
use std::mem;

use serde::{Deserialize, Serialize};

use super::evidence::{FailedPart, Failure, PgFacts, dump_evidence};
use super::key::object_key;
use super::lexer::{
    ItemKind, ScanItem, TokenKind, has_unsafe_form, read_ident, read_qualified, scan, tokens,
};
use super::model::*;
use super::print::{
    print_extension, print_routine, print_sequence, print_table, print_type, print_view,
};
use super::{HEADER_SETS, TRAILER};
use crate::completeness::Cut;
use crate::model::{EvidenceLevel, UNIDENTIFIED_NAME, literal};
use crate::parse_dump::{ParseWarning, ParseWarningCode, ParseWarningKind, ROUND_TRIP, warning};

mod objects;
mod relation;

use relation::Action;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PgParsedDump {
    pub model: PgSchemaModel,
    pub warnings: Vec<ParseWarning>,
}

const PREAMBLE_LABEL: &str = "/* Extensions, Types, Sequences & Functions */";
const AFTER_TABLES_LABEL: &str = "/* Functions using table row types */";
const FOREIGN_KEYS_LABEL: &str = "/* Foreign Keys */";
const TABLE_LABEL: (&str, &str) = ("/* Table : ", " */");
const DATABASE_LABEL: (&str, &str) = ("/* Database : ", " */");
/// 조회에 실패한 DDL 자리 표시 `/* DDL 조회 실패 — 실행 로그의 경고를 확인하세요 */` 의 앞부분
const MARKER_PREFIX: &str = "/* DDL 조회 실패";
const SCHEMA_HEAD: &str = "CREATE SCHEMA IF NOT EXISTS ";
const EXTENSION_HEAD: &str = "CREATE EXTENSION IF NOT EXISTS ";

const NON_SCHEMA: &str =
    "스키마 정의가 아닌 문장입니다 (td-export PostgreSQL 정의서의 문장만 받습니다)";
const UNREADABLE: &str = "td-export 출력 모양으로 읽지 못했습니다. 원문 보기로 확인하세요";
const OTHER_SCHEMA: &str = "파일 스키마가 아닌 스키마의 정의입니다. 원문 보기로 확인하세요";
const DUPLICATE: &str = "종류와 이름이 같은 객체가 앞에 있어 이 정의는 받지 않았습니다";
const UNREADABLE_PART: &str =
    "이 객체에 붙는 문장을 td-export 출력 모양으로 읽지 못했습니다. 원문 보기로 확인하세요";

/// 지금 읽는 섹션 (라벨 주석이 바꾼다)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    /// 첫 섹션 라벨 앞 — 헤더 SET 은 여기서만 받는다
    Header,
    Preamble,
    /// `/* Table : x */` 블록
    Block,
    /// `/* Functions using table row types */`
    AfterTables,
    /// `/* Foreign Keys */` — 여기서 온 제약·기본값은 `deferred`
    ForeignKeys,
}

/// 바로 앞 항목이 섹션 라벨이었으면 그 라벨 (조회 실패 표시를 그 자리에 붙인다)
enum Label {
    None,
    Preamble,
    Table(String),
}

/// 받는 문장의 머리
#[derive(Debug, Clone, Copy)]
enum Head {
    Set,
    Schema,
    Extension,
    Sequence,
    Type,
    Domain,
    AlterDomain,
    Function,
    Procedure,
    Table,
    ForeignTable,
    View,
    MaterializedView,
    /// 다른 객체(릴레이션)에 딸린 문장
    Sub(SubHead),
}

#[derive(Debug, Clone, Copy)]
enum SubHead {
    AlterTable,
    AlterForeignTable,
    Index,
    AlterSequence,
    CommentOnRelation,
    CommentOnColumn,
}

const HEADS: [(&str, Head); 23] = [
    ("SET ", Head::Set),
    (SCHEMA_HEAD, Head::Schema),
    (EXTENSION_HEAD, Head::Extension),
    ("CREATE SEQUENCE ", Head::Sequence),
    ("CREATE TYPE ", Head::Type),
    ("CREATE DOMAIN ", Head::Domain),
    ("ALTER DOMAIN ", Head::AlterDomain),
    ("CREATE OR REPLACE FUNCTION ", Head::Function),
    ("CREATE OR REPLACE PROCEDURE ", Head::Procedure),
    ("CREATE TABLE ", Head::Table),
    ("CREATE FOREIGN TABLE ", Head::ForeignTable),
    ("CREATE VIEW ", Head::View),
    ("CREATE MATERIALIZED VIEW ", Head::MaterializedView),
    ("ALTER TABLE ", Head::Sub(SubHead::AlterTable)),
    (
        "ALTER FOREIGN TABLE ",
        Head::Sub(SubHead::AlterForeignTable),
    ),
    ("CREATE INDEX ", Head::Sub(SubHead::Index)),
    ("CREATE UNIQUE INDEX ", Head::Sub(SubHead::Index)),
    ("ALTER SEQUENCE ", Head::Sub(SubHead::AlterSequence)),
    ("COMMENT ON TABLE ", Head::Sub(SubHead::CommentOnRelation)),
    (
        "COMMENT ON FOREIGN TABLE ",
        Head::Sub(SubHead::CommentOnRelation),
    ),
    ("COMMENT ON VIEW ", Head::Sub(SubHead::CommentOnRelation)),
    (
        "COMMENT ON MATERIALIZED VIEW ",
        Head::Sub(SubHead::CommentOnRelation),
    ),
    ("COMMENT ON COLUMN ", Head::Sub(SubHead::CommentOnColumn)),
];

/// 릴레이션 이름이 가리키는 객체 자리 (하위 파티션은 뿌리 테이블)
#[derive(Debug, Clone, Copy)]
enum Rel {
    Table(usize),
    View(usize),
}

/// 문장 하나를 읽은 결과
enum Read {
    NonSchema,
    /// 받았지만 객체에 붙지 않는 문장 (헤더 SET·CREATE SCHEMA)
    Accepted,
    /// 이 이름의 객체 문장이다
    Object(String),
}

/// 읽은 객체와 그 객체에 딸린 원문 문장들 (파일 순서)
struct Entry<T> {
    item: T,
    /// 첫 문장의 줄
    line: usize,
    source: Vec<String>,
}

impl<T> Entry<T> {
    fn new(item: T, statement: &ScanItem) -> Self {
        Self {
            item,
            line: statement.line,
            source: vec![statement.text.clone()],
        }
    }
}

/// 파싱 실패·왕복 불일치 때 원문을 rawDdl 로 남기는 객체 (확장 밖 모두)
trait Raw {
    fn name(&self) -> &str;
    fn is_parsed(&self) -> bool;
    fn keep_raw(&mut self, raw: String);
    fn fail(&mut self, reason: &str);

    /// 이름을 아는가 (식별 불가 파싱 실패가 아니다)
    fn is_identified(&self) -> bool {
        self.is_parsed() || self.name() != UNIDENTIFIED_NAME
    }
}

macro_rules! impl_raw {
    ($($t:ty),*) => {$(
        impl Raw for $t {
            fn name(&self) -> &str {
                &self.name
            }
            fn is_parsed(&self) -> bool {
                self.parse_error.is_none()
            }
            fn keep_raw(&mut self, raw: String) {
                self.raw_ddl = Some(raw);
            }
            fn fail(&mut self, reason: &str) {
                self.parse_error = Some(reason.to_owned());
            }
        }
    )*};
}
impl_raw!(PgTable, PgView, PgRoutine, PgSequence, PgType);

/// 모델에 자리가 있는데 넣지 못한 딸린 문장. RoundTrip 으로 숨기면 하류가 그 정의를 없는 것으로 보므로, 객체를 읽지 못한
/// 것으로 두고 그 줄에 ParseError 를 낸다 (원문은 끝에서 rawDdl 로)
fn fail_part(
    object: &mut impl Raw,
    kind: ParseWarningKind,
    line: usize,
    warnings: &mut Vec<ParseWarning>,
) {
    object.fail(UNREADABLE_PART);
    let code = ParseWarningCode::ParseError;
    warnings.push(warning(code, kind, object.name(), line, UNREADABLE_PART));
}

/// 실패하지 않는다 — 문제는 경고·parseError·증거로 낸다
pub fn parse_pg_dump(text: &str) -> PgParsedDump {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let scan = scan(text);
    let mut walk = Walk::new(file_schema(&scan.items));
    let mut object = None;
    for (i, item) in scan.items.iter().enumerate() {
        match item.kind {
            ItemKind::Comment => walk.comment(item),
            ItemKind::Statement => object = walk.statement(item, scan.items.get(i + 1)),
        }
    }
    let last = scan.items.last();
    // 잘린 문장은 늘 마지막 항목이다
    walk.facts.cut = scan.cut.then(|| Cut {
        line: last.map_or(1, |i| i.line),
        object,
    });
    walk.facts.unterminated = scan.unterminated;
    walk.facts.header = has_header(&scan.items);
    walk.facts.trailer = last.is_some_and(|i| i.kind == ItemKind::Comment && i.text == TRAILER);
    walk.finish()
}

/// 파일 스키마: 헤더(첫 섹션 라벨 앞)의 `CREATE SCHEMA IF NOT EXISTS "x";`, 없으면 `/* Database : x */`
fn file_schema(items: &[ScanItem]) -> String {
    let header: Vec<&ScanItem> = (items.iter())
        .take_while(|i| i.kind == ItemKind::Statement || labeled(&i.text, DATABASE_LABEL).is_some())
        .collect();
    let created =
        (header.iter()).find_map(|i| i.text.strip_prefix(SCHEMA_HEAD).and_then(schema_name));
    created
        .or_else(|| header.iter().find_map(|i| labeled(&i.text, DATABASE_LABEL)))
        .unwrap_or_default()
}

/// td-export PG 정의서의 머리: 1행 `/* Database : x */` 와 2–5행 SET 4줄 (설계 §4.1)
fn has_header(items: &[ScanItem]) -> bool {
    let Some((label, rest)) = items.split_first() else {
        return false;
    };
    let sets = rest.iter().take(HEADER_SETS.len());
    label.line == 1
        && labeled(&label.text, DATABASE_LABEL).is_some()
        && sets.len() == HEADER_SETS.len()
        && (sets.zip(2..).zip(HEADER_SETS)).all(|((s, line), set)| s.line == line && s.text == set)
}

/// `/* 머리말 x */` 의 x
fn labeled(text: &str, (open, close): (&str, &str)) -> Option<String> {
    Some(text.strip_prefix(open)?.strip_suffix(close)?.to_owned())
}

/// `CREATE SCHEMA IF NOT EXISTS ` 뒤 `"x";` 의 x
fn schema_name(rest: &str) -> Option<String> {
    let (name, n) = read_ident(rest)?;
    (&rest[n..] == ";").then_some(name)
}

/// 파일 스키마로 한정한 이름 `"s"."x"` → (x, 뒤 글)
fn in_schema<'a>(s: &'a str, schema: &str) -> Option<(String, &'a str)> {
    let (Some(owner), name, n) = read_qualified(s)? else {
        return None;
    };
    (owner == schema).then(|| (name, &s[n..]))
}

/// 괄호·인용 밖 단어 중 `matches` 가 참인 첫 단어의 바이트 위치
fn find_top_word(s: &str, matches: impl Fn(&str) -> bool) -> Option<usize> {
    let mut depth = 0usize;
    for t in tokens(s) {
        let piece = &s[t.start..t.end];
        match t.kind {
            TokenKind::Punct if piece == "(" || piece == "[" => depth += 1,
            TokenKind::Punct if piece == ")" || piece == "]" => depth = depth.saturating_sub(1),
            TokenKind::Word if depth == 0 && matches(piece) => return Some(t.start),
            _ => {}
        }
    }
    None
}

/// 괄호·인용 밖에서 `words` 중 하나와 글자가 똑같은 단어가 처음 나오는 바이트 위치. td-export 의 절 키워드는 대문자이고
/// format_type·이름은 소문자이거나 인용돼 있어 둘이 섞이지 않는다
fn find_upper(s: &str, words: &[&str]) -> Option<usize> {
    find_top_word(s, |word| words.contains(&word))
}

/// `words` 의 첫 절이 시작하는 자리(앞 빈칸). 절이 없으면 글 끝, 빈칸 없이 붙었으면 None
fn clause_start(s: &str, words: &[&str]) -> Option<usize> {
    match find_upper(s, words) {
        None => Some(s.len()),
        Some(at) => s[..at].strip_suffix(' ').map(str::len),
    }
}

/// `s[open]` 의 `(` 와 짝인 `)` 의 바이트 위치 (문자열·인용 안의 괄호는 세지 않는다)
fn matching_paren(s: &str, open: usize) -> Option<usize> {
    if s.as_bytes().get(open) != Some(&b'(') {
        return None;
    }
    let mut depth = 0usize;
    for t in tokens(&s[open..])
        .into_iter()
        .filter(|t| t.kind == TokenKind::Punct)
    {
        match &s[open + t.start..open + t.end] {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + t.start);
                }
            }
            _ => {}
        }
    }
    None
}

/// 원문 문장들과 출력기 결과를 바이트 비교한다. 다르면 RoundTrip 경고를 내고, 파싱 실패 객체와 함께 원문을 rawDdl 로 남긴다
fn settle<T: Raw>(
    entries: Vec<Entry<T>>,
    kind: ParseWarningKind,
    warnings: &mut Vec<ParseWarning>,
    print: impl Fn(&T) -> String,
) -> Vec<T> {
    (entries.into_iter())
        .map(
            |Entry {
                 mut item,
                 line,
                 source,
             }| {
                let raw = source.join("\n");
                if item.is_parsed() {
                    if print(&item) == raw {
                        return item;
                    }
                    let name = item.name();
                    warnings.push(warning(
                        ParseWarningCode::RoundTrip,
                        kind,
                        name,
                        line,
                        ROUND_TRIP,
                    ));
                }
                item.keep_raw(raw);
                item
            },
        )
        .collect()
}

/// parse_pg_dump 의 상태 (항목 순서대로 읽는다)
struct Walk {
    schema: String,
    section: Section,
    label: Label,
    extensions: Vec<Entry<PgExtension>>,
    types: Vec<Entry<PgType>>,
    sequences: Vec<Entry<PgSequence>>,
    routines: Vec<Entry<PgRoutine>>,
    tables: Vec<Entry<PgTable>>,
    views: Vec<Entry<PgView>>,
    /// 릴레이션 이름 → 딸린 문장을 붙일 객체 (같은 이름이면 먼저 나온 것)
    relations: HashMap<String, Rel>,
    /// 받은 객체의 `object_key` — 같은 키는 먼저 나온 것만 둔다
    keys: HashSet<String>,
    warnings: Vec<ParseWarning>,
    facts: PgFacts,
    /// 지금 읽는 문장에 서버가 lexer 와 다르게 끊을 수 있는 꼴이 있다 — 그 문장의 객체는 읽지 못한 것이다
    misread: bool,
}

impl Walk {
    fn new(schema: String) -> Self {
        Self {
            schema,
            section: Section::Header,
            label: Label::None,
            extensions: Vec::new(),
            types: Vec::new(),
            sequences: Vec::new(),
            routines: Vec::new(),
            tables: Vec::new(),
            views: Vec::new(),
            relations: HashMap::new(),
            keys: HashSet::new(),
            warnings: Vec::new(),
            facts: PgFacts::default(),
            misread: false,
        }
    }

    /// 섹션 라벨·조회 실패 표시. 그 밖의 주석은 건너뛴다 (끝 표시는 마지막 항목일 때만 뜻이 있어 따로 본다)
    fn comment(&mut self, item: &ScanItem) {
        let label = mem::replace(&mut self.label, Label::None);
        let text = item.text.as_str();
        if text.starts_with(MARKER_PREFIX) {
            let part = match label {
                Label::Table(name) => FailedPart::Table(name),
                Label::Preamble => FailedPart::Preamble,
                Label::None => FailedPart::Unknown,
            };
            let line = item.line;
            self.facts.failures.push(Failure { line, part });
        } else if text == PREAMBLE_LABEL {
            self.section = Section::Preamble;
            self.label = Label::Preamble;
        } else if text == AFTER_TABLES_LABEL {
            self.section = Section::AfterTables;
        } else if text == FOREIGN_KEYS_LABEL {
            self.section = Section::ForeignKeys;
        } else if let Some(name) = labeled(text, TABLE_LABEL) {
            self.section = Section::Block;
            self.label = Label::Table(name);
        }
    }

    /// 문장 하나. 붙은 객체의 이름을 돌려준다 (잘린 끝 문장이면 증거의 objects)
    fn statement(&mut self, item: &ScanItem, next: Option<&ScanItem>) -> Option<String> {
        self.label = Label::None;
        let text = item.text.as_str();
        self.misread = has_unsafe_form(text);
        let read = match HEADS.iter().find(|(prefix, _)| text.starts_with(*prefix)) {
            Some((prefix, head)) => self.read(item, *head, &text[prefix.len()..], next),
            None => Read::NonSchema,
        };
        match read {
            Read::NonSchema => {
                self.facts.non_schema_lines.push(item.line);
                self.warnings.push(warning(
                    ParseWarningCode::NonSchema,
                    ParseWarningKind::Schema,
                    &self.schema,
                    item.line,
                    NON_SCHEMA,
                ));
                None
            }
            Read::Accepted => None,
            Read::Object(name) => (name != UNIDENTIFIED_NAME).then_some(name),
        }
    }

    fn read(&mut self, item: &ScanItem, head: Head, rest: &str, next: Option<&ScanItem>) -> Read {
        match head {
            Head::Set => self.header_set(&item.text),
            Head::Schema => self.create_schema(rest, next),
            Head::Extension => self.extension(item, rest),
            Head::Sequence => self.sequence(item, rest),
            Head::Type => self.create_type(item, rest, false),
            Head::Domain => self.create_type(item, rest, true),
            Head::AlterDomain => self.alter_domain(item, rest),
            Head::Function => self.routine(item, rest, PgRoutineKind::Function),
            Head::Procedure => self.routine(item, rest, PgRoutineKind::Procedure),
            Head::Table => self.create_table(item, rest, false),
            Head::ForeignTable => self.create_table(item, rest, true),
            Head::View => self.view(item, rest, PgViewKind::View),
            Head::MaterializedView => self.view(item, rest, PgViewKind::MaterializedView),
            Head::Sub(sub) => match relation::sub_statement(sub, rest, &item.text, &self.schema) {
                Some((target, action)) => self.attach(item, &target, action),
                None => Read::NonSchema,
            },
        }
    }

    fn header_set(&self, text: &str) -> Read {
        if self.section == Section::Header && HEADER_SETS.contains(&text) {
            Read::Accepted
        } else {
            Read::NonSchema
        }
    }

    /// 파일 스키마는 어디서든 받는다. 다른 스키마는 바로 뒤 `CREATE EXTENSION … WITH SCHEMA` 의 스키마이고 public·pg_* 가
    /// 아닐 때만 받는다 (td-export 가 확장 스키마를 먼저 만드는 문장). 어느 쪽이든 모델에 두지 않는다
    fn create_schema(&self, rest: &str, next: Option<&ScanItem>) -> Read {
        let Some(name) = schema_name(rest) else {
            return Read::NonSchema;
        };
        let extension =
            (next.and_then(|n| n.text.strip_prefix(EXTENSION_HEAD))).and_then(objects::extension);
        let makes_extension_schema = extension.is_some_and(|e| e.schema == name)
            && name != "public"
            && !name.starts_with("pg_");
        if name == self.schema || makes_extension_schema {
            Read::Accepted
        } else {
            Read::NonSchema
        }
    }

    /// 같은 kind·이름의 객체가 이미 있으면 ParseError 경고를 남기고 false (먼저 나온 것을 둔다)
    fn claim(&mut self, kind: &str, name: &str, warn: ParseWarningKind, line: usize) -> bool {
        if self.keys.insert(object_key(kind, name)) {
            return true;
        }
        let code = ParseWarningCode::ParseError;
        self.warnings
            .push(warning(code, warn, name, line, DUPLICATE));
        false
    }

    /// 읽은 객체, 또는 읽지 못했으면 ParseError 경고와 이름·사유만 둔 껍데기
    fn or_shell<T>(
        &mut self,
        parsed: Result<T, &'static str>,
        warn: ParseWarningKind,
        (name, line): (&str, usize),
        shell: impl FnOnce(String) -> T,
    ) -> T {
        let misread = self.misread;
        let parsed = parsed.and_then(|t| if misread { Err(UNREADABLE) } else { Ok(t) });
        parsed.unwrap_or_else(|reason| {
            let code = ParseWarningCode::ParseError;
            self.warnings.push(warning(code, warn, name, line, reason));
            shell(reason.to_owned())
        })
    }

    /// 이름을 아는 릴레이션이면 딸린 문장을 붙일 수 있게 둔다
    fn register(&mut self, relation: &impl Raw, rel: Rel) {
        if relation.is_identified() {
            self.relations
                .entry(relation.name().to_owned())
                .or_insert(rel);
        }
    }

    /// 객체 머리 `"s"."x"` 의 이름과 그 뒤 글. 이름을 못 읽으면 UNIDENTIFIED_NAME, 파일 스키마로 한정하지 않았으면 읽기 실패
    fn name_of<'a>(&self, rest: &'a str) -> (String, Result<&'a str, &'static str>) {
        match read_qualified(rest) {
            Some((Some(schema), name, n)) if schema == self.schema => (name, Ok(&rest[n..])),
            Some((Some(_), name, _)) => (name, Err(OTHER_SCHEMA)),
            Some((None, name, _)) => (name, Err(UNREADABLE)),
            None => (UNIDENTIFIED_NAME.to_owned(), Err(UNREADABLE)),
        }
    }

    /// 확장은 parseError 자리가 없어, 읽지 못하면 비스키마 문장이다
    fn extension(&mut self, item: &ScanItem, rest: &str) -> Read {
        let Some(extension) = objects::extension(rest).filter(|_| !self.misread) else {
            return Read::NonSchema;
        };
        let name = extension.name.clone();
        if self.claim("extension", &name, ParseWarningKind::Extension, item.line) {
            self.extensions.push(Entry::new(extension, item));
        }
        Read::Object(name)
    }

    fn sequence(&mut self, item: &ScanItem, rest: &str) -> Read {
        let (name, tail) = self.name_of(rest);
        let warn = ParseWarningKind::Sequence;
        if !self.claim("sequence", &name, warn, item.line) {
            return Read::Object(name);
        }
        let parsed = tail.and_then(|t| objects::sequence(&name, t).ok_or(UNREADABLE));
        let at = (name.as_str(), item.line);
        let sequence = self.or_shell(parsed, warn, at, |e| objects::sequence_shell(&name, e));
        self.sequences.push(Entry::new(sequence, item));
        Read::Object(name)
    }

    fn create_type(&mut self, item: &ScanItem, rest: &str, domain: bool) -> Read {
        let (name, tail) = self.name_of(rest);
        let warn = ParseWarningKind::Type;
        if !self.claim("type", &name, warn, item.line) {
            return Read::Object(name);
        }
        let parsed =
            tail.and_then(|t| objects::create_type(&name, &item.text, t, domain).ok_or(UNREADABLE));
        let at = (name.as_str(), item.line);
        let shell = |e| objects::type_shell(&name, tail.ok(), domain, e);
        let pg_type = self.or_shell(parsed, warn, at, shell);
        self.types.push(Entry::new(pg_type, item));
        Read::Object(name)
    }

    /// `ALTER DOMAIN "s"."d" ADD CONSTRAINT …;` → 그 도메인의 extra
    fn alter_domain(&mut self, item: &ScanItem, rest: &str) -> Read {
        let Some((name, tail)) = in_schema(rest, &self.schema) else {
            return Read::NonSchema;
        };
        let domain = (self.types.iter_mut())
            .find(|t| t.item.name == name && t.item.type_kind == PgTypeVariant::Domain);
        let (Some(entry), true) = (domain, tail.starts_with(" ADD CONSTRAINT ")) else {
            return Read::NonSchema;
        };
        entry.source.push(item.text.clone());
        if entry.item.parse_error.is_none() {
            match item.text.strip_suffix(';') {
                Some(statement) if !self.misread => entry.item.extra.push(statement.to_owned()),
                _ => {
                    let kind = ParseWarningKind::Type;
                    fail_part(&mut entry.item, kind, item.line, &mut self.warnings);
                }
            }
        }
        Read::Object(name)
    }

    fn routine(&mut self, item: &ScanItem, rest: &str, kind: PgRoutineKind) -> Read {
        let head = objects::routine_head(rest);
        let name = (head.as_ref()).map_or_else(|| UNIDENTIFIED_NAME.to_owned(), |h| h.name.clone());
        let warn = ParseWarningKind::Routine;
        if !self.claim(&literal(&kind), &name, warn, item.line) {
            return Read::Object(name);
        }
        let after_tables = self.section == Section::AfterTables;
        let parsed = match &head {
            None => Err(UNREADABLE),
            Some(h) if h.schema.as_deref() != Some(self.schema.as_str()) => Err(OTHER_SCHEMA),
            Some(h) => objects::routine(kind, h, &item.text, after_tables).ok_or(UNREADABLE),
        };
        let fname = head.map_or_else(String::new, |h| h.fname);
        let at = (name.as_str(), item.line);
        let shell = |e| objects::routine_shell(kind, &name, fname, after_tables, e);
        let routine = self.or_shell(parsed, warn, at, shell);
        self.routines.push(Entry::new(routine, item));
        Read::Object(name)
    }

    /// `CREATE [FOREIGN ]TABLE`. `… PARTITION OF "s"."부모" …` 는 하위 파티션이라 부모의 뿌리 테이블에 딸린다
    fn create_table(&mut self, item: &ScanItem, rest: &str, foreign: bool) -> Read {
        if let Some((_, child, n)) = read_qualified(rest)
            && let Some(of) = rest[n..].strip_prefix(" PARTITION OF ")
        {
            return match in_schema(of, &self.schema) {
                Some((parent, tail)) => self.attach(item, &parent, Action::Partition(child, tail)),
                None => Read::NonSchema,
            };
        }
        let (name, tail) = self.name_of(rest);
        let warn = ParseWarningKind::Table;
        if !self.claim("table", &name, warn, item.line) {
            return Read::Object(name);
        }
        let parsed = tail.and_then(|t| relation::create_table(&name, t, foreign).ok_or(UNREADABLE));
        let at = (name.as_str(), item.line);
        let table = self.or_shell(parsed, warn, at, |e| {
            relation::table_shell(&name, foreign, e)
        });
        self.register(&table, Rel::Table(self.tables.len()));
        self.tables.push(Entry::new(table, item));
        Read::Object(name)
    }

    fn view(&mut self, item: &ScanItem, rest: &str, kind: PgViewKind) -> Read {
        let (name, tail) = self.name_of(rest);
        let warn = ParseWarningKind::View;
        if !self.claim(&literal(&kind), &name, warn, item.line) {
            return Read::Object(name);
        }
        let parsed = tail.and_then(|t| objects::view(kind, &name, t).ok_or(UNREADABLE));
        let at = (name.as_str(), item.line);
        let view = self.or_shell(parsed, warn, at, |e| objects::view_shell(kind, &name, e));
        self.register(&view, Rel::View(self.views.len()));
        self.views.push(Entry::new(view, item));
        Read::Object(name)
    }

    fn finish(self) -> PgParsedDump {
        let Walk {
            schema,
            extensions,
            types,
            sequences,
            routines,
            tables,
            views,
            mut warnings,
            facts,
            ..
        } = self;
        let extensions = (extensions.into_iter())
            .map(|e| {
                // 확장은 rawDdl 자리가 없어 경고만 낸다
                if print_extension(&e.item) != e.source.join("\n") {
                    let kind = ParseWarningKind::Extension;
                    let code = ParseWarningCode::RoundTrip;
                    warnings.push(warning(code, kind, &e.item.name, e.line, ROUND_TRIP));
                }
                e.item
            })
            .collect();
        let w = &mut warnings;
        let sequences = settle(sequences, ParseWarningKind::Sequence, w, |s| {
            print_sequence(&schema, s)
        });
        let types = settle(types, ParseWarningKind::Type, w, print_type);
        let routines = settle(routines, ParseWarningKind::Routine, w, print_routine);
        let tables = settle(tables, ParseWarningKind::Table, w, |t| {
            print_table(&schema, t, &sequences)
        });
        let views = settle(views, ParseWarningKind::View, w, |v| print_view(&schema, v));
        // 객체마다 끝에서 낸 RoundTrip 경고도 파일 순서로 둔다
        warnings.sort_by(|a, b| a.line.total_cmp(&b.line));
        let evidence = dump_evidence(&facts);
        if evidence.level == EvidenceLevel::Incomplete && facts.non_schema_lines.is_empty() {
            let line = (facts.cut.as_ref().map(|c| c.line))
                .or_else(|| facts.failures.first().map(|f| f.line))
                .unwrap_or(1);
            let reason = evidence.reason.as_deref().unwrap_or_default();
            let (code, kind) = (ParseWarningCode::Incomplete, ParseWarningKind::Schema);
            warnings.push(warning(code, kind, &schema, line, reason));
        }
        let model = PgSchemaModel {
            dialect: PgDialect::Postgresql,
            name: schema,
            extensions,
            types,
            sequences,
            routines,
            tables,
            views,
            evidence: Some(evidence),
        };
        PgParsedDump { model, warnings }
    }
}

#[cfg(test)]
mod tests;
