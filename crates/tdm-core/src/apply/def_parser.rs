//! TS apply/def-parser.ts: 사람이 쓴 컬럼·인덱스·FK 정의를 읽는다 (ALTER TABLE ADD·MODIFY·CHANGE, CREATE TABLE, CREATE INDEX).
//! 백틱 없는 이름·소문자 키워드·컬럼 안 제약(PRIMARY KEY·UNIQUE·REFERENCES)을 받는다. 덤프용 parse_table 은 SHOW CREATE 형식만 읽으므로 따로 두고,
//! 키 파트·인덱스 옵션·FK 본문은 그 파서를 그대로 쓴다
use crate::apply::comment_length::{CommentOf, assert_comment_length};
use crate::apply::lists::split_list;
use crate::apply::normalize_mysql::{
    ER_INVALID_DEFAULT, ER_INVALID_ON_UPDATE, normalize_user_type,
};
use crate::apply::types::{
    ColumnSpec, ConstraintItem, DefaultSpec, FkItem, IndexItem, NowSpec, Position, RE_EXPORT,
    TableItem, fail,
};
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::js::{StoredNum, to_number};
use crate::lexer::{Token, TokenType};
use crate::model::{ColumnFormat, ColumnStorage, ForeignKey, Index, IndexKind};
use crate::parse_table::{index_kind, parse_foreign_key, parse_index, ref_action};

const TYPE_MODIFIERS: [&str; 5] = ["UNSIGNED", "SIGNED", "ZEROFILL", "PRECISION", "VARYING"];
const CONSTRAINT_START: [&str; 9] = [
    "PRIMARY",
    "KEY",
    "INDEX",
    "UNIQUE",
    "FULLTEXT",
    "SPATIAL",
    "CONSTRAINT",
    "FOREIGN",
    "CHECK",
];
const NOW_WORDS: [&str; 4] = ["CURRENT_TIMESTAMP", "NOW", "LOCALTIME", "LOCALTIMESTAMP"];
const INDEX_TYPES: [&str; 3] = ["BTREE", "HASH", "RTREE"];
const REFERENCES_LIST: &str = "REFERENCES 컬럼";
const FK_LISTS: [&str; 2] = ["FOREIGN KEY 컬럼", REFERENCES_LIST];
const ER_UNKNOWN_CHARACTER_SET: u32 = 1115;
const ER_UNKNOWN_COLLATION: u32 = 1273;
/// JS Number.MAX_SAFE_INTEGER
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// TS OUT_OF_SCOPE: MySQL 이 식을 다시 써서 저장하는 정의
fn out_of_scope(what: &str) -> String {
    format!(
        "{what}은(는) 1차 지원 범위가 아닙니다 (MySQL 이 식을 다시 써서 저장합니다) — {RE_EXPORT}"
    )
}

/// TS `/^\d+$/`·`/^[0-9]+$/` (ASCII 숫자만)
pub(crate) fn is_digits(v: &str) -> bool {
    !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())
}

/// JS `toUpperCase` 한 단어가 목록에 있는가
fn is_one_of(v: &str, words: &[&str]) -> bool {
    words.contains(&v.to_uppercase().as_str())
}

/// 컬럼 정의: 이름 타입 [속성…]. FIRST·AFTER 앞에서 멈춘다 (위치는 parse_position)
pub fn parse_column_spec(c: &mut Cursor) -> Result<ColumnSpec, CoreError> {
    let name = c.ident()?.to_owned();
    let type_start = c.next()?;
    let mut type_end = type_start;
    loop {
        if c.is_op("(") {
            c.next()?;
            type_end = c.close_paren()?;
            continue;
        }
        match c.peek(0) {
            Some(t) if t.t == TokenType::Word && is_one_of(&t.v, &TYPE_MODIFIERS) => {
                type_end = c.next()?;
            }
            _ => break,
        }
    }
    let written = c.src.get(type_start.bs..type_end.be).unwrap_or_default();
    let mut spec = ColumnSpec {
        name,
        r#type: normalize_user_type(written)?,
        ..ColumnSpec::default()
    };
    while !c.done() && !c.is_word(&["FIRST"]) && !c.is_word(&["AFTER"]) {
        column_attr(c, &mut spec)?;
    }
    Ok(spec)
}

