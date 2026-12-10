//! 실행 문장 가드 (설계 §5·§8.3·§8.4). 순서: 무시·충돌한 rename 매핑 → 증거 가드 → 원문을 다 읽지 못한 객체 → 안전 검사 →
//! 묶음 넓히기. 조작한 덤프가 원문 글(기본값·CHECK·뷰 본문 등)로 psql 메타명령이나 다른 문장·ALTER 절을 끼워 넣지 못하게 한다
use std::collections::HashSet;

use indexmap::IndexMap;

use super::Draft;
use crate::completeness::{UNVERIFIED_PREFIX, holds_absence_drops};
use crate::ddl::{Kind, Statement};
use crate::ddl_alter::{StatementBody, is_manual};
use crate::ddl_guard::rename_conflict;
use crate::model::SchemaEvidence;
use crate::pg::diff::PgSchemaDiff;
use crate::pg::lexer::{ItemKind, TokenKind, has_unsafe_form, psql_holds_open, scan, tokens};
use crate::pg::model::SEQUENCE_TYPES;
use crate::rename_check::IgnoredRename;

pub(super) const SAFETY_REASON: &str = "안전하게 실행할 수 없는 글이 들어 있습니다";
pub(super) const UNREAD_REASON: &str =
    "td-export 원문을 모델로 다 읽지 못한 객체라 자동으로 만들지 않습니다 — 원문 보기로 확인하세요";
const BUNDLE_REASON: &str =
    "함께 실행해야 하는 묶음의 다른 문장이 수동 확인이라 이 문장도 실행하지 않습니다";
/// 증거에 이유가 없을 때 (MySQL ddl_guard 와 같은 글)
const UNKNOWN_REASON: &str = "판정 정보가 없습니다";
/// 루틴 문장의 머리 (td-export 파일 헤더와 같은 설정)
pub(super) const ROUTINE_HEAD: &str = "SET check_function_bodies = false;";
/// 바이트 ≥ 0x80 이 든 실행 문장의 첫 머리 (td-export 파일 헤더와 같은 설정). psql 은 줄마다 세션 인코딩으로 읽는데, 서버 인코딩이
/// 될 수 없는 클라이언트 인코딩(UHC·SJIS 등)은 UTF-8 글자 뒤 바이트(닫는 `'` 등)를 가려 서버와 문장 경계를 다르게 읽는다.
/// psql 은 이 SET 을 보낸 뒤 다음 줄부터 UTF8 로 읽으므로 머리는 따로 된 줄이고 모든 머리보다 먼저다
pub(super) const ENCODING_HEAD: &str = "SET client_encoding = 'UTF8';";
/// `'…'` 문자열 안에 `\` 가 든 실행 문장의 머리 (td-export 파일 헤더와 같은 설정). standard_conforming_strings = off 세션에서는
/// `\'` 가 문자열을 닫지 않아 서버·psql 이 문장 경계를 다르게 읽는다. `ENCODING_HEAD` 다음, 루틴 머리 앞이다
pub(super) const SCS_HEAD: &str = "SET standard_conforming_strings = on;";
/// R3: 정수 값 하나가 따르는 시퀀스·identity 옵션 (생성기가 내는 꼴 — WITH·BY 를 늘 쓴다)
const VALUE_OPTIONS: [&[&str]; 5] = [
    &["START", "WITH"],
    &["INCREMENT", "BY"],
    &["MINVALUE"],
    &["MAXVALUE"],
    &["CACHE"],
];
/// R3: 값이 없는 시퀀스·identity 옵션
const FLAG_OPTIONS: [&[&str]; 4] = [
    &["CYCLE"],
    &["NO", "CYCLE"],
    &["NO", "MINVALUE"],
    &["NO", "MAXVALUE"],
];
/// R3: identity 종류를 바꾸는 동작 (`SET` 뒤)
const IDENTITY_KINDS: [&[&str]; 2] = [&["GENERATED", "ALWAYS"], &["GENERATED", "BY", "DEFAULT"]];
/// R4: 컬럼 정의에 올 수 없는 제약 낱말. 생성기는 컬럼 줄에 제약을 쓰지 않는다 — PG18 의 `CONSTRAINT "n" NOT NULL` 만 쓴다
const COLUMN_CONSTRAINTS: [&str; 4] = ["REFERENCES", "CHECK", "PRIMARY", "UNIQUE"];

pub(super) fn finish(drafts: Vec<Draft>, diff: &PgSchemaDiff) -> Vec<Statement> {
    let checked: Vec<Draft> = (hold_rename_conflicts(drafts, &diff.ignored_renames).into_iter())
        .map(|d| hold_without_evidence(d, &diff.target_evidence))
        // 다 읽지 못한 원문은 안전 검사 전에 그 이유로 돌린다 (원문 글이 검사를 어겨도 이유는 이것이다)
        .map(|d| if d.unread { d.held(UNREAD_REASON) } else { d })
        .map(hold_unsafe)
        .collect();
    let held = held_bundles(&checked);
    (checked.into_iter())
        .map(|d| match d.bundles.iter().any(|k| held.contains(k)) {
            true => d.held(BUNDLE_REASON).st,
            false => d.st,
        })
        .collect()
}

/// 수동 문장이 든 묶음. 그 묶음의 문장이 다른 묶음에도 들어 있으면 그 묶음도 수동이다 (더 늘지 않을 때까지)
fn held_bundles(drafts: &[Draft]) -> HashSet<String> {
    let mut held: HashSet<String> = (drafts.iter())
        .filter(|d| is_manual(&d.st.body))
        .flat_map(|d| d.bundles.iter().cloned())
        .collect();
    loop {
        let more: Vec<String> = (drafts.iter())
            .filter(|d| d.bundles.iter().any(|k| held.contains(k)))
            .flat_map(|d| d.bundles.iter().filter(|k| !held.contains(*k)).cloned())
            .collect();
        if more.is_empty() {
            return held;
        }
        held.extend(more);
    }
}

