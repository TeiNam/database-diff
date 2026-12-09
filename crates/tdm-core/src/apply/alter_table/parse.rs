//! alter-table.ts 의 절 읽기 (parseClause 와 그 갈래). 절은 쓴 차례로 모은다 — 적용 단계는 alter_table.rs 가 MySQL 차례로 정한다
use crate::apply::auto_index::IndexRename;
use crate::apply::def_parser::{
    parse_column_spec, parse_constraint, parse_default, parse_position, starts_constraint,
};
use crate::apply::keys::{KeyDrop, KeyDropKind, column_key_items};
use crate::apply::lists::split_list;
use crate::apply::options::{innodb_engine_name, option_value, parse_common_option};
use crate::apply::state::{State, object_name};
use crate::apply::types::{ColumnSpec, ConstraintItem, DefaultSpec, Position, RE_EXPORT, fail};
use crate::cursor::Cursor;
use crate::error::CoreError;

const PARTITION_WORDS: [&str; 13] = [
    "PARTITION",
    "REMOVE",
    "COALESCE",
    "REORGANIZE",
    "TRUNCATE",
    "EXCHANGE",
    "ANALYZE",
    "CHECK",
    "OPTIMIZE",
    "REBUILD",
    "REPAIR",
    "DISCARD",
    "IMPORT",
];
const CHARSET_WORDS: [&str; 5] = ["CONVERT", "DEFAULT", "CHARACTER", "CHARSET", "COLLATE"];

fn partition<T>() -> Result<T, CoreError> {
    fail(format!(
        "파티션 절은 1차 지원 범위가 아닙니다 (MySQL 이 행을 옮깁니다) — {RE_EXPORT}"
    ))
}

/// ALTER COLUMN 이 컬럼에 하는 일 (TS 는 컬럼을 바꾸는 함수를 담는다)
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ColumnSet {
    Default(DefaultSpec),
    DropDefault,
    Invisible(bool),
}

/// ALTER TABLE 절 하나 (TS `Clause`). pos None: 위치를 쓰지 않았다
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Clause {
    Add {
        spec: ColumnSpec,
        pos: Option<Position>,
    },
    /// MODIFY(rename=false)·CHANGE(true)
    Modify {
        old: String,
        spec: ColumnSpec,
        pos: Option<Position>,
        rename: bool,
    },
    RenameColumn {
        old: String,
        to: String,
    },
    AlterColumn {
        old: String,
        set: ColumnSet,
    },
    DropColumn {
        name: String,
    },
    Key(ConstraintItem),
    DropKey(KeyDrop),
    RenameIndex(IndexRename),
    IndexVisibility {
        name: String,
        invisible: bool,
    },
    /// value None 은 옵션을 지운다
    SetOption {
        key: String,
        value: Option<String>,
    },
    RenameTable {
        to: String,
    },
    Noop,
}

impl Clause {
    /// TS COLUMN_CLAUSES
    pub(super) fn is_column(&self) -> bool {
        matches!(
            self,
            Self::Add { .. }
                | Self::Modify { .. }
                | Self::RenameColumn { .. }
                | Self::AlterColumn { .. }
                | Self::DropColumn { .. }
        )
    }

    /// 컬럼 이름과 자리를 바꾸지 않는 절: 컬럼 절이 아니거나, 기본값·가시성(ALTER COLUMN)이나 위치 없이 정의만 바꾸는 MODIFY
    pub(super) fn keeps_column_names(&self) -> bool {
        !self.is_column()
            || matches!(
                self,
                Self::AlterColumn { .. }
                    | Self::Modify {
                        rename: false,
                        pos: None,
                        ..
                    }
            )
    }
}

/// 쉼표로 나눈 절 목록 (한 항목이 여러 절이 될 수 있다: 컬럼 정의 안의 키, ADD (…), 이어 쓴 테이블 옵션)
pub(super) fn parse_clauses(c: &Cursor, st: &State) -> Result<Vec<Clause>, CoreError> {
    let mut clauses = Vec::new();
    for toks in split_list(c.toks.get(c.i..).unwrap_or_default(), "ALTER TABLE 절")? {
        clauses.extend(parse_clause(&mut Cursor::new(toks, c.src), st)?);
    }
    Ok(clauses)
}

