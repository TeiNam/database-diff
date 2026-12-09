use super::*;
use crate::diff::{Op, PartitionChange, TableDiff};
use crate::js::StoredNum;

fn def(name: &str, def: &str) -> PartitionDef {
    PartitionDef {
        name: name.into(),
        def: def.into(),
    }
}

/// TS `P(name, bound = name.slice(1))`
fn pb(name: &str, bound: &str) -> PartitionDef {
    def(name, &format!("VALUES LESS THAN ({bound})"))
}

fn p(name: &str) -> PartitionDef {
    pb(name, &name[1..])
}

fn max() -> PartitionDef {
    def("pmax", "VALUES LESS THAN MAXVALUE")
}

/// TS `L(name, values = name.slice(1))` (ENGINE 이 붙는 쪽)
fn li(name: &str, values: &str) -> PartitionDef {
    def(name, &format!("VALUES IN ({values}) ENGINE = InnoDB"))
}

fn l(name: &str) -> PartitionDef {
    li(name, &name[1..])
}

fn statements(a: &[PartitionDef], b: &[PartitionDef]) -> Vec<String> {
    list_partition_statements("`t`", a, b, true)
}

fn bodies(a: &[PartitionDef], b: &[PartitionDef], range: bool) -> Vec<PartitionStatement> {
    list_partition_bodies("`t`", a, b, range)
}

fn first_note(st: &PartitionStatement) -> &str {
    st.notes
        .as_deref()
        .and_then(<[String]>::first)
        .map_or("", String::as_str)
}

/// TS: '끝에 추가만 되면 ADD PARTITION'
#[test]
fn add_at_end_is_add_partition() {
    assert_eq!(
        statements(&[p("p1"), p("p2")], &[p("p1"), p("p2"), p("p3")]),
        ["ALTER TABLE `t` ADD PARTITION (\n PARTITION `p3` VALUES LESS THAN (3))"]
    );
}

/// TS: '앞쪽 삭제 + MAXVALUE 앞 추가 = DROP + REORGANIZE pmax'
#[test]
fn drop_front_and_add_before_maxvalue() {
    assert_eq!(
        statements(&[p("p1"), p("p2"), max()], &[p("p2"), p("p3"), max()]),
        [
            "ALTER TABLE `t` DROP PARTITION `p1`",
            "ALTER TABLE `t` REORGANIZE PARTITION `pmax` INTO (\n PARTITION `p3` VALUES LESS THAN (3),\n PARTITION `pmax` VALUES LESS THAN MAXVALUE)",
        ]
    );
}

fn assert_shrink_manual(found: &[PartitionStatement], case: &str) {
    assert_eq!(found.len(), 1, "{case}");
    assert!(
        found[0].sql.starts_with(
            "-- [수동 확인 필요] `t`: RANGE 마지막 파티션 상한이 줄거나 비교할 수 없어"
        ),
        "{case}"
    );
}

/// TS: 'RANGE 마지막 상한이 줄면(MAXVALUE → 유한, 30 → 15) REORGANIZE 대신 수동 확인 문장 (error 1520)'
#[test]
fn range_last_bound_shrink_is_manual() {
    let cases = [
        (
            vec![p("p1"), p("p2"), max()],
            vec![p("p1"), p("p2"), pb("p3", "30")],
        ),
        (vec![p("p1"), pb("p3", "30")], vec![p("p1"), pb("p4", "15")]),
    ];
    for (a, b) in cases {
        let found = bodies(&a, &b, true);
        assert_shrink_manual(&found, &found[0].sql);
        assert!(found[0].sql.split('\n').all(|l| l.starts_with("--")));
        assert!(
            found[0]
                .sql
                .contains("-- ALTER TABLE `t` REORGANIZE PARTITION")
        );
    }
}