/// 이름 충돌·매핑 충돌로 무시한 테이블·컬럼 rename 매핑의 테이블 문장 (§8.4, MySQL ddl_guard 와 같은 규칙·사유 글).
/// 테이블마다 첫 매핑의 사유와 모든 매핑의 안내를 단다. 이미 수동인 문장은 그대로 둔다
fn hold_rename_conflicts(drafts: Vec<Draft>, ignored: &[IgnoredRename]) -> Vec<Draft> {
    let mut tables: IndexMap<&str, (String, Vec<String>)> = IndexMap::new();
    for conflict in ignored.iter().filter_map(rename_conflict) {
        for name in &conflict.names {
            let entry = (tables.entry(name)).or_insert_with(|| (conflict.why(name), vec![]));
            entry.1.push(conflict.note.clone());
        }
    }
    (drafts.into_iter())
        .map(|d| match tables.get(d.st.object.as_str()) {
            Some((why, notes)) if d.st.kind == Kind::Table && !d.st.body.comment => {
                let notes: Vec<&str> = notes.iter().map(String::as_str).collect();
                d.notes(&notes).held(why)
            }
            _ => d,
        })
        .collect()
}

/// TARGET 이 완전한 덤프라는 증거가 없으면 부재 기반 파괴 문장을, 정의가 끊겼을 수 있는 객체는 모든 문장을 수동으로 돌린다
fn hold_without_evidence(d: Draft, evidence: &SchemaEvidence) -> Draft {
    let suspect = evidence.objects.contains(&d.st.object);
    let holds = (d.absent && holds_absence_drops(evidence)) || suspect;
    // 이미 수동인 부재 기반 문장(확장 지우기 등)은 글은 두고 표시만 단다 (held 는 주석 문장을 바꾸지 않는다)
    if !holds {
        return d;
    }
    let why = evidence.reason.as_deref().unwrap_or(UNKNOWN_REASON);
    let held = d.held(&format!("{UNVERIFIED_PREFIX}: {why}"));
    Draft {
        st: Statement {
            evidence_hold: Some(true),
            ..held.st
        },
        ..held
    }
}

/// 안전하지 않은 문장은 수동으로 돌리고, 안전한 문장에는 필요한 머리를 줄마다 붙인다: `ENCODING_HEAD`, `SCS_HEAD` 순서이고 루틴
/// 머리는 이미 문장 첫 줄이라 그 뒤다. 머리는 가드만 안전 검사 뒤에 붙이므로 알려진 머리만 이 자리에 나간다
fn hold_unsafe(d: Draft) -> Draft {
    if d.st.body.comment {
        return d;
    }
    if !is_safe(&d.st.body.sql, d.routine) {
        return d.held(SAFETY_REASON);
    }
    let sql = &d.st.body.sql;
    let encoding = (!sql.is_ascii()).then_some(ENCODING_HEAD);
    let scs = has_backslash_in_standard_string(sql).then_some(SCS_HEAD);
    let lines: Vec<&str> = (encoding.into_iter().chain(scs))
        .chain([sql.as_str()])
        .collect();
    if lines.len() == 1 {
        return d;
    }
    let body = StatementBody {
        sql: lines.join("\n"),
        ..d.st.body
    };
    Draft {
        st: Statement { body, ..d.st },
        ..d
    }
}

/// `'…'`(E'…' 가 아닌 문자열) 안에 `\` 가 있다. 달러 인용·인용 식별자·주석 안의 `\` 는 설정과 무관하다
fn has_backslash_in_standard_string(sql: &str) -> bool {
    tokens(sql).iter().any(|t| {
        let text = &sql[t.start..t.end];
        t.kind == TokenKind::String && text.starts_with('\'') && text.contains('\\')
    })
}

/// 문장이 하나이고(루틴은 `SET check_function_bodies = false;` 머리 + 문장 하나), 닫히지 않은 인용·주석이 없고,
/// 탭·줄바꿈 밖의 제어 문자가 없고, 따옴표·달러 인용·인용 식별자·주석 밖에 `\`(psql 메타명령)가 없고, lexer 가 서버·psql 과
/// 다르게 끊을 수 있는 꼴(문자열 이어 쓰기, 숫자에 붙은 이름 글자, psql 변수, 문장을 끝내지 않는 `;`, psql 의 괄호 깊이·begin 셈이
/// 남는 `;`)이 없고, 끼운 절이 없다 (R1–R5). 문자열은 standard_conforming_strings = on 으로 읽는다
pub(super) fn is_safe(sql: &str, routine: bool) -> bool {
    let text = format!("{sql};");
    let s = scan(&text);
    if s.unterminated || s.cut || s.items.iter().any(|i| i.kind != ItemKind::Statement) {
        return false;
    }
    let shape = match s.items.as_slice() {
        [_] => !routine,
        [head, _] => routine && head.text == ROUTINE_HEAD,
        _ => false,
    };
    shape
        && !has_control_char(&text)
        && !has_stray_backslash(&text)
        && !has_unsafe_form(&text)
        && !has_psql_variable(&text)
        && semicolons(&text) == s.items.len()
        && !psql_holds_open(&text)
        && !injects_clause(sql)
}

