//! ddl-alter.ts: 변경 테이블 하나의 ALTER TABLE 문장들 (스펙 4.6 의 5·6단계)
use std::collections::{HashMap, HashSet};

use indexmap::IndexSet;
use serde::{Deserialize, Serialize};

use crate::charset_ddl::{CharsetPlan, base_columns, charset_options, charset_plan};
use crate::comment_text::{comment_line, comment_lines};
use crate::convert_keys::{charset_maxlen, key_limit, oversized_indexes, row_format_of};
use crate::diff::{Change, Op, OptionChange, TableDiff, has_text};
use crate::error::CoreError;
use crate::lexer::{TokenType, quote_ident as q, quote_string, tokenize};
use crate::model::{Column, Index, IndexKind, Table};
use crate::partial_fill::{
    column_note, fill_column, fill_index, generated_reason, has_unknown_generated, index_note,
    printable,
};
use crate::partition_ddl::{PartitionStatement, partition_bodies, partition_redefinition};
use crate::print::{print_check, print_column, print_index_parts, stored_text};

/// 문장 본문: sql 은 ';' 없음(delimited 제외). comment 면 '-- ' 주석 줄로만 이루어진다
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatementBody {
    pub sql: String,
    pub comment: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<String>>,
    /// sql 이 스스로 문장 끝(DELIMITER … ;;)을 갖고 있어 ';' 를 덧붙이지 않는다 (루틴 CREATE)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delimited: Option<bool>,
}

fn add_keyword(kind: IndexKind) -> &'static str {
    match kind {
        IndexKind::Primary => "PRIMARY KEY",
        IndexKind::Unique => "UNIQUE INDEX",
        IndexKind::Index => "INDEX",
        IndexKind::Fulltext => "FULLTEXT INDEX",
        IndexKind::Spatial => "SPATIAL INDEX",
    }
}

/// 옵션을 지울 때 기본값으로 되돌리는 구문 (TS OPTION_RESET). 판정 13: 고정 키만 찾는다 — 'constructor' 같은 프로토타입 키는 없는 키다
fn option_reset(key: &str) -> Option<&'static str> {
    Some(match key {
        "COMMENT" => "COMMENT=''",
        "ROW_FORMAT" => "ROW_FORMAT=DEFAULT",
        "KEY_BLOCK_SIZE" => "KEY_BLOCK_SIZE=0",
        "STATS_PERSISTENT" => "STATS_PERSISTENT=DEFAULT",
        "STATS_AUTO_RECALC" => "STATS_AUTO_RECALC=DEFAULT",
        "STATS_SAMPLE_PAGES" => "STATS_SAMPLE_PAGES=DEFAULT",
        "COMPRESSION" => "COMPRESSION='None'",
        _ => return None,
    })
}

/// 안내가 없으면 notes 키를 두지 않는다
fn notes_of(notes: Vec<String>) -> Option<Vec<String>> {
    (!notes.is_empty()).then_some(notes)
}

pub fn sql_body(sql: String, notes: Vec<String>) -> StatementBody {
    StatementBody {
        sql,
        comment: false,
        notes: notes_of(notes),
        delimited: None,
    }
}

/// 실행할 SQL 없는 안내 문장 한 줄. message 는 '-- ' 없이 넘기고, 이름 같은 사용자 유래 문자열의 줄바꿈은 이스케이프된다 (comment-text)
fn comment_body(message: &str) -> StatementBody {
    StatementBody {
        sql: comment_line(message),
        comment: true,
        notes: None,
        delimited: None,
    }
}

const MANUAL_MARK: &str = "[수동 확인 필요]";

pub fn manual_note(reason: &str) -> StatementBody {
    comment_body(&format!("{MANUAL_MARK} {reason}"))
}

/// 수동 확인 문장(manual_note·manual_body)인가 (안내만 하는 주석 문장과 구분한다)
pub fn is_manual(st: &StatementBody) -> bool {
    st.comment && st.sql.starts_with(&comment_line(MANUAL_MARK))
}

/// 실행하면 안 되는 문장: 사유와 함께 SQL 을 주석 처리해 보여 준다
pub fn manual_body(reason: &str, sql: &str, notes: Vec<String>) -> StatementBody {
    let head = comment_line(&format!("{MANUAL_MARK} {reason}"));
    StatementBody {
        sql: format!("{head}\n{}", comment_lines(sql)),
        comment: true,
        notes: notes_of(notes),
        delimited: None,
    }
}

