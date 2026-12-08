//! parse-table.ts: SHOW CREATE TABLE 출력 → Table 모델
use crate::cursor::{Cursor, split_top_level};
use crate::error::CoreError;
use crate::js::{StoredNum, js_trim_end, to_number};
use crate::lexer::{Token, TokenType, quote_ident, quote_string, tokenize};
use crate::model::{
    Check, Column, ColumnFormat, ColumnStorage, Fidelity, ForeignKey, Generated, Index, IndexKind,
    IndexPart, PartitionDef, Partitioning, Table, TableKind, TableOption,
};
use crate::normalize::normalize_type;
use crate::sql_safety::{assert_data_type, assert_expression, assert_on_update, assert_word};

/// 컬럼 타입이 끝나고 속성이 시작됨을 알리는 단어
const COLUMN_ATTRS: &[&str] = &[
    "CHARACTER",
    "CHARSET",
    "COLLATE",
    "GENERATED",
    "AS",
    "NOT",
    "NULL",
    "DEFAULT",
    "ON",
    "AUTO_INCREMENT",
    "COMMENT",
    "INVISIBLE",
    "VISIBLE",
    "SRID",
    "COLUMN_FORMAT",
    "STORAGE",
    "VIRTUAL",
    "STORED",
    "PRIMARY",
    "UNIQUE",
    "KEY",
    "CHECK",
    "REFERENCES",
];

pub const REF_ACTIONS: &[&[&str]] = &[
    &["SET", "NULL"],
    &["SET", "DEFAULT"],
    &["NO", "ACTION"],
    &["CASCADE"],
    &["RESTRICT"],
];

/// 따옴표 없이 찍는 식별자형 테이블 옵션 값 (\w+ 만 허용). 그 밖의 문자열 값은 문자열로 다시 인용한다
const WORD_OPTIONS: &[&str] = &[
    "ENGINE",
    "DEFAULT CHARSET",
    "CHARSET",
    "DEFAULT CHARACTER SET",
    "CHARACTER SET",
    "COLLATE",
    "DEFAULT COLLATE",
    "ROW_FORMAT",
    "INSERT_METHOD",
    "SECONDARY_ENGINE",
];

const STORAGES: &[(&str, ColumnStorage)] = &[
    ("DISK", ColumnStorage::Disk),
    ("MEMORY", ColumnStorage::Memory),
];
const COLUMN_FORMATS: &[(&str, ColumnFormat)] = &[
    ("FIXED", ColumnFormat::Fixed),
    ("DYNAMIC", ColumnFormat::Dynamic),
    ("DEFAULT", ColumnFormat::Default),
];

/// 파티션 절 앞에 '/*!NNNNN' 이 없을 때의 버전
const DEFAULT_PARTITION_VERSION: &str = "50100";

pub fn parse_create_table(ddl: &str) -> Result<Table, CoreError> {
    let mut toks = tokenize(ddl)?;
    if toks
        .last()
        .is_some_and(|t| t.t == TokenType::Op && t.v == ";")
    {
        toks.pop();
    }
    let mut c = Cursor::new(&toks, ddl);
    c.expect_word(&["CREATE"])?;
    c.accept_word(&["TEMPORARY"]);
    c.expect_word(&["TABLE"])?;
    c.accept_word(&["IF", "NOT", "EXISTS"]);
    let mut table = Table {
        kind: TableKind::Table,
        name: c.ident()?.to_owned(),
        columns: Vec::new(),
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
        checks: Vec::new(),
        options: Vec::new(),
        partition: None,
        fidelity: Fidelity::Full,
        unknown: None,
        comparable_options: None,
        parse_error: None,
        raw_ddl: None,
    };
    match parse_body(&mut c, &mut table) {
        // 값 검사 실패는 바깥 커서 자리의 ParseError 로 낸다 (TS 와 같다)
        Err(e) if e.kind == "UnsafeValueError" => Err(c.error(&e.message, None)),
        Err(e) => Err(e),
        Ok(()) => Ok(table),
    }
}