/// TS: '괄호형 (MAXVALUE)·날짜·문자열·다중 컬럼 상한이 줄거나 비교할 수 없으면 수동 확인 (4회차 4, 5회차 4)'
#[test]
fn shrinking_or_incomparable_last_bounds_are_manual() {
    let cases = [
        ("MAXVALUE", "20"),
        ("'2025-01-01'", "'2024-01-01'"),
        ("10,MAXVALUE", "10,5"),
        ("MAXVALUE,MAXVALUE", "'a',1"),
        ("TO_DAYS('2027-01-01')", "TO_DAYS('2026-12-01')"),
        // 비교할 수 없음: 종류가 다르거나, 콜레이션에 따라 순서가 달라질 수 있는 문자열, 모르는 함수, 튜플 길이 차이
        ("'2026-12-01'", "20261201"),
        ("'Abc'", "'abd'"),
        ("TO_DAYS('2026-12-01')", "UNIX_TIMESTAMP('2027-01-01')"),
        ("LOWER('a')", "LOWER('b')"),
        ("1,2", "3"),
    ];
    for (a, b) in cases {
        let found = bodies(&[p("p1"), pb("pz", a)], &[p("p1"), pb("py", b)], true);
        assert_shrink_manual(&found, &format!("{a} → {b}"));
    }
}

fn assert_reorganizes_last(a: &str, b: &str) {
    let found = bodies(&[p("p1"), pb("pz", a)], &[p("p1"), pb("py", b)], true);
    assert!(
        found[0]
            .sql
            .starts_with("ALTER TABLE `t` REORGANIZE PARTITION `pz`"),
        "{a} → {b}"
    );
}

/// TS: '새 상한이 (MAXVALUE)·(MAXVALUE,MAXVALUE) 면 그대로 REORGANIZE'
#[test]
fn new_maxvalue_bound_reorganizes() {
    for (a, b) in [("'2025-01-01'", "MAXVALUE"), ("10,5", "MAXVALUE,MAXVALUE")] {
        assert_reorganizes_last(a, b);
    }
}

/// TS: '같은 종류로 비교할 수 있는 마지막 상한 확대는 그대로 REORGANIZE'
#[test]
fn comparable_last_bound_growth_reorganizes() {
    let cases = [
        ("202612", "202702"),
        ("'2026-12-01'", "'2027-01-01'"),
        ("'2026-12-01 00:00:00'", "'2027-01-01 00:00:00'"),
        ("TO_DAYS('2026-12-01')", "TO_DAYS('2027-01-01')"),
        (
            "UNIX_TIMESTAMP('2026-12-01 00:00:00')",
            "unix_timestamp('2027-01-01 00:00:00')",
        ),
        ("'m'", "'z'"),
        ("'2026-12-01','m'", "'2026-12-01','z'"),
        ("10,MAXVALUE", "11,0"),
    ];
    for (a, b) in cases {
        assert_reorganizes_last(a, b);
    }
}

/// TS: 'RANGE 마지막 상한이 늘면 그대로 REORGANIZE'
#[test]
fn range_last_bound_growth_reorganizes() {
    assert_eq!(
        statements(&[p("p1"), pb("p2", "20")], &[p("p1"), pb("p3", "30")]),
        [
            "ALTER TABLE `t` REORGANIZE PARTITION `p2` INTO (\n PARTITION `p3` VALUES LESS THAN (30))"
        ]
    );
}

/// TS: '앞쪽 병합은 DROP이 아니라 REORGANIZE'
#[test]
fn front_merge_is_reorganize() {
    assert_eq!(
        statements(&[p("p1"), p("p2"), p("p3")], &[pb("p12", "2"), p("p3")]),
        [
            "ALTER TABLE `t` REORGANIZE PARTITION `p1`, `p2` INTO (\n PARTITION `p12` VALUES LESS THAN (2))"
        ]
    );
}

/// TS: 'RANGE 중간 삭제는 다음 파티션과 합쳐(REORGANIZE) 데이터를 보존한다'
#[test]
fn range_middle_drop_merges_into_next() {
    assert_eq!(
        statements(&[p("p1"), p("p2"), p("p3"), p("p4")], &[p("p1"), p("p4")]),
        [
            "ALTER TABLE `t` REORGANIZE PARTITION `p2`, `p3`, `p4` INTO (\n PARTITION `p4` VALUES LESS THAN (4))"
        ]
    );
}