/// psql 변수 `:이름`·`:'이름'`·`:"이름"`·`:{?이름}` (psqlscan.l). psql 은 값을 끼워 다시 읽는다 — 앞 문장의 오류 글이 채우는
/// LAST_ERROR_MESSAGE 도 그렇다. `::`·`:=` 와 숫자만인 이름(배열 조각 `[1:2]`)은 된다: psql 은 숫자 이름 변수를 스스로 두지
/// 않고, 변수를 두는 메타명령은 위에서 막는다. 인용·주석 밖의 `:` 는 연산자 토큰에만 든다
fn has_psql_variable(text: &str) -> bool {
    let b = text.as_bytes();
    let name_char = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_' || *c >= 0x80;
    let mut operators = tokens(text)
        .into_iter()
        .filter(|t| t.kind == TokenKind::Operator);
    operators.any(|t| {
        let mut i = t.start;
        while i < t.end {
            match (b[i], b.get(i + 1)) {
                (b':', Some(b':' | b'=')) => i += 2,
                (b':', Some(b'\'' | b'"' | b'{')) => return true,
                (b':', Some(c)) if name_char(c) => {
                    let mut name = b[i + 1..].iter().take_while(|&c| name_char(c));
                    if !name.all(u8::is_ascii_digit) {
                        return true;
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        }
        false
    })
}

/// 문장 끝이 아닌 것까지 센 `;` 수. psql 13 은 BEGIN ATOMIC 본문을 세지 않아(psqlscan.l 의 begin_depth 는 14 부터) 본문 안의
/// `;` 에서도 끊고 본문 문장을 따로 보낸다 — 모든 `;` 가 문장을 끝내야 한다
fn semicolons(text: &str) -> usize {
    (tokens(text).iter())
        .filter(|t| t.kind == TokenKind::Punct && &text[t.start..t.end] == ";")
        .count()
}

/// 탭·줄바꿈 밖의 제어 문자(U+0000–U+001F, U+007F). td-export 출력에는 없다 — PG·psql 이 `\r` 로 주석을 끝내고
/// psql 이 줄의 NUL 뒤를 버려, 읽는 쪽마다 문장 경계가 달라진다
fn has_control_char(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_ascii_control() && c != '\t' && c != '\n')
}

fn has_stray_backslash(text: &str) -> bool {
    tokens(text).iter().any(|t| {
        let quoted = matches!(
            t.kind,
            TokenKind::String
                | TokenKind::DollarString
                | TokenKind::QuotedIdent
                | TokenKind::Comment
        );
        !quoted && text[t.start..t.end].contains('\\')
    })
}

/// 공백·주석을 뺀 토큰과 그 괄호·대괄호 깊이 (여는·닫는 괄호는 바깥 깊이다)
struct Piece<'a> {
    kind: TokenKind,
    text: &'a str,
    depth: usize,
}

impl Piece<'_> {
    fn word(&self, w: &str) -> bool {
        self.kind == TokenKind::Word && self.text.eq_ignore_ascii_case(w)
    }

    fn punct(&self, p: &str) -> bool {
        self.kind == TokenKind::Punct && self.text == p
    }
}

fn pieces(sql: &str) -> Vec<Piece<'_>> {
    let mut depth = 0usize;
    let mut out = Vec::new();
    for t in tokens(sql) {
        if matches!(t.kind, TokenKind::Space | TokenKind::Comment) {
            continue;
        }
        let text = &sql[t.start..t.end];
        let punct = t.kind == TokenKind::Punct;
        if punct && matches!(text, ")" | "]") {
            depth = depth.saturating_sub(1);
        }
        out.push(Piece {
            kind: t.kind,
            text,
            depth,
        });
        if punct && matches!(text, "(" | "[") {
            depth += 1;
        }
    }
    out
}

/// 원문 글로 끼운 절 (설계 §8.3 R1–R5). 생성기는 ALTER 문장마다 동작 하나를 내고 USING 을 내지 않는다
fn injects_clause(sql: &str) -> bool {
    let p = pieces(sql);
    let alter = p.first().is_some_and(|x| x.word("ALTER"));
    // R1: 괄호·대괄호·인용·주석 밖 `,` 는 ALTER 의 다른 동작을 잇는다 (CHECK·기본값 글의 `, DROP COLUMN …`)
    let joined = alter && p.iter().any(|x| x.depth == 0 && x.punct(","));
    // R2: 괄호·인용 밖 TYPE 뒤의 USING 은 컬럼 값을 모두 바꾼다 (타입 글 `integer using null`)
    let top = p.iter().filter(|x| x.depth == 0);
    let using = alter && top.skip_while(|x| !x.word("TYPE")).any(|x| x.word("USING"));
    joined || using || !sequence_clauses_ok(&p) || !columns_ok(&p) || !partition_ok(&p)
}

/// R4: 깊이 0 `ADD COLUMN` 뒤와 `CREATE [FOREIGN] TABLE 이름 (` 괄호 안의 컬럼 항목(인용 이름으로 시작 — `CONSTRAINT …` 제약
/// 항목은 아니다)에 제약이 없다
fn columns_ok(p: &[Piece]) -> bool {
    let added = (0..p.len()).filter(|&k| p[k].depth == 0 && words_at(p, k, &["ADD", "COLUMN"]));
    let open = created_table_end(p).filter(|&k| p.get(k).is_some_and(|x| x.punct("(")));
    let created = open.map_or(&p[..0], |k| {
        let close = (k + 1..p.len())
            .find(|&i| p[i].depth == 0)
            .unwrap_or(p.len());
        &p[k + 1..close]
    });
    let mut entries = (created.split(|x| x.depth == 1 && x.punct(","))).filter(|entry| {
        entry
            .first()
            .is_some_and(|x| x.kind == TokenKind::QuotedIdent)
    });
    let mut added = added.map(|k| &p[k + 2..]);
    added.all(|column| column_ok(column, 0)) && entries.all(|column| column_ok(column, 1))
}