fn parse_body(c: &mut Cursor, t: &mut Table) -> Result<(), CoreError> {
    for item in split_top_level(c.paren_tokens()?) {
        parse_item(&mut Cursor::new(item, c.src), t)?;
    }
    parse_tail(c, t)
}

fn parse_item(c: &mut Cursor, t: &mut Table) -> Result<(), CoreError> {
    if c.peek(0).is_some_and(|tok| tok.t == TokenType::Ident) {
        t.columns.push(parse_column(c)?);
        return Ok(());
    }
    if c.accept_word(&["PRIMARY", "KEY"]) {
        t.indexes
            .push(parse_index(c, IndexKind::Primary, "PRIMARY")?);
        return Ok(());
    }
    if let Some(kind) = index_kind(c) {
        let name = c.ident()?;
        t.indexes.push(parse_index(c, kind, name)?);
        return Ok(());
    }
    if c.accept_word(&["CONSTRAINT"]) {
        let name = c.ident()?;
        if c.accept_word(&["FOREIGN", "KEY"]) {
            t.foreign_keys.push(parse_foreign_key(c, name)?);
            return Ok(());
        }
        if c.accept_word(&["CHECK"]) {
            t.checks.push(parse_check(c, name)?);
            return Ok(());
        }
    }
    Err(c.error("알 수 없는 테이블 요소", None))
}

fn parse_column(c: &mut Cursor) -> Result<Column, CoreError> {
    let name = c.ident()?;
    let Some(type_start) = c.peek(0) else {
        return Err(c.error("컬럼 타입 필요", None));
    };
    let mut type_end = type_start;
    while let Some(t) = c.peek(0) {
        if t.t == TokenType::Word && COLUMN_ATTRS.contains(&t.v.to_uppercase().as_str()) {
            break;
        }
        if t.t == TokenType::Op && t.v == "(" {
            c.next()?;
            type_end = c.close_paren()?;
            continue;
        }
        type_end = c.next()?;
    }
    let raw_type = c.src.get(type_start.bs..type_end.be).unwrap_or_default();
    let mut col = Column {
        name: name.to_owned(),
        r#type: normalize_type(assert_data_type(raw_type)?),
        charset: None,
        collation: None,
        generated: None,
        nullable: true,
        srid: StoredNum::Absent,
        storage: None,
        column_format: None,
        invisible: false,
        default: None,
        on_update: None,
        auto_increment: false,
        comment: None,
        unknown: None,
    };
    while !c.done() {
        parse_column_attr(c, &mut col)?;
    }
    Ok(col)
}

fn parse_column_attr(c: &mut Cursor, col: &mut Column) -> Result<(), CoreError> {
    if c.accept_word(&["CHARACTER", "SET"]) || c.accept_word(&["CHARSET"]) {
        col.charset = Some(assert_word(&c.next()?.v, "CHARACTER SET")?.to_owned());
    } else if c.accept_word(&["COLLATE"]) {
        col.collation = Some(assert_word(&c.next()?.v, "COLLATE")?.to_owned());
    } else if c.accept_word(&["GENERATED", "ALWAYS", "AS"]) || c.accept_word(&["AS"]) {
        let expr = assert_expression(c.paren_raw()?, "생성 컬럼 식", false)?.to_owned();
        let stored = c.accept_word(&["STORED"]);
        if !stored {
            c.accept_word(&["VIRTUAL"]);
        }
        col.generated = Some(Generated { expr, stored });
    } else if c.accept_word(&["NOT", "NULL"]) {
        col.nullable = false;
    } else if c.accept_word(&["NULL"]) {
        col.nullable = true;
    } else if c.accept_word(&["SRID"]) {
        col.srid = StoredNum::Num(to_number(&c.next()?.v));
    } else if c.accept_word(&["STORAGE"]) {
        col.storage = Some(one_of(c, STORAGES)?);
    } else if c.accept_word(&["COLUMN_FORMAT"]) {
        col.column_format = Some(one_of(c, COLUMN_FORMATS)?);
    } else if c.accept_word(&["INVISIBLE"]) {
        col.invisible = true;
    } else if c.accept_word(&["VISIBLE"]) {
        col.invisible = false;
    } else if c.accept_word(&["DEFAULT"]) {
        col.default = Some(assert_expression(c.value_raw()?, "DEFAULT", false)?.to_owned());
    } else if c.accept_word(&["ON", "UPDATE"]) {
        col.on_update = Some(assert_on_update(c.value_raw()?)?.to_owned());
    } else if c.accept_word(&["AUTO_INCREMENT"]) {
        col.auto_increment = true;
    } else if c.accept_word(&["COMMENT"]) {
        col.comment = Some(c.string()?.to_owned());
    } else {
        return Err(unknown_here(c, "알 수 없는 컬럼 속성"));
    }
    Ok(())
}