pub fn alter(name: &str, clauses: &[String]) -> String {
    let lines: Vec<String> = clauses.iter().map(|c| format!("  {c}")).collect();
    format!("ALTER TABLE {}\n{}", q(name), lines.join(",\n"))
}

fn quoted_list(names: &[String]) -> String {
    names.iter().map(|n| q(n)).collect::<Vec<_>>().join(", ")
}

#[derive(Default)]
struct Collected {
    clauses: Vec<String>,
    notes: Vec<String>,
    /// 표현식을 모르는 생성 컬럼
    missing: Vec<String>,
    /// VIRTUAL↔STORED 가 바뀐 생성 컬럼 (MySQL 은 MODIFY 로 바꿀 수 없다: error 3106)
    storage: Vec<String>,
    /// 일반 ↔ VIRTUAL 생성 컬럼으로 바뀐 컬럼 (error 3106. 일반 ↔ STORED 는 MODIFY 로 된다 — 8.0/8.4 실측)
    to_virtual: Vec<String>,
    /// clauses 앞쪽의 삭제 절 수 (CONVERT 와 합칠 때 그 뒤에 CONVERT 를 넣는다)
    drop_count: usize,
}

impl Collected {
    fn is_blocked(&self) -> bool {
        !(self.missing.is_empty() && self.storage.is_empty() && self.to_virtual.is_empty())
    }
}

fn storage_reason(table: &str, storage: &[String], to_virtual: &[String]) -> String {
    let kinds: Vec<String> = [
        (!storage.is_empty()).then(|| format!("({})의 VIRTUAL↔STORED", quoted_list(storage))),
        (!to_virtual.is_empty()).then(|| format!("({})의 일반↔VIRTUAL", quoted_list(to_virtual))),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!(
        "{table}: 생성 컬럼{} 변경은 MODIFY 로 할 수 없습니다. 컬럼을 삭제한 뒤 다시 추가하세요",
        kinds.join(", ")
    )
}

/// MODIFY 로 바꿀 수 없는 생성 방식 변경: VIRTUAL↔STORED, 일반↔VIRTUAL
fn storage_of(c: &Column) -> &'static str {
    match &c.generated {
        Some(g) if g.stored => "STORED",
        Some(_) => "VIRTUAL",
        None => "NONE",
    }
}

/// 파티션 식 토큰을 읽지 못하면(손으로 만든 식) TS 처럼 LexError 를 그대로 올린다 (판정 8)
pub fn alter_statements(d: &TableDiff) -> Result<Vec<StatementBody>, CoreError> {
    if d.unparsed {
        return Ok(vec![manual_note(&format!(
            "{}: 파싱할 수 없는 DDL이 변경되었습니다. 원문을 비교하세요",
            d.name
        ))]);
    }
    let planned = plan_options(d);
    let main = alter_clauses(d, &planned);
    alter_bodies(d, &planned, main)
}

/// 행 저장 형식 옵션: 인덱스 키 길이 한도(COMPACT 767바이트)를 정하므로 CONVERT TO 와 같은 ALTER 에 넣는다.
/// 따로 실행하면 어느 순서든 한쪽 방향에서 실패한다 (COMPACT→DYNAMIC+utf8mb4 는 CONVERT 먼저 error 3886, 반대는 ROW_FORMAT 먼저 1071 — 8.0/8.4 실측)
const LAYOUT_KEYS: [&str; 2] = ["ROW_FORMAT", "KEY_BLOCK_SIZE"];

struct Planned {
    plan: Option<CharsetPlan>,
    /// 본 ALTER 에 들어갈 옵션
    options: Vec<OptionChange>,
    /// CONVERT 문장의 절 (CONVERT TO …, 행 저장 형식 옵션). CONVERT 가 없으면 빈 목록
    convert: Vec<String>,
    /// CONVERT 직후 키 한도를 넘는 BASE 인덱스. 있으면 본 ALTER 를 CONVERT 와 같은 ALTER 로 합친다 (merged)
    oversized: Vec<String>,
}