/// R5: `CREATE [FOREIGN] TABLE 이름 PARTITION OF 부모` 뒤는 경계 `FOR VALUES …`·`DEFAULT` 다 — 경계 앞에 컬럼·제약 목록 `(…)` 을
/// 끼우지 못한다. 부모 이름은 생성기가 인용해 낸 꼴이다
fn partition_ok(p: &[Piece]) -> bool {
    let Some(k) = created_table_end(p).filter(|&k| words_at(p, k, &["PARTITION", "OF"])) else {
        return true;
    };
    name_end(p, k + 2)
        .is_some_and(|b| words_at(p, b, &["FOR", "VALUES"]) || word_at(p, b, "DEFAULT"))
}

/// `CREATE [FOREIGN] TABLE 이름` 의 이름 끝
fn created_table_end(p: &[Piece]) -> Option<usize> {
    let head = match (word_at(p, 0, "CREATE"), word_at(p, 1, "TABLE")) {
        (true, true) => Some(2),
        (true, false) => words_at(p, 1, &["FOREIGN", "TABLE"]).then_some(3),
        _ => None,
    };
    head.and_then(|k| name_end(p, k))
}

/// 컬럼 정의 조각의 그 깊이 낱말에 제약이 없다 (이름 있는 `CONSTRAINT "n" NOT NULL` 만 된다). 이 낱말은 모두 PG 예약어라
/// `.` 뒤에서도 센다 — 이름으로 쓴 예약어는 인용되어 온다(`s."check"`)
fn column_ok(column: &[Piece], depth: usize) -> bool {
    (0..column.len())
        .filter(|&i| column[i].depth == depth)
        .all(|i| {
            let named_not_null = (column.get(i + 1))
                .is_some_and(|x| x.kind == TokenKind::QuotedIdent)
                && words_at(column, i + 2, &["NOT", "NULL"]);
            let constraint = column[i].word("CONSTRAINT") && !named_not_null;
            !constraint && !COLUMN_CONSTRAINTS.iter().any(|w| column[i].word(w))
        })
}

/// R3: 시퀀스·identity 옵션 자리에는 생성기가 내는 꼴만 온다. 낱말은 lexer 토큰이라 빈칸·탭·줄바꿈·주석은 구분일 뿐이다.
/// 옵션은 `START WITH n`·`INCREMENT BY n`·`MINVALUE n`·`MAXVALUE n`·`CACHE n`·`CYCLE`·`NO CYCLE|MINVALUE|MAXVALUE` (n 은 정수)
/// - CREATE·ALTER SEQUENCE 이름 뒤: `[AS smallint|integer|bigint] 옵션*`. ALTER 는 그 대신 `OWNED BY NONE|이름` 만 올 수 있다
/// - `ALWAYS|DEFAULT AS IDENTITY (` 괄호 안: `[SEQUENCE NAME 이름] 옵션*` 뒤 `)`
/// - `ALTER COLUMN "c"` 뒤가 identity 동작(DEFAULT·NOT 이 아닌 SET, RESTART)이면 끝까지 `SET GENERATED ALWAYS|BY DEFAULT`·`SET 옵션` 만
fn sequence_clauses_ok(p: &[Piece]) -> bool {
    if (word_at(p, 0, "CREATE") || word_at(p, 0, "ALTER")) && word_at(p, 1, "SEQUENCE") {
        return sequence_ok(p, word_at(p, 0, "ALTER"));
    }
    let mut identity_parens = (3..p.len()).filter(|&k| {
        p[k].punct("(")
            && words_at(p, k - 2, &["AS", "IDENTITY"])
            && (word_at(p, k - 3, "ALWAYS") || word_at(p, k - 3, "DEFAULT"))
    });
    let parens_ok = identity_parens.all(|k| {
        let named = words_at(p, k + 1, &["SEQUENCE", "NAME"]);
        let start = if named {
            name_end(p, k + 3)
        } else {
            Some(k + 1)
        };
        start.is_some_and(|s| p.get(options_end(p, s)).is_some_and(|x| x.punct(")")))
    });
    let mut actions = (0..p.len())
        .filter(|&k| p[k].depth == 0 && words_at(p, k, &["ALTER", "COLUMN"]))
        .map(|k| k + 3)
        .filter(|&s| {
            let set =
                word_at(p, s, "SET") && !["DEFAULT", "NOT"].iter().any(|w| word_at(p, s + 1, w));
            set || word_at(p, s, "RESTART")
        });
    parens_ok && actions.all(|s| identity_actions_end(p, s) == p.len())
}

/// CREATE·ALTER SEQUENCE 이름 뒤가 생성기 꼴이다 (OWNED BY 는 옵션에 붙지 않고 따로 된 ALTER SEQUENCE 문장으로만 낸다)
fn sequence_ok(p: &[Piece], alter: bool) -> bool {
    let Some(k) = name_end(p, 2) else {
        return false;
    };
    if alter && words_at(p, k, &["OWNED", "BY"]) {
        let none = word_at(p, k + 2, "NONE").then_some(k + 3);
        return none.or_else(|| name_end(p, k + 2)) == Some(p.len());
    }
    let typed = word_at(p, k, "AS")
        && (p.get(k + 1)).is_some_and(|x| SEQUENCE_TYPES.iter().any(|t| x.word(t)));
    options_end(p, k + 2 * usize::from(typed)) == p.len()
}

/// k 부터 이어지는 `SET GENERATED ALWAYS|BY DEFAULT`·`SET 옵션` 들의 끝
fn identity_actions_end(p: &[Piece], mut k: usize) -> usize {
    while word_at(p, k, "SET") {
        let kind = IDENTITY_KINDS.iter().find(|w| words_at(p, k + 1, w));
        match kind
            .map(|w| k + 1 + w.len())
            .or_else(|| option_end(p, k + 1))
        {
            Some(next) => k = next,
            None => break,
        }
    }
    k
}

/// k 부터 이어지는 옵션들의 끝 (옵션이 아닌 낱말에서 멈춘다)
fn options_end(p: &[Piece], mut k: usize) -> usize {
    while let Some(next) = option_end(p, k) {
        k = next;
    }
    k
}

