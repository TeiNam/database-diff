//! absence-drops.ts: 부재 기반 파괴 문장 (15회차 원칙, 17회차 3 일반화). TARGET 에 없다는 이유로 나오는 삭제다.
//! TARGET 이 완전한 덤프라는 양성 증거가 없으면(ddl-guard) 이 목록의 객체 문장을 실행하지 않는다. 한 곳에서 모두 열거한다 —
//! 객체(테이블·뷰·함수·프로시저), 컬럼, 행이 지워지는 파티션 변경(파티션 삭제·LIST 값 제거·재정의), 인덱스·PRIMARY KEY·FK·CHECK 삭제.
//! 교체(정의가 바뀌어 DROP→ADD 하는 인덱스·FK·CHECK·PK, op 'modify')는 TARGET 에 있는 정의로 다시 만들므로 부재 기반이 아니다

use crate::diff::{Op, SchemaDiff, TableDiff};
use crate::model::{IndexKind, RoutineKind};
use crate::partition_ddl::partition_drops_rows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbsenceKind {
    Table,
    View,
    Function,
    Procedure,
    Column,
    Partition,
    Index,
    PrimaryKey,
    ForeignKey,
    Check,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AbsenceDrop {
    pub kind: AbsenceKind,
    /// 테이블·뷰·루틴 이름 (TARGET 이름, 삭제되는 객체는 BASE 이름)
    pub object: String,
    /// 테이블 안의 컬럼·인덱스·FK·CHECK 이름 (PRIMARY KEY 는 'PRIMARY')
    pub name: Option<String>,
}

fn drop_of(kind: AbsenceKind, object: &str, name: Option<&str>) -> AbsenceDrop {
    AbsenceDrop {
        kind,
        object: object.to_owned(),
        name: name.map(str::to_owned),
    }
}

/// 바뀌는(modify·rename) 테이블 안의 부재 기반 삭제
fn table_parts(d: &TableDiff) -> Vec<AbsenceDrop> {
    let part = |kind, name: &str| drop_of(kind, &d.name, Some(name));
    let columns = d
        .columns
        .iter()
        .filter(|c| c.op == Op::Drop)
        .map(|c| part(AbsenceKind::Column, &c.name));
    let partition = partition_drops_rows(d).then(|| drop_of(AbsenceKind::Partition, &d.name, None));
    let indexes = d.indexes.iter().filter(|i| i.op == Op::Drop).map(|i| {
        let is_primary = i
            .from
            .as_ref()
            .is_some_and(|f| f.kind == IndexKind::Primary);
        part(
            if is_primary {
                AbsenceKind::PrimaryKey
            } else {
                AbsenceKind::Index
            },
            &i.name,
        )
    });
    let fks = d
        .foreign_keys
        .iter()
        .filter(|f| f.op == Op::Drop)
        .map(|f| part(AbsenceKind::ForeignKey, &f.name));
    let checks = d
        .checks
        .iter()
        .filter(|c| c.op == Op::Drop)
        .map(|c| part(AbsenceKind::Check, &c.name));
    columns
        .chain(partition)
        .chain(indexes)
        .chain(fks)
        .chain(checks)
        .collect()
}

pub fn absence_drops(diff: &SchemaDiff) -> Vec<AbsenceDrop> {
    let tables = diff.tables.iter().flat_map(|d| match d.op {
        Op::Drop => vec![drop_of(AbsenceKind::Table, &d.name, None)],
        Op::Modify | Op::Rename => table_parts(d),
        Op::Add => vec![],
    });
    let views = diff
        .views
        .iter()
        .filter(|v| v.op == Op::Drop)
        .map(|v| drop_of(AbsenceKind::View, &v.name, None));
    let routines = diff.routines.iter().filter(|r| r.op == Op::Drop).map(|r| {
        let kind = match r.kind {
            RoutineKind::Function => AbsenceKind::Function,
            RoutineKind::Procedure => AbsenceKind::Procedure,
        };
        drop_of(kind, &r.name, None)
    });
    tables.chain(views).chain(routines).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ddl::tests::td_export;
    use crate::diff::diff_schemas;
    use crate::model::SchemaModel;
    use crate::parse_dump::parse_sql_dump;

    fn t(name: &str, body: &str, tail: &str) -> String {
        format!(
            "/* Table : {name} */\nCREATE TABLE `{name}` (\n{body}\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci{tail};\n"
        )
    }

    fn dump(text: &str) -> SchemaModel {
        parse_sql_dump(&td_export(text)).unwrap().model
    }

    fn label(kind: AbsenceKind) -> &'static str {
        match kind {
            AbsenceKind::Table => "table",
            AbsenceKind::View => "view",
            AbsenceKind::Function => "function",
            AbsenceKind::Procedure => "procedure",
            AbsenceKind::Column => "column",
            AbsenceKind::Partition => "partition",
            AbsenceKind::Index => "index",
            AbsenceKind::PrimaryKey => "primary-key",
            AbsenceKind::ForeignKey => "foreign-key",
            AbsenceKind::Check => "check",
        }
    }

    /// absence-drops.test 의 kinds: `${kind}:${object}.${name}`
    fn kinds(base: &SchemaModel, target: &SchemaModel) -> Vec<String> {
        absence_drops(&diff_schemas(base, target, &[]))
            .iter()
            .map(|d| {
                let name = d.name.as_ref().map(|n| format!(".{n}")).unwrap_or_default();
                format!("{}:{}{name}", label(d.kind), d.object)
            })
            .collect()
    }

    const FULL: [&str; 9] = [
        "  `id` int NOT NULL",
        "  `pid` int NOT NULL",
        "  `a` int NOT NULL",
        "  `b` int NOT NULL",
        "  PRIMARY KEY (`id`)",
        "  KEY `ix_a` (`a`)",
        "  KEY `fk_c_p` (`pid`)",
        "  CONSTRAINT `fk_c_p` FOREIGN KEY (`pid`) REFERENCES `p` (`id`)",
        "  CONSTRAINT `ck_b` CHECK ((`b` > 0))",
    ];

    fn parent() -> String {
        t("p", "  `id` int NOT NULL,\n  PRIMARY KEY (`id`)", "")
    }

    fn child(lines: &[String]) -> String {
        t("c", &lines.join(",\n"), "")
    }

    fn without(drop: &[&str]) -> Vec<String> {
        FULL.iter()
            .filter(|l| !drop.iter().any(|d| l.contains(d)))
            .map(|l| (*l).to_owned())
            .collect()
    }

    /// absence-drops.test 'absenceDrops: 부재 기반 파괴 문장의 종류를 모두 열거한다' (it.each 6)
    #[test]
    fn lists_every_absence_kind() {
        let base = dump(&(parent() + &child(&without(&[]))));
        let cases: [(String, &[&str]); 6] = [
            (parent(), &["table:c"]),
            (
                parent() + &child(&without(&["`b` int", "ck_b"])),
                &["column:c.b", "check:c.ck_b"],
            ),
            (parent() + &child(&without(&["ix_a"])), &["index:c.ix_a"]),
            (
                parent() + &child(&without(&["PRIMARY KEY"])),
                &["primary-key:c.PRIMARY"],
            ),
            (
                parent() + &child(&without(&["CONSTRAINT `fk_c_p`"])),
                &["foreign-key:c.fk_c_p"],
            ),
            (parent() + &child(&without(&["ck_b"])), &["check:c.ck_b"]),
        ];
        for (target, expected) in cases {
            assert_eq!(kinds(&base, &dump(&target)), expected, "{target}");
        }
    }

    /// absence-drops.test '뷰·함수·프로시저 삭제'
    #[test]
    fn lists_view_and_routine_drops() {
        let view = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1 AS `x`;\n";
        let func = "DELIMITER ;;\nCREATE DEFINER=`root`@`%` FUNCTION `f`() RETURNS int\n    NO SQL\nRETURN 1;;\nDELIMITER ;\n";
        let proc =
            "DELIMITER ;;\nCREATE DEFINER=`root`@`%` PROCEDURE `pr`()\nBEGIN\nEND;;\nDELIMITER ;\n";
        let base = dump(&format!("{}{view}{func}{proc}", parent()));
        assert_eq!(
            kinds(&base, &dump(&parent())),
            ["view:v", "function:f", "procedure:pr"]
        );
    }

    /// absence-drops.test '파티션 삭제와 LIST 값 제거 (행이 지워지는 파티션 변경)'
    #[test]
    fn lists_row_losing_partition_changes() {
        let part = |defs: &str| {
            dump(&t(
                "l",
                "  `id` int NOT NULL,\n  `r` int NOT NULL",
                &format!("\n/*!50100 PARTITION BY LIST (`r`)\n({defs}) */"),
            ))
        };
        let two = part(
            "PARTITION p1 VALUES IN (1) ENGINE = InnoDB,\n PARTITION p2 VALUES IN (2,3) ENGINE = InnoDB",
        );
        assert_eq!(
            kinds(&two, &part("PARTITION p2 VALUES IN (2,3) ENGINE = InnoDB")),
            ["partition:l"]
        );
        assert_eq!(
            kinds(
                &two,
                &part(
                    "PARTITION p1 VALUES IN (1) ENGINE = InnoDB,\n PARTITION p2 VALUES IN (2) ENGINE = InnoDB"
                )
            ),
            ["partition:l"]
        );
        assert!(
            kinds(
                &two,
                &part(
                    "PARTITION p1 VALUES IN (1) ENGINE = InnoDB,\n PARTITION p2 VALUES IN (2,3) ENGINE = InnoDB,\n PARTITION p3 VALUES IN (4) ENGINE = InnoDB"
                )
            )
            .is_empty()
        );
    }

    /// absence-drops.test '교체(DROP→ADD 쌍: 인덱스·FK·CHECK·PK 정의 변경)와 추가는 부재 기반이 아니다'
    #[test]
    fn replacements_and_additions_are_not_absence_drops() {
        let base = dump(&(parent() + &child(&without(&[]))));
        let changed: Vec<String> = FULL
            .iter()
            .map(|l| {
                l.replace("KEY `ix_a` (`a`)", "KEY `ix_a` (`a`,`b`)")
                    .replace(
                        "REFERENCES `p` (`id`)",
                        "REFERENCES `p` (`id`) ON DELETE CASCADE",
                    )
                    .replace("(`b` > 0)", "(`b` > 1)")
                    .replace("PRIMARY KEY (`id`)", "PRIMARY KEY (`id`,`a`)")
            })
            .chain(["  KEY `ix_b` (`b`)".to_owned()])
            .collect();
        assert!(kinds(&base, &dump(&(parent() + &child(&changed)))).is_empty());
    }
}
