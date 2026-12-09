// 업로드 파일의 형식·이름 제안 타입 (구현은 Rust core: crates/tdm-core/src/suggest.rs)

// 업로드 파일의 형식과 Database/Schema 이름을 추정한다. 사용자가 확정하기 전 제안값이다
export type SourceFormat = 'sql' | 'md';

export interface TargetSuggestion {
  format?: SourceFormat;
  databaseName?: string;
  schemaName?: string;
  // PostgreSQL 정의서일 때만 있다
  dialect?: 'postgresql';
}