fn column_attr(c: &mut Cursor, s: &mut ColumnSpec) -> Result<(), CoreError> {
    if c.accept_word(&["NOT", "NULL"]) {
        s.nullable = Some(false);
    } else if c.accept_word(&["NULL"]) {
        s.nullable = Some(true);
    } else if c.accept_word(&["DEFAULT"]) {
        s.default = Some(parse_default(c)?);
    } else if c.accept_word(&["ON", "UPDATE"]) {
        let Some(now) = now_spec(c, ER_INVALID_ON_UPDATE)? else {
            return fail("ON UPDATE 에는 CURRENT_TIMESTAMP 만 쓸 수 있습니다");
        };
        s.on_update = Some(now);
    } else if c.accept_word(&["AUTO_INCREMENT"]) {
        s.auto_increment = true;
    } else if c.accept_word(&["PRIMARY", "KEY"]) || c.accept_word(&["KEY"]) {
        s.primary_key = true;
    } else if c.accept_word(&["UNIQUE"]) {
        c.accept_word(&["KEY"]);
        s.unique = true;
    } else if c.accept_word(&["COMMENT"]) {
        let comment = c.string()?;
        // 1024자 (리뷰 11회차 Claude F1)
        assert_comment_length(CommentOf::Column, &s.name, comment)?;
        s.comment = Some(comment.to_owned());
    } else {
        return column_option(c, s);
    }
    Ok(())
}