/// k 의 옵션 하나의 끝
fn option_end(p: &[Piece], k: usize) -> Option<usize> {
    match VALUE_OPTIONS.iter().find(|o| words_at(p, k, o)) {
        Some(o) => integer_end(p, k + o.len()),
        None => (FLAG_OPTIONS.iter().find(|o| words_at(p, k, o))).map(|o| k + o.len()),
    }
}

/// k 의 정수 값(앞에 붙은 `-` 하나는 된다)의 끝. `1.5`·`1e3`·`+1` 은 아니고, `0x10`·`1_000`·`2DROP` 은 숫자 뒤 낱말이 남는다
fn integer_end(p: &[Piece], k: usize) -> Option<usize> {
    let minus = p
        .get(k)
        .is_some_and(|x| x.kind == TokenKind::Operator && x.text == "-");
    let k = k + usize::from(minus);
    let number = p
        .get(k)
        .is_some_and(|x| x.kind == TokenKind::Number && x.text.bytes().all(|b| b.is_ascii_digit()));
    number.then_some(k + 1)
}

/// 생성기가 인용해 낸 이름(`"s"."q"`, `"s"."t"."c"`)의 끝
fn name_end(p: &[Piece], k: usize) -> Option<usize> {
    let quoted = |i: usize| p.get(i).is_some_and(|x| x.kind == TokenKind::QuotedIdent);
    let mut end = quoted(k).then_some(k + 1)?;
    while p.get(end).is_some_and(|x| x.punct(".")) && quoted(end + 1) {
        end += 2;
    }
    Some(end)
}

fn word_at(p: &[Piece], k: usize, w: &str) -> bool {
    p.get(k).is_some_and(|x| x.word(w))
}

/// k 부터 낱말들이 words 다
fn words_at(p: &[Piece], k: usize, words: &[&str]) -> bool {
    (words.iter().enumerate()).all(|(i, w)| word_at(p, k + i, w))
}

#[cfg(test)]
mod tests {
    use super::is_safe;

    #[test]
    fn one_statement_without_meta_commands() {
        assert!(is_safe(
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" text",
            false
        ));
        assert!(is_safe("COMMENT ON TABLE \"s\".\"t\" IS 'a\\b; c'", false));
        assert!(is_safe(
            "ALTER TABLE \"s\".\"a\\b\" DROP COLUMN \"c\"",
            false
        ));
        // 문장 둘, 메타명령, 닫히지 않은 글, 끝이 주석
        assert!(!is_safe("SELECT 1; DROP TABLE x", false));
        assert!(!is_safe(
            "ALTER TABLE t ALTER COLUMN c SET DEFAULT 0 \\! echo x",
            false
        ));
        assert!(!is_safe("COMMENT ON TABLE t IS 'open", false));
        assert!(!is_safe("ALTER TABLE t ADD COLUMN c text -- x", false));
        // E'' 안의 \' 는 문자열이 이어진다
        assert!(is_safe(
            "ALTER TABLE t ALTER COLUMN c SET DEFAULT E'a\\'b'",
            false
        ));
    }

    /// 수정 1차 C1: PG·psql 은 `--` 주석을 `\r` 에서도 끝내고, psql 은 줄의 NUL 뒤를 버린다. 제어 문자는 탭·줄바꿈만 된다
    #[test]
    fn control_characters_never_execute() {
        let view = |body: &str| format!("CREATE VIEW \"s\".\"v\" AS\n{body}");
        assert!(!is_safe(
            &view(" SELECT 2 AS z -- note\r; DROP TABLE s.t; --\n"),
            false
        ));
        assert!(!is_safe(
            &view(" SELECT 1 AS y -- note\r\\! echo pwned\n"),
            false
        ));
        assert!(!is_safe(
            &view(" SELECT 'a' AS y, \0'\n\\! echo pwned\n' AS z"),
            false
        ));
        assert!(!is_safe("COMMENT ON TABLE t IS 'a\x0bb'", false));
        assert!(!is_safe("COMMENT ON TABLE t IS 'a\x7fb'", false));
        assert!(is_safe("COMMENT ON TABLE t IS 'a\tb\nc'", false));
    }

    /// 최종 리뷰 A-C1: 비 ASCII 태그 달러 인용 안의 `'` 를 문자열 시작으로 읽으면 psql 이 끊는 `;` 와 `\` 를 못 본다
    #[test]
    fn non_ascii_dollar_quote_cannot_hide_statements() {
        let view = |body: &str| format!("CREATE VIEW \"s\".\"v\" AS\n{body}");
        assert!(!is_safe(
            &view(" SELECT $é$ ' $é$; DROP TABLE s.t; -- ' AS a"),
            false
        ));
        assert!(!is_safe(
            &view(" SELECT $é$ ' $é$ AS a\n\\! echo pwned\n-- '"),
            false
        ));
        assert!(is_safe(&view(" SELECT $é$ ' ; \\ $é$ AS a"), false));
    }