/// `알 수 없는 … '토큰'` 오류 (지금 토큰 자리)
fn unknown_here(c: &Cursor, what: &str) -> CoreError {
    let v = c.peek(0).map_or("", |t| t.v.as_str());
    c.error(&format!("{what} '{v}'"), None)
}

/// TS `oneOf`: 다음 토큰이 values 의 이름 중 하나인 단어여야 한다 (Unicode 대문자로 견준다)
pub(crate) fn one_of<T: Copy>(c: &mut Cursor, values: &[(&str, T)]) -> Result<T, CoreError> {
    let t = c.next()?;
    let v = t.v.to_uppercase();
    match values.iter().find(|(name, _)| *name == v) {
        Some(&(_, value)) if t.t == TokenType::Word => Ok(value),
        _ => {
            let names: Vec<&str> = values.iter().map(|(name, _)| *name).collect();
            Err(c.error(&format!("{} 필요", names.join("|")), Some(t)))
        }
    }
}

pub fn index_kind(c: &mut Cursor) -> Option<IndexKind> {
    if c.accept_word(&["KEY"]) || c.accept_word(&["INDEX"]) {
        return Some(IndexKind::Index);
    }
    let kinds = [
        ("UNIQUE", IndexKind::Unique),
        ("FULLTEXT", IndexKind::Fulltext),
        ("SPATIAL", IndexKind::Spatial),
    ];
    let (_, kind) = kinds.into_iter().find(|(word, _)| c.accept_word(&[word]))?;
    if !c.accept_word(&["KEY"]) {
        c.accept_word(&["INDEX"]);
    }
    Some(kind)
}

pub fn parse_index(c: &mut Cursor, kind: IndexKind, name: &str) -> Result<Index, CoreError> {
    let mut index = Index {
        name: name.to_owned(),
        kind,
        parts: parse_index_parts(c)?,
        using: None,
        key_block_size: StoredNum::Absent,
        parser: None,
        comment: None,
        invisible: false,
        unknown: None,
    };
    while !c.done() {
        if c.accept_word(&["USING"]) {
            index.using = Some(assert_word(&c.next()?.v, "USING")?.to_uppercase());
        } else if c.accept_word(&["KEY_BLOCK_SIZE"]) {
            c.accept_op("=");
            index.key_block_size = StoredNum::Num(to_number(&c.next()?.v));
        } else if c.accept_word(&["WITH", "PARSER"]) {
            index.parser = Some(c.ident()?.to_owned());
        } else if c.accept_word(&["COMMENT"]) {
            index.comment = Some(c.string()?.to_owned());
        } else if c.accept_word(&["INVISIBLE"]) {
            index.invisible = true;
        } else if c.accept_word(&["VISIBLE"]) {
            index.invisible = false;
        } else {
            return Err(unknown_here(c, "알 수 없는 인덱스 옵션"));
        }
    }
    Ok(index)
}

fn parse_index_parts(c: &mut Cursor) -> Result<Vec<IndexPart>, CoreError> {
    let src = c.src;
    split_top_level(c.paren_tokens()?)
        .into_iter()
        .map(|toks| {
            let mut p = Cursor::new(toks, src);
            let mut part = IndexPart {
                column: None,
                expr: None,
                length: None,
                desc: false,
            };
            if p.is_op("(") {
                part.expr = Some(assert_expression(p.paren_raw()?, "인덱스 식", false)?.to_owned());
            } else {
                part.column = Some(p.ident()?.to_owned());
                if p.is_op("(") {
                    part.length = Some(prefix_length(&mut p)?);
                }
            }
            part.desc = p.accept_word(&["DESC"]);
            if !part.desc {
                p.accept_word(&["ASC"]);
            }
            if !p.done() {
                return Err(p.error("알 수 없는 키 파트", None));
            }
            Ok(part)
        })
        .collect()
}

