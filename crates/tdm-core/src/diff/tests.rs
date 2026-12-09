use serde::Serialize;
use serde_json::{Value, json};

use super::*;
use crate::api::call;
use crate::canonical::canonical_json;
use crate::model::{IndexField, TableField};
use crate::partition_ddl::partition_statements;
use crate::rename_check::IgnoredRename;

/// 값으로 비교한다 (키 순서·수 표기 5·5.0 은 보지 않는다, 판정 1)
pub(crate) fn same<T: Serialize>(actual: &T, expected: &str) {
    let actual = canonical_json(&serde_json::to_value(actual).unwrap());
    let expected = canonical_json(&serde_json::from_str::<Value>(expected).unwrap());
    assert_eq!(actual, expected);
}

/// 객체 a 에 b 의 키를 덮어쓴 새 객체 (TS `{ ...a, ...b }`)
pub(crate) fn with(a: Value, b: Value) -> Value {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => Value::Object(a.into_iter().chain(b).collect()),
        (a, _) => a,
    }
}

/// parseCreateTable 이 만드는 컬럼과 같은 값 (TS 탐침 /tmp/rust-core-t8/probe/diff-tables.out)
pub(crate) fn col(name: &str, ty: &str) -> Value {
    json!({"name": name, "type": ty, "nullable": false, "invisible": false, "autoIncrement": false})
}

pub(crate) fn idx(name: &str, kind: &str, columns: &[&str]) -> Value {
    let parts: Vec<Value> = columns
        .iter()
        .map(|c| json!({"column": c, "desc": false}))
        .collect();
    json!({"name": name, "kind": kind, "parts": parts, "invisible": false})
}

pub(crate) fn fk(name: &str, columns: &[&str], ref_table: &str, ref_columns: &[&str]) -> Value {
    json!({"name": name, "columns": columns, "refTable": ref_table, "refColumns": ref_columns})
}

/// `CREATE TABLE t (…) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4` 에 extra 를 덮어쓴 테이블
pub(crate) fn table(extra: Value) -> Table {
    let base = json!({"kind": "table", "name": "t", "columns": [], "indexes": [], "foreignKeys": [], "checks": [],
        "options": [{"key": "ENGINE", "value": "InnoDB"}, {"key": "DEFAULT CHARSET", "value": "utf8mb4"}], "fidelity": "full"});
    serde_json::from_value(with(base, extra)).unwrap()
}

pub(crate) fn model_with(tables: &[Table], extra: Value) -> SchemaModel {
    let base = json!({"name": "s", "tables": tables, "views": [], "routines": []});
    serde_json::from_value(with(base, extra)).unwrap()
}

pub(crate) fn model(tables: &[Table]) -> SchemaModel {
    model_with(tables, json!({}))
}

pub(crate) fn renames(text: &str) -> Vec<RenameMapping> {
    serde_json::from_str(text).unwrap()
}

/// 변경 목록의 [op, name, fields] (TS 테스트의 `map((c) => [c.op, c.name, c.fields])`)
pub(crate) fn summary<T>(changes: &[Change<T>]) -> Vec<(Op, &str, &[String])> {
    changes
        .iter()
        .map(|c| (c.op, c.name.as_str(), c.fields.as_slice()))
        .collect()
}

fn fields_of<T>(changes: &[Change<T>]) -> Vec<&[String]> {
    changes.iter().map(|c| c.fields.as_slice()).collect()
}

fn diff_one(a: &Table, b: &Table) -> TableDiff {
    diff_table(a, b, &[], None)
}