/// TS: '앞쪽 보관기간 정리·뒤쪽·LIST 삭제는 모두 데이터 확인 안내를 붙인 DROP'
#[test]
fn drops_carry_data_notes() {
    let lead = &bodies(&[p("p1"), p("p2"), p("p3")], &[p("p2"), p("p3")], true)[0];
    assert_eq!(lead.sql, "ALTER TABLE `t` DROP PARTITION `p1`");
    assert!(first_note(lead).starts_with("[데이터 확인] p1: 보관 기간"));
    let tail = &bodies(&[p("p1"), p("p2"), p("p3")], &[p("p1"), p("p2")], true)[0];
    assert_eq!(tail.sql, "ALTER TABLE `t` DROP PARTITION `p3`");
    assert!(first_note(tail).starts_with("[데이터 확인] p3"));
    let plain = |name: &str| def(name, &format!("VALUES IN ({})", &name[1..]));
    let list = &bodies(
        &[plain("p1"), plain("p2"), plain("p3")],
        &[plain("p1"), plain("p3")],
        false,
    )[0];
    assert_eq!(list.sql, "ALTER TABLE `t` DROP PARTITION `p2`");
    assert!(first_note(list).starts_with("[데이터 확인] p2"));
}

/// TS: 'LIST 병합: 값이 TARGET 에 남으면 DROP 하지 않고 함께 REORGANIZE 한다'
#[test]
fn list_merge_keeps_values_and_reorganizes() {
    assert_eq!(
        bodies(&[l("p1"), l("p2"), l("p3")], &[li("p2", "1,2"), l("p3")], false),
        [PartitionStatement {
            sql: "ALTER TABLE `t` REORGANIZE PARTITION `p1`, `p2` INTO (\n PARTITION `p2` VALUES IN (1,2) ENGINE = InnoDB)".into(),
            notes: None,
            row_loss: false,
        }]
    );
}

/// TS: 'LIST 첫 파티션 삭제: 값이 TARGET 어디에도 없으면 데이터 확인 안내를 붙인 DROP'
#[test]
fn list_first_drop_when_values_vanish() {
    let found = bodies(&[l("p1"), l("p2"), l("p3")], &[l("p2"), l("p3")], false);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].sql, "ALTER TABLE `t` DROP PARTITION `p1`");
    assert!(first_note(&found[0]).starts_with("[데이터 확인] p1"));
    assert!(found[0].row_loss);
}

/// TS: 'LIST COLUMNS 튜플 값도 공백 차이 없이 비교한다'
#[test]
fn list_columns_tuples_compare_without_spaces() {
    let found = bodies(
        &[li("p1", "('x',1)"), li("p2", "('y',2)")],
        &[li("p2", "('x', 1),('y',2)")],
        false,
    );
    assert!(found[0].sql.contains("REORGANIZE PARTITION `p1`, `p2`"));
    assert_eq!(found[0].notes, None);
}

/// TS: 'LIST REORGANIZE 에서 사라지는 값은 그 행이 삭제된다고 안내한다'
#[test]
fn list_reorganize_notes_vanishing_values() {
    let found = bodies(&[li("p1", "1,5"), l("p2")], &[li("p2", "1,2")], false);
    assert_eq!(
        found[0].sql,
        "ALTER TABLE `t` REORGANIZE PARTITION `p1`, `p2` INTO (\n PARTITION `p2` VALUES IN (1,2) ENGINE = InnoDB)"
    );
    assert_eq!(
        found[0].notes,
        Some(vec![
            "[데이터 확인] 값 5: TARGET 파티션에 없어 REORGANIZE 하면 그 값의 행이 삭제됩니다"
                .into()
        ])
    );
    assert!(found[0].row_loss);
}

