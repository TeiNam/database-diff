//! apply/no-op.ts: 스키마(SHOW CREATE 결과)를 바꾸지 않아 무시하는 문장 — 이미 MySQL 에서 돈 스크립트에 흔하다 (적용한 문장 수에 세지 않는다).
//! apply_statement 가 덩어리에 문장이 하나만 있는지(assert_one_statement) 먼저 본 뒤 처리기를 부른다 — 뒤 DDL 이 함께 버려지지 않게
use crate::apply::lists::split_list;
use crate::apply::normalize_mysql::{
    canonical_charset, canonical_collation, charset_of_collation, primary_collation,
};
use crate::apply::options::option_value;
use crate::apply::state::{State, find_table, object_name};
use crate::apply::stored_call::{forget_state_changed_by, stored_function_call};
use crate::apply::types::{ApplyDefaults, RE_EXPORT, fail};
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::lexer::{Token, TokenType};

/// TS `NoOp`: 무시하는 문장의 처리기 (apply/mod.rs 의 Handler 와 같은 꼴)
pub type NoOp = fn(&mut State, &mut Cursor<'_>) -> Result<(), CoreError>;

/// 트랜잭션 제어, 데이터 문장, 권한. DDL 은 MySQL 이 암묵적으로 커밋하므로 ROLLBACK 이 되돌리지 않고, TRUNCATE 가 바꾸는 AUTO_INCREMENT 값은 비교하지 않는다
const NO_OP_WORDS: [&str; 10] = [
    "BEGIN", "COMMIT", "ROLLBACK", "INSERT", "UPDATE", "DELETE", "REPLACE", "TRUNCATE", "GRANT",
    "REVOKE",
];
/// 두 단어로 여는 무시 문장. 계정 삭제·이름 변경(DROP·RENAME USER)은 비밀번호를 담지 않는다 — CREATE·ALTER USER 는 apply/mod.rs 가 지우라고 안내한다
const NO_OP_PAIRS: [[&str; 2]; 7] = [
    ["START", "TRANSACTION"],
    ["LOCK", "TABLES"],
    ["LOCK", "TABLE"],
    ["UNLOCK", "TABLES"],
    ["UNLOCK", "TABLE"],
    ["DROP", "USER"],
    ["RENAME", "USER"],
];
/// 조회: 함수는 DDL 을 실행할 수 없어 스키마가 그대로다. 저장 함수가 바꿨을 수 있는 값은 모르는 값으로 둔다 (forget_state_changed_by).
/// CALL·PREPARE·EXECUTE 는 DDL 을 실행할 수 있어 무시하지 않는다 (지원하지 않는 문장)
const QUERY_WORDS: [&str; 6] = ["SELECT", "SHOW", "DESC", "DESCRIBE", "EXPLAIN", "DO"];
const SCHEMA_OPTION_WORDS: [&str; 6] = [
    "DEFAULT",
    "CHARACTER",
    "CHARSET",
    "COLLATE",
    "ENCRYPTION",
    "READ",
];

/// 테이블 점검 문장(ANALYZE·OPTIMIZE·CHECK·CHECKSUM TABLE)의 이름 목록 뒤에 쓸 수 있는 검사 방식 (점검 문장이 아니면 None)
fn maintenance_options(verb: &str) -> Option<&'static [&'static str]> {
    match verb {
        "ANALYZE" | "OPTIMIZE" => Some(&[]),
        "CHECK" => Some(&[
            "FOR", "UPGRADE", "QUICK", "FAST", "MEDIUM", "EXTENDED", "CHANGED",
        ]),
        "CHECKSUM" => Some(&["QUICK", "EXTENDED"]),
        _ => None,
    }
}