/// 문자셋 계획과 본 ALTER 에 들어갈 옵션. CONVERT 가 있으면 행 저장 형식 옵션은 CONVERT 문장으로 옮긴다
fn plan_options(d: &TableDiff) -> Planned {
    let plan = charset_plan(d);
    let options = charset_options(&d.options, plan.as_ref());
    let Some(p) = plan.as_ref().filter(|p| has_text(&p.convert)) else {
        return Planned {
            plan,
            options,
            convert: vec![],
            oversized: vec![],
        };
    };
    let (layout, rest): (Vec<OptionChange>, Vec<OptionChange>) = options
        .into_iter()
        .partition(|o| LAYOUT_KEYS.contains(&o.key.as_str()));
    let convert = p
        .convert
        .iter()
        .cloned()
        .chain(option_clauses(&layout))
        .collect();
    let oversized = convert_oversized(d, p);
    Planned {
        plan,
        options: rest,
        convert,
        oversized,
    }
}

/// CONVERT 는 모든 문자 컬럼을 새 문자셋으로 바꾸므로 BASE 인덱스 키 바이트(문자 길이 × 새 문자셋 maxlen, prefix 반영)가 한도
/// (TARGET 행 저장 형식 기준 — ROW_FORMAT 변경은 CONVERT 와 같은 ALTER 다)를 넘으면 CONVERT 만 실행할 때 error 1071 로 실패한다.
/// 합칠 때(merged)는 늘 계획이 있다
fn merged_plan(planned: &Planned) -> Option<&CharsetPlan> {
    planned
        .plan
        .as_ref()
        .filter(|_| !planned.oversized.is_empty())
}

fn convert_oversized(d: &TableDiff, plan: &CharsetPlan) -> Vec<String> {
    let (Some(from), Some(to), Some(charset)) = (&d.from, &d.to, &plan.charset) else {
        return vec![];
    };
    if has_text(&from.parse_error) || has_text(&to.parse_error) {
        return vec![];
    }
    let limit = key_limit(row_format_of(to));
    oversized_indexes(&from.indexes, &from.columns, charset_maxlen(charset), limit)
}

/// 합친 ALTER 를 실행하지 않고 수동 확인으로 돌릴 이유: 파티션 함수 컬럼 변경(재정의를 함께 붙여야 해 검증하지 않은 조합),
/// 합친 뒤에도 TARGET 정의(넓힌 TEXT 는 prefix 라 바이트가 같다)가 한도를 넘음(판정 불가 — 계산이 MySQL 과 다르거나 TARGET 이 이상하다)
fn merged_reason(
    d: &TableDiff,
    planned: &Planned,
    plan: &CharsetPlan,
) -> Result<Option<String>, CoreError> {
    if !partition_key_changes(d)?.is_empty() {
        let names = quoted_list(&planned.oversized);
        return Ok(Some(format!(
            "{}: CONVERT 직후 키 한도를 넘는 인덱스({names})를 풀려면 컬럼 변경을 CONVERT 와 같은 ALTER 에 넣어야 하는데, 그 변경이 파티션 함수 컬럼을 바꿉니다 — 직접 작성하세요",
            d.name
        )));
    }
    // 합칠 때는 convert_oversized 가 TARGET·문자셋을 이미 확인했다
    let (Some(to), Some(charset)) = (&d.to, &plan.charset) else {
        return Ok(None);
    };
    let limit = key_limit(row_format_of(to));
    let still = oversized_indexes(&to.indexes, &to.columns, charset_maxlen(charset), limit);
    Ok((!still.is_empty()).then(|| {
        format!(
            "{}: CONVERT 뒤 인덱스({}) 키 길이가 한도를 넘는 것으로 계산되어 같은 ALTER 로도 풀 수 없습니다 (error 1071) — 키 길이를 확인해 직접 작성하세요",
            d.name,
            quoted_list(&still)
        )
    }))
}

/// 본 ALTER 가 수동 확인 문장이 되는지 (파싱 실패, 생성식 미상, VIRTUAL↔STORED·일반↔VIRTUAL). 그 ALTER 가 만들 컬럼·인덱스를
/// 다른 테이블의 FK·뷰가 쓸 수 있으므로 ddl-guard 가 전파 시드로 쓴다
pub fn is_alter_blocked(d: &TableDiff) -> Result<bool, CoreError> {
    if d.unparsed {
        return Ok(true);
    }
    let planned = plan_options(d);
    let main = alter_clauses(d, &planned);
    if let Some(plan) = merged_plan(&planned)
        && merged_reason(d, &planned, plan)?.is_some()
    {
        return Ok(true);
    }
    Ok(!main.clauses.is_empty() && main.is_blocked())
}