/// TS: '중간 RANGE 파티션의 경계가 바뀌면 뒤쪽 파티션까지 묶어 REORGANIZE'
#[test]
fn middle_bound_change_takes_following_partitions() {
    assert_eq!(
        statements(
            &[pb("p1", "10"), pb("p2", "20"), pb("p3", "30")],
            &[pb("p1", "10"), pb("p2", "25"), pb("p3", "30")]
        ),
        [
            "ALTER TABLE `t` REORGANIZE PARTITION `p2`, `p3` INTO (\n PARTITION `p2` VALUES LESS THAN (25),\n PARTITION `p3` VALUES LESS THAN (30))"
        ]
    );
}

/// TS: 'COMMENT만 바뀌면 안내 주석만'
#[test]
fn comment_only_change_is_note() {
    assert_eq!(
        statements(
            &[def("p1", "VALUES LESS THAN (1) COMMENT = 'a'")],
            &[def("p1", "VALUES LESS THAN (1) COMMENT = 'b'")]
        ),
        [
            "-- 파티션 COMMENT 변경(p1): MySQL은 COMMENT만 바꾸는 DDL이 없습니다. 필요하면 REORGANIZE PARTITION으로 재정의하세요"
        ]
    );
}

fn hash(count: f64) -> Partitioning {
    Partitioning {
        version: "50100".into(),
        clause: format!("PARTITION BY HASH (`id`)\nPARTITIONS {count}"),
        method: "HASH".into(),
        expr: "`id`".into(),
        count: StoredNum::Num(count),
        partitions: vec![],
    }
}

fn named(ps: &[&str]) -> Partitioning {
    let clause: Vec<String> = ps
        .iter()
        .map(|n| format!("PARTITION {n} ENGINE = InnoDB"))
        .collect();
    Partitioning {
        version: "50100".into(),
        clause: format!("PARTITION BY HASH (`id`)\n({})", clause.join(",\n ")),
        method: "HASH".into(),
        expr: "`id`".into(),
        count: StoredNum::Absent,
        partitions: ps.iter().map(|n| def(n, "ENGINE = InnoDB")).collect(),
    }
}

/// TS `({ name: 't', partition: { from, to } }) as TableDiff`
fn diff(from: Option<Partitioning>, to: Option<Partitioning>) -> TableDiff {
    TableDiff {
        op: Op::Modify,
        name: "t".into(),
        old_name: None,
        from: None,
        to: None,
        columns: vec![],
        moved: vec![],
        indexes: vec![],
        foreign_keys: vec![],
        checks: vec![],
        options: vec![],
        partition: Some(PartitionChange { from, to }),
        skipped: vec![],
        unparsed: false,
    }
}

fn of(from: Partitioning, to: Partitioning) -> Vec<String> {
    partition_statements(&diff(Some(from), Some(to)))
}

/// TS: partitionStatements › 'HASH 개수 증감'
#[test]
fn hash_count_change() {
    assert_eq!(
        of(hash(4.0), hash(6.0)),
        ["ALTER TABLE `t` ADD PARTITION PARTITIONS 2"]
    );
    assert_eq!(
        of(hash(6.0), hash(4.0)),
        ["ALTER TABLE `t` COALESCE PARTITION 2"]
    );
}

/// TS: partitionStatements › '이름 있는 HASH 파티션: 뒤쪽 감소는 COALESCE, 뒤쪽 증가는 ADD PARTITION, 그 외는 전체 재정의'
#[test]
fn named_hash_partitions() {
    assert_eq!(
        of(named(&["a", "b", "c"]), named(&["a"])),
        ["ALTER TABLE `t` COALESCE PARTITION 2"]
    );
    assert_eq!(
        of(named(&["a"]), named(&["a", "b"])),
        ["ALTER TABLE `t` ADD PARTITION (\n PARTITION `b` ENGINE = InnoDB)"]
    );
    assert_eq!(
        of(named(&["a", "b"]), named(&["x", "b"])),
        [
            "ALTER TABLE `t` PARTITION BY HASH (`id`)\n(PARTITION x ENGINE = InnoDB,\n PARTITION b ENGINE = InnoDB)"
        ]
    );
    assert_eq!(
        of(hash(2.0), named(&["a", "b"])),
        [
            "ALTER TABLE `t` PARTITION BY HASH (`id`)\n(PARTITION a ENGINE = InnoDB,\n PARTITION b ENGINE = InnoDB)"
        ]
    );
}