    /// 최종 리뷰 B-C1 (3차): 원문 글로 끼운 ALTER 절 — R1 다른 동작을 잇는 `,`, R2 타입 바꾸기의 USING,
    /// R3 정수가 아닌 시퀀스·identity 옵션 값과 smallint·integer·bigint 가 아닌 시퀀스 타입
    #[test]
    fn injected_alter_clauses_never_execute() {
        for clause in [
            "ADD CONSTRAINT \"t_c\" CHECK (true), DROP COLUMN \"a\" CASCADE",
            "ADD CONSTRAINT \"t_fk\" FOREIGN KEY (id) REFERENCES s.u(id), DROP COLUMN \"a\"",
            "ALTER COLUMN \"b\" SET DEFAULT 1, DROP COLUMN \"a\"",
            "ADD CONSTRAINT \"n_c\" CHECK (true), OWNER TO postgres",
            "ALTER COLUMN \"id\" SET INCREMENT BY 2,DROP\"a\"",
            "ALTER COLUMN \"id\" SET START WITH x",
            "ALTER COLUMN \"id\" SET CACHE 2DROP",
            "ADD COLUMN \"id\" integer GENERATED ALWAYS AS IDENTITY (START WITH 1 INCREMENT BY 2,DROP\"a\" CACHE 1)",
            "ALTER COLUMN \"a\" TYPE integer using null",
            "ALTER COLUMN \"a\" SET DATA TYPE integer USING (a / 0)",
        ] {
            let sql = format!("ALTER TABLE \"s\".\"t\" {clause}");
            assert!(!is_safe(&sql, false), "{sql}");
        }
        for sql in [
            "ALTER SEQUENCE \"s\".\"q\" INCREMENT BY 1.5",
            "ALTER SEQUENCE \"s\".\"q\" RESTART",
            "ALTER SEQUENCE \"s\".\"q\" AS text",
            "CREATE SEQUENCE \"s\".\"q\" AS integer USING x START WITH 1",
            "CREATE SEQUENCE \"s\".\"q\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE x CACHE 1",
        ] {
            assert!(!is_safe(sql, false), "{sql}");
        }
    }

    /// 최종 리뷰 B-C1 (4차): 시퀀스·identity 옵션 자리는 생성기가 내는 꼴만 받는다. 탭·줄바꿈·주석으로 나눈 RESTART, 옵션 뒤에 붙인
    /// OWNED BY, 제자리 밖 AS 는 값이 정수여도 수동이다
    #[test]
    fn injected_sequence_clauses_never_execute() {
        for clause in [
            "ALTER COLUMN \"id\" SET INCREMENT BY 2\tRESTART\tWITH\t1",
            "ALTER COLUMN \"id\" SET INCREMENT BY 2\nRESTART\n1",
            "ALTER COLUMN \"id\" SET CACHE 2\tRESTART",
            "ALTER COLUMN \"id\" SET INCREMENT BY 2 RESTART WITH 1",
            "ALTER COLUMN \"id\" SET INCREMENT BY 2/**/RESTART",
            "ALTER COLUMN \"id\" SET GENERATED ALWAYS RESTART",
            "ALTER COLUMN \"id\" RESTART WITH 1",
            "ALTER COLUMN \"id\" SET MAXVALUE 10 SET OWNED BY \"s\".\"t\".\"b\"",
            "ALTER COLUMN \"id\" ADD GENERATED ALWAYS AS IDENTITY (START WITH 1 INCREMENT BY 1\tRESTART\tWITH\t1)",
            "ADD COLUMN \"id\" integer GENERATED BY DEFAULT AS IDENTITY (SEQUENCE NAME \"s\".\"q\" START WITH 1 OWNED BY \"s\".\"t\".\"b\")",
        ] {
            let sql = format!("ALTER TABLE \"s\".\"t\" {clause}");
            assert!(!is_safe(&sql, false), "{sql}");
        }
        let numbers = "START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1";
        for sql in [
            "ALTER SEQUENCE \"s\".\"q\" AS integer RESTART WITH 1".to_owned(),
            "ALTER SEQUENCE \"s\".\"q\" AS integer\nRESTART\nWITH\n1".to_owned(),
            "ALTER SEQUENCE \"s\".\"q2\" AS integer CYCLE OWNED BY \"s\".\"t\".\"b\"".to_owned(),
            "ALTER SEQUENCE \"s\".\"q\" AS integer RESTART WITH 1 OWNED BY NONE".to_owned(),
            "ALTER SEQUENCE \"s\".\"q\" AS integer NO CYCLE RESTART WITH 1".to_owned(),
            "ALTER SEQUENCE \"s\".\"q\" INCREMENT BY 5 AS integer".to_owned(),
            "ALTER SEQUENCE \"s\".\"q\" OWNED BY \"s\".\"t\".\"c\" INCREMENT BY 1".to_owned(),
            format!("CREATE SEQUENCE \"s\".\"q\" AS integer RESTART WITH 1 {numbers}"),
            format!(
                "CREATE SEQUENCE \"s\".\"q\" AS integer CYCLE OWNED BY \"s\".\"t\".\"b\" {numbers}"
            ),
            format!("CREATE SEQUENCE \"s\".\"q\" {numbers} OWNED BY NONE"),
        ] {
            assert!(!is_safe(&sql, false), "{sql}");
        }
    }