fn blocked_reason(d: &TableDiff, main: &Collected) -> Option<String> {
    if !main.missing.is_empty() {
        return Some(generated_reason(&d.name, &main.missing));
    }
    (!main.storage.is_empty() || !main.to_virtual.is_empty())
        .then(|| storage_reason(&d.name, &main.storage, &main.to_virtual))
}

fn alter_bodies(
    d: &TableDiff,
    planned: &Planned,
    main: Collected,
) -> Result<Vec<StatementBody>, CoreError> {
    if let Some(plan) = merged_plan(planned) {
        return merged_bodies(d, planned, plan, main);
    }
    let mut out = vec![];
    if !planned.convert.is_empty() {
        out.push(convert_body(d, planned, main.is_blocked()));
    }
    // 파티션 함수가 쓰는 컬럼을 rename·삭제하면 파티션 재정의를 같은 ALTER 에 넣어야 한다 (따로 실행하면 error 3855)
    let key_columns = if main.clauses.is_empty() {
        vec![]
    } else {
        partition_key_changes(d)?
    };
    // TS `if (redefinition)`: 빈 절은 없는 것으로 본다
    let redefinition = if key_columns.is_empty() {
        None
    } else {
        partition_redefinition(d).filter(|r| !r.is_empty())
    };
    if !main.clauses.is_empty() {
        let tail = redefinition.map_or(String::new(), |r| format!("\n  {r}"));
        let sql = alter(&d.name, &main.clauses) + &tail;
        let plan_notes = planned.plan.iter().filter(|p| !has_text(&p.convert));
        let notes = plan_notes
            .flat_map(|p| p.notes.iter().cloned())
            .chain(redefinition.map(|_| partition_key_note(&key_columns)))
            .chain(main.notes.iter().cloned())
            .collect();
        out.push(match blocked_reason(d, &main) {
            Some(reason) => manual_body(&reason, &sql, notes),
            None => sql_body(sql, notes),
        });
    }
    out.extend(
        option_notes(&planned.options)
            .iter()
            .map(|n| comment_body(n)),
    );
    if redefinition.is_none() {
        out.extend(partition_bodies(d).into_iter().map(partition_body));
    }
    Ok(out)
}

/// CONVERT 직후 키 한도를 넘는 인덱스가 있으면 본 ALTER 를 CONVERT 와 같은 ALTER 로 합친다: 삭제(CHECK·인덱스·컬럼) → CONVERT·행 저장
/// 형식 → 컬럼 추가·변경 → 인덱스 추가 → CHECK → 옵션. 넓힌 TEXT 계열 컬럼만 뒤 ALTER 에서 되돌린다 (같은 ALTER 면 다시 넓어진다).
/// 8.4 실측: DROP INDEX, CONVERT, MODIFY … NOT NULL, ADD INDEX ix(title(191)) / CONVERT, MODIFY … varchar(700) / CONVERT, ADD COLUMN, ADD INDEX
fn merged_bodies(
    d: &TableDiff,
    planned: &Planned,
    plan: &CharsetPlan,
    main: Collected,
) -> Result<Vec<StatementBody>, CoreError> {
    let (drops, rest) = main.clauses.split_at(main.drop_count);
    let clauses: Vec<String> = drops
        .iter()
        .chain(&planned.convert)
        .chain(rest)
        .cloned()
        .collect();
    let sql = alter(&d.name, &clauses);
    // TS `blockedReason ?? mergedReason`: 앞의 사유가 있으면 mergedReason(파티션 식 토큰 읽기)을 부르지 않는다
    let reason = match blocked_reason(d, &main) {
        Some(reason) => Some(reason),
        None => merged_reason(d, planned, plan)?,
    };
    let widened_notes = plan.widened_notes.clone().unwrap_or_default();
    let notes = plan
        .notes
        .iter()
        .filter(|n| !widened_notes.contains(n))
        .chain(&main.notes)
        .cloned()
        .collect();
    let mut out = vec![match &reason {
        Some(reason) => manual_body(reason, &sql, notes),
        None => sql_body(sql, notes),
    }];
    let no_widened = IndexSet::new();
    let widened = plan.widened.as_ref().unwrap_or(&no_widened);
    let mut post = Collected {
        notes: widened_notes,
        ..Collected::default()
    };
    column_clauses(d, widened, &mut post, |n| widened.contains(n), Split::Post);
    if !post.clauses.is_empty() {
        let post_sql = alter(&d.name, &post.clauses);
        out.push(if reason.is_some() {
            let reason = format!(
                "{}: 앞선 ALTER 가 수동 확인 문장이므로 함께 확인한 뒤 실행하세요",
                d.name
            );
            manual_body(&reason, &post_sql, post.notes)
        } else {
            sql_body(post_sql, post.notes)
        });
    }
    out.extend(
        option_notes(&planned.options)
            .iter()
            .map(|n| comment_body(n)),
    );
    out.extend(partition_bodies(d).into_iter().map(partition_body));
    Ok(out)
}