fn parse_clause(c: &mut Cursor, st: &State) -> Result<Vec<Clause>, CoreError> {
    if c.accept_word(&["ADD"]) {
        return parse_add(c);
    }
    if c.accept_word(&["MODIFY"]) {
        c.accept_word(&["COLUMN"]);
        let spec = parse_column_spec(c)?;
        let old = spec.name.clone();
        return parse_modify(c, old, spec, false);
    }
    if c.accept_word(&["CHANGE"]) {
        c.accept_word(&["COLUMN"]);
        let old = c.ident()?.to_owned();
        let spec = parse_column_spec(c)?;
        return parse_modify(c, old, spec, true);
    }
    let clause = if c.accept_word(&["DROP"]) {
        parse_drop(c)?
    } else if c.accept_word(&["RENAME"]) {
        parse_rename(c, st)?
    } else if c.accept_word(&["ALTER"]) {
        parse_alter(c)?
    } else {
        return parse_options(c);
    };
    end(c)?;
    Ok(vec![clause])
}

/// MODIFY·CHANGE 의 위치와 그 뒤의 컬럼 키
fn parse_modify(
    c: &mut Cursor,
    old: String,
    spec: ColumnSpec,
    rename: bool,
) -> Result<Vec<Clause>, CoreError> {
    let pos = parse_position(c)?;
    end(c)?;
    let keys = column_keys(&spec);
    let modify = Clause::Modify {
        old,
        spec,
        pos,
        rename,
    };
    Ok(std::iter::once(modify).chain(keys).collect())
}

/// 컬럼 정의 안의 PRIMARY KEY·UNIQUE 는 그 컬럼 절 바로 뒤의 키 절과 같다 (MySQL 도 문장의 키 목록에 쓴 차례대로 넣는다)
fn column_keys(spec: &ColumnSpec) -> Vec<Clause> {
    column_key_items(spec)
        .into_iter()
        .map(|item| Clause::Key(ConstraintItem::Index(item)))
        .collect()
}

/// 절 끝: 남은 토큰이 있으면 실패
fn end(c: &Cursor) -> Result<(), CoreError> {
    match c.peek(0) {
        Some(t) => fail(format!("알 수 없는 내용입니다: {} (MySQL 1064)", t.v)),
        None => Ok(()),
    }
}

fn parse_add(c: &mut Cursor) -> Result<Vec<Clause>, CoreError> {
    if c.is_word(&["PARTITION"]) {
        return partition();
    }
    if !c.accept_word(&["COLUMN"]) && starts_constraint(c) {
        let item = parse_constraint(c)?;
        end(c)?;
        return Ok(vec![Clause::Key(item)]);
    }
    if c.is_op("(") {
        let mut specs = Vec::new();
        for toks in split_list(c.paren_tokens()?, "컬럼")? {
            let mut one = Cursor::new(toks, c.src);
            specs.push(parse_column_spec(&mut one)?);
            end(&one)?;
        }
        end(c)?;
        let mut clauses = Vec::new();
        for spec in specs {
            let keys = column_keys(&spec);
            clauses.push(Clause::Add { spec, pos: None });
            clauses.extend(keys);
        }
        return Ok(clauses);
    }
    let spec = parse_column_spec(c)?;
    let pos = parse_position(c)?;
    end(c)?;
    let keys = column_keys(&spec);
    Ok(std::iter::once(Clause::Add { spec, pos })
        .chain(keys)
        .collect())
}

fn parse_drop(c: &mut Cursor) -> Result<Clause, CoreError> {
    let key = |what, name: &str| {
        Clause::DropKey(KeyDrop {
            what,
            name: name.to_owned(),
        })
    };
    if c.accept_word(&["PRIMARY", "KEY"]) {
        return Ok(key(KeyDropKind::Primary, "PRIMARY"));
    }
    if c.accept_word(&["INDEX"]) || c.accept_word(&["KEY"]) {
        return Ok(key(KeyDropKind::Index, c.ident()?));
    }
    if c.accept_word(&["FOREIGN", "KEY"]) {
        return Ok(key(KeyDropKind::Fk, c.ident()?));
    }
    if c.accept_word(&["CHECK"]) {
        return Ok(key(KeyDropKind::Check, c.ident()?));
    }
    if c.accept_word(&["CONSTRAINT"]) {
        return Ok(key(KeyDropKind::Constraint, c.ident()?));
    }
    if c.is_word(&["PARTITION"]) {
        return partition();
    }
    c.accept_word(&["COLUMN"]);
    let name = c.ident()?.to_owned();
    if !c.accept_word(&["RESTRICT"]) {
        c.accept_word(&["CASCADE"]);
    }
    Ok(Clause::DropColumn { name })
}