/// `/^\d+$/` (ASCII 숫자) 만 길이로 읽는다
fn prefix_length(c: &mut Cursor) -> Result<f64, CoreError> {
    let raw = c.paren_raw()?;
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(c.error(&format!("키 파트 길이가 정수가 아닙니다: {raw}"), None));
    }
    Ok(to_number(raw))
}

fn ident_list(c: &mut Cursor) -> Result<Vec<String>, CoreError> {
    split_top_level(c.paren_tokens()?)
        .into_iter()
        .map(|toks| match toks {
            [t] => Ok(t.v.clone()),
            // 빈 묶음이면 TS 처럼 지금 토큰 자리다 (toks[0] 이 undefined 라 기본값을 쓴다)
            _ => Err(c.error("식별자 목록 필요", toks.first())),
        })
        .collect()
}

pub fn parse_foreign_key(c: &mut Cursor, name: &str) -> Result<ForeignKey, CoreError> {
    let columns = ident_list(c)?;
    c.expect_word(&["REFERENCES"])?;
    let mut ref_table = c.ident()?;
    let mut ref_schema = None;
    if c.accept_op(".") {
        ref_schema = Some(ref_table);
        ref_table = c.ident()?;
    }
    let mut fk = ForeignKey {
        name: name.to_owned(),
        columns,
        // TS `if (refSchema)`: 빈 이름은 없는 것으로 본다
        ref_schema: ref_schema.filter(|s| !s.is_empty()).map(str::to_owned),
        ref_table: ref_table.to_owned(),
        ref_columns: ident_list(c)?,
        on_delete: None,
        on_update: None,
    };
    while !c.done() {
        if c.accept_word(&["ON", "DELETE"]) {
            fk.on_delete = Some(ref_action(c)?);
        } else if c.accept_word(&["ON", "UPDATE"]) {
            fk.on_update = Some(ref_action(c)?);
        } else {
            return Err(c.error("알 수 없는 FK 옵션", None));
        }
    }
    Ok(fk)
}

pub fn ref_action(c: &mut Cursor) -> Result<String, CoreError> {
    for words in REF_ACTIONS {
        if c.accept_word(words) {
            return Ok(words.join(" "));
        }
    }
    Err(c.error("참조 동작 필요", None))
}

fn parse_check(c: &mut Cursor, name: &str) -> Result<Check, CoreError> {
    let expr = assert_expression(c.paren_raw()?, "CHECK 식", false)?.to_owned();
    let enforced = !c.accept_word(&["NOT", "ENFORCED"]);
    c.accept_word(&["ENFORCED"]);
    if !c.done() {
        return Err(c.error("알 수 없는 CHECK 옵션", None));
    }
    Ok(Check {
        name: name.to_owned(),
        expr,
        enforced,
    })
}

/// ')' 뒤: 테이블 옵션과 파티션 절
fn parse_tail(c: &mut Cursor, t: &mut Table) -> Result<(), CoreError> {
    const PARTITION_BY: &[&str] = &["PARTITION", "BY"];
    while !c.done() && !c.is_word(PARTITION_BY) {
        let mut words = Vec::new();
        while c.peek(0).is_some_and(|tok| tok.t == TokenType::Word) && !c.is_word(PARTITION_BY) {
            words.push(c.next()?.v.to_uppercase());
        }
        if words.is_empty() {
            return Err(c.error("테이블 옵션 필요", None));
        }
        c.accept_op("="); // TABLESPACE `x` 처럼 '=' 없는 형식 허용
        let key = words.join(" ");
        let value = option_value(c, &key)?;
        if key != "AUTO_INCREMENT" {
            t.options.push(TableOption { key, value });
        }
    }
    if let Some(first) = c.peek(0) {
        t.partition = Some(parse_partition(c, first)?);
    }
    Ok(())
}