/// TS: partitionStatements › '방식이 바뀌면 전체 재정의, 없어지면 REMOVE PARTITIONING'
#[test]
fn method_change_redefines_and_removal_removes() {
    let key = Partitioning {
        method: "KEY".into(),
        clause: "PARTITION BY KEY (`id`)\nPARTITIONS 4".into(),
        ..hash(4.0)
    };
    assert_eq!(
        of(hash(4.0), key),
        ["ALTER TABLE `t` PARTITION BY KEY (`id`)\nPARTITIONS 4"]
    );
    assert_eq!(
        partition_statements(&diff(Some(hash(4.0)), None)),
        ["ALTER TABLE `t` REMOVE PARTITIONING"]
    );
}

/// TS: diffSchemas › 'SUBPARTITION 절 변경을 감지하고 PARTITION BY로 재정의한다' (diff.test.ts:217). 방식·식이 같아도
/// 서브파티션 키(`SUBPARTITIONS n` 포함)가 다르면 전체 재정의다. diffTableOf 부분은 diff.ts 몫이다 (값은 TS 탐침)
#[test]
fn subpartition_count_change_redefines_partitioning() {
    let sub = |n: u32| Partitioning {
        version: "50100".into(),
        clause: format!(
            "PARTITION BY RANGE (year(`d`))\nSUBPARTITION BY HASH (to_days(`d`))\nSUBPARTITIONS {n}\n(PARTITION p0 VALUES LESS THAN (2000) ENGINE = InnoDB)"
        ),
        method: "RANGE".into(),
        expr: "year(`d`)".into(),
        count: StoredNum::Absent,
        partitions: vec![def("p0", "VALUES LESS THAN (2000) ENGINE = InnoDB")],
    };
    assert_eq!(
        of(sub(2), sub(4)),
        [format!("ALTER TABLE `t` {}", sub(4).clause)]
    );
    let same = diff(Some(sub(2)), Some(sub(2)));
    assert_eq!(partition_redefinition(&same), None);
    assert!(partition_statements(&same).is_empty());
}

/// 판정 4: count 가 없거나 null 이면 1 로 본다 (`?? 1`). NaN 이면 증감이 없다
#[test]
fn hash_count_reads_stored_number() {
    let with = |count: StoredNum| Partitioning { count, ..hash(1.0) };
    assert_eq!(
        of(with(StoredNum::Null), hash(3.0)),
        ["ALTER TABLE `t` ADD PARTITION PARTITIONS 2"]
    );
    assert_eq!(
        of(hash(3.0), with(StoredNum::Absent)),
        ["ALTER TABLE `t` COALESCE PARTITION 2"]
    );
    assert!(of(with(StoredNum::Num(f64::NAN)), hash(3.0)).is_empty());
}

/// 행이 지워지는 변경(DROP PARTITION·값이 사라지는 REORGANIZE)만 rowLoss 다
#[test]
fn partition_drops_rows_only_for_row_loss() {
    let list = |defs: Vec<PartitionDef>| Partitioning {
        version: "50100".into(),
        clause: "PARTITION BY LIST (`r`)".into(),
        method: "LIST".into(),
        expr: "`r`".into(),
        count: StoredNum::Absent,
        partitions: defs,
    };
    let drops = |a, b| partition_drops_rows(&diff(Some(list(a)), Some(list(b))));
    assert!(drops(vec![l("p1"), l("p2")], vec![l("p2")]));
    assert!(!drops(vec![l("p1")], vec![l("p1"), l("p2")]));
    assert!(!partition_drops_rows(&diff(None, None)));
}

