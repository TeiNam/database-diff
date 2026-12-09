//! charset-ddl.ts: 테이블 기본 문자셋·콜레이션 변경 계획.
//! CONVERT TO 는 모든 문자열 컬럼의 데이터를 새 문자셋으로 옮기므로 손실이 없을 때만 쓰고,
//! 그 밖에는 테이블 옵션(DEFAULT CHARSET=… COLLATE=…)과 실제로 바뀌는 컬럼의 MODIFY 로 처리한다
use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex_lite::Regex;

use crate::diff::{Op, OptionChange, TableDiff, has_text};
use crate::js::regex;
use crate::lexer::quote_ident;
use crate::model::{Column, Fidelity, Table};
use crate::partial_fill::{NOTE_PREFIX, fill_column, is_string_type};

pub const CHARSET_KEYS: [&str; 2] = ["DEFAULT CHARSET", "COLLATE"];
/// `/^(tiny|medium|long)?text\b/i` (`\b`·`/i` 는 ASCII, 판정 11)
static TEXT_TYPE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^(?:tiny|medium|long)?text\b"));
/// utf8mb4 로 옮겨도 모든 문자를 표현할 수 있는 문자셋
const UTF8MB4_SUBSETS: [&str; 3] = ["latin1", "ascii", "utf8mb3"];
pub const DATA_NOTE_PREFIX: &str = "[데이터 확인]";

/// TS Set 은 넣은 순서를 지킨다 (IndexSet)
#[derive(Debug, Clone, PartialEq)]
pub struct CharsetPlan {
    /// 안전할 때만 만드는 CONVERT TO 절 ('ALTER TABLE …' 없이)
    pub convert: Option<String>,
    /// 본 ALTER 에서 MODIFY 로 다시 정의할 컬럼 (TARGET 이름)
    pub columns: IndexSet<String>,
    /// convert 가 있으면 CONVERT 문장, 없으면 본 ALTER 에 붙인다
    pub notes: Vec<String>,
    /// convert 의 대상 문자셋
    pub charset: Option<String>,
    /// notes 중 넓힌 TEXT 계열 컬럼 되돌리기 안내
    pub widened_notes: Option<Vec<String>>,
    /// convert 가 넓힌 TEXT 계열 컬럼 (columns 의 부분 집합). CONVERT 와 같은 ALTER 에서 정의하면 다시 넓어지므로 뒤 ALTER 에서만 되돌린다 (8.4 실측)
    pub widened: Option<IndexSet<String>>,
}

struct TableCharset {
    charset: Option<String>,
    collation: Option<String>,
}

struct ColumnPair<'a> {
    /// unknown 속성을 BASE 로 채운 TARGET 컬럼
    col: Column,
    /// 짝지어진 BASE 문자열 컬럼
    base: Option<&'a Column>,
}

/// 컬럼의 실제 문자셋·콜레이션. 콜레이션이 문자셋 기본값이라 이름을 모르면 ''
#[derive(PartialEq)]
struct Effective {
    charset: Option<String>,
    collation: String,
}

fn norm_charset(c: &str) -> String {
    let lower = c.to_lowercase();
    if lower == "utf8" {
        "utf8mb3".to_owned()
    } else {
        lower
    }
}

/// 콜레이션 이름의 문자셋 부분 (`collation.split('_')[0]`)
fn charset_part(collation: &str) -> &str {
    collation.split('_').next().unwrap_or(collation)
}

/// TARGET 이름 → 짝지어진 BASE 컬럼 (rename 반영). 같은 이름이면 TS Map 처럼 처음 자리에 뒤의 값이 남는다
pub fn base_columns(d: &TableDiff) -> IndexMap<&str, &Column> {
    let own = d
        .from
        .iter()
        .flat_map(|t| &t.columns)
        .map(|c| (c.name.as_str(), c));
    let renamed = d
        .columns
        .iter()
        .filter(|c| c.op == Op::Rename)
        .filter_map(|c| c.from.as_ref().map(|from| (c.name.as_str(), from)));
    own.chain(renamed).collect()
}

fn table_charset(t: &Table) -> TableCharset {
    let value = |key: &str| {
        t.options
            .iter()
            .find(|o| o.key == key)
            .map(|o| o.value.as_str())
    };
    let collation = value("COLLATE");
    let charset = value("DEFAULT CHARSET").or_else(|| collation.map(charset_part));
    TableCharset {
        charset: charset.map(norm_charset),
        collation: collation.map(str::to_owned),
    }
}