    /// 최종 리뷰 B-C1 (5차): 컬럼 정의(깊이 0 `ADD COLUMN` 뒤, CREATE TABLE 괄호 안의 컬럼 항목)에 끼운 제약은 수동이다.
    /// 생성기는 컬럼 줄에 제약을 쓰지 않는다 — PG18 의 `CONSTRAINT "n" NOT NULL` 만 쓴다
    #[test]
    fn injected_column_constraints_never_execute() {
        for column in [
            "\"c\" integer references s.u on delete cascade",
            "\"c\" integer check (false)",
            "\"c\" integer DEFAULT 1 REFERENCES s.u ON DELETE CASCADE",
            "\"c\" integer DEFAULT 1 PRIMARY KEY",
            "\"c\" integer DEFAULT 1 UNIQUE",
            // 6차: 숫자 뒤 `.` 은 한정 이름이 아니다
            "\"c\" integer DEFAULT 1. references s.u on delete cascade",
            "\"c\" integer DEFAULT 1./**/unique",
            "\"c\" integer DEFAULT 1.check (false)",
            // 7차: 예약어는 `.` 뒤·숫자 뒤에서도 낱말이다 (PG16+ 는 밑줄 숫자 `1_0.` 을 숫자 상수 하나로 읽는다)
            "\"c\" integer DEFAULT 1_0. references s.u on delete cascade",
            "\"c\" integer DEFAULT 0_1. primary key",
            "\"c\" integer DEFAULT -1_0. check (true)",
            "\"c\" integer DEFAULT 1_0./**/unique",
            "\"c\" integer DEFAULT 1. references s.u",
            "\"c\" integer DEFAULT s.references",
            "\"c\" s.check",
            "\"c\" s.check DEFAULT (x).unique",
            "\"c\" s.references DEFAULT \"s\".primary(1)",
            "\"c\" integer CONSTRAINT \"k\" CHECK (false)",
            "\"c\" integer CONSTRAINT \"k\" DEFAULT 1",
            "\"c\" integer CONSTRAINT k NOT NULL",
            // 생성식 글이 제 괄호를 일찍 닫았다
            "\"g\" integer GENERATED ALWAYS AS (a) STORED REFERENCES s.u ON DELETE CASCADE CHECK (true) STORED",
        ] {
            let add = format!("ALTER TABLE \"s\".\"t\" ADD COLUMN {column}");
            assert!(!is_safe(&add, false), "{add}");
            let create = format!("CREATE TABLE \"s\".\"t\" (\n    \"a\" integer,\n    {column}\n)");
            assert!(!is_safe(&create, false), "{create}");
            // 7차: 외부 테이블의 컬럼 더하기·새로 만들기도 같다
            let add = format!("ALTER FOREIGN TABLE \"s\".\"f\" ADD COLUMN {column}");
            assert!(!is_safe(&add, false), "{add}");
            let create = format!(
                "CREATE FOREIGN TABLE \"s\".\"f\" (\n    \"a\" integer,\n    {column}\n) SERVER \"srv\""
            );
            assert!(!is_safe(&create, false), "{create}");
        }
        for sql in [
            // 생성식 글이 제 괄호를 일찍 닫아 CREATE TABLE 에 컬럼 항목을 더했다
            "CREATE TABLE \"s\".\"t\" (\n    \"g\" integer GENERATED ALWAYS AS (a) STORED, \"x\" integer REFERENCES s.u ON DELETE CASCADE, \"y\" integer GENERATED ALWAYS AS (1) STORED\n)",
            "CREATE FOREIGN TABLE \"s\".\"f\" (\n    \"c\" integer check (false)\n) SERVER \"srv\"",
        ] {
            assert!(!is_safe(sql, false), "{sql}");
        }
    }

    /// 최종 리뷰 B-C1 (5차) 음성 대조: 이름 있는 NOT NULL, 인용 안의 제약 낱말, ADD CONSTRAINT, CREATE TABLE 의 제약 항목은 실행 문장이다
    #[test]
    fn legitimate_column_definitions_stay_executable() {
        for sql in [
            "ALTER TABLE \"public\".\"customers\" ADD COLUMN \"display_name\" character varying(100) CONSTRAINT \"customers_full_name_not_null\" NOT NULL",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" integer CONSTRAINT \"nn\" NOT NULL NO INHERIT",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"check\" text NOT NULL DEFAULT 'references, unique'::text",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"total\" integer GENERATED ALWAYS AS (((a + b) + c)) STORED",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" boolean DEFAULT NOT false",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" s.cascade",
            // 6차: EXCLUDE 는 컬럼 제약이 아니다. 7차: 인용한 예약어와 unreserved 낱말(EXCLUDE·GENERATED·CASCADE)은 이름이다
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" s.exclude DEFAULT s.exclude()",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" \"s\".\"unique\" DEFAULT s.\"check\"()",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"c\" s.generated DEFAULT s.generated()",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"g\" boolean GENERATED ALWAYS AS (generated) STORED",
            "ALTER TABLE \"s\".\"t\" ADD COLUMN \"g\" integer GENERATED ALWAYS AS (CASE\n    WHEN exclude THEN 1\n    ELSE 0\nEND) STORED",
            "CREATE TABLE \"s\".\"t\" (\n    \"c\" s.\"references\" DEFAULT \"s\".\"primary\"(1)\n)",
            "ALTER FOREIGN TABLE \"s\".\"f\" ADD COLUMN \"c\" s.cascade DEFAULT s.\"check\"()",
            "CREATE FOREIGN TABLE \"s\".\"f\" (\n    \"c\" s.exclude DEFAULT s.exclude()\n) SERVER \"srv\"",
            "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_fk\" FOREIGN KEY (a) REFERENCES s.u(id) ON DELETE CASCADE",
            "ALTER TABLE \"s\".\"t\" ADD CONSTRAINT \"t_c\" CHECK ((a > 0))",
            "CREATE TABLE \"s\".\"t\" (\n    \"id\" integer CONSTRAINT \"nn_id\" NOT NULL,\n    \"a\" integer DEFAULT 0,\n    CONSTRAINT \"t_pkey\" PRIMARY KEY (id),\n    CONSTRAINT \"t_a_check\" CHECK ((a > 0)),\n    CONSTRAINT \"t_a_key\" UNIQUE (a)\n)",
            "CREATE TABLE \"s\".\"p\" (\n    \"a\" integer\n) PARTITION BY RANGE (a)",
            "CREATE TABLE \"s\".\"c1\" PARTITION OF \"s\".\"p\" FOR VALUES IN ('a', 'b')",
        ] {
            assert!(is_safe(sql, false), "{sql}");
        }
    }