/// 조사 §2: toLowerCase 와 같다 (İ → i̇, 어말 시그마, ẞ → ß)
#[test]
fn routine_name_key_lowercases_like_js() {
    assert_eq!(
        ["İSTANBUL", "ΣΑΣ", "ẞ", "AbC", "Σ", "AΣ B", "ΑΣ."].map(routine_name_key),
        ["i̇stanbul", "σας", "ß", "abc", "σ", "aς b", "ας."]
    );
    assert_eq!(call("routineNameKey", r#"["ΣΑΣ"]"#), r#"{"ok":"σας"}"#);
}

/// 판정 6: 서버가 붙이는 source·reversed 같은 모르는 키를 지킨다 (ignoredRenames[].mapping 으로 나간다)
#[test]
fn rename_mapping_keeps_unknown_keys() {
    let text = r#"{"kind":"column","table":"t","from":"a","to":"b","allowOverlap":true,"source":"dms","reversed":false}"#;
    let mapping: RenameMapping = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&mapping).unwrap(), text);
    // 아는 키는 타입 필드로 읽는다 (extra 로 새면 왕복으로는 철자 오류를 잡지 못한다)
    assert_eq!(mapping.table.as_deref(), Some("t"));
    assert_eq!(mapping.allow_overlap, Some(true));
    assert_eq!(
        mapping.extra.keys().collect::<Vec<_>>(),
        ["source", "reversed"]
    );
    let ignored = format!(r#"{{"mapping":{text},"reason":"매핑 충돌"}}"#);
    let read: IgnoredRename = serde_json::from_str(&ignored).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), ignored);
}

/// TS lcs '공통 부분 수열'
#[test]
fn lcs_common_subsequence() {
    let keep: Vec<&str> = lcs(&["a", "b", "c"], &["a", "c", "b"])
        .into_iter()
        .collect();
    assert_eq!(keep, ["a", "c"]);
}

/// 조사 §5.2 LCS :454-470: 동점이면 i 를 늘린다(`dp[i+1][j] >= dp[i][j+1]`). 결과는 Set 이라 같은 이름은 한 번 (TS 탐침 lcs.tie·lcs.dup)
#[test]
fn lcs_breaks_ties_like_ts() {
    fn run<'a>(a: &[&'a str], b: &[&str]) -> Vec<&'a str> {
        lcs(a, b).into_iter().collect()
    }
    assert_eq!(run(&["a", "b"], &["b", "a"]), ["b"]);
    assert_eq!(
        run(&["a", "b", "a", "c"], &["b", "a", "c", "a"]),
        ["b", "a", "c"]
    );
    assert_eq!(run(&["a", "a"], &["a", "a"]), ["a"]);
    assert!(run(&[], &["a"]).is_empty());
}

/// TS 'rename 컬럼 참조 갱신' 의 두 테이블
fn rename_tables() -> (Table, Table) {
    let t = |nick: &str| {
        table(json!({
            "columns": [col("id", "int"), col("p", "int"), col(nick, "varchar(10)")],
            "indexes": [idx("PRIMARY", "PRIMARY", &["id"]), idx("ix", "INDEX", &[nick])],
            "foreignKeys": [fk("fk", &[nick], "o", &["n"])],
        }))
    };
    (t("nick"), t("nickname"))
}