fn effective(c: &Column, t: &TableCharset) -> Effective {
    let charset = match (c.charset.as_deref(), c.collation.as_deref()) {
        (Some(charset), _) if !charset.is_empty() => Some(norm_charset(charset)),
        (_, Some(collation)) if !collation.is_empty() => {
            Some(norm_charset(charset_part(collation)))
        }
        _ => t.charset.clone(),
    };
    let collation = match &c.collation {
        Some(collation) => collation.clone(),
        None if charset == t.charset => t.collation.clone().unwrap_or_default(),
        None => String::new(),
    };
    Effective { charset, collation }
}

/// 손실 없는 변환: 같은 문자셋(콜레이션만 변경), ascii 에서, latin1·ascii·utf8mb3 에서 utf8mb4 로
pub fn is_lossless_conversion(from: Option<&str>, to: Option<&str>) -> bool {
    let (Some(from), Some(to)) = (from, to) else {
        return false;
    };
    from == to || from == "ascii" || (to == "utf8mb4" && UTF8MB4_SUBSETS.contains(&from))
}

/// TARGET 에서 테이블 기본값을 상속하지 않는(명시 지정한) 문자열 컬럼
fn is_explicit(c: &Column, t: &TableCharset) -> bool {
    has_text(&c.charset) || (has_text(&c.collation) && c.collation != t.collation)
}