/// '--' 로 시작하는 파티션 문장은 partition-ddl 이 comment_line 으로 만든 안내다
fn partition_body(p: PartitionStatement) -> StatementBody {
    if p.sql.starts_with("--") {
        return StatementBody {
            sql: p.sql,
            comment: true,
            notes: None,
            delimited: None,
        };
    }
    sql_body(p.sql, p.notes.unwrap_or_default())
}

fn partition_key_note(columns: &[String]) -> String {
    format!(
        "파티션 함수가 쓰는 컬럼({})을 바꾸므로 파티션 재정의를 같은 ALTER 에 넣습니다 (따로 실행하면 error 3855)",
        columns.join(", ")
    )
}

/// BASE 파티션 식이 쓰는 컬럼 중 rename·삭제되는 컬럼 (BASE 이름). RANGE COLUMNS(d) 처럼 따옴표 없는 이름도 본다.
/// 판정 8 (조사 §7-8): tokenize 의 LexError 는 잡지 않는다
fn partition_key_changes(d: &TableDiff) -> Result<Vec<String>, CoreError> {
    let Some(from) = d.partition.as_ref().and_then(|p| p.from.as_ref()) else {
        return Ok(vec![]);
    };
    let used: HashSet<String> = tokenize(&from.expr)?
        .into_iter()
        .filter(|t| matches!(t.t, TokenType::Ident | TokenType::Word))
        .map(|t| t.v.to_lowercase())
        .collect();
    let changed = d.columns.iter().filter_map(|c| match c.op {
        Op::Rename => c.old_name.as_deref(),
        Op::Drop => Some(c.name.as_str()),
        Op::Add | Op::Modify => None,
    });
    Ok(changed
        .filter(|n| used.contains(&n.to_lowercase()))
        .map(str::to_owned)
        .collect())
}

/// CONVERT 문장. 본 ALTER 가 수동 확인 문장이면 앞선 CONVERT TO 도 실행하지 않도록 함께 수동 확인으로 돌린다
fn convert_body(d: &TableDiff, planned: &Planned, is_blocked: bool) -> StatementBody {
    let notes = planned
        .plan
        .as_ref()
        .map(|p| p.notes.clone())
        .unwrap_or_default();
    let sql = format!("ALTER TABLE {} {}", q(&d.name), planned.convert.join(", "));
    if !is_blocked {
        return sql_body(sql, notes);
    }
    let reason = format!(
        "{}: 이어지는 ALTER가 수동 확인 문장이므로 함께 확인한 뒤 실행하세요",
        d.name
    );
    manual_body(&reason, &sql, notes)
}