/// 무시하는 문장의 처리기 (아니면 None). 처리기는 MySQL 이 거부하거나 1차에서 받지 않는 꼴만 거부한다
pub fn no_op_handler(c: &Cursor) -> Option<NoOp> {
    let first = c.peek(0).filter(|t| t.t == TokenType::Word)?;
    let word = first.v.to_uppercase();
    if QUERY_WORDS.contains(&word.as_str()) {
        return Some(ignore_query);
    }
    if NO_OP_WORDS.contains(&word.as_str())
        || NO_OP_PAIRS.iter().any(|pair| c.is_word(pair))
        || is_flush(c)
    {
        return Some(ignore_statement);
    }
    if is_maintenance(c, &word) {
        return Some(check_maintained_tables);
    }
    if is_keys_toggle(c) {
        return Some(check_keys_toggle);
    }
    if c.is_word(&["ALTER", "SCHEMA"]) || c.is_word(&["ALTER", "DATABASE"]) {
        return Some(alter_schema_defaults);
    }
    if c.is_word(&["DROP", "SCHEMA"]) || c.is_word(&["DROP", "DATABASE"]) {
        return Some(drop_schema);
    }
    let creates = c.is_word(&["CREATE", "SCHEMA"]) || c.is_word(&["CREATE", "DATABASE"]);
    creates.then_some(create_schema as NoOp)
}

fn is_op(t: Option<&Token>, v: &str) -> bool {
    t.is_some_and(|t| t.t == TokenType::Op && t.v == v)
}

/// TS `isWordToken`: 단어 토큰이고 toUpperCase 가 words 가운데 하나다
fn is_word_token(t: Option<&Token>, words: &[&str]) -> bool {
    t.is_some_and(|t| t.t == TokenType::Word && words.contains(&t.v.to_uppercase().as_str()))
}

/// k 자리에서 사용자 변수 대입 ':=' 가 시작하는가 (문자열·주석 속 ':=' 는 토큰이 아니다)
fn is_assignment_at(toks: &[Token], k: usize) -> bool {
    is_op(toks.get(k), ":") && is_op(toks.get(k + 1), "=")
}

/// 조회 문장의 사용자 변수 대입(@v := …, … INTO @v)은 뒤 SET 이 읽는 저장 값과 어긋날 수 있어 받지 않는다
fn ignore_query(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let assigns = (0..c.toks.len())
        .any(|k| is_word_token(c.toks.get(k), &["INTO"]) || is_assignment_at(c.toks, k));
    if assigns {
        return fail(format!(
            "사용자 변수에 대입하는 조회 문장(:=·INTO)은 뒤 SET 이 읽는 값을 바꿀 수 있어 받지 않습니다 — {RE_EXPORT}"
        ));
    }
    forget_stored_calls(st, c);
    Ok(())
}

/// 그 밖의 무시하는 문장도 같다: 데이터 문장의 ':=' 대입은 실행하지 않으니 값을 모른다. INSERT·REPLACE 의 INTO 는 테이블을 가리켜 대입이 아니므로 ':=' 만 본다.
/// 저장 함수를 부르는 문장은 받고, 함수가 바꿨을 수 있는 값을 모르는 값으로 둔다
fn ignore_statement(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    if (0..c.toks.len()).any(|k| is_assignment_at(c.toks, k)) {
        return fail(format!(
            "사용자 변수에 대입하는 데이터 문장(:=)은 뒤 SET 이 읽는 값을 바꿀 수 있어 받지 않습니다 — {RE_EXPORT}"
        ));
    }
    forget_stored_calls(st, c);
    Ok(())
}

fn forget_stored_calls(st: &mut State, c: &Cursor) {
    let call = stored_function_call(st, c.toks, c.src);
    forget_state_changed_by(st, call.as_deref());
}

/// FLUSH PRIVILEGES·FLUSH TABLES: 권한 표를 다시 읽거나 열린 테이블을 닫을 뿐이다. 뒤에 더 쓴 꼴과 그 밖의 FLUSH 는 드물어 받지 않는다
fn is_flush(c: &Cursor) -> bool {
    c.toks.len() == 2
        && c.is_word(&["FLUSH"])
        && is_word_token(c.toks.get(1), &["PRIVILEGES", "TABLES"])
}

/// {ANALYZE|OPTIMIZE} [NO_WRITE_TO_BINLOG|LOCAL] {TABLE|TABLES} …, {CHECK|CHECKSUM} {TABLE|TABLES} … (verb: 첫 단어의 toUpperCase)
fn is_maintenance(c: &Cursor, verb: &str) -> bool {
    if maintenance_options(verb).is_none() {
        return false;
    }
    let skips_binlog = matches!(verb, "ANALYZE" | "OPTIMIZE")
        && is_word_token(c.peek(1), &["NO_WRITE_TO_BINLOG", "LOCAL"]);
    is_word_token(
        c.peek(if skips_binlog { 2 } else { 1 }),
        &["TABLE", "TABLES"],
    )
}

