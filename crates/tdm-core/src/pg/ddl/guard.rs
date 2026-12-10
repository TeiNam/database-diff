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
use crate::pg::lexer::{ItemKind, TokenKind, scan, tokens};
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
/// `'…'` 문자열 안에 `\` 가 든 실행 문장의 머리 (td-export 파일 헤더와 같은 설정). standard_conforming_strings = off 세션에서는
/// `\'` 가 문자열을 닫지 않아 서버·psql 이 문장 경계를 다르게 읽는다. 루틴 문장이면 이 머리가 먼저다
pub(super) const SCS_HEAD: &str = "SET standard_conforming_strings = on;";
/// 시퀀스·identity 옵션 낱말 (R3: 값은 정수다). 값 앞의 WITH·BY 는 건너뛴다
const SEQUENCE_OPTIONS: [&str; 6] = [
    "START",
    "INCREMENT",
    "MINVALUE",
    "MAXVALUE",
    "CACHE",
    "RESTART",
];
/// 시퀀스 `AS` 타입 (PG 는 이 셋만 받는다)
const SEQUENCE_TYPES: [&str; 3] = ["smallint", "integer", "bigint"];
/// 시퀀스 문장에서 `AS` 타입 뒤에 오는 옵션 밖 낱말
const SEQUENCE_FLAGS: [&str; 2] = ["CYCLE", "NO"];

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

/// 안전하지 않은 문장은 수동으로 돌리고, 안전한 문장에는 필요한 머리(`SCS_HEAD`)를 붙인다. 머리는 가드만 붙이므로 알려진 머리만 나간다
fn hold_unsafe(d: Draft) -> Draft {
    if d.st.body.comment {
        return d;
    }
    if !is_safe(&d.st.body.sql, d.routine) {
        return d.held(SAFETY_REASON);
    }
    if !has_backslash_in_standard_string(&d.st.body.sql) {
        return d;
    }
    let body = StatementBody {
        sql: format!("{SCS_HEAD}\n{}", d.st.body.sql),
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
/// 탭·줄바꿈 밖의 제어 문자가 없고, 따옴표·달러 인용·인용 식별자·주석 밖에 `\`(psql 메타명령)가 없고, 끼운 절이 없다(R1–R3).
/// 문자열은 standard_conforming_strings = on 으로 읽는다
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
    shape && !has_control_char(&text) && !has_stray_backslash(&text) && !injects_clause(sql)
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
    start: usize,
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
            start: t.start,
            depth,
        });
        if punct && matches!(text, "(" | "[") {
            depth += 1;
        }
    }
    out
}

/// 원문 글로 끼운 절 (설계 §8.3 R1–R3). 생성기는 ALTER 문장마다 동작 하나를 내고 USING 을 내지 않는다
fn injects_clause(sql: &str) -> bool {
    let p = pieces(sql);
    let alter = p.first().is_some_and(|x| x.word("ALTER"));
    // R1: 괄호·대괄호·인용·주석 밖 `,` 는 ALTER 의 다른 동작을 잇는다 (CHECK·기본값 글의 `, DROP COLUMN …`)
    let joined = alter && p.iter().any(|x| x.depth == 0 && x.punct(","));
    // R2: 괄호·인용 밖 TYPE 뒤의 USING 은 컬럼 값을 모두 바꾼다 (타입 글 `integer using null`)
    let top = p.iter().filter(|x| x.depth == 0);
    let using = alter && top.skip_while(|x| !x.word("TYPE")).any(|x| x.word("USING"));
    joined || using || bad_sequence_option(sql, &p, alter)
}

/// R3: 옵션 자리(CREATE·ALTER SEQUENCE 문장, `GENERATED … AS IDENTITY (…)` 괄호 안, ALTER 문장의 `SET` 바로 뒤)의
/// 옵션 값이 정수가 아니거나, 시퀀스 `AS` 뒤가 smallint·integer·bigint 낱말 하나가 아니다
fn bad_sequence_option(sql: &str, p: &[Piece], alter: bool) -> bool {
    let is_word = |k: Option<usize>, words: &[&str]| {
        k.and_then(|k| p.get(k))
            .is_some_and(|x| words.iter().any(|w| x.word(w)))
    };
    let sequence = is_word(Some(0), &["CREATE", "ALTER"]) && is_word(Some(1), &["SEQUENCE"]);
    // 열린 identity 괄호 안의 깊이
    let mut identity: Option<usize> = None;
    for (k, x) in p.iter().enumerate() {
        if identity.is_some_and(|d| x.depth < d) {
            identity = None;
        }
        let before = |n: usize| k.checked_sub(n);
        let opens_identity = x.punct("(")
            && is_word(before(1), &["IDENTITY"])
            && is_word(before(2), &["AS"])
            && is_word(before(3), &["ALWAYS", "DEFAULT"]);
        if opens_identity {
            identity = Some(x.depth + 1);
            continue;
        }
        let zone = (sequence && x.depth == 0)
            || identity == Some(x.depth)
            || (alter && x.depth == 0 && is_word(before(1), &["SET"]));
        let bad_value = SEQUENCE_OPTIONS.iter().any(|w| x.word(w)) && !integer_after(sql, p, k);
        let bad_type = sequence && x.depth == 0 && x.word("AS") && !plain_type_after(p, k);
        if zone && (bad_value || bad_type) {
            return true;
        }
    }
    false
}

/// 옵션 낱말 k 뒤(WITH·BY 는 건너뛴다) 값 글이 정수다(앞의 `-` 는 된다). 값 글은 다음 공백·`)` 까지다
fn integer_after(sql: &str, p: &[Piece], k: usize) -> bool {
    let linked = p.get(k + 1).is_some_and(|x| x.word("WITH") || x.word("BY"));
    p.get(k + 1 + usize::from(linked)).is_some_and(|x| {
        let value = (sql[x.start..].split(|c: char| c.is_ascii_whitespace() || c == ')'))
            .next()
            .unwrap_or_default();
        let digits = value.strip_prefix('-').unwrap_or(value);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

/// 시퀀스 `AS` 뒤부터 다음 옵션 낱말까지가 smallint·integer·bigint 낱말 하나다
fn plain_type_after(p: &[Piece], k: usize) -> bool {
    let typed: Vec<&Piece> = (p.iter().skip(k + 1))
        .take_while(|x| {
            !SEQUENCE_OPTIONS
                .iter()
                .chain(&SEQUENCE_FLAGS)
                .any(|w| x.word(w))
        })
        .collect();
    matches!(typed.as_slice(), [x] if SEQUENCE_TYPES.iter().any(|t| x.word(t)))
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
            "ADD COLUMN \"id\" bigint GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"s\".\"t_id_seq\" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1)",
        ] {
            let sql = format!("ALTER TABLE \"s\".\"t\" {clause}");
            assert!(is_safe(&sql, false), "{sql}");
        }
        for sql in [
            "ALTER SEQUENCE \"s\".\"q1\" INCREMENT BY 5 CACHE 20 CYCLE",
            "ALTER SEQUENCE \"s\".\"q1\" AS integer MINVALUE -2147483648 NO CYCLE",
            "CREATE SEQUENCE \"s\".\"q2\" AS bigint START WITH 100 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1",
            "CREATE TABLE \"s\".\"n\" (\n    \"a\" numeric(10,2),\n    \"b\" text\n)",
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