/// 컬럼 속성의 나머지: 문자셋·콜레이션·보이기·SRID·STORAGE·COLUMN_FORMAT·컬럼 안 REFERENCES, 그리고 1차 범위 밖 속성
fn column_option(c: &mut Cursor, s: &mut ColumnSpec) -> Result<(), CoreError> {
    if c.accept_word(&["CHARACTER", "SET"]) || c.accept_word(&["CHARSET"]) {
        s.charset = Some(word_name(c, "문자셋", ER_UNKNOWN_CHARACTER_SET)?);
    } else if c.accept_word(&["COLLATE"]) {
        s.collation = Some(word_name(c, "콜레이션", ER_UNKNOWN_COLLATION)?);
    } else if c.accept_word(&["VISIBLE"]) {
        s.invisible = false;
    } else if c.accept_word(&["INVISIBLE"]) {
        s.invisible = true;
    } else if c.accept_word(&["SRID"]) {
        s.srid = Some(srid_value(c)?);
    } else if c.accept_word(&["STORAGE"]) {
        s.storage = Some(one_of(
            c,
            &[
                ("DISK", ColumnStorage::Disk),
                ("MEMORY", ColumnStorage::Memory),
            ],
        )?);
    } else if c.accept_word(&["COLUMN_FORMAT"]) {
        let formats = [
            ("FIXED", ColumnFormat::Fixed),
            ("DYNAMIC", ColumnFormat::Dynamic),
            ("DEFAULT", ColumnFormat::Default),
        ];
        s.column_format = Some(one_of(c, &formats)?);
    } else if c.accept_word(&["REFERENCES"]) {
        // MySQL 은 컬럼 안 REFERENCES 를 읽고 무시한다
        skip_references(c)?;
    } else if c.is_word(&["CHECK"]) {
        return fail(out_of_scope("CHECK 제약"));
    } else if c.is_word(&["GENERATED"]) || c.is_word(&["AS"]) {
        return fail(out_of_scope("생성 컬럼"));
    } else if c.is_word(&["SERIAL"]) {
        return fail(format!(
            "SERIAL DEFAULT VALUE 는 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        ));
    } else if c.is_word(&["BINARY"]) {
        return fail(format!(
            "컬럼 속성 BINARY 는 1차 지원 범위가 아닙니다 (COLLATE …_bin 으로 쓰면 됩니다) — {RE_EXPORT}"
        ));
    } else {
        let v = c.peek(0).map_or("", |t| t.v.as_str());
        return fail(format!("알 수 없는 컬럼 속성 '{v}'"));
    }
    Ok(())
}

/// 문자셋·콜레이션 이름: 식별자 외에 문자열('latin1')로 써도 MySQL 이 받는다. SHOW CREATE 에 따옴표 없이 찍는 값이라 ASCII `\w+` 만 받는다
/// — 아니면 'utf8mb4_bin, DROP COLUMN b' 가 DDL 로 새어 나간다
fn word_name(c: &mut Cursor, what: &str, errno: u32) -> Result<String, CoreError> {
    let name = match c.peek(0) {
        Some(t) if t.t == TokenType::String => c.next()?.v.as_str(),
        _ => c.ident()?,
    };
    let is_word = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !is_word {
        return fail(format!("알 수 없는 {what}입니다: {name} (MySQL {errno})"));
    }
    Ok(name.to_owned())
}

fn srid_value(c: &mut Cursor) -> Result<f64, CoreError> {
    let t = c.next()?;
    if t.t == TokenType::Number && is_digits(&t.v) {
        return Ok(to_number(&t.v));
    }
    fail(format!("SRID 는 0 이상의 정수여야 합니다: {}", t.v))
}

/// TS def-parser 의 oneOf: 토큰 종류와 상관없이 대문자로 견주고 ApplyFailure 다 (parse_table::one_of 는 단어만 받고 ParseError 다)
fn one_of<T: Copy>(c: &mut Cursor, values: &[(&str, T)]) -> Result<T, CoreError> {
    let v = c.next()?.v.to_uppercase();
    match values.iter().find(|(name, _)| *name == v) {
        Some(&(_, value)) => Ok(value),
        None => {
            let names: Vec<&str> = values.iter().map(|(name, _)| *name).collect();
            fail(format!("{} 가 필요합니다", names.join("|")))
        }
    }
}

fn skip_references(c: &mut Cursor) -> Result<(), CoreError> {
    c.ident()?;
    if c.accept_op(".") {
        c.ident()?;
    }
    if c.is_op("(") {
        check_list(c.paren_tokens()?, REFERENCES_LIST)?;
    }
    loop {
        if c.accept_word(&["MATCH"]) {
            c.next()?;
        } else if c.accept_word(&["ON", "DELETE"]) || c.accept_word(&["ON", "UPDATE"]) {
            ref_action(c)?;
        } else {
            return Ok(());
        }
    }
}

/// 렉서는 '1.2.3' 처럼 숫자와 점이 이어진 것도 숫자 토큰 하나로 읽는다. MySQL 이 받는 10진 리터럴(12, 1.5, 1.)만 통과시킨다 (`/^\d+(?:\.\d*)?$/`)
fn is_decimal_literal(v: &str) -> bool {
    let (int, frac) = v.split_once('.').unwrap_or((v, ""));
    is_digits(int) && frac.bytes().all(|b| b.is_ascii_digit())
}

/// TS EXPONENT_LITERAL `/[0-9.]+[eE][+-]?[0-9]+/y` 를 s 의 맨 앞에서 맞춘다 (sticky). 앞의 [0-9.]+ 은 e 를 품지 않아 가장 길게 잡으면 된다
fn exponent_literal(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    let mut at = b
        .iter()
        .take_while(|x| x.is_ascii_digit() || **x == b'.')
        .count();
    if at == 0 || !matches!(b.get(at), Some(b'e' | b'E')) {
        return None;
    }
    at += 1;
    if matches!(b.get(at), Some(b'+' | b'-')) {
        at += 1;
    }
    let digits = b
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take_while(|x| x.is_ascii_digit())
        .count();
    (digits > 0).then(|| s.get(..at + digits)).flatten()
}

/// 지수 표기 기본값: 렉서는 1e3 을 숫자 1 과 단어 e3 으로 나눈다 (MySQL 은 실수 리터럴로 읽는다). 렉서는 그대로 두고 지수 없는 숫자나 따옴표로 감싼 값으로 쓰라고 안내한다.
/// sign: 숫자 앞에 쓴 부호
fn assert_not_exponent(c: &Cursor, n: &Token, sign: &str) -> Result<(), CoreError> {
    let Some(next) = c.peek(0) else {
        return Ok(());
    };
    if next.t != TokenType::Word || next.s != n.e {
        return Ok(());
    }
    let Some(written) = exponent_literal(c.src.get(n.bs..).unwrap_or_default()) else {
        return Ok(());
    };
    fail(format!(
        "기본값의 지수 표기 숫자({sign}{written})는 읽지 못합니다 — 지수 없는 숫자로 쓰거나(1e3 → 1000) FLOAT·DOUBLE·DECIMAL 컬럼이면 따옴표로 감싸 주세요('1e3')"
    ))
}

/// DEFAULT 뒤의 값 (ALTER COLUMN … SET DEFAULT 도 쓴다)
pub fn parse_default(c: &mut Cursor) -> Result<DefaultSpec, CoreError> {
    let t = c.next()?;
    match t.t {
        TokenType::Op if t.v == "-" || t.v == "+" => {
            let n = c.next()?;
            if n.t != TokenType::Number || !is_decimal_literal(&n.v) {
                return fail(format!("기본값으로 쓸 수 없는 값입니다: {}{}", t.v, n.v));
            }
            assert_not_exponent(c, n, &t.v)?;
            let sign = if t.v == "-" { "-" } else { "" };
            return Ok(DefaultSpec::Number(format!("{sign}{}", n.v)));
        }
        TokenType::Op if t.v == "(" => return fail(out_of_scope("식 기본값 DEFAULT (…)")),
        TokenType::String => return Ok(DefaultSpec::String(t.v.clone())),
        TokenType::Number => return number_default(c, t),
        TokenType::Word => {
            let w = t.v.to_uppercase();
            match w.as_str() {
                "NULL" => return Ok(DefaultSpec::Null),
                "TRUE" | "FALSE" => {
                    return Ok(DefaultSpec::Number(
                        if w == "TRUE" { "1" } else { "0" }.into(),
                    ));
                }
                _ => {}
            }
            c.i -= 1;
            if let Some(now) = now_spec(c, ER_INVALID_DEFAULT)? {
                return Ok(DefaultSpec::Now(now));
            }
        }
        _ => {}
    }
    fail(format!(
        "기본값으로 쓸 수 없는 값입니다: {} (1차 지원 범위: 리터럴, NULL, CURRENT_TIMESTAMP)",
        t.v
    ))
}

/// 숫자 토큰 기본값: b'…' 비트, 16진수(거부), 10진 리터럴
fn number_default(c: &Cursor, t: &Token) -> Result<DefaultSpec, CoreError> {
    let v = t.v.as_str();
    if v.starts_with("b'") || v.starts_with("B'") {
        // TS `v.slice(2, -1)`
        let digits = v.get(2..v.len().saturating_sub(1)).unwrap_or_default();
        return Ok(DefaultSpec::Bit(format!("b'{digits}'")));
    }
    if ["0x", "0b", "x'", "X'"].iter().any(|p| v.starts_with(p)) {
        return fail(format!(
            "16진수 기본값은 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        ));
    }
    if !is_decimal_literal(v) {
        return fail(format!("기본값으로 쓸 수 없는 값입니다: {v}"));
    }
    assert_not_exponent(c, t, "")?;
    Ok(DefaultSpec::Number(v.to_owned()))
}

/// CURRENT_TIMESTAMP[()|(n)], NOW([n]), LOCALTIME[()], LOCALTIMESTAMP[()]. 해당하지 않으면 소비하지 않고 None.
/// errno: 자릿수가 6 을 넘을 때 MySQL 이 내는 번호 (DEFAULT 는 1067, ON UPDATE 는 1294 — 8.0.46 실측)
fn now_spec(c: &mut Cursor, errno: u32) -> Result<Option<NowSpec>, CoreError> {
    let Some(t) = c.peek(0) else {
        return Ok(None);
    };
    if t.t != TokenType::Word || !is_one_of(&t.v, &NOW_WORDS) {
        return Ok(None);
    }
    c.next()?;
    if !c.is_op("(") {
        if t.v.to_uppercase() == "NOW" {
            return fail("NOW 뒤에 () 가 필요합니다");
        }
        return Ok(Some(NowSpec { fsp: None }));
    }
    let raw = c.paren_raw()?;
    if raw.is_empty() || raw == "0" {
        return Ok(Some(NowSpec { fsp: None }));
    }
    if let [d @ b'1'..=b'6'] = raw.as_bytes() {
        return Ok(Some(NowSpec {
            fsp: Some(usize::from(d - b'0')),
        }));
    }
    let errno = if is_digits(raw) && to_number(raw) > 6.0 {
        format!(" (MySQL {errno})")
    } else {
        String::new()
    };
    fail(format!("소수 초 자릿수는 0~6 이어야 합니다: {raw}{errno}"))
}

/// FIRST·AFTER 이름 (없으면 None)
pub fn parse_position(c: &mut Cursor) -> Result<Option<Position>, CoreError> {
    if c.accept_word(&["FIRST"]) {
        return Ok(Some(Position::First));
    }
    if c.accept_word(&["AFTER"]) {
        return Ok(Some(Position::After(c.ident()?.to_owned())));
    }
    Ok(None)
}

pub fn starts_constraint(c: &Cursor) -> bool {
    c.peek(0)
        .is_some_and(|t| t.t == TokenType::Word && is_one_of(&t.v, &CONSTRAINT_START))
}

/// CREATE TABLE 괄호 안 항목 하나 (끝까지 소비한다)
pub fn parse_table_item(c: &mut Cursor) -> Result<TableItem, CoreError> {
    let item = if starts_constraint(c) {
        TableItem::Constraint(parse_constraint(c)?)
    } else {
        TableItem::Column(parse_column_spec(c)?)
    };
    if let Some(t) = c.peek(0) {
        return fail(format!("정의 뒤에 알 수 없는 내용이 있습니다: {}", t.v));
    }
    Ok(item)
}

/// 인덱스·제약 정의 (CREATE TABLE 항목, ALTER TABLE ADD 뒤)
pub fn parse_constraint(c: &mut Cursor) -> Result<ConstraintItem, CoreError> {
    let mut symbol = None;
    let is_bare = |c: &Cursor| {
        !["PRIMARY", "UNIQUE", "FOREIGN", "CHECK"]
            .iter()
            .any(|w| c.is_word(&[w]))
    };
    if c.accept_word(&["CONSTRAINT"]) && is_bare(c) {
        symbol = Some(c.ident()?.to_owned());
    }
    if c.is_word(&["CHECK"]) {
        return fail(out_of_scope("CHECK 제약 추가"));
    }
    if c.accept_word(&["PRIMARY", "KEY"]) {
        let index = Index {
            name: "PRIMARY".into(),
            ..parse_index_body(c, IndexKind::Primary, "")?
        };
        return Ok(ConstraintItem::Index(IndexItem { index, named: true }));
    }
    if c.accept_word(&["FOREIGN", "KEY"]) {
        return parse_fk(c, symbol);
    }
    let Some(kind) = index_kind(c) else {
        let at = c.peek(0).map_or("(끝)", |t| t.v.as_str());
        return fail(format!("알 수 없는 정의입니다: {at}"));
    };
    if symbol.is_some() && kind != IndexKind::Unique {
        return fail("CONSTRAINT 이름은 PRIMARY KEY·UNIQUE·FOREIGN KEY 에만 붙일 수 있습니다");
    }
    let name = if c.is_op("(") || c.is_word(&["USING"]) {
        symbol
    } else {
        Some(c.ident()?.to_owned())
    };
    let index = parse_index_body(c, kind, name.as_deref().unwrap_or(""))?;
    Ok(ConstraintItem::Index(IndexItem {
        index,
        named: name.is_some(),
    }))
}

/// FOREIGN KEY [인덱스 이름] (…) REFERENCES …
fn parse_fk(c: &mut Cursor, symbol: Option<String>) -> Result<ConstraintItem, CoreError> {
    let rest = c.toks.get(c.i..).unwrap_or_default();
    if rest
        .iter()
        .any(|t| t.t == TokenType::Word && t.v.to_uppercase() == "MATCH")
    {
        return fail(format!(
            "FK 의 MATCH 절은 1차 지원 범위가 아닙니다 (MySQL 은 읽고 무시합니다) — {RE_EXPORT}"
        ));
    }
    let index_name = if c.is_op("(") {
        None
    } else {
        Some(c.ident()?.to_owned())
    };
    for (inner, what) in top_level_lists(c).into_iter().zip(FK_LISTS) {
        check_fk_list(inner, what, c.src)?;
    }
    let fk = without_no_action(parse_foreign_key(c, symbol.as_deref().unwrap_or(""))?);
    Ok(ConstraintItem::Fk(FkItem {
        fk,
        index_name,
        named: symbol.is_some(),
    }))
}

/// SHOW CREATE 는 ON DELETE·ON UPDATE NO ACTION 을 찍지 않는다 (RESTRICT 는 찍는다 — 8.0.46·8.4.11 실측). 덤프를 읽은 모델과 같게 저장하지 않는다
fn without_no_action(fk: ForeignKey) -> ForeignKey {
    let keep = |action: Option<String>| action.filter(|a| a != "NO ACTION");
    ForeignKey {
        on_delete: keep(fk.on_delete),
        on_update: keep(fk.on_update),
        ..fk
    }
}

/// [USING x] (키 파트) [옵션…]. PRIMARY KEY 뒤의 이름은 MySQL 이 무시한다. 함수 인덱스는 1차 범위 밖.
/// 그대로 찍는 값(USING 의 인덱스 타입)은 허용 목록으로, 빈 목록·끝 쉼표·정수가 아닌 KEY_BLOCK_SIZE 는 MySQL 처럼 1064 로 거부한다.
/// 빈 COMMENT('')는 SHOW CREATE 가 찍지 않으므로 남기지 않는다 (8.0.46·8.4.11 실측, 리뷰 2회차 M-1)
pub fn parse_index_body(c: &mut Cursor, kind: IndexKind, name: &str) -> Result<Index, CoreError> {
    if kind == IndexKind::Primary && !c.is_op("(") && !c.is_word(&["USING"]) {
        c.ident()?;
    }
    let using = parse_using(c)?;
    // 닫히지 않았으면 없다 — parse_index 가 ParseError 를 낸다
    let key_parts = if c.is_op("(") {
        top_level_lists(c).into_iter().next()
    } else {
        None
    };
    if let Some(parts) = key_parts {
        check_list(parts, "키 파트")?;
    }
    let parsed = parse_index(c, kind, name)?;
    if let Some(comment) = &parsed.comment {
        let of = if kind == IndexKind::Primary {
            "PRIMARY"
        } else {
            name
        };
        // 1024자 (리뷰 11회차 Claude F1)
        assert_comment_length(CommentOf::Index, of, comment)?;
    }
    let comment = parsed.comment.clone().filter(|s| !s.is_empty());
    let index = Index { comment, ..parsed };
    if let Some(written) = &index.using {
        // 키 파트 뒤에 쓴 USING (parse_table 은 \w+ 만 본다)
        if !INDEX_TYPES.contains(&written.as_str()) {
            return bad_index_type(written);
        }
    }
    assert_no_key_block_size(index.key_block_size)?;
    if index.parts.iter().any(|p| p.expr.is_some()) {
        return fail(out_of_scope("함수 인덱스"));
    }
    Ok(match (using, &index.using) {
        (Some(front), None) => Index {
            using: Some(front),
            ..index
        },
        _ => index,
    })
}

/// MySQL 은 인덱스의 KEY_BLOCK_SIZE 를 테이블에 KEY_BLOCK_SIZE 가 있을 때만 저장하고 문장 순서에 따라 달라진다 — 정수면 1차 범위 밖, 아니면 1064
fn assert_no_key_block_size(size: StoredNum) -> Result<(), CoreError> {
    match size {
        StoredNum::Absent => Ok(()),
        StoredNum::Num(x) if x.fract() == 0.0 && x.abs() <= MAX_SAFE_INTEGER => fail(format!(
            "인덱스의 KEY_BLOCK_SIZE 는 1차 지원 범위가 아닙니다 (MySQL 은 테이블 KEY_BLOCK_SIZE 가 있을 때만 저장합니다) — {RE_EXPORT}"
        )),
        _ => fail("KEY_BLOCK_SIZE 는 정수여야 합니다 (MySQL 1064)"),
    }
}

fn bad_index_type<T>(value: &str) -> Result<T, CoreError> {
    fail(format!(
        "인덱스 타입은 BTREE·HASH·RTREE 만 쓸 수 있습니다: {value} (MySQL 1064)"
    ))
}

/// [USING x]: 있으면 소비해 인덱스 타입(대문자)을 돌려준다. 그대로 찍는 값이라 따옴표 없는 키워드만 받는다 (MySQL 은 `BTREE`·'BTREE' 도 1064).
/// CREATE INDEX 의 이름 뒤 USING 도 이 함수로 읽는다
pub fn parse_using(c: &mut Cursor) -> Result<Option<String>, CoreError> {
    if !c.accept_word(&["USING"]) {
        return Ok(None);
    }
    let t = c.next()?;
    let upper = t.v.to_uppercase();
    if t.t == TokenType::Word && INDEX_TYPES.contains(&upper.as_str()) {
        return Ok(Some(upper));
    }
    bad_index_type(&t.v)
}

/// c.i 부터 깊이 0 인 `( … )` 목록들의 안쪽 토큰 (소비하지 않는다)
fn top_level_lists<'a>(c: &Cursor<'a>) -> Vec<&'a [Token]> {
    let mut lists = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (i, t) in c.toks.iter().enumerate().skip(c.i) {
        if t.t != TokenType::Op {
            continue;
        }
        if t.v == "(" {
            if depth == 0 {
                start = i + 1;
            }
            depth += 1;
        } else if t.v == ")" && depth > 0 {
            depth -= 1;
            if depth == 0 {
                lists.push(&c.toks[start..i]);
            }
        }
    }
    lists
}

/// 키 파트·FK 컬럼 목록의 모양만 본다 (빈 목록·빈 항목·끝 쉼표는 MySQL 처럼 1064). 항목을 읽는 일은 parse_table 이 한다
fn check_list(inner: &[Token], what: &str) -> Result<(), CoreError> {
    split_list(inner, what).map(|_| ())
}

/// FK 컬럼 목록: 공용 파서는 따옴표 없는 숫자 시작 이름(6ref — 렉서는 숫자와 단어로 나눈다)을 '식별자 목록 필요' 로만 거부하므로,
/// 다른 이름 자리처럼 백틱으로 감싸라고 안내한다 (Cursor::ident, 리뷰 10회차 Claude 참고 1)
fn check_fk_list(inner: &[Token], what: &str, src: &str) -> Result<(), CoreError> {
    for item in split_list(inner, what)? {
        if item.first().is_some_and(|t| t.t == TokenType::Number) {
            Cursor::new(item, src).ident()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