/// TS 'rename 컬럼 참조 갱신' / '인덱스·FK 안의 컬럼명 변경은 변경으로 보지 않는다'
#[test]
fn renamed_column_references_are_not_changes() {
    let (base, target) = rename_tables();
    let mapping = renames(r#"[{"kind":"column","table":"t","from":"nick","to":"nickname"}]"#);
    let t = diff_table(&base, &target, &mapping, None);
    same(&summary(&t.columns), r#"[["rename","nickname",[]]]"#);
    assert!(t.indexes.is_empty());
    assert!(t.foreign_keys.is_empty());
}

/// TS 'rename 컬럼 참조 갱신' / '매핑이 없으면 인덱스·FK도 변경으로 나온다'
#[test]
fn without_mapping_index_and_fk_change() {
    let (base, target) = rename_tables();
    let t = diff_one(&base, &target);
    same(&summary(&t.indexes), r#"[["modify","ix",["parts"]]]"#);
    same(
        &summary(&t.foreign_keys),
        r#"[["modify","fk",["columns"]]]"#,
    );
}

/// TS 'diffSchemas 건너뛰기와 동등성' / 'unknown 컬럼 속성은 비교하지 않고 skipped에 기록한다'
#[test]
fn unknown_column_fields_are_skipped() {
    let column = |charset: &str, extra: Value| {
        with(
            with(col("a", "varchar(10)"), json!({"charset": charset})),
            extra,
        )
    };
    let a = table(json!({"columns": [column("latin1", json!({}))]}));
    let b = table(json!({"columns": [column("utf8mb4", json!({}))]}));
    assert_eq!(diff_one(&a, &b).columns.len(), 1);
    let p = table(
        json!({"columns": [column("latin1", json!({"unknown": ["charset"]}))], "fidelity": "partial"}),
    );
    let r = diff_schemas(&model(std::slice::from_ref(&p)), &model(&[b]), &[]);
    assert!(r.partial);
    assert!(r.tables.is_empty());
    let d = diff_one(
        &p,
        &table(json!({"columns": [column("utf8mb4", json!({"default": "'x'"}))]})),
    );
    same(&fields_of(&d.columns), r#"[["default"]]"#);
    assert!(d.skipped.contains(&"column.charset".to_owned()));
}

fn options(comment: &str) -> Value {
    json!([{"key": "ENGINE", "value": "InnoDB"}, {"key": "DEFAULT CHARSET", "value": "utf8mb4"}, {"key": "COMMENT", "value": comment}])
}

/// TS 'diffSchemas 건너뛰기와 동등성' / 'unknown checks/partition과 comparableOptions'
#[test]
fn unknown_checks_partition_and_comparable_options() {
    let a = table(
        json!({"columns": [col("a", "int")], "checks": [{"name": "c", "expr": "(`a` > 0)", "enforced": true}], "options": options("'x'")}),
    );
    let b = table(json!({"columns": [col("a", "int")], "options": options("'y'")}));
    let p = Table {
        unknown: Some(vec![TableField::Checks, TableField::Partition]),
        comparable_options: Some(vec!["ENGINE".into()]),
        ..a.clone()
    };
    let d = diff_one(&p, &b);
    assert!(d.checks.is_empty());
    assert!(d.partition.is_none());
    assert!(d.options.is_empty());
    for key in ["checks", "partition", "options"] {
        assert!(d.skipped.contains(&key.to_owned()), "{key}");
    }
    assert_eq!(diff_one(&a, &b).checks.len(), 1);
    assert_eq!(diff_one(&a, &b).options.len(), 1);
}

/// TS 'diffSchemas 건너뛰기와 동등성' / 'partOrder unknown이면 PK 컬럼 순서를 무시한다'
#[test]
fn unknown_part_order_ignores_pk_column_order() {
    let t = |parts: &[&str]| {
        table(
            json!({"columns": [col("a", "int"), col("b", "int")], "indexes": [idx("PRIMARY", "PRIMARY", parts)]}),
        )
    };
    let (a, b) = (t(&["a", "b"]), t(&["b", "a"]));
    same(&fields_of(&diff_one(&a, &b).indexes), r#"[["parts"]]"#);
    let indexes = a
        .indexes
        .iter()
        .map(|i| Index {
            unknown: Some(vec![IndexField::PartOrder]),
            ..i.clone()
        })
        .collect();
    let d = diff_one(&Table { indexes, ..a }, &b);
    assert!(d.indexes.is_empty());
    assert!(d.skipped.contains(&"index.partOrder".to_owned()));
}

/// TS 'diffSchemas 건너뛰기와 동등성' / 'FK 동작: 미지정, RESTRICT, NO ACTION은 같고 CASCADE는 다르다'
#[test]
fn fk_actions_default_restrict_and_no_action_are_equal() {
    let t = |action: Value| {
        table(
            json!({"columns": [col("a", "int")], "foreignKeys": [with(fk("f", &["a"], "o", &["a"]), action)]}),
        )
    };
    let none = t(json!({}));
    let restrict = t(json!({"onDelete": "RESTRICT"}));
    assert!(diff_one(&none, &restrict).foreign_keys.is_empty());
    let no_action = t(json!({"onDelete": "NO ACTION"}));
    assert!(diff_one(&no_action, &restrict).foreign_keys.is_empty());
    let cascade = t(json!({"onDelete": "CASCADE"}));
    same(
        &fields_of(&diff_one(&none, &cascade).foreign_keys),
        r#"[["onDelete"]]"#,
    );
}

/// TS 'diffSchemas 건너뛰기와 동등성' / 'SUBPARTITION 절 변경을 감지하고 PARTITION BY로 재정의한다'
#[test]
fn subpartition_change_redefines_partitioning() {
    let clause = |n: u32| {
        format!(
            "PARTITION BY RANGE (year(`d`))\nSUBPARTITION BY HASH (to_days(`d`))\nSUBPARTITIONS {n}\n(PARTITION p0 VALUES LESS THAN (2000) ENGINE = InnoDB)"
        )
    };
    let sub = |n: u32| {
        table(
            json!({"columns": [col("d", "date")], "partition": {"version": "50100", "clause": clause(n), "method": "RANGE",
            "expr": "year(`d`)", "partitions": [{"name": "p0", "def": "VALUES LESS THAN (2000) ENGINE = InnoDB"}]}}),
        )
    };
    let d = diff_one(&sub(2), &sub(4));
    assert!(d.partition.is_some());
    assert_eq!(
        partition_statements(&d),
        [format!("ALTER TABLE `t` {}", clause(4))]
    );
    assert!(diff_one(&sub(2), &sub(2)).partition.is_none());
}

/// 조사 §5.2: TS 는 충돌 매핑을 객체 Set 으로 가린다. Rust 는 배열 위치로 가린다. 똑같은 매핑의 반복은 충돌이 아니고
/// 대소문자만 다른 목적지는 충돌이다 (TS 탐침 A)
#[test]
fn conflicting_renames_are_excluded_by_position() {
    let base = table(json!({"columns": [col("a", "int"), col("b", "int"), col("c", "int")]}));
    let target = table(json!({"columns": [col("x", "int"), col("d", "int")]}));
    let mapping = renames(
        r#"[{"kind":"column","table":"t","from":"a","to":"x"},{"kind":"column","table":"t","from":"b","to":"X"},
        {"kind":"column","table":"t","from":"c","to":"d"},{"kind":"column","table":"t","from":"c","to":"d","source":"dms"}]"#,
    );
    let d = diff_schemas(&model(&[base]), &model(&[target]), &mapping);
    let columns: Vec<_> = d.tables[0]
        .columns
        .iter()
        .map(|c| (c.op, &c.name, &c.old_name))
        .collect();
    same(
        &columns,
        r#"[["drop","a",null],["drop","b",null],["rename","d","c"],["add","x",null]]"#,
    );
    same(
        &d.ignored_renames,
        r#"[{"mapping":{"kind":"column","table":"t","from":"a","to":"x"},"reason":"매핑 충돌"},
        {"mapping":{"kind":"column","table":"t","from":"b","to":"X"},"reason":"매핑 충돌"}]"#,
    );
}

fn routine(kind: &str, name: &str, extra: Value) -> Value {
    with(
        json!({"kind": kind, "name": name, "params": "", "characteristics": {}, "body": "BEGIN SELECT 1; END"}),
        extra,
    )
}

/// 조사 §5.2: `new Map(target.map(…))` 은 같은 이름의 마지막 TARGET 이 이긴다. 컬럼·테이블·루틴 (TS 탐침 B·B2)
#[test]
fn duplicate_target_names_last_wins() {
    let inner = diff_one(
        &table(json!({"columns": [col("a", "int")]})),
        &table(json!({"columns": [col("a", "int"), col("a", "varchar(10)")]})),
    );
    let to_types: Vec<_> = inner
        .columns
        .iter()
        .map(|c| (c.op, c.to.as_ref().map(|t| &t.r#type)))
        .collect();
    same(&to_types, r#"[["modify","varchar(10)"]]"#);
    let base = model_with(
        &[table(json!({"columns": [col("a", "int")]}))],
        json!({"routines": [routine("function", "F", json!({"returns": "int"}))]}),
    );
    let target = model_with(
        &[
            table(json!({"columns": [col("a", "varchar(10)")]})),
            table(json!({"columns": [col("a", "bigint")]})),
        ],
        json!({"routines": [routine("function", "f", json!({"returns": "int"})), routine("function", "f", json!({"returns": "bigint"}))]}),
    );
    let d = diff_schemas(&base, &target, &[]);
    let tables: Vec<_> = d
        .tables
        .iter()
        .map(|t| (t.op, t.to.as_ref().map(|t| &t.columns[0].r#type)))
        .collect();
    same(&tables, r#"[["modify","bigint"]]"#);
    let routines: Vec<_> = d
        .routines
        .iter()
        .map(|r| (r.op, &r.name, &r.fields))
        .collect();
    same(&routines, r#"[["modify","f",["returns"]]]"#);
    same(&d.object_names, r#"["t"]"#);
}

/// 조사 §5.2 DROPPED_MARK: 겹침 허용 rename(x → y)이 다시 쓰는 삭제 컬럼 y 를 쓰던 인덱스는 TARGET 과 같아 보여도 다시 만든다.
/// 그 컬럼을 참조하는 자식 FK 는 수동 확인이다 (TS 탐침 C)
#[test]
fn dropped_mark_recreates_index_on_reused_name() {
    let base = table(
        json!({"columns": [col("x", "int"), col("y", "int")], "indexes": [idx("ix", "INDEX", &["y"])]}),
    );
    let child = table(
        json!({"name": "c", "columns": [col("y", "int")], "foreignKeys": [fk("c_ibfk_1", &["y"], "t", &["y"])]}),
    );
    let target =
        table(json!({"columns": [col("y", "int")], "indexes": [idx("ix", "INDEX", &["y"])]}));
    let mapping =
        renames(r#"[{"kind":"column","table":"t","from":"x","to":"y","allowOverlap":true}]"#);
    let d = diff_schemas(
        &model(&[base, child.clone()]),
        &model(&[target, child]),
        &mapping,
    );
    let t = &d.tables[0];
    let columns: Vec<_> = t
        .columns
        .iter()
        .map(|c| (c.op, &c.name, &c.old_name))
        .collect();
    same(&columns, r#"[["rename","y","x"],["drop","y",null]]"#);
    same(&summary(&t.indexes), r#"[["modify","ix",["parts"]]]"#);
    same(
        &d.manual_tables.iter().map(|m| &m.table).collect::<Vec<_>>(),
        r#"["t","t"]"#,
    );
    assert_eq!(
        d.manual_tables[0].reason,
        "t: 삭제되는 컬럼(y) 이름을 rename 이 다시 쓰는데 c 의 FK 가 그 컬럼을 참조합니다 — 직접 작성하세요"
    );
}

/// 조사 §1.3: FK 변경의 from 은 이름을 고친 BASE 사본이고 참조는 원래 값이다. 참조 테이블 rename 은 비교에만 쓴다 (TS 탐침 D)
#[test]
fn fk_from_is_renamed_base_copy() {
    let base = model(&[
        table(
            json!({"columns": [col("a", "int")], "foreignKeys": [fk("t_ibfk_1", &["a"], "o", &["a"])]}),
        ),
        table(
            json!({"name": "o", "columns": [col("a", "int")], "indexes": [idx("PRIMARY", "PRIMARY", &["a"])]}),
        ),
    ]);
    let target = model(&[
        table(json!({"name": "t2", "columns": [col("a", "int")],
            "foreignKeys": [with(fk("t2_ibfk_1", &["a"], "o2", &["a"]), json!({"onDelete": "CASCADE"}))]})),
        table(
            json!({"name": "o2", "columns": [col("a", "int")], "indexes": [idx("PRIMARY", "PRIMARY", &["a"])]}),
        ),
    ]);
    let mapping =
        renames(r#"[{"kind":"table","from":"t","to":"t2"},{"kind":"table","from":"o","to":"o2"}]"#);
    let d = diff_schemas(&base, &target, &mapping);
    let tables: Vec<_> = d
        .tables
        .iter()
        .map(|t| (t.op, &t.name, &t.old_name, summary(&t.foreign_keys)))
        .collect();
    same(
        &tables,
        r#"[["rename","t2","t",[["modify","t2_ibfk_1",["onDelete"]]]],["rename","o2","o",[]]]"#,
    );
    same(
        &d.tables[0].foreign_keys[0],
        r#"{"op":"modify","name":"t2_ibfk_1","from":{"name":"t2_ibfk_1","columns":["a"],"refTable":"o","refColumns":["a"]},
        "to":{"name":"t2_ibfk_1","columns":["a"],"refTable":"o2","refColumns":["a"],"onDelete":"CASCADE"},"fields":["onDelete"]}"#,
    );
}

/// 판정 1: 변경이 없는 비교의 결과 전체와 TARGET 완전성 증거 (TS 탐침 E)
#[test]
fn target_evidence_follows_completeness() {
    let one = model(&[table(json!({}))]);
    let unnamed = model_with(&[table(json!({}))], json!({"name": ""}));
    same(
        &diff_schemas(&one, &unnamed, &[]),
        r#"{"tables":[],"views":[],"renameCandidates":[],"ignoredRenames":[],"partial":false,"routines":[],"routinesUnknown":false,
        "objectNames":["t"],"manualTables":[],"schemaNames":["s"],
        "targetEvidence":{"level":"unknown","reason":"원문 판정이 없는 모델입니다 (판정 전에 저장한 버전 등)","objects":[]}}"#,
    );
    same(
        &diff_schemas(&one, &model(&[]), &[]).target_evidence,
        r#"{"level":"incomplete","reason":"TARGET 에 객체가 없습니다","objects":[]}"#,
    );
    let complete = model_with(
        &[table(json!({}))],
        json!({"evidence": {"level": "complete", "objects": []}}),
    );
    same(
        &diff_schemas(&one, &complete, &[]).target_evidence,
        r#"{"level":"complete","objects":[]}"#,
    );
}

/// 루틴: (종류, 소문자 이름) 짝, 기본값과 같은 명시 특성은 생략과 같고, 본문은 정규화해 견주고, sqlMode 는 둘 다 알 때만 본다 (TS 탐침 F)
#[test]
fn routines_pair_by_kind_and_lowercase_name() {
    let base = model_with(
        &[],
        json!({"routines": [
            routine("function", "F", json!({"returns": "int", "characteristics": {"deterministic": false, "dataAccess": "CONTAINS SQL"}})),
            routine("procedure", "p", json!({})),
            routine("procedure", "Q", json!({"sqlMode": "A"})),
            routine("procedure", "m", json!({"sqlMode": "A"})),
        ]}),
    );
    let target = model_with(
        &[],
        json!({"routines": [
            routine("function", "f", json!({"returns": "int", "body": "BEGIN  SELECT 1;  END"})),
            routine("procedure", "q", json!({"characteristics": {"security": "INVOKER", "comment": "x"}})),
            routine("procedure", "M", json!({"sqlMode": "B"})),
            routine("function", "p", json!({"returns": "int"})),
        ]}),
    );
    let routines: Vec<_> = diff_schemas(&base, &target, &[])
        .routines
        .iter()
        .map(|r| (r.op, r.kind, r.name.clone(), r.fields.clone()))
        .collect();
    same(
        &routines,
        r#"[["modify","function","f",["body"]],["drop","procedure","p",[]],
        ["modify","procedure","q",["characteristics.security","characteristics.comment"]],
        ["modify","procedure","M",["sqlMode"]],["add","function","p",[]]]"#,
    );
    let unknown = SchemaModel {
        routines_unknown: Some(true),
        ..base
    };
    assert!(diff_schemas(&unknown, &target, &[]).routines.is_empty());
}

/// rename 후보: 이름만 다른 drop·add 짝 (테이블은 파싱 실패 제외, 인덱스는 PRIMARY 제외, TS 탐침 G)
#[test]
fn rename_candidates_pair_same_signatures() {
    let base = model(&[
        table(json!({"name": "a1", "columns": [col("x", "int")]})),
        table(json!({"columns": [col("id", "int"), col("p", "int")],
            "indexes": [idx("PRIMARY", "PRIMARY", &["id"]), idx("i1", "INDEX", &["id"])]})),
    ]);
    let target = model(&[
        table(json!({"name": "a2", "columns": [col("x", "int")]})),
        table(json!({"columns": [col("id2", "int"), col("q", "int")],
            "indexes": [idx("PRIMARY", "PRIMARY", &["id2"]), idx("i2", "INDEX", &["id"])]})),
    ]);
    same(
        &diff_schemas(&base, &target, &[]).rename_candidates,
        r#"[{"kind":"table","from":"a1","to":"a2"},{"kind":"column","table":"t","from":"id","to":"id2"},
        {"kind":"column","table":"t","from":"p","to":"q"},{"kind":"index","table":"t","from":"i1","to":"i2"}]"#,
    );
}

/// 뷰: 파싱 실패면 출력(정규화한 원문)을 견주고, 아니면 필드를 견준다 (TS 탐침 H)
#[test]
fn views_compare_fields_or_printed_text() {
    let v = |name: &str, extra: Value| {
        with(
            json!({"kind": "view", "name": name, "body": "select 1", "fidelity": "full"}),
            extra,
        )
    };
    let base = model_with(
        &[],
        json!({"views": [v("a", json!({})), v("b", json!({"parseError": "x", "rawDdl": "CREATE VIEW b AS select 1"})),
            v("c", json!({"algorithm": "MERGE"}))]}),
    );
    let target = model_with(
        &[],
        json!({"views": [v("a", json!({"body": "select 2", "security": "INVOKER"})),
            v("b", json!({"parseError": "x", "rawDdl": "CREATE VIEW b AS select  2"})), v("c", json!({"algorithm": "MERGE"}))]}),
    );
    let views: Vec<_> = diff_schemas(&base, &target, &[])
        .views
        .iter()
        .map(|v| (v.op, v.name.clone(), v.fields.clone()))
        .collect();
    same(
        &views,
        r#"[["modify","a",["security","body"]],["modify","b",["body"]]]"#,
    );
}

/// 조사 §5.2: skipped 는 기본 sort(UTF-16)로 정렬해 출력에 보인다. partOrder 정렬은 비교에만 쓴다 (비 ASCII 이름, TS 탐침 N)
#[test]
fn skipped_is_sorted_and_part_order_sort_is_only_for_comparison() {
    let a = table(json!({
        "columns": [with(col("😀", "varchar(9)"), json!({"storage": "DISK", "unknown": ["charset"]})), col("｡", "int")],
        "indexes": [with(idx("PRIMARY", "PRIMARY", &["😀", "｡"]), json!({"unknown": ["partOrder"]}))],
        "unknown": ["partition", "checks"], "comparableOptions": ["ENGINE"], "fidelity": "partial",
    }));
    let b = table(json!({
        "columns": [with(col("😀", "varchar(9)"), json!({"charset": "latin1"})), col("｡", "int")],
        "indexes": [idx("PRIMARY", "PRIMARY", &["｡", "😀"])],
    }));
    let d = diff_one(&a, &b);
    same(
        &d.skipped,
        r#"["checks","column.charset","column.storage","index.partOrder","options","partition"]"#,
    );
    assert!(d.indexes.is_empty());
    assert!(d.columns.is_empty());
}

/// 경계: renames 는 생략하거나 null 이면 [] 이다. 타입에 맞지 않는 입력은 경계 오류다 (판정 2)
#[test]
fn dispatch_reads_optional_renames() {
    let one = serde_json::to_string(&model(&[table(json!({}))])).unwrap();
    let other = serde_json::to_string(&model(&[table(json!({"name": "u"}))])).unwrap();
    let expected = format!(
        r#"{{"ok":{}}}"#,
        serde_json::to_string(&diff_schemas(
            &model(&[table(json!({}))]),
            &model(&[table(json!({"name": "u"}))]),
            &[]
        ))
        .unwrap()
    );
    assert_eq!(call("diffSchemas", &format!("[{one},{other}]")), expected);
    assert_eq!(
        call("diffSchemas", &format!("[{one},{other},null]")),
        expected
    );
    assert!(call("diffSchemas", &format!("[{one},{{}}]")).starts_with(
        r#"{"err":{"kind":"Error","message":"core 인자 JSON 을 읽을 수 없습니다: diffSchemas: "#
    ));
}

/// localSchemas: 스키마 이름이 없거나 비면 None (한정자를 보지 않는다)
#[test]
fn local_schemas_needs_names() {
    let d = diff_schemas(&model(&[]), &model(&[table(json!({}))]), &[]);
    assert_eq!(local_schemas(&d), Some(HashSet::from(["s".to_owned()])));
    let none = SchemaDiff {
        schema_names: Some(vec![]),
        ..d.clone()
    };
    assert_eq!(local_schemas(&none), None);
    assert_eq!(
        local_schemas(&SchemaDiff {
            schema_names: None,
            ..d
        }),
        None
    );
}