/// 조사 §5.2 lookahead :13 — `\bSUBPARTITION\s+BY\b[\s\S]*?(?=\(\s*PARTITION\b|$)`: 첫 `(PARTITION` 앞까지(없으면 끝까지),
/// `\s+` 를 공백 하나로 바꾸고 JS trim. `\s` 는 JS 공백(U+0085 제외), `\b`·`/i` 는 ASCII (값은 TS 탐침)
#[test]
fn subpartition_key_stops_before_first_partition_list() {
    let cases = [
        (
            "PARTITION BY RANGE (a) SUBPARTITION BY HASH (b)\nSUBPARTITIONS 2 (PARTITION p0 VALUES LESS THAN (1))",
            Some("SUBPARTITION BY HASH (b) SUBPARTITIONS 2"),
        ),
        (
            "PARTITION BY RANGE (a) subpartition  by key(b) ( \n partition p0 VALUES LESS THAN (1))",
            Some("subpartition by key(b)"),
        ),
        (
            "PARTITION BY RANGE (a) SUBPARTITION BY HASH (b) SUBPARTITIONS 2",
            Some("SUBPARTITION BY HASH (b) SUBPARTITIONS 2"),
        ),
        (
            "PARTITION BY RANGE (a) SUBPARTITION BY HASH (b) (PARTITIONS 3) (PARTITION p0)",
            Some("SUBPARTITION BY HASH (b) (PARTITIONS 3)"),
        ),
        (
            "PARTITION BY RANGE (a) SUBPARTITION BY HASH (b)(PARTITIONX) (\u{3000}PARTITION p0)",
            Some("SUBPARTITION BY HASH (b)(PARTITIONX)"),
        ),
        ("PARTITION BY RANGE (a) XSUBPARTITION BY HASH (b)", None),
        (
            "PARTITION BY RANGE (a) SUBPARTITION\u{3000}BY\u{FEFF}HASH (b)\u{85}\u{A0} SUBPARTITIONS\t\t2\n",
            Some("SUBPARTITION BY HASH (b)\u{85} SUBPARTITIONS 2"),
        ),
        ("PARTITION BY RANGE (a) SUBPARTITION\u{85}BY HASH (b)", None),
        (
            "PARTITION BY RANGE (a) SUBPARTITION BYE (b) (PARTITION p0)",
            None,
        ),
        (
            "PARTITION BY RANGE (a) SUBPARTITION BY",
            Some("SUBPARTITION BY"),
        ),
        (
            "PARTITION BY RANGE (a) SUBPARTITION BY HASH (`é`) (PARTITION p0 SUBPARTITION BY x)",
            Some("SUBPARTITION BY HASH (`é`)"),
        ),
        ("PARTITION BY LIST (a)", None),
    ];
    for (clause, expected) in cases {
        let p = Partitioning {
            clause: clause.into(),
            ..hash(1.0)
        };
        assert_eq!(subpartition_key(&p).as_deref(), expected, "{clause:?}");
    }
}

/// `/^\s*VALUES\s+IN\s*\(/i` 뒤 값 목록 (따옴표 밖 공백 제거). `\s` 는 JS 공백
#[test]
fn list_values_reads_values_in() {
    let cases: [(&str, Option<&[&str]>); 6] = [
        ("VALUES IN (1,2)", Some(&["1", "2"])),
        (" values  in(1, 2) ENGINE = InnoDB", Some(&["1", "2"])),
        ("VALUES\u{3000}IN\u{3000}(1)", Some(&["1"])),
        ("VALUES\u{85}IN (1)", None),
        ("VALUES IN 1", None),
        ("VALUES IN ('a b', (1, 2))", Some(&["'a b'", "(1,2)"])),
    ];
    for (text, expected) in cases {
        let expected = expected.map(|v| v.iter().map(|s| s.to_string()).collect());
        assert_eq!(list_values(text), expected, "{text:?}");
    }
}