/// 절 순서: 삭제(CHECK·인덱스·컬럼) → 컬럼 추가·변경(TARGET 순서) → 인덱스 추가·rename·가시성 → CHECK 추가 → 옵션.
/// CONVERT 와 합치는 경우(merged) 넓힌 TEXT 계열 컬럼은 뒤 ALTER 에서 정의하므로 뺀다 — rename 된 컬럼은 이름만 본 ALTER 에서 바꾼다
/// (같은 ALTER 의 인덱스·CHECK 가 새 이름을 쓴다. 미루면 'Key column doesn't exist' error 1072, 8.4 실측)
fn alter_clauses(d: &TableDiff, planned: &Planned) -> Collected {
    let mut out = Collected::default();
    let no_columns = IndexSet::new();
    let widened = merged_plan(planned)
        .and_then(|p| p.widened.as_ref())
        .unwrap_or(&no_columns);
    for c in &d.checks {
        if matches!(c.op, Op::Drop | Op::Modify) {
            out.clauses.push(format!("DROP CHECK {}", q(&c.name)));
        }
    }
    for i in &d.indexes {
        if rebuilds_index(i) || i.op == Op::Drop {
            // TS `i.from!`: 지우는 인덱스는 BASE 정의가 있다 (없으면 정의역 밖이라 일반 인덱스로 본다)
            let kind = i.from.as_ref().map_or(IndexKind::Index, |f| f.kind);
            out.clauses
                .push(drop_index(i.old_name.as_deref().unwrap_or(&i.name), kind));
        }
    }
    for c in &d.columns {
        if c.op == Op::Drop {
            out.clauses.push(format!("DROP COLUMN {}", q(&c.name)));
        }
    }
    out.drop_count = out.clauses.len();
    let forced = planned.plan.as_ref().map_or(&no_columns, |p| &p.columns);
    column_clauses(d, forced, &mut out, |n| !widened.contains(n), Split::Main);
    for i in &d.indexes {
        index_clauses(i, &mut out);
    }
    for c in &d.checks {
        if let (Op::Add | Op::Modify, Some(to)) = (c.op, &c.to) {
            out.clauses.push(format!("ADD {}", print_check(to, false)));
        }
    }
    out.clauses.extend(option_clauses(&planned.options));
    out
}

/// 인덱스 추가·다시 만들기·rename·가시성 절
fn index_clauses(i: &Change<Index>, out: &mut Collected) {
    if i.op == Op::Add || rebuilds_index(i) {
        // 정의역 밖 (TS `i.to!` 는 TypeError)
        let Some(to) = &i.to else {
            return;
        };
        let base = if i.op == Op::Add {
            None
        } else {
            i.from.as_ref()
        };
        let idx = fill_index(to, base);
        out.clauses.push(add_index(&idx));
        out.notes.extend(index_note(&idx));
    } else if i.op == Op::Rename {
        let old = i.old_name.as_deref().unwrap_or_default();
        out.clauses
            .push(format!("RENAME INDEX {} TO {}", q(old), q(&i.name)));
    } else if i.op == Op::Modify {
        let invisible = i.to.as_ref().is_some_and(|t| t.invisible);
        let visibility = if invisible { "INVISIBLE" } else { "VISIBLE" };
        out.clauses
            .push(format!("ALTER INDEX {} {visibility}", q(&i.name)));
    }
}

/// 테이블 콜레이션과 같은 COLLATE 만 있는 컬럼은 상속한 값이다. COLLATE 를 쓰면 명시 지정이 되어
/// SHOW CREATE 출력이 'CHARACTER SET … COLLATE …' 로 바뀌므로 빼고 출력한다
pub fn inherit_collation(c: &Column, t: &Table) -> Column {
    let table_collation = t
        .options
        .iter()
        .find(|o| o.key == "COLLATE")
        .map(|o| o.value.as_str());
    if has_text(&c.charset) || c.collation.is_none() || c.collation.as_deref() != table_collation {
        return c.clone();
    }
    Column {
        collation: None,
        ..c.clone()
    }
}

/// merged 에서 넓힌 TEXT 컬럼 정의를 두 ALTER 로 나눌 때. Main 은 빠진(include=false) rename 컬럼의 RENAME COLUMN 만 내고,
/// Post 는 이미 새 이름이 된 rename 컬럼을 새 이름으로 MODIFY 한다
#[derive(Clone, Copy, PartialEq, Eq)]
enum Split {
    Main,
    Post,
}