/// 이름 목록[, …] 과 끝의 검사 방식만 받는다 — 그 밖의 꼴(ANALYZE 의 히스토그램 절 …)은 드물어 받지 않는다.
/// 이름을 쓴 테이블이 있어야 한다: 기준 버전과 스크립트가 맞지 않으니 DISABLE KEYS 처럼 거부한다
fn check_maintained_tables(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let verb = c.next()?.v.to_uppercase();
    if !c.accept_word(&["NO_WRITE_TO_BINLOG"]) {
        c.accept_word(&["LOCAL"]);
    }
    if !c.accept_word(&["TABLE"]) {
        c.expect_word(&["TABLES"])?;
    }
    let options = maintenance_options(&verb).unwrap_or_default();
    let rest = c.toks.get(c.i..).unwrap_or_default();
    let mut end = rest.len();
    while end > 1 && is_word_token(rest.get(end - 1), options) {
        end -= 1;
    }
    for item in split_list(
        rest.get(..end).unwrap_or_default(),
        &format!("{verb} TABLE"),
    )? {
        let mut one = Cursor::new(item, c.src);
        let name = object_name(&mut one, st)?; // 다른 스키마의 테이블은 거부한다
        if let Some(t) = one.peek(0) {
            return fail(format!(
                "{verb} TABLE 은 테이블 이름과 검사 방식만 쓴 꼴만 무시합니다: {} … — {RE_EXPORT}",
                t.v
            ));
        }
        if find_table(st, name).is_none() {
            return fail(format!("테이블 `{name}` 이 없습니다 (MySQL 1146)"));
        }
    }
    Ok(())
}

/// ALTER TABLE t DISABLE KEYS·ENABLE KEYS 만 쓴 문장 (mysqldump 데이터 덤프): InnoDB 는 note 1031 만 남긴다. 다른 절과 함께 쓴 꼴은
/// ALTER TABLE 이 지원하지 않는 절로 거부한다. 이름은 t 나 db.t 다
fn is_keys_toggle(c: &Cursor) -> bool {
    let n = c.toks.len();
    let is_name = n == 5 || (n == 7 && is_op(c.toks.get(3), "."));
    let tail = |back: usize| n.checked_sub(back).and_then(|k| c.toks.get(k));
    c.is_word(&["ALTER", "TABLE"])
        && is_name
        && is_word_token(tail(2), &["DISABLE", "ENABLE"])
        && is_word_token(tail(1), &["KEYS"])
}

fn check_keys_toggle(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    c.expect_word(&["ALTER", "TABLE"])?;
    let name = object_name(c, st)?; // 다른 스키마의 테이블은 거부한다
    if find_table(st, name).is_none() {
        return fail(format!("테이블 `{name}` 이 없습니다 (MySQL 1146)"));
    }
    Ok(())
}

/// CREATE {SCHEMA|DATABASE} [IF NOT EXISTS] 이름 [옵션]: 다른 스키마는 무시한다. 현재 스키마는 이미 있어 MySQL 은 옵션도 무시한다 — 스키마 기본값은 그대로다.
/// IF NOT EXISTS 가 없으면 MySQL 은 1007 로 거부하지만 정의는 그대로라 같이 무시한다
fn create_schema(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    c.next()?;
    c.next()?;
    c.accept_word(&["IF", "NOT", "EXISTS"]);
    if c.ident()? != st.schema_name {
        return Ok(());
    }
    check_schema_options(c, SchemaVerb::Create).map(|_| ())
}

/// DROP {SCHEMA|DATABASE} [IF EXISTS] 이름: 다른 스키마는 무시한다. 현재 스키마를 지우는 스크립트는 기준 버전에 이어 적용할 수 없어 받지 않는다
fn drop_schema(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    c.next()?;
    c.next()?;
    c.accept_word(&["IF", "EXISTS"]);
    let name = c.ident()?;
    if name == st.schema_name {
        return fail(format!(
            "현재 스키마 `{name}` 를 지우는 DROP SCHEMA·DATABASE 는 받지 않습니다 (모든 객체를 지웁니다) — 스키마를 새로 만든 덤프라면 {RE_EXPORT}"
        ));
    }
    Ok(())
}

