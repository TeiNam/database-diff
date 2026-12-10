//! 실행 문장 가드 (설계 §5·§8.3·§8.4). 순서: 무시·충돌한 rename 매핑 → 증거 가드 → 원문을 다 읽지 못한 객체 → 안전 검사 →
//! 묶음 넓히기. 조작한 덤프가 원문 글(기본값·CHECK·뷰 본문 등)로 psql 메타명령이나 다른 문장을 끼워 넣지 못하게 한다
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
/// 탭·줄바꿈 밖의 제어 문자가 없고, 따옴표·달러 인용·인용 식별자·주석 밖에 `\`(psql 메타명령)가 없다.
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
    shape && !has_control_char(&text) && !has_stray_backslash(&text)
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