/// 테이블 옵션 값: 식별자형(엔진·문자셋·콜레이션·행 형식)은 \w+ 만, 문자열은 다시 인용, 백틱 이름은 다시 인용, 단어·숫자는 그대로,
/// 그 밖(괄호 목록 등)은 식 규칙으로 검사한다
fn option_value(c: &mut Cursor, key: &str) -> Result<String, CoreError> {
    let at = c.i;
    let raw = c.value_raw()?;
    let first = &c.toks[at]; // value_raw 가 이 토큰부터 읽었다
    let is_single = raw.len() == first.be - first.bs;
    if WORD_OPTIONS.contains(&key) {
        let quoted = matches!(first.t, TokenType::String | TokenType::Ident);
        let value = if is_single && quoted { &first.v } else { raw };
        return Ok(assert_word(value, key)?.to_owned());
    }
    if !is_single {
        return Ok(assert_expression(raw, key, false)?.to_owned());
    }
    match first.t {
        TokenType::String => Ok(quote_string(&first.v)),
        TokenType::Ident => Ok(quote_ident(&first.v)),
        TokenType::Word => Ok(assert_word(raw, key)?.to_owned()),
        TokenType::Number => Ok(raw.to_owned()),
        TokenType::Op => Err(c.error(&format!("알 수 없는 테이블 옵션 값 '{raw}'"), Some(first))),
    }
}

/// `/\/\*!(\d+)\s*$/` 의 숫자: 절 앞 원문이 '/*!' + ASCII 숫자 + JS 공백으로 끝나면 그 숫자, 아니면 기본값
fn partition_version(before: &str) -> &str {
    let trimmed = js_trim_end(before);
    let digits_at = trimmed
        .trim_end_matches(|ch: char| ch.is_ascii_digit())
        .len();
    let digits = &trimmed[digits_at..];
    if !digits.is_empty() && trimmed[..digits_at].ends_with("/*!") {
        digits
    } else {
        DEFAULT_PARTITION_VERSION
    }
}

fn parse_partition<'a>(c: &mut Cursor<'a>, first: &'a Token) -> Result<Partitioning, CoreError> {
    let last = c.toks.last().unwrap_or(first);
    let version = partition_version(c.src.get(..first.bs).unwrap_or_default());
    c.expect_word(&["PARTITION", "BY"])?;
    let mut method = Vec::new();
    while !c.done() && !c.is_op("(") {
        method.push(c.next()?.v.to_uppercase());
    }
    let mut p = Partitioning {
        version: version.to_owned(),
        clause: c.src.get(first.bs..last.be).unwrap_or_default().to_owned(),
        method: method.join(" "),
        expr: c.paren_raw()?.to_owned(),
        count: StoredNum::Absent,
        partitions: Vec::new(),
    };
    if c.accept_word(&["PARTITIONS"]) {
        p.count = StoredNum::Num(to_number(&c.next()?.v));
    }
    while !c.done() {
        let is_list = c
            .peek(1)
            .is_some_and(|t| t.t == TokenType::Word && t.v.to_uppercase() == "PARTITION");
        if c.is_op("(") && is_list {
            p.partitions = parse_partition_list(c)?;
        } else if c.is_op("(") {
            c.paren_tokens()?; // SUBPARTITION BY … (expr) 는 clause 에만 보존
        } else {
            c.next()?;
        }
    }
    Ok(p)
}

fn parse_partition_list(c: &mut Cursor) -> Result<Vec<PartitionDef>, CoreError> {
    let src = c.src;
    split_top_level(c.paren_tokens()?)
        .into_iter()
        .map(|toks| {
            let mut pc = Cursor::new(toks, src);
            pc.expect_word(&["PARTITION"])?;
            let name = pc.ident()?.to_owned();
            let def = match (pc.peek(0), toks.last()) {
                (Some(rest), Some(end)) => src.get(rest.bs..end.be).unwrap_or_default(),
                _ => "",
            };
            Ok(PartitionDef {
                name,
                def: def.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