/// 현재 스키마의 ALTER {DATABASE|SCHEMA} [이름] 문자셋·콜레이션: 스키마 기본값만 바꾼다 (뒤에 문자셋 없이 만드는 테이블·루틴이 새 기본값을 쓴다).
/// 문자셋만 쓰면 그 기본 콜레이션, 콜레이션만 쓰면 그 문자셋이다. READ ONLY 는 무시하고, 다른 스키마의 ALTER 는 무시한다
fn alter_schema_defaults(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    c.next()?;
    c.next()?;
    let named = c.peek(0).is_some_and(|h| {
        h.t == TokenType::Ident
            || (h.t == TokenType::Word
                && !SCHEMA_OPTION_WORDS.contains(&h.v.to_uppercase().as_str()))
    });
    if named && c.ident()? != st.schema_name {
        return Ok(()); // 다른 스키마는 이 버전의 정의와 상관없다
    }
    if c.done() {
        return fail("ALTER SCHEMA·DATABASE 에 바꿀 옵션이 없습니다 (MySQL 1064)");
    }
    st.defaults = match check_schema_options(c, SchemaVerb::Alter)? {
        (None, None) => return Ok(()), // READ ONLY 만 바꿨다
        (None, Some(collation)) => ApplyDefaults {
            charset: charset_of_collation(&collation)?.to_owned(),
            collation,
        },
        (Some(charset), collation) => ApplyDefaults {
            collation: match collation {
                Some(collation) => collation,
                None => primary_collation(charset)?.to_owned(),
            },
            charset: charset.to_owned(),
        },
    };
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SchemaVerb {
    Create,
    Alter,
}

/// [DEFAULT] {CHARACTER SET|CHARSET} [=] 이름, [DEFAULT] COLLATE [=] 이름, [DEFAULT] ENCRYPTION [=] 'Y'|'N' (쉼표 없이 이어 쓴다). 있는 스키마여도 MySQL 은 이름을 먼저 본다
/// (모르는 문자셋 1115, 콜레이션 1273, 서로 맞지 않으면 1253). ALTER 는 스키마 기본값을 바꾸므로 문자셋·콜레이션만 받는다. 돌려주는 값: (문자셋, 콜레이션)
fn check_schema_options(
    c: &mut Cursor,
    verb: SchemaVerb,
) -> Result<(Option<&'static str>, Option<String>), CoreError> {
    let (mut charset, mut collation) = (None, None);
    while !c.done() {
        c.accept_word(&["DEFAULT"]);
        if c.accept_word(&["CHARACTER", "SET"]) || c.accept_word(&["CHARSET"]) {
            charset = Some(canonical_charset(option_value(c)?)?);
        } else if c.accept_word(&["COLLATE"]) {
            collation = Some(canonical_collation(option_value(c)?)?);
        } else if (verb == SchemaVerb::Create && c.accept_word(&["ENCRYPTION"]))
            || (verb == SchemaVerb::Alter && c.accept_word(&["READ", "ONLY"]))
        {
            option_value(c)?;
        } else {
            let at = c.peek(0).map_or("(끝)", |t| t.v.as_str());
            return fail(match verb {
                SchemaVerb::Alter => format!(
                    "ALTER SCHEMA·DATABASE 는 문자셋·콜레이션·READ ONLY 만 받습니다: {at} — {RE_EXPORT}"
                ),
                SchemaVerb::Create => format!(
                    "CREATE SCHEMA·DATABASE 의 옵션은 문자셋·콜레이션·ENCRYPTION 만 받습니다: {at} — {RE_EXPORT}"
                ),
            });
        }
    }
    if let (Some(charset), Some(collation)) = (charset, &collation)
        && charset_of_collation(collation)? != charset
    {
        return fail(format!(
            "COLLATE {collation} 은 문자셋 {charset} 의 콜레이션이 아닙니다 (MySQL 1253)"
        ));
    }
    Ok((charset, collation))
}