/// TARGET 문자열 컬럼과 짝지어진 BASE 컬럼. d 는 짝지어진 테이블의 diff 다 (to 가 없으면 정의역 밖이라 빈 목록, TS 는 TypeError)
fn column_pairs(d: &TableDiff) -> Vec<ColumnPair<'_>> {
    let Some(to) = &d.to else {
        return vec![];
    };
    let bases = base_columns(d);
    let added: HashSet<&str> = d
        .columns
        .iter()
        .filter(|c| c.op == Op::Add)
        .map(|c| c.name.as_str())
        .collect();
    to.columns
        .iter()
        .filter(|c| is_string_type(&c.r#type))
        .map(|raw| {
            let base = if added.contains(raw.name.as_str()) {
                None
            } else {
                bases.get(raw.name.as_str()).copied()
            };
            ColumnPair {
                col: fill_column(raw, base),
                base: base.filter(|b| is_string_type(&b.r#type)),
            }
        })
        .collect()
}

/// 실효 문자셋·콜레이션이 바뀌는 짝지어진 컬럼 (TARGET 이름)
fn changed_columns(pairs: &[ColumnPair], from: &TableCharset, to: &TableCharset) -> Vec<String> {
    pairs
        .iter()
        .filter(|p| {
            p.base
                .is_some_and(|b| effective(b, from) != effective(&p.col, to))
        })
        .map(|p| p.col.name.clone())
        .collect()
}

pub fn charset_plan(d: &TableDiff) -> Option<CharsetPlan> {
    let sets_charset = d
        .options
        .iter()
        .any(|o| CHARSET_KEYS.contains(&o.key.as_str()) && o.to.is_some());
    // from·to 가 없는 diff 는 정의역 밖이다 (TS 는 TypeError)
    let (true, Some(from_table), Some(to_table)) = (sets_charset, &d.from, &d.to) else {
        return None;
    };
    let to = table_charset(to_table);
    if !has_text(&to.charset) {
        return None;
    }
    let from = table_charset(from_table);
    let pairs = column_pairs(d);
    let narrowed: Vec<&ColumnPair> = pairs
        .iter()
        .filter(|p| {
            p.base.is_some_and(|b| {
                !is_lossless_conversion(
                    effective(b, &from).charset.as_deref(),
                    effective(&p.col, &to).charset.as_deref(),
                )
            })
        })
        .collect();
    let notes = common_notes(to_table);
    let is_safe = is_lossless_conversion(from.charset.as_deref(), to.charset.as_deref())
        && narrowed.is_empty()
        && !pairs.iter().any(|p| is_explicit(&p.col, &to));
    if is_safe {
        return Some(convert_plan(&pairs, &from, &to, notes));
    }
    let notes = if narrowed.is_empty() {
        notes
    } else {
        notes
            .into_iter()
            .chain([narrow_note(&narrowed, &from, &to)])
            .collect()
    };
    Some(CharsetPlan {
        convert: None,
        columns: changed_columns(&pairs, &from, &to).into_iter().collect(),
        notes,
        charset: None,
        widened_notes: None,
        widened: None,
    })
}

/// 테이블 기본 문자셋·콜레이션 변경으로 실효 문자셋·콜레이션이 바뀌는 문자열 컬럼(TARGET 이름).
/// 컬럼 diff 에는 안 잡히는 상속 컬럼도 포함한다 (FK 다시 만들기 판정용)
pub fn effective_charset_changes(d: &TableDiff) -> Vec<String> {
    let (Some(from), Some(to)) = (&d.from, &d.to) else {
        return vec![];
    };
    if d.unparsed || has_text(&from.parse_error) || has_text(&to.parse_error) {
        return vec![];
    }
    if !d
        .options
        .iter()
        .any(|o| CHARSET_KEYS.contains(&o.key.as_str()))
    {
        return vec![];
    }
    changed_columns(&column_pairs(d), &table_charset(from), &table_charset(to))
}

/// 문자셋 변경 문장에 맞춘 옵션 변경 목록. CONVERT TO 가 문자셋·콜레이션을 함께 바꾸고,
/// 옵션으로 바꿀 때는 DEFAULT CHARSET 만으로 기본 콜레이션이 정해지므로 COLLATE 제거는 따로 처리하지 않는다
pub fn charset_options(options: &[OptionChange], plan: Option<&CharsetPlan>) -> Vec<OptionChange> {
    let Some(plan) = plan else {
        return options.to_vec();
    };
    if has_text(&plan.convert) {
        return options
            .iter()
            .filter(|o| !CHARSET_KEYS.contains(&o.key.as_str()))
            .cloned()
            .collect();
    }
    let sets_charset = options
        .iter()
        .any(|o| o.key == "DEFAULT CHARSET" && o.to.is_some());
    options
        .iter()
        .filter(|o| !(sets_charset && o.key == "COLLATE" && o.to.is_none()))
        .cloned()
        .collect()
}

/// CONVERT TO 는 같은 ALTER 안의 컬럼 문자셋 지정을 덮어쓰므로 별도 문장으로 먼저 실행한다.
/// 그 뒤 본 ALTER 에서 BASE 에 명시 문자셋이 있던 컬럼, CONVERT 가 넓힌 TEXT 계열 컬럼(TEXT → MEDIUMTEXT 등)을 다시 정의한다
fn convert_plan(
    pairs: &[ColumnPair],
    from: &TableCharset,
    to: &TableCharset,
    notes: Vec<String>,
) -> CharsetPlan {
    let restored = pairs
        .iter()
        .filter(|p| p.base.is_some_and(|b| has_text(&b.charset)));
    let texts: Vec<&ColumnPair> = if from.charset == to.charset {
        vec![]
    } else {
        pairs
            .iter()
            .filter(|p| {
                p.base.is_some_and(|b| !has_text(&b.charset)) && TEXT_TYPE.is_match(&p.col.r#type)
            })
            .collect()
    };
    let collate = to
        .collation
        .as_deref()
        .filter(|c| !c.is_empty())
        .map_or_else(String::new, |c| format!(" COLLATE {c}"));
    let convert = format!(
        "CONVERT TO CHARACTER SET {}{collate}",
        to.charset.as_deref().unwrap_or_default()
    );
    let text_note: Vec<String> = if texts.is_empty() {
        vec![]
    } else {
        let names: Vec<String> = texts.iter().map(|p| quote_ident(&p.col.name)).collect();
        vec![format!(
            "{DATA_NOTE_PREFIX} CONVERT TO가 넓힌 TEXT 계열 컬럼({})을 TARGET 타입으로 되돌립니다. 변환으로 길어진 값이 타입 한도를 넘으면 실패하거나 잘릴 수 있습니다",
            names.join(", ")
        )]
    };
    CharsetPlan {
        convert: Some(convert),
        columns: restored
            .chain(texts.iter().copied())
            .map(|p| p.col.name.clone())
            .collect(),
        notes: notes.into_iter().chain(text_note.iter().cloned()).collect(),
        charset: to.charset.clone(),
        widened: Some(texts.iter().map(|p| p.col.name.clone()).collect()),
        widened_notes: Some(text_note),
    }
}

fn common_notes(to: &Table) -> Vec<String> {
    // TS 템플릿의 undefined 표기. DEFAULT CHARSET 이 없으면 문자셋을 콜레이션에서 얻었으므로 실제로는 나오지 않는다
    let collation = to
        .options
        .iter()
        .find(|o| o.key == "COLLATE")
        .map_or("undefined", |o| o.value.as_str());
    let guessed = (!to.options.iter().any(|o| o.key == "DEFAULT CHARSET"))
        .then(|| format!("{NOTE_PREFIX} 테이블 문자셋을 콜레이션({collation})에서 추정했습니다"));
    let partial = (to.fidelity == Fidelity::Partial).then(|| {
        format!("{NOTE_PREFIX} 컬럼별 문자셋을 알 수 없어 BASE의 명시 문자셋을 유지했습니다")
    });
    guessed.into_iter().chain(partial).collect()
}

fn narrow_note(narrowed: &[&ColumnPair], from: &TableCharset, to: &TableCharset) -> String {
    let list: Vec<String> = narrowed
        .iter()
        .map(|p| {
            let before = p.base.and_then(|b| effective(b, from).charset);
            let after = effective(&p.col, to).charset;
            format!(
                "{}({} → {})",
                quote_ident(&p.col.name),
                before.as_deref().unwrap_or("?"),
                after.as_deref().unwrap_or("?")
            )
        })
        .collect();
    format!(
        "{DATA_NOTE_PREFIX} 문자셋이 좁아지는 컬럼: {}. 대상 문자셋에 없는 문자가 있으면 엄격 모드에서는 오류(1366)로 실패하고, 아니면 '?'로 바뀝니다. 실행 전에 데이터를 확인하세요",
        list.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::diff::diff_table;
    use crate::diff::tests::{col, same, table, with};
    use crate::model::Table;

    /// TS ddl.test '손실 없는 변환 판정' (isLosslessConversion)
    #[test]
    fn lossless_conversion() {
        let to_utf8mb4 = ["latin1", "ascii", "utf8mb3", "utf8mb4"]
            .map(|c| is_lossless_conversion(Some(c), Some("utf8mb4")));
        assert_eq!(to_utf8mb4, [true, true, true, true]);
        assert!(is_lossless_conversion(Some("ascii"), Some("latin1")));
        assert!(!is_lossless_conversion(Some("utf8mb4"), Some("latin1")));
        assert!(!is_lossless_conversion(Some("utf8mb4"), Some("utf8mb3")));
        assert!(!is_lossless_conversion(Some("latin1"), Some("utf8mb3")));
        assert!(!is_lossless_conversion(None, Some("utf8mb4")));
    }

    /// 조사 §5.2 `/^(tiny|medium|long)?text\b/i`: `/i`·`\b` 는 ASCII 만 본다 (ı 는 i 가 아니고, ä 는 단어 글자가 아니다)
    #[test]
    fn text_type_is_ascii_case_insensitive() {
        let cases = [
            ("TEXT", true),
            ("MediumText", true),
            ("text(10)", true),
            ("textä", true),
            ("longtext", true),
            ("texts", false),
            ("tınytext", false),
            ("varchar(5)", false),
        ];
        for (ty, expected) in cases {
            assert_eq!(TEXT_TYPE.is_match(ty), expected, "{ty}");
        }
    }

    fn charset_table(charset: &str, columns: serde_json::Value, extra: serde_json::Value) -> Table {
        table(with(
            json!({"columns": columns, "options": [{"key": "ENGINE", "value": "InnoDB"}, {"key": "DEFAULT CHARSET", "value": charset}]}),
            extra,
        ))
    }

    /// 손실 없는 변환은 CONVERT TO 로 하고, BASE 명시 문자셋 컬럼과 넓어진 TEXT 계열 컬럼을 다시 정의한다. Set 은 넣은 순서다 (TS 탐침 M.convert)
    #[test]
    fn convert_plan_restores_explicit_and_widened_text() {
        let columns = |b: serde_json::Value| {
            json!([col("a", "text"), b, col("i", "int"), col("m", "MediumText")])
        };
        let base = charset_table(
            "utf8mb3",
            columns(with(col("b", "varchar(5)"), json!({"charset": "latin1"}))),
            json!({}),
        );
        let target = charset_table("utf8mb4", columns(col("b", "varchar(5)")), json!({}));
        let d = diff_table(&base, &target, &[], None);
        let plan = charset_plan(&d).unwrap();
        let note = "[데이터 확인] CONVERT TO가 넓힌 TEXT 계열 컬럼(`a`, `m`)을 TARGET 타입으로 되돌립니다. 변환으로 길어진 값이 타입 한도를 넘으면 실패하거나 잘릴 수 있습니다";
        assert_eq!(
            plan.convert.as_deref(),
            Some("CONVERT TO CHARACTER SET utf8mb4")
        );
        assert_eq!(plan.columns.iter().collect::<Vec<_>>(), ["b", "a", "m"]);
        assert_eq!(plan.notes, [note]);
        assert_eq!(plan.widened_notes, Some(vec![note.to_owned()]));
        assert_eq!(plan.charset.as_deref(), Some("utf8mb4"));
        assert_eq!(
            plan.widened
                .as_ref()
                .map(|w| w.iter().map(String::as_str).collect::<Vec<_>>()),
            Some(vec!["a", "m"])
        );
        assert_eq!(effective_charset_changes(&d), ["a", "b", "m"]);
        // CONVERT TO 가 문자셋·콜레이션을 함께 바꾸므로 옵션 변경은 뺀다
        assert!(charset_options(&d.options, Some(&plan)).is_empty());
    }

    /// 좁아지는 변환은 옵션과 MODIFY 로 하고 데이터 확인 안내를 붙인다. partial TARGET 안내가 먼저다 (TS 탐침 M.narrow)
    #[test]
    fn narrowed_columns_get_data_note() {
        let columns = json!([
            col("a", "text"),
            with(col("b", "varchar(5)"), json!({"collation": "utf8mb4_bin"}))
        ]);
        let base = charset_table("utf8mb4", columns.clone(), json!({}));
        let target = charset_table("latin1", columns, json!({"fidelity": "partial"}));
        let d = diff_table(&base, &target, &[], None);
        let plan = charset_plan(&d).unwrap();
        assert_eq!(plan.convert, None);
        assert_eq!(plan.columns.iter().collect::<Vec<_>>(), ["a"]);
        assert_eq!(
            plan.notes,
            [
                "[MD 기반 미확인] 컬럼별 문자셋을 알 수 없어 BASE의 명시 문자셋을 유지했습니다",
                "[데이터 확인] 문자셋이 좁아지는 컬럼: `a`(utf8mb4 → latin1). 대상 문자셋에 없는 문자가 있으면 엄격 모드에서는 오류(1366)로 실패하고, 아니면 '?'로 바뀝니다. 실행 전에 데이터를 확인하세요",
            ]
        );
        assert_eq!(effective_charset_changes(&d), ["a"]);
        assert_eq!(charset_options(&d.options, Some(&plan)), d.options);
    }

    /// DEFAULT CHARSET 이 없으면 콜레이션에서 문자셋을 추정하고 그렇게 안내한다 (TS 탐침 M.collate)
    #[test]
    fn charset_from_collation_is_noted() {
        let base = charset_table("utf8mb4", json!([col("a", "text")]), json!({}));
        let target = table(
            json!({"columns": [col("a", "text")], "options": [{"key": "ENGINE", "value": "InnoDB"}, {"key": "COLLATE", "value": "latin1_bin"}]}),
        );
        let plan = charset_plan(&diff_table(&base, &target, &[], None)).unwrap();
        assert_eq!(plan.columns.iter().collect::<Vec<_>>(), ["a"]);
        assert_eq!(
            plan.notes,
            [
                "[MD 기반 미확인] 테이블 문자셋을 콜레이션(latin1_bin)에서 추정했습니다",
                "[데이터 확인] 문자셋이 좁아지는 컬럼: `a`(utf8mb4 → latin1). 대상 문자셋에 없는 문자가 있으면 엄격 모드에서는 오류(1366)로 실패하고, 아니면 '?'로 바뀝니다. 실행 전에 데이터를 확인하세요",
            ]
        );
    }

    /// 옵션 계획에서 DEFAULT CHARSET 을 바꾸면 사라지는 COLLATE 는 따로 내지 않는다. CONVERT 계획은 문자셋 옵션을 모두 뺀다 (TS 탐침 charset-options)
    #[test]
    fn charset_options_follow_plan() {
        let options = |extra: serde_json::Value| {
            table(json!({"columns": [col("a", "text")], "options": extra}))
        };
        let narrow = diff_table(
            &options(
                json!([{"key": "ENGINE", "value": "InnoDB"}, {"key": "DEFAULT CHARSET", "value": "utf8mb4"}, {"key": "COLLATE", "value": "utf8mb4_bin"}]),
            ),
            &options(
                json!([{"key": "ENGINE", "value": "InnoDB"}, {"key": "DEFAULT CHARSET", "value": "latin1"}]),
            ),
            &[],
            None,
        );
        let plan = charset_plan(&narrow).unwrap();
        assert_eq!(plan.convert, None);
        same(
            &charset_options(&narrow.options, Some(&plan)),
            r#"[{"key":"DEFAULT CHARSET","from":"utf8mb4","to":"latin1"}]"#,
        );
        let convert = diff_table(
            &options(
                json!([{"key": "ENGINE", "value": "InnoDB"}, {"key": "COLLATE", "value": "latin1_bin"}]),
            ),
            &options(
                json!([{"key": "ENGINE", "value": "InnoDB"}, {"key": "DEFAULT CHARSET", "value": "latin1"}]),
            ),
            &[],
            None,
        );
        let plan = charset_plan(&convert).unwrap();
        assert_eq!(
            plan.convert.as_deref(),
            Some("CONVERT TO CHARACTER SET latin1")
        );
        assert!(charset_options(&convert.options, Some(&plan)).is_empty());
    }

    /// 문자셋 옵션이 바뀌지 않으면 계획이 없다 (TS 탐침 M.none)
    #[test]
    fn no_plan_without_charset_option_change() {
        let base = charset_table("utf8mb4", json!([col("a", "text")]), json!({}));
        let target = charset_table(
            "utf8mb4",
            json!([with(col("a", "text"), json!({"charset": "latin1"}))]),
            json!({}),
        );
        let d = diff_table(&base, &target, &[], None);
        assert!(charset_plan(&d).is_none());
        assert_eq!(charset_options(&d.options, None), d.options);
    }

    /// SQL 덤프 두 개의 첫 테이블 diff (carry 탐침과 같은 입력)
    fn sql_diff(base: &str, target: &str, renames: &str) -> TableDiff {
        let model = |sql: &str| crate::parse_dump::parse_sql_dump(sql).unwrap().model;
        let renames = crate::diff::tests::renames(renames);
        let mut d = crate::diff::diff_schemas(&model(base), &model(target), &renames);
        d.tables.remove(0)
    }

    fn create(cols: &str, tail: &str) -> String {
        format!("CREATE TABLE `t` (\n{cols}\n) ENGINE=InnoDB {tail};")
    }

    /// CharsetPlan 을 TS 탐침 출력과 같은 모양으로 (Set 은 배열, 없는 필드는 키 없음)
    fn plan_value(p: &CharsetPlan) -> serde_json::Value {
        let mut v = json!({"columns": p.columns.iter().collect::<Vec<_>>(), "notes": p.notes});
        let optional = [
            ("convert", p.convert.as_ref().map(|c| json!(c))),
            ("charset", p.charset.as_ref().map(|c| json!(c))),
            ("widenedNotes", p.widened_notes.as_ref().map(|n| json!(n))),
            (
                "widened",
                p.widened
                    .as_ref()
                    .map(|w| json!(w.iter().collect::<Vec<_>>())),
            ),
        ];
        for (key, value) in optional {
            if let Some(value) = value {
                v[key] = value;
            }
        }
        v
    }

    fn check_plan(d: &TableDiff, plan: &str, options: &str) {
        let p = charset_plan(d).unwrap();
        assert_eq!(
            plan_value(&p),
            serde_json::from_str::<serde_json::Value>(plan).unwrap()
        );
        same(&charset_options(&d.options, Some(&p)), options);
    }

    /// carry(Task 8 리뷰 Minor 3): 콜레이션이 붙는 CONVERT 와 다른 문자셋이라 넓힌 TEXT (TS 탐침 /tmp/rust-core-t10/probe/carry.out C1)
    #[test]
    fn convert_with_collate_restores_widened_text() {
        let cols = "  `a` varchar(10) DEFAULT NULL,\n  `b` text";
        let d = sql_diff(
            &create(cols, "DEFAULT CHARSET=latin1"),
            &create(cols, "DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci"),
            "[]",
        );
        let note = "[데이터 확인] CONVERT TO가 넓힌 TEXT 계열 컬럼(`b`)을 TARGET 타입으로 되돌립니다. 변환으로 길어진 값이 타입 한도를 넘으면 실패하거나 잘릴 수 있습니다";
        check_plan(
            &d,
            &json!({"convert": "CONVERT TO CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci", "columns": ["b"], "notes": [note], "widenedNotes": [note], "charset": "utf8mb4", "widened": ["b"]}).to_string(),
            "[]",
        );
    }

    /// carry: 콜레이션만 다른 명시 컬럼(is_explicit 의 두 번째 조건)이면 CONVERT 하지 않고 바뀌는 컬럼을 다시 정의한다 (탐침 C2)
    #[test]
    fn collation_only_explicit_column_blocks_convert() {
        let d = sql_diff(
            &create("  `a` varchar(10) DEFAULT NULL", "DEFAULT CHARSET=utf8mb3"),
            &create(
                "  `a` varchar(10) COLLATE utf8mb4_bin DEFAULT NULL",
                "DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci",
            ),
            "[]",
        );
        check_plan(
            &d,
            r#"{"columns":["a"],"notes":[]}"#,
            r#"[{"key":"DEFAULT CHARSET","from":"utf8mb3","to":"utf8mb4"},{"key":"COLLATE","to":"utf8mb4_0900_ai_ci"}]"#,
        );
    }

    /// carry: 같은 문자셋의 콜레이션 변경은 TEXT 를 넓히지 않는다 — texts 가 비고 widened 는 빈 집합이다 (탐침 C3)
    #[test]
    fn same_charset_collation_change_widens_nothing() {
        let d = sql_diff(
            &create(
                "  `a` text",
                "DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_general_ci",
            ),
            &create(
                "  `a` text",
                "DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci",
            ),
            "[]",
        );
        check_plan(
            &d,
            r#"{"convert":"CONVERT TO CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci","columns":[],"notes":[],"widenedNotes":[],"charset":"utf8mb4","widened":[]}"#,
            "[]",
        );
    }

    /// carry: column_pairs 의 rename 갈래(옛 이름의 BASE 컬럼)와 add 갈래(같은 이름의 BASE 컬럼이 있어도 짝이 없다)
    /// (탐침 carry.out C4, 컬럼 fields 는 c4.out)
    #[test]
    fn column_pairs_follow_rename_and_skip_added() {
        let d = sql_diff(
            &create(
                "  `a` varchar(10) CHARACTER SET latin1 DEFAULT NULL,\n  `x` int DEFAULT NULL",
                "DEFAULT CHARSET=utf8mb3",
            ),
            &create(
                "  `a2` varchar(10) DEFAULT NULL,\n  `a` varchar(10) DEFAULT NULL,\n  `x` int DEFAULT NULL",
                "DEFAULT CHARSET=utf8mb4",
            ),
            r#"[{"kind":"column","table":"t","from":"a","to":"a2","allowOverlap":true}]"#,
        );
        same(
            &crate::diff::tests::summary(&d.columns),
            r#"[["rename","a2",["charset"]],["add","a",[]]]"#,
        );
        check_plan(
            &d,
            r#"{"convert":"CONVERT TO CHARACTER SET utf8mb4","columns":["a2"],"notes":[],"widenedNotes":[],"charset":"utf8mb4","widened":[]}"#,
            "[]",
        );
    }

    /// carry: 'utf8' 은 utf8mb3 이고 문자셋 이름은 소문자로 본다 (UTF8 → UTF8MB4 는 손실 없는 CONVERT, 탐침 C5)
    #[test]
    fn utf8_alias_and_case_are_normalized() {
        let cols = "  `a` varchar(10) DEFAULT NULL";
        let d = sql_diff(
            &create(cols, "DEFAULT CHARSET=UTF8"),
            &create(cols, "DEFAULT CHARSET=UTF8MB4"),
            "[]",
        );
        check_plan(
            &d,
            r#"{"convert":"CONVERT TO CHARACTER SET utf8mb4","columns":[],"notes":[],"widenedNotes":[],"charset":"utf8mb4","widened":[]}"#,
            "[]",
        );
    }
}
