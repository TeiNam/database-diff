// 수동 확인으로 돌릴 테이블 타입 (구현은 Rust core: crates/tdm-core/src/manual_review.rs)

export interface ManualTable {
  table: string; // 문장을 막을 테이블 (TARGET 이름, 삭제 테이블은 BASE 이름)
  reason: string;
  note: string;
}