fn parse_rename(c: &mut Cursor, st: &State) -> Result<Clause, CoreError> {
    if c.accept_word(&["COLUMN"]) {
        let old = c.ident()?.to_owned();
        c.expect_word(&["TO"])?;
        let to = c.ident()?.to_owned();
        return Ok(Clause::RenameColumn { old, to });
    }
    if c.accept_word(&["INDEX"]) || c.accept_word(&["KEY"]) {
        let old = c.ident()?.to_owned();
        c.expect_word(&["TO"])?;
        let to = c.ident()?.to_owned();
        return Ok(Clause::RenameIndex(IndexRename { old, to }));
    }
    if !c.accept_word(&["TO"]) {
        c.accept_word(&["AS"]);
    }
    let to = object_name(c, st)?.to_owned();
    Ok(Clause::RenameTable { to })
}

fn parse_alter(c: &mut Cursor) -> Result<Clause, CoreError> {
    if c.accept_word(&["INDEX"]) {
        let name = c.ident()?.to_owned();
        if c.accept_word(&["INVISIBLE"]) {
            return Ok(Clause::IndexVisibility {
                name,
                invisible: true,
            });
        }
        c.expect_word(&["VISIBLE"])?;
        return Ok(Clause::IndexVisibility {
            name,
            invisible: false,
        });
    }
    if c.is_word(&["CHECK"]) || c.is_word(&["CONSTRAINT"]) {
        return fail(format!(
            "ALTER CHECK·CONSTRAINT 는 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
        ));
    }
    c.accept_word(&["COLUMN"]);
    let old = c.ident()?.to_owned();
    let set = if c.accept_word(&["SET", "DEFAULT"]) {
        if c.is_op("(") {
            return fail(format!(
                "식 기본값 SET DEFAULT (…) 은 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
            ));
        }
        ColumnSet::Default(parse_default(c)?)
    } else if c.accept_word(&["DROP", "DEFAULT"]) {
        ColumnSet::DropDefault
    } else if c.accept_word(&["SET", "VISIBLE"]) {
        ColumnSet::Invisible(false)
    } else if c.accept_word(&["SET", "INVISIBLE"]) {
        ColumnSet::Invisible(true)
    } else {
        let at = c.peek(0).map_or("(끝)", |t| t.v.as_str());
        return fail(format!(
            "알 수 없는 ALTER COLUMN 절입니다: {at} (MySQL 1064)"
        ));
    };
    Ok(Clause::AlterColumn { old, set })
}

/// 테이블 옵션 (쉼표 없이 이어 쓸 수 있다). ROW_FORMAT=DEFAULT·KEY_BLOCK_SIZE=0·COMMENT='' 는 옵션을 지운다
fn parse_options(c: &mut Cursor) -> Result<Vec<Clause>, CoreError> {
    let mut out = Vec::new();
    while let Some(head) = c.peek(0) {
        let word = head.v.to_uppercase();
        if let Some(common) = parse_common_option(c)? {
            out.push(Clause::SetOption {
                key: common.key,
                value: common.value,
            });
        } else if c.accept_word(&["ENGINE"]) {
            let engine = innodb_engine_name(option_value(c)?)?;
            out.push(Clause::SetOption {
                key: "ENGINE".into(),
                value: Some(engine.to_owned()),
            });
        } else if c.accept_word(&["AUTO_INCREMENT"])
            || c.accept_word(&["ALGORITHM"])
            || c.accept_word(&["LOCK"])
        {
            option_value(c)?;
            out.push(Clause::Noop);
        } else if c.accept_word(&["FORCE"]) {
            out.push(Clause::Noop);
        } else if CHARSET_WORDS.contains(&word.as_str()) {
            return fail(format!(
                "테이블 문자셋 변경(CONVERT TO·CHARACTER SET=·COLLATE=)은 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
            ));
        } else if PARTITION_WORDS.contains(&word.as_str()) {
            return partition();
        } else {
            return fail(format!(
                "지원하지 않는 ALTER TABLE 절입니다: {} — {RE_EXPORT}",
                head.v
            ));
        }
    }
    Ok(out)
}
