//! 테이블·하위 파티션과 거기 딸린 문장: CREATE TABLE 의 컬럼·제약·꼬리, 그리고 블록과 Foreign Keys 섹션의
//! ALTER·CREATE INDEX·COMMENT 를 대상 릴레이션과 동작으로 읽어 모델에 넣는다
use super::{
    Read, Rel, Section, SubHead, Walk, clause_start, fail_part, find_top_word, in_schema,
    matching_paren,
};
use crate::model::Fidelity;
use crate::parse_dump::ParseWarningKind;
use crate::pg::lexer::{
    ScanItem, TokenKind, read_ident, read_qualified, split_top_level, tokens, unquote_literal,
};
use crate::pg::model::*;

/// 다른 객체에 딸린 문장이 하는 일. 글은 그 부분부터 문장 끝(`;` 포함)까지의 원문이다
pub(super) enum Action<'a> {
    /// `ALTER TABLE … ADD CONSTRAINT ` 뒤 `"n" def;`
    Constraint(&'a str),
    /// `ALTER TABLE … ALTER COLUMN "c" SET DEFAULT ` 뒤 `expr;`
    Default(String, &'a str),
    /// `ALTER FOREIGN TABLE … ALTER COLUMN "c" OPTIONS ` 뒤 `(…);`
    ColumnOptions(String, &'a str),
    /// `CREATE [UNIQUE ]INDEX` 의 인덱스 이름과 문장 전체
    Index(String, &'a str),
    /// `ALTER SEQUENCE … OWNED BY … ."c";` — 시퀀스 이름(파일 스키마일 때만)과 컬럼
    OwnedBy(Option<String>, String),
    /// `COMMENT ON TABLE|FOREIGN TABLE|VIEW|MATERIALIZED VIEW … IS ` 뒤 `'…';`
    Comment(&'a str),
    /// `COMMENT ON COLUMN … ."c" IS ` 뒤 `'…';`
    ColumnComment(String, &'a str),
    /// `CREATE [FOREIGN ]TABLE "s"."p" PARTITION OF "s"."부모"` 의 p 와 부모 이름 뒤 글
    Partition(String, &'a str),
}

/// 딸린 문장의 대상 릴레이션(파일 스키마)과 동작. 받는 모양이 아니면 None (비스키마 문장)
pub(super) fn sub_statement<'a>(
    head: SubHead,
    rest: &'a str,
    text: &'a str,
    schema: &str,
) -> Option<(String, Action<'a>)> {
    match head {
        SubHead::AlterTable => {
            let (target, tail) = in_schema(rest, schema)?;
            if let Some(body) = tail.strip_prefix(" ADD CONSTRAINT ") {
                return Some((target, Action::Constraint(body)));
            }
            let (column, tail) = column_name(tail.strip_prefix(" ALTER COLUMN ")?)?;
            let expr = tail.strip_prefix(" SET DEFAULT ")?;
            Some((target, Action::Default(column, expr)))
        }
        SubHead::AlterForeignTable => {
            let (target, tail) = in_schema(rest, schema)?;
            let (column, tail) = column_name(tail.strip_prefix(" ALTER COLUMN ")?)?;
            let options = tail.strip_prefix(" OPTIONS ")?;
            Some((target, Action::ColumnOptions(column, options)))
        }
        SubHead::Index => {
            let (name, n) = read_ident(rest)?;
            let on = rest[n..].strip_prefix(" ON ")?;
            let (target, _) = in_schema(on.strip_prefix("ONLY ").unwrap_or(on), schema)?;
            Some((target, Action::Index(name, text)))
        }
        SubHead::AlterSequence => {
            // 시퀀스는 다른 스키마일 수 있다 — 블록 주인인 테이블로 붙인다
            let (sequence_schema, sequence, n) = read_qualified(rest)?;
            let (table, tail) = in_schema(rest[n..].strip_prefix(" OWNED BY ")?, schema)?;
            let (column, tail) = column_name(tail.strip_prefix('.')?)?;
            let sequence = (sequence_schema.as_deref() == Some(schema)).then_some(sequence);
            (tail == ";").then_some((table, Action::OwnedBy(sequence, column)))
        }
        SubHead::CommentOnRelation => {
            let (target, tail) = in_schema(rest, schema)?;
            Some((target, Action::Comment(tail.strip_prefix(" IS ")?)))
        }
        SubHead::CommentOnColumn => {
            let (target, tail) = in_schema(rest, schema)?;
            let (column, tail) = column_name(tail.strip_prefix('.')?)?;
            let literal = tail.strip_prefix(" IS ")?;
            Some((target, Action::ColumnComment(column, literal)))
        }
    }
}

fn column_name(s: &str) -> Option<(String, &str)> {
    let (name, n) = read_ident(s)?;
    Some((name, &s[n..]))
}

impl Walk {
    /// 딸린 문장: 대상 릴레이션 객체의 원문에 더하고 모델에 넣는다. 모델에 자리가 없는 문장은 원문에만 남아 그 객체가
    /// RoundTrip 이 되고, 자리가 있는데 넣지 못하면 그 객체를 읽지 못한 것으로 둔다. 대상을 모르면 비스키마 문장이다
    pub(super) fn attach(&mut self, item: &ScanItem, target: &str, action: Action) -> Read {
        let Some(&rel) = self.relations.get(target) else {
            return Read::NonSchema;
        };
        let deferred = self.section == Section::ForeignKeys;
        match rel {
            Rel::Table(i) => {
                if let Action::Partition(child, _) = &action {
                    self.relations.entry(child.clone()).or_insert(rel);
                }
                self.tables[i].source.push(item.text.clone());
                if self.tables[i].item.parse_error.is_none() {
                    let applied = match action {
                        _ if self.misread => None,
                        Action::OwnedBy(sequence, column) => self.own(i, target, sequence, column),
                        action => apply_table(&mut self.tables[i].item, target, action, deferred),
                    };
                    if applied.is_none() {
                        let kind = ParseWarningKind::Table;
                        fail_part(
                            &mut self.tables[i].item,
                            kind,
                            item.line,
                            &mut self.warnings,
                        );
                    }
                }
                Read::Object(self.tables[i].item.name.clone())
            }
            Rel::View(i) => {
                let entry = &mut self.views[i];
                entry.source.push(item.text.clone());
                if entry.item.parse_error.is_none()
                    && (self.misread || apply_view(&mut entry.item, action).is_none())
                {
                    let kind = ParseWarningKind::View;
                    fail_part(&mut entry.item, kind, item.line, &mut self.warnings);
                }
                Read::Object(entry.item.name.clone())
            }
        }
    }

    /// `ALTER SEQUENCE q OWNED BY t.c`: q 가 이 파일의 시퀀스이고 아직 주인이 없으며 c 가 t 자신의 컬럼일 때만 넣는다.
    /// 시퀀스 주인은 모델에 자리가 있어, 넣지 못하면 None
    fn own(
        &mut self,
        table: usize,
        target: &str,
        sequence: Option<String>,
        column: String,
    ) -> Option<()> {
        let t = &self.tables[table].item;
        if t.name != target || !t.columns.iter().any(|c| c.name == column) {
            return None;
        }
        let sequence = sequence?;
        let s = (self.sequences.iter_mut())
            .find(|s| s.item.name == sequence && s.item.owned_by.is_none())?;
        let table = t.name.clone();
        s.item.owned_by = Some(PgOwnedBy { table, column });
        Some(())
    }
}

/// 문장의 대상: 테이블 자신 또는 그 하위 파티션
enum Target<'t> {
    Itself(&'t mut PgTable),
    Partition(&'t mut PgPartition),
    /// 읽지 못한 하위 파티션
    Missing,
}

fn target<'t>(t: &'t mut PgTable, name: &str) -> Target<'t> {
    if t.name == name {
        return Target::Itself(t);
    }
    match t.partitions.iter_mut().find(|p| p.name == name) {
        Some(p) => Target::Partition(p),
        None => Target::Missing,
    }
}

fn column_mut<'t>(t: &'t mut PgTable, name: &str) -> Option<&'t mut PgColumn> {
    t.columns.iter_mut().find(|c| c.name == name)
}

/// 테이블(또는 하위 파티션 `name`)에 딸린 문장을 넣는다. 모델에 자리가 없는 문장은 넣지 않고 Some 이다 (원문에만 남아
/// RoundTrip). 자리가 있는데 읽지 못하거나 넣을 곳(읽은 하위 파티션·컬럼)이 없으면 None
fn apply_table(t: &mut PgTable, name: &str, action: Action, deferred: bool) -> Option<()> {
    match action {
        Action::Constraint(body) => {
            let c = constraint(body.strip_suffix(';')?, deferred)?;
            match target(t, name) {
                Target::Itself(t) => t.constraints.push(c),
                Target::Partition(p) => p.constraints.push(c),
                Target::Missing => return None,
            }
        }
        Action::Default(column, expr) => {
            let expr = expression(expr.strip_suffix(';')?)?;
            match target(t, name) {
                Target::Itself(t) => {
                    let c = column_mut(t, &column)?;
                    c.default = Some(expr.to_owned());
                    c.default_deferred = deferred;
                }
                // 하위 파티션의 기본값은 모델에 자리가 없다
                Target::Partition(_) => {}
                Target::Missing => return None,
            }
        }
        Action::ColumnOptions(column, rest) => {
            let options = paren_content(rest.strip_suffix(';')?)?;
            match target(t, name) {
                Target::Itself(t) => column_mut(t, &column)?.fdw_options = Some(options),
                Target::Partition(p) => p.column_options.push(PgColumnOptions { column, options }),
                Target::Missing => return None,
            }
        }
        Action::Index(index, text) => {
            let def = text.strip_suffix(';')?.to_owned();
            let (name, table) = (index, name.to_owned());
            t.indexes.push(PgIndex { name, table, def });
        }
        Action::Comment(literal) => {
            let comment = comment_text(literal)?;
            match target(t, name) {
                Target::Itself(t) => t.comment = Some(comment),
                Target::Partition(p) => p.comment = Some(comment),
                Target::Missing => return None,
            }
        }
        Action::ColumnComment(column, literal) => {
            let comment = comment_text(literal)?;
            match target(t, name) {
                Target::Itself(t) => column_mut(t, &column)?.comment = Some(comment),
                // 하위 파티션의 컬럼 코멘트는 모델에 자리가 없다
                Target::Partition(_) => {}
                Target::Missing => return None,
            }
        }
        Action::Partition(child, tail) => {
            // 같은 이름의 하위 파티션은 둘 수 없다 (먼저 나온 것도 믿을 수 없다)
            if t.partitions.iter().any(|p| p.name == child) {
                return None;
            }
            t.partitions.push(partition(child, name, tail)?);
        }
        // Walk::own 이 다룬다
        Action::OwnedBy(..) => {}
    }
    Some(())
}

/// MV 의 인덱스, 뷰·MV 의 코멘트와 컬럼 코멘트. 뷰에 자리가 없는 문장은 넣지 않고 Some, 읽지 못하면 None
fn apply_view(v: &mut PgView, action: Action) -> Option<()> {
    match action {
        Action::Index(name, text) => {
            let (table, def) = (v.name.clone(), text.strip_suffix(';')?.to_owned());
            v.indexes.push(PgIndex { name, table, def });
        }
        Action::Comment(literal) => v.comment = Some(comment_text(literal)?),
        Action::ColumnComment(column, literal) => {
            let comment = comment_text(literal)?;
            v.column_comments.push(PgColumnComment { column, comment });
        }
        // 뷰에는 제약·기본값·외부 옵션·시퀀스 주인·하위 파티션 자리가 없다
        Action::Constraint(_)
        | Action::Default(..)
        | Action::ColumnOptions(..)
        | Action::OwnedBy(..)
        | Action::Partition(..) => {}
    }
    Some(())
}

/// `'…';` → 코멘트 글
fn comment_text(literal: &str) -> Option<String> {
    unquote_literal(literal.strip_suffix(';')?)
}

/// `(…)` 하나 → 괄호 안 원문
fn paren_content(s: &str) -> Option<String> {
    let close = matching_paren(s, 0)?;
    (close + 1 == s.len()).then(|| s[1..close].to_owned())
}

fn empty_table(name: &str, relkind: PgRelkind) -> PgTable {
    PgTable {
        kind: PgTableKind::Table,
        name: name.to_owned(),
        relkind,
        columns: Vec::new(),
        constraints: Vec::new(),
        indexes: Vec::new(),
        partition_by: None,
        partitions: Vec::new(),
        server: None,
        options: None,
        comment: None,
        fidelity: Fidelity::Full,
        parse_error: None,
        raw_ddl: None,
    }
}

/// 읽지 못한 테이블: 이름과 사유만 둔다 (원문은 끝에서 rawDdl 로)
pub(super) fn table_shell(name: &str, foreign: bool, reason: String) -> PgTable {
    let relkind = if foreign {
        PgRelkind::Foreign
    } else {
        PgRelkind::Ordinary
    };
    PgTable {
        parse_error: Some(reason),
        ..empty_table(name, relkind)
    }
}

/// `CREATE [FOREIGN ]TABLE "s"."t"` 뒤 ` (\n    항목,\n    …\n)` + 꼬리 + `;`. 항목은 컬럼과 `CONSTRAINT` 제약
pub(super) fn create_table(name: &str, tail: &str, foreign: bool) -> Option<PgTable> {
    if !tail.starts_with(" (") {
        return None;
    }
    let close = matching_paren(tail, 1)?;
    let entries = tail[2..close].strip_prefix('\n')?.strip_suffix('\n')?;
    let suffix = relation_suffix(tail[close + 1..].strip_suffix(';')?)?;
    let relkind = match (foreign, &suffix.partition_by, &suffix.server) {
        (true, None, Some(_)) => PgRelkind::Foreign,
        (false, Some(_), None) => PgRelkind::Partitioned,
        (false, None, None) => PgRelkind::Ordinary,
        _ => return None,
    };
    let mut columns = Vec::new();
    let mut constraints = Vec::new();
    for entry in split_top_level(entries) {
        match entry.strip_prefix("CONSTRAINT ") {
            Some(c) => constraints.push(constraint(c, false)?),
            None => columns.push(column(&entry)?),
        }
    }
    Some(PgTable {
        columns,
        constraints,
        partition_by: suffix.partition_by,
        server: suffix.server,
        options: suffix.options,
        ..empty_table(name, relkind)
    })
}

/// 릴레이션 꼬리 `[ PARTITION BY {key}][ SERVER "srv"[ OPTIONS (…)]]`
struct Suffix {
    partition_by: Option<String>,
    server: Option<String>,
    /// `OPTIONS (…)` 괄호 안
    options: Option<String>,
}

fn relation_suffix(s: &str) -> Option<Suffix> {
    let (head, server) = s.split_at(clause_start(s, &["SERVER"])?);
    let partition_by = match head {
        "" => None,
        head => Some(head.strip_prefix(" PARTITION BY ")?.to_owned()),
    };
    let (server, options) = match server {
        "" => (None, None),
        clause => server_clause(clause)?,
    };
    Some(Suffix {
        partition_by,
        server,
        options,
    })
}

/// ` SERVER "srv"[ OPTIONS (…)]` → (서버 이름, 옵션 괄호 안)
fn server_clause(s: &str) -> Option<(Option<String>, Option<String>)> {
    let rest = s.strip_prefix(" SERVER ")?;
    let (server, n) = read_ident(rest)?;
    let options = match &rest[n..] {
        "" => None,
        more => Some(paren_content(more.strip_prefix(" OPTIONS ")?)?),
    };
    Some((Some(server), options))
}

/// 하위 파티션: 부모 이름 뒤 ` {bound}[ PARTITION BY {key}][ SERVER …];` (bound 는 `FOR VALUES …` 또는 `DEFAULT`)
fn partition(name: String, of: &str, tail: &str) -> Option<PgPartition> {
    let body = tail.strip_prefix(' ')?.strip_suffix(';')?;
    let (bound, suffix) = body.split_at(clause_start(body, &["PARTITION", "SERVER"])?);
    let suffix = relation_suffix(suffix)?;
    is_bound(bound).then(|| PgPartition {
        name,
        of: of.to_owned(),
        bound: bound.to_owned(),
        partition_by: suffix.partition_by,
        server: suffix.server,
        options: suffix.options,
        column_options: Vec::new(),
        constraints: Vec::new(),
        comment: None,
    })
}

/// 하위 파티션 경계 글의 꼴 (pg_get_expr 의 relpartbound 출력). `()` 는 괄호 묶음 하나다
const BOUNDS: [&[&str]; 4] = [
    &["DEFAULT"],
    &["FOR", "VALUES", "IN", "()"],
    &["FOR", "VALUES", "FROM", "()", "TO", "()"],
    &["FOR", "VALUES", "WITH", "()"],
];

/// 경계 글의 괄호·인용 밖 토큰(낱말은 대소문자 무시, 주석은 건너뛰고, 괄호 묶음 `(…)` 은 하나)이 `BOUNDS` 의 한 꼴이고 괄호가
/// 종류까지 짝이 맞는다 — 꾸민 원문이 `PARTITION OF` 의 경계 앞에 컬럼·제약 목록 `(…)` 을, 뒤에 절을 끼우지 못한다 (설계 §8.3).
/// psql 은 `(`·`)` 만 세어 문장을 나누므로 `(2]` 는 뒤 문장을 이 문장에 붙인다. td-export 는 경계 뒤에 ` PARTITION BY …`·
/// ` SERVER …` 만 내고, 그 둘은 `partition` 이 먼저 떼어 읽는다
fn is_bound(s: &str) -> bool {
    let mut open: Vec<&str> = Vec::new();
    let mut shape: Vec<String> = Vec::new();
    for t in tokens(s) {
        let piece = &s[t.start..t.end];
        match t.kind {
            TokenKind::Space | TokenKind::Comment => {}
            TokenKind::Punct if matches!(piece, "(" | "[") => {
                if open.is_empty() {
                    shape.push(if piece == "(" { "()" } else { piece }.to_owned());
                }
                open.push(piece);
            }
            TokenKind::Punct if matches!(piece, ")" | "]") => {
                let opener = if piece == ")" { "(" } else { "[" };
                if open.pop() != Some(opener) {
                    return false;
                }
            }
            _ if !open.is_empty() => {}
            _ => shape.push(piece.to_ascii_uppercase()),
        }
    }
    open.is_empty() && BOUNDS.iter().any(|b| b[..] == shape[..])
}

/// 컬럼 줄의 타입 뒤에 오는 절 (출력 순서: COLLATE → NOT NULL → identity → 생성식|DEFAULT)
const COLUMN_CLAUSES: [&str; 5] = ["COLLATE", "CONSTRAINT", "NOT", "GENERATED", "DEFAULT"];

/// 컬럼 줄 `"c" {type}[ COLLATE x][[ CONSTRAINT "n"] NOT NULL[ NO INHERIT]][ identity][ 생성식| DEFAULT …]`
fn column(entry: &str) -> Option<PgColumn> {
    // td-export 는 컬럼 이름을 늘 인용한다 (`PRIMARY KEY (a)` 같은 이름 없는 제약을 컬럼으로 읽지 않는다)
    if !entry.starts_with('"') {
        return None;
    }
    let (name, n) = read_ident(entry)?;
    let rest = entry[n..].strip_prefix(' ')?;
    let (data_type, tail) = rest.split_at(clause_start(rest, &COLUMN_CLAUSES)?);
    if !is_format_type(data_type) {
        return None;
    }
    let (collation, tail) = collation(tail)?;
    let (not_null, tail) = not_null(tail)?;
    let (identity, tail) = identity(tail)?;
    let (generated, tail) = generated(tail)?;
    let default = match tail {
        "" => None,
        tail => Some(expression(tail.strip_prefix(" DEFAULT ")?)?.to_owned()),
    };
    let (not_null_name, not_null_no_inherit) =
        (not_null.as_ref()).map_or((None, false), |n| (n.name.clone(), n.no_inherit));
    Some(PgColumn {
        name,
        r#type: data_type.to_owned(),
        collation,
        not_null: not_null.is_some(),
        not_null_name,
        not_null_no_inherit,
        identity,
        generated,
        default,
        default_deferred: false,
        comment: None,
        fdw_options: None,
    })
}

/// format_type 글인가: 비어 있지 않고 앞뒤 빈칸이 없으며 괄호·인용 밖 단어에 대문자가 없고 절을 더하지 않는다. PG 는 대문자
/// 이름을 인용해 내고, 괄호 안 typmod(`public.geometry(Point,4326)`)는 확장이 정하는 글이라 보지 않는다
fn is_format_type(s: &str) -> bool {
    let has_upper = |word: &str| word.bytes().any(|b| b.is_ascii_uppercase());
    !s.is_empty()
        && s.trim() == s
        && find_top_word(s, has_upper).is_none()
        && !adds_clause(s, &TYPE_CLAUSES)
}

/// 타입 글에 올 수 없는 낱말: 컬럼 제약·절의 머리와 FK 동작. format_type 은 예약어 이름을 인용하고 사용자 타입은 스키마로
/// 한정해 내므로(`s.cascade`) 맞지 않는다
pub(super) const TYPE_CLAUSES: [&str; 14] = [
    "REFERENCES",
    "CHECK",
    "DEFAULT",
    "NOT",
    "NULL",
    "CONSTRAINT",
    "PRIMARY",
    "UNIQUE",
    "EXCLUDE",
    "GENERATED",
    "COLLATE",
    "USING",
    "ON",
    "CASCADE",
];

/// 기본값·생성식 글에 올 수 없는 낱말: 컬럼 제약의 머리. NOT·NULL·COLLATE 는 식에 쓰인다(`NOT false`, `NULL::integer`).
/// 비예약어 EXCLUDE·GENERATED 는 pg_get_expr 가 컬럼 이름으로 인용 없이 내고, 그것만으로는 `,`·`)` 없이 절을 열지 못한다
/// (EXCLUDE 는 컬럼 제약이 아니고, 기본값 뒤 GENERATED 는 PG 오류다)
pub(super) const EXPR_CLAUSES: [&str; 5] =
    ["REFERENCES", "CHECK", "CONSTRAINT", "PRIMARY", "UNIQUE"];

/// 기본값·생성식 글. 절을 더하면 None — 그 테이블은 읽지 못한 테이블이다
fn expression(s: &str) -> Option<&str> {
    (!adds_clause(s, &EXPR_CLAUSES)).then_some(s)
}

/// 목록 낱말 가운데 PG 의 unreserved 키워드다 (kwlist.h REL_13·17·18). 나머지는 reserved 라 이름으로 쓰면 td-export 가 늘
/// 인용한다 (ruleutils.c `quote_identifier`)
const UNRESERVED: [&str; 3] = ["EXCLUDE", "GENERATED", "CASCADE"];

/// 컬럼 정의 조각(타입·기본값·생성식 글)이 괄호·인용 밖에서 `words` 낱말(대소문자 무시)이나 `,` 를 쓰거나 괄호가 종류까지
/// 맞지 않는다 — 꾸민 원문이 ADD COLUMN·CREATE TABLE 의 컬럼 줄에 제약·절을 더한다 (설계 §8.3). 예약어는 `.` 뒤에서도 낱말로
/// 센다 — `.` 앞 토큰을 PG 처럼 읽지 않아도 된다(PG16+ 는 `1_0.` 을 숫자 상수 하나로 읽는다). 한정 이름의 `.` 뒤 unreserved
/// 낱말만 이름이고, 그 `.` 은 앞 토큰이 이름이나 `)`·`]` 일 때만이다
pub(super) fn adds_clause(s: &str, words: &[&str]) -> bool {
    let mut open: Vec<&str> = Vec::new();
    let mut after_dot = false;
    let mut after_name = false;
    for t in tokens(s) {
        let piece = &s[t.start..t.end];
        match t.kind {
            TokenKind::Space | TokenKind::Comment => continue,
            TokenKind::Punct if matches!(piece, "(" | "[") => open.push(piece),
            TokenKind::Punct if matches!(piece, ")" | "]") => {
                let opener = if piece == ")" { "(" } else { "[" };
                if open.pop() != Some(opener) {
                    return true;
                }
            }
            TokenKind::Punct if piece == "," && open.is_empty() => return true,
            TokenKind::Word
                if open.is_empty()
                    && words.iter().any(|w| piece.eq_ignore_ascii_case(w))
                    && !(after_dot && UNRESERVED.iter().any(|w| piece.eq_ignore_ascii_case(w))) =>
            {
                return true;
            }
            _ => {}
        }
        after_dot = piece == "." && after_name;
        after_name = matches!(t.kind, TokenKind::Word | TokenKind::QuotedIdent)
            || (t.kind == TokenKind::Punct && matches!(piece, ")" | "]"));
    }
    !open.is_empty()
}

/// ` COLLATE x` (x 는 `pg_catalog."C"` 같은 한정 이름 원문)
fn collation(tail: &str) -> Option<(Option<String>, &str)> {
    let Some(rest) = tail.strip_prefix(" COLLATE ") else {
        return Some((None, tail));
    };
    let (_, _, n) = read_qualified(rest)?;
    Some((Some(rest[..n].to_owned()), &rest[n..]))
}

/// 컬럼 줄의 NOT NULL (PG18 은 이름·NO INHERIT 가 붙을 수 있다)
struct NotNull {
    name: Option<String>,
    no_inherit: bool,
}

/// `[ CONSTRAINT "n"] NOT NULL[ NO INHERIT]`
fn not_null(tail: &str) -> Option<(Option<NotNull>, &str)> {
    let (name, tail) = match tail.strip_prefix(" CONSTRAINT ") {
        Some(rest) => {
            let (name, n) = read_ident(rest)?;
            (Some(name), &rest[n..])
        }
        None => (None, tail),
    };
    let Some(tail) = tail.strip_prefix(" NOT NULL") else {
        // 컬럼 줄에 이름이 붙는 제약은 NOT NULL 뿐이다
        return name.is_none().then_some((None, tail));
    };
    let (no_inherit, tail) = match tail.strip_prefix(" NO INHERIT") {
        Some(rest) => (true, rest),
        None => (false, tail),
    };
    Some((Some(NotNull { name, no_inherit }), tail))
}

/// ` GENERATED ALWAYS|BY DEFAULT AS IDENTITY[ (…)]`
fn identity(tail: &str) -> Option<(Option<PgIdentity>, &str)> {
    let (always, rest) = match (
        tail.strip_prefix(" GENERATED ALWAYS AS IDENTITY"),
        tail.strip_prefix(" GENERATED BY DEFAULT AS IDENTITY"),
    ) {
        (Some(rest), _) => (true, rest),
        (None, Some(rest)) => (false, rest),
        (None, None) => return Some((None, tail)),
    };
    if !rest.starts_with(" (") {
        let identity = PgIdentity {
            always,
            sequence_name: None,
            options: None,
        };
        return Some((Some(identity), rest));
    }
    let close = matching_paren(rest, 1)?;
    let (sequence_name, options) = identity_options(&rest[2..close])?;
    let identity = PgIdentity {
        always,
        sequence_name,
        options,
    };
    Some((Some(identity), &rest[close + 1..]))
}

/// identity 괄호 안 `[SEQUENCE NAME "s"."q"][ ]{옵션}` → (시퀀스 이름 원문, 옵션 원문)
fn identity_options(inner: &str) -> Option<(Option<String>, Option<String>)> {
    let Some(rest) = inner.strip_prefix("SEQUENCE NAME ") else {
        return Some((None, Some(inner.to_owned())));
    };
    let (_, _, n) = read_qualified(rest)?;
    let options = match &rest[n..] {
        "" => None,
        more => Some(more.strip_prefix(' ')?.to_owned()),
    };
    Some((Some(rest[..n].to_owned()), options))
}

/// ` GENERATED ALWAYS AS ({expr}) STORED|VIRTUAL`
fn generated(tail: &str) -> Option<(Option<PgGenerated>, &str)> {
    const HEAD: &str = " GENERATED ALWAYS AS ";
    if !tail.starts_with(" GENERATED ALWAYS AS (") {
        return Some((None, tail));
    }
    let close = matching_paren(tail, HEAD.len())?;
    let rest = &tail[close + 1..];
    let (stored, rest) = match (rest.strip_prefix(" STORED"), rest.strip_prefix(" VIRTUAL")) {
        (Some(rest), _) => (true, rest),
        (None, Some(rest)) => (false, rest),
        (None, None) => return None,
    };
    let expr = expression(&tail[HEAD.len() + 1..close])?.to_owned();
    Some((Some(PgGenerated { expr, stored }), rest))
}

/// pg_get_constraintdef 머리 → 종류
const CONSTRAINT_KINDS: [(&str, PgConstraintKind); 6] = [
    ("PRIMARY KEY ", PgConstraintKind::Primary),
    ("UNIQUE ", PgConstraintKind::Unique),
    ("CHECK ", PgConstraintKind::Check),
    ("EXCLUDE ", PgConstraintKind::Exclude),
    ("FOREIGN KEY ", PgConstraintKind::Foreign),
    ("NOT NULL ", PgConstraintKind::Notnull),
];

/// `CONSTRAINT ` 뒤 `"n" {def}` (끝 `;` 없이)
fn constraint(s: &str, deferred: bool) -> Option<PgConstraint> {
    let (name, n) = read_ident(s)?;
    let def = s[n..].strip_prefix(' ')?;
    let (_, kind) = CONSTRAINT_KINDS
        .iter()
        .find(|(head, _)| def.starts_with(*head))?;
    Some(PgConstraint {
        name,
        kind: *kind,
        def: def.to_owned(),
        deferred,
    })
}