fn column_clauses(
    d: &TableDiff,
    forced: &IndexSet<String>,
    out: &mut Collected,
    include: impl Fn(&str) -> bool,
    split: Split,
) {
    // 정의역 밖 (TS `d.to!` 는 TypeError)
    let Some(to) = &d.to else {
        return;
    };
    // 삭제는 앞에서 DROP 으로 처리했다. 같은 이름으로 들어오는 rename(x→y, 기존 y 삭제)을 덮지 않도록 뺀다 (이름이 겹치면 TS Map 처럼 뒤의 것)
    let changes: HashMap<&str, &Change<Column>> = d
        .columns
        .iter()
        .filter(|c| c.op != Op::Drop)
        .map(|c| (c.name.as_str(), c))
        .collect();
    let moved: HashSet<&str> = d.moved.iter().map(String::as_str).collect();
    let bases = base_columns(d);
    for (idx, raw) in to.columns.iter().enumerate() {
        let ch = changes.get(raw.name.as_str()).copied();
        let op = ch.map(|c| c.op);
        let old = ch.and_then(|c| c.old_name.as_deref()).unwrap_or_default();
        if !include(&raw.name) {
            if split == Split::Main && op == Some(Op::Rename) {
                out.clauses
                    .push(format!("RENAME COLUMN {} TO {}", q(old), q(&raw.name)));
            }
            continue;
        }
        let is_moved = moved.contains(raw.name.as_str());
        let is_forced = forced.contains(&raw.name);
        if !is_moved && !is_forced && op.is_none() {
            continue;
        }
        let before = if op == Some(Op::Add) {
            None
        } else {
            bases.get(raw.name.as_str()).copied()
        };
        let col = fill_column(raw, before);
        out.notes.extend(column_note(&col));
        if has_unknown_generated(&col) {
            out.missing.push(col.name.clone());
        }
        if let Some(before) = before {
            let kinds = [storage_of(before), storage_of(&col)];
            if kinds.contains(&"VIRTUAL") && kinds.contains(&"STORED") {
                out.storage.push(col.name.clone());
            } else if kinds.contains(&"VIRTUAL") && kinds.contains(&"NONE") {
                out.to_virtual.push(col.name.clone());
            }
        }
        let pos = match idx.checked_sub(1) {
            None => " FIRST".to_owned(),
            Some(prev) => format!(" AFTER {}", q(&to.columns[prev].name)),
        };
        let moved_pos = if is_moved { pos.as_str() } else { "" };
        let def = print_column(&printable(&inherit_collation(&col, to)), false);
        let is_plain_rename = ch.is_some_and(|c| c.fields.is_empty()) && !is_moved && !is_forced;
        out.clauses.push(match op {
            Some(Op::Add) => {
                let is_last = idx + 1 == to.columns.len();
                format!("ADD COLUMN {def}{}", if is_last { "" } else { &pos })
            }
            Some(Op::Rename) if is_plain_rename => {
                format!("RENAME COLUMN {} TO {}", q(old), q(&col.name))
            }
            Some(Op::Rename) if split != Split::Post => {
                format!("CHANGE COLUMN {} {def}{moved_pos}", q(old))
            }
            _ => format!("MODIFY COLUMN {def}{moved_pos}"),
        });
    }
}

/// 가시성만 바뀐 인덱스는 ALTER INDEX 로 처리, 그 외 변경은 DROP 후 ADD
fn rebuilds_index(i: &Change<Index>) -> bool {
    match i.op {
        Op::Rename => !i.fields.is_empty(),
        Op::Modify => {
            let is_primary = i.to.as_ref().is_some_and(|t| t.kind == IndexKind::Primary);
            !(i.fields.len() == 1 && i.fields[0] == "invisible" && !is_primary)
        }
        Op::Add | Op::Drop => false,
    }
}

fn drop_index(name: &str, kind: IndexKind) -> String {
    if kind == IndexKind::Primary {
        "DROP PRIMARY KEY".to_owned()
    } else {
        format!("DROP INDEX {}", q(name))
    }
}

fn add_index(i: &Index) -> String {
    let name = if i.kind == IndexKind::Primary {
        String::new()
    } else {
        format!(" {}", q(&i.name))
    };
    let parts = print_index_parts(&i.parts);
    let mut s = format!("ADD {}{name} {parts}", add_keyword(i.kind));
    if let Some(using) = i.using.as_deref().filter(|u| !u.is_empty()) {
        s.push_str(&format!(" USING {using}"));
    }
    // 판정 4: 저장된 null 은 'null' 로 쓴다 (TS `${i.keyBlockSize}`)
    if let Some(size) = stored_text(i.key_block_size) {
        s.push_str(&format!(" KEY_BLOCK_SIZE={size}"));
    }
    if let Some(parser) = i.parser.as_deref().filter(|p| !p.is_empty()) {
        s.push_str(&format!(" WITH PARSER {}", q(parser)));
    }
    if let Some(comment) = &i.comment {
        s.push_str(&format!(" COMMENT {}", quote_string(comment)));
    }
    if i.invisible {
        s.push_str(" INVISIBLE");
    }
    s
}