    /// 최종 리뷰 B-C1 (6차): `CREATE [FOREIGN] TABLE … PARTITION OF 부모` 뒤는 경계(`FOR VALUES …`·`DEFAULT`)다. 경계 앞에 끼운
    /// 컬럼·제약 목록과 생성기가 쓰지 않는 부모 이름은 수동이다 (R5)
    #[test]
    fn injected_partition_lists_never_execute() {
        for sql in [
            "CREATE TABLE \"s\".\"ev_2\" PARTITION OF \"s\".\"ev\" (\"id\" WITH OPTIONS REFERENCES s.u ON DELETE CASCADE, CONSTRAINT \"x\" CHECK (false)) FOR VALUES FROM ('2026-02-01') TO ('2026-03-01')",
            "CREATE TABLE \"s\".\"ev_2\" PARTITION OF \"s\".\"ev\" /* x */ (CONSTRAINT \"x\" CHECK (false)) DEFAULT",
            "CREATE FOREIGN TABLE \"s\".\"f\" PARTITION OF \"s\".\"ev\" (\"id\" WITH OPTIONS REFERENCES s.u) FOR VALUES IN ('us') SERVER \"rs\"",
            "CREATE TABLE \"s\".\"ev_2\" PARTITION OF s.ev FOR VALUES IN (1)",
            "create table \"s\".\"ev_2\" partition of \"s\".\"ev\" (\"id\" with options not null) for values in (1)",
        ] {
            assert!(!is_safe(sql, false), "{sql}");
        }
        for sql in [
            "CREATE TABLE \"s\".\"r_1\" PARTITION OF \"s\".\"r\" FOR VALUES FROM (MINVALUE, MINVALUE) TO (10, MAXVALUE)",
            "CREATE TABLE \"s\".\"h_0\" PARTITION OF \"s\".\"h\" FOR VALUES WITH (modulus 4, remainder 0)",
            "CREATE TABLE \"s\".\"l_d\" PARTITION OF \"s\".\"l\" DEFAULT",
            "CREATE TABLE \"s\".\"l_1\" PARTITION OF \"s\".\"l\" for values in ('a', NULL) PARTITION BY RANGE (b)",
            "CREATE FOREIGN TABLE \"s\".\"l_f\" PARTITION OF \"s\".\"l\" FOR VALUES IN ('us') SERVER \"rs\" OPTIONS (\"table_name\" 'l_f')",
        ] {
            assert!(is_safe(sql, false), "{sql}");
        }
    }

    /// 괄호·대괄호·인용 안의 `,`, ADD CONSTRAINT 의 EXCLUDE USING, 파티션 경계의 MINVALUE, 정수 옵션 값은 실행 문장이다
    #[test]
    fn legitimate_commas_and_options_stay_executable() {
        for clause in [
            "ALTER COLUMN \"a\" TYPE numeric(10,2)",
            "ADD COLUMN \"a\" integer[] DEFAULT ARRAY[1, 2]",
            "ADD CONSTRAINT \"x\" EXCLUDE USING gist (a WITH =, b WITH &&)",
            "ALTER COLUMN \"c\" SET DEFAULT 'a,b'",
            "ATTACH PARTITION \"s\".\"c\" FOR VALUES IN ('a', 'b')",
            "ATTACH PARTITION \"s\".\"h\" FOR VALUES WITH (MODULUS 4, REMAINDER 0)",
            "ATTACH PARTITION \"s\".\"r\" FOR VALUES FROM (MINVALUE) TO (10)",
            "ALTER COLUMN \"id\" SET GENERATED BY DEFAULT SET INCREMENT BY 5 SET MINVALUE -10 SET CYCLE",
            "ALTER COLUMN \"id\" SET GENERATED ALWAYS",
            "ALTER COLUMN \"id\" SET NO CYCLE",
            "ALTER COLUMN \"id\" ADD GENERATED BY DEFAULT AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1 CYCLE)",
            "ALTER COLUMN \"id\" ADD GENERATED ALWAYS AS IDENTITY",
            "ALTER COLUMN \"id\" DROP IDENTITY",
            "ALTER COLUMN \"n\" SET DEFAULT nextval('s.q2'::regclass)",
            "ALTER COLUMN \"n\" SET NOT NULL",
            "ADD COLUMN \"id\" bigint GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1)",
        ] {
            let sql = format!("ALTER TABLE \"s\".\"t\" {clause}");
            assert!(is_safe(&sql, false), "{sql}");
        }
        for sql in [
            "ALTER SEQUENCE \"s\".\"q1\" INCREMENT BY 5 CACHE 20 CYCLE",
            "ALTER SEQUENCE \"s\".\"q1\" AS integer MINVALUE -2147483648 NO CYCLE",
            "ALTER SEQUENCE \"s\".\"q1\" AS bigint NO MINVALUE NO MAXVALUE",
            "ALTER SEQUENCE \"s\".\"q\" OWNED BY NONE",
            "ALTER SEQUENCE \"s\".\"q2\" OWNED BY \"s\".\"t\".\"n\"",
            "CREATE SEQUENCE \"s\".\"q2\" AS bigint START WITH 100 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1",
            "CREATE SEQUENCE \"s\".\"d\" START WITH -1 INCREMENT BY -1 MINVALUE -9223372036854775808 MAXVALUE -1 CACHE 1 CYCLE",
            "CREATE TABLE \"s\".\"n\" (\n    \"a\" numeric(10,2),\n    \"b\" text\n)",
            "CREATE TABLE \"s\".\"c\" (\n    \"id\" bigint NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"c_id_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1),\n    \"p_id\" integer NOT NULL\n)",
        ] {
            assert!(is_safe(sql, false), "{sql}");
        }
    }

    #[test]
    fn routine_allows_only_the_body_check_head() {
        let def = "CREATE OR REPLACE FUNCTION s.f()\n RETURNS integer\n LANGUAGE sql\nAS $f$ SELECT 1; \\! x $f$";
        assert!(is_safe(
            &format!("SET check_function_bodies = false;\n{def}"),
            true
        ));
        assert!(!is_safe(def, true));
        assert!(!is_safe(&format!("SET search_path = x;\n{def}"), true));
        assert!(!is_safe(
            &format!("SET check_function_bodies = false;\n{def}"),
            false
        ));
    }
}
