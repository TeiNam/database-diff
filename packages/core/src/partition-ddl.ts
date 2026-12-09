// 파티션 DDL 문장 타입 (구현은 Rust core: crates/tdm-core/src/partition_ddl.rs)

// sql 이 '--' 로 시작하면 실행할 SQL 이 없는 안내 문장이다 (commentLine 으로 만든다). notes 는 문장 위에 붙는 안내
export interface PartitionStatement {
  sql: string;
  notes?: string[];
  rowLoss?: true; // 행이 지워지는 변경 (DROP PARTITION, LIST 값이 사라지는 REORGANIZE) — TARGET 에 없다는 이유로 나오는 파괴 문장
}