fn option_clauses(changes: &[OptionChange]) -> Vec<String> {
    changes
        .iter()
        .filter_map(|o| match &o.to {
            Some(to) => Some(format!("{}={to}", o.key)),
            None => option_reset(&o.key).map(str::to_owned),
        })
        .collect()
}

fn option_notes(changes: &[OptionChange]) -> Vec<String> {
    changes
        .iter()
        .filter(|o| o.to.is_none() && option_reset(&o.key).is_none())
        .map(|o| {
            format!(
                "[수동 확인 필요] {} 옵션 제거: 기본값으로 되돌리는 구문이 없습니다",
                o.key
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::ddl::generate_ddl;
    use crate::ddl::tests::scenario_diff;

    fn change(key: &str, to: Option<&str>) -> OptionChange {
        OptionChange {
            key: key.to_owned(),
            from: Some("x".to_owned()),
            to: to.map(str::to_owned),
        }
    }

    /// 조사 §5.2 `OPTION_RESET[key]` (ddl-alter.ts:284·289): 고정 키만 찾는다. 판정 13 — 'constructor' 같은 프로토타입 키는 없는 키로 본다
    /// (TS 는 Object 생성자 함수를 찾아 그 소스 문자열을 절로 낸다)
    #[test]
    fn option_reset_looks_up_own_keys_only() {
        let changes = [
            change("ENGINE", Some("MyISAM")),
            change("COMMENT", None),
            change("COMPRESSION", None),
            change("constructor", None),
            change("UNION", None),
        ];
        assert_eq!(
            option_clauses(&changes),
            ["ENGINE=MyISAM", "COMMENT=''", "COMPRESSION='None'"]
        );
        assert_eq!(
            option_notes(&changes),
            [
                "[수동 확인 필요] constructor 옵션 제거: 기본값으로 되돌리는 구문이 없습니다",
                "[수동 확인 필요] UNION 옵션 제거: 기본값으로 되돌리는 구문이 없습니다",
            ]
        );
    }

    /// 판정 4: KEY_BLOCK_SIZE 는 없음·null·수를 가른다 (TS `${i.keyBlockSize}` — null 은 'null')
    #[test]
    fn add_index_prints_stored_key_block_size() {
        let index = |kbs: serde_json::Value| -> Index {
            serde_json::from_value(json!({"name": "ix", "kind": "INDEX", "parts": [{"column": "a", "desc": false}], "invisible": false, "keyBlockSize": kbs}))
                .unwrap()
        };
        assert_eq!(
            add_index(&index(json!(null))),
            "ADD INDEX `ix` (`a`) KEY_BLOCK_SIZE=null"
        );
        assert_eq!(
            add_index(&index(json!(8))),
            "ADD INDEX `ix` (`a`) KEY_BLOCK_SIZE=8"
        );
    }

    /// 판정 8 (조사 §7-8): partitionKeyChanges 의 tokenize 는 오류를 잡지 않는다. 손으로 만든 파티션 식이면 alterStatements·generateDdl 이
    /// 같은 LexError 를 낸다 (TS 탐침 /tmp/rust-core-t10/probe/risk.out pk lex)
    #[test]
    fn partition_key_changes_raise_lex_error() {
        let mut d = scenario_diff("partition-key-rename");
        let from = d.tables[0].partition.as_mut().and_then(|p| p.from.as_mut());
        from.unwrap().expr = "`id` + 'x".to_owned();
        for err in [
            alter_statements(&d.tables[0]).unwrap_err(),
            generate_ddl(&d).unwrap_err(),
        ] {
            assert_eq!(
                (err.kind, err.message.as_str()),
                ("LexError", "닫히지 않은 따옴표 (위치 7)")
            );
        }
    }
}
