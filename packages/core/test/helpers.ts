import { parseMdDump, parseSqlDump, renderDdl, statementText, type RenameMapping, type Statement } from '../src';
import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

// core 안내 문구 (Rust core 상수와 같은 글자: crates/tdm-core/src/apply/types.rs·statement_check.rs). 사용자에게 보이는 문구라 시험이 글자 그대로 고정한다
export const RE_EXPORT = 'td-export 로 다시 뽑아 올려 주세요';
export const DEFAULT_SQL_MODE = 'ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION';
export const UNSAFE_STATEMENT_REASON = '생성 문장이 한 문장이 아님(입력 값 확인 필요)';
export const UNSAFE_IDENTIFIER_REASON = '이름에 실행 문장으로 내보내지 않는 글자(제어 문자·세미콜론·백슬래시·주석 표식)가 있음 — 이름을 확인한 뒤 직접 실행하세요';

const path = (rel: string) => fileURLToPath(new URL(rel, import.meta.url));

export const fixture = (rel: string): string => readFileSync(path(`./fixtures/${rel}`), 'utf8');
export const hasFixture = (rel: string): boolean => existsSync(path(`./fixtures/${rel}`));

// 실데이터 샘플 (td-export 0.1.15, sample-app 스키마 33개 테이블)
export const sample = (kind: 'sql' | 'md'): string => fixture(`td-export-0115/sample-app.${kind}`);

// 같은 DB를 td-export 0.1.30으로 다시 뽑은 샘플 (SET FOREIGN_KEY_CHECKS, 따옴표 기본값, DESC·Fulltext 인덱스)
export const sampleV2 = (kind: 'sql' | 'md'): string => fixture(`td-export-0130/sample-app.${kind}`);

export const SCENARIOS = ['columns', 'tables', 'rename-table', 'rename-column', 'partitions', 'order-view', 'mysql8', 'drop-fk-tables', 'partition-bound', 'charset', 'charset-narrow', 'charset-text',
  'remove-rename-column', 'remove-rename-column-reverse', 'routines', 'table-swap', 'table-replace', 'column-swap', 'column-chain', 'partition-middle-drop',
  'rename-table-fk', 'table-replace-fk', 'table-swap-fk', 'remove-rename-column-order', 'rename-table-check',
  'partition-list-merge', 'partition-hash-named', 'rename-table-fk-auto', 'remove-rename-column-index',
  'generated-stored-convert', 'partition-key-rename', 'fk-type-widen', 'partition-date-bound', 'fk-charset-convert',
  'fk-drop-parent-widen', 'fk-rename-widen', 'row-format-convert', 'row-format-convert-reverse',
  'table-to-view', 'view-to-table', 'view-drop-rename-into', 'fk-retype-generated', 'convert-index-prefix', 'fk-unique-replace', 'routine-comment-nbe',
  'card-table-proc-same-name', 'card-function-view-same-name', 'view-order-alias', 'column-literal-attrs', 'parse-error-new-table', 'fk-unique-replace-cascade',
  'convert-index-notnull', 'convert-column-shrink', 'convert-index-new-column', 'convert-text-index', 'comment-injection-names',
  'card-function-table-same-name', 'convert-text-rename-index',
  'column-literal-binary', 'fk-alter-blocked', 'view-external-schema', 'card-view-fk-closure',
  'card-parent-child-drop', 'card-view-swap-rename', 'card-parent-rename-keep-fk', 'add-column-nondeterministic-default',
  'card-parent-rename-child-drop', 'card-swap-rename-child-drop', 'card-parent-rename-add-child-drop', 'card-swap-rename-add-child-drop',
  'rename-table-many-to-one', 'rename-column-many-to-one'];

// 값 보존 확인 (선택): base 에 seed 를 넣고 DDL 적용 뒤 query 결과가 rows 와 같아야 한다
export interface ScenarioValues {
  seed: string;
  query: string;
  rows: Record<string, unknown>[];
}

export function scenarioValues(name: string): ScenarioValues | undefined {
  const rel = `scenarios/${name}/values.json`;
  return hasFixture(rel) ? (JSON.parse(fixture(rel)) as ScenarioValues) : undefined;
}

// 수동 확인 시나리오 (선택): 생성 DDL 이 실행하지 않아 BASE 그대로 남아야 하는 객체 (이름순). manual.json 은 테이블 이름 배열이거나
// { tables, views, routines } 다 (routines 는 '종류 이름')
export interface ScenarioManual {
  tables: string[];
  views: string[];
  routines: string[];
}

export function scenarioManualObjects(name: string): ScenarioManual {
  const rel = `scenarios/${name}/manual.json`;
  if (!hasFixture(rel)) return { tables: [], views: [], routines: [] };
  const raw = JSON.parse(fixture(rel)) as string[] | Partial<ScenarioManual>;
  return Array.isArray(raw) ? { tables: raw, views: [], routines: [] } : { tables: raw.tables ?? [], views: raw.views ?? [], routines: raw.routines ?? [] };
}

export const scenarioManual = (name: string): string[] => scenarioManualObjects(name).tables;

export function scenario(name: string) {
  const dir = `scenarios/${name}`;
  return {
    base: parseSqlDump(fixture(`${dir}/base.sql`)).model,
    target: parseSqlDump(fixture(`${dir}/target.sql`)).model,
    renames: (hasFixture(`${dir}/renames.json`) ? JSON.parse(fixture(`${dir}/renames.json`)) : []) as RenameMapping[],
  };
}

// MD(partial) TARGET 시나리오: 실행 가능한 왕복이 아니므로 실 MySQL 테스트(SCENARIOS)에는 넣지 않는다
export const MD_SCENARIOS = ['partial-target'];

export function mdScenario(name: string) {
  const dir = `scenarios-md/${name}`;
  return { base: parseSqlDump(fixture(`${dir}/base.sql`)).model, target: parseMdDump(fixture(`${dir}/target.md`)).model };
}

// 문장 블록의 주석 부분: 주석 문장은 블록 전체, 실행 문장은 머리·notes 줄 (MySQL 이 실행할 토큰이 없어야 한다)
export function commentPart(st: Statement): string {
  const block = renderDdl([st]).replace(/\n$/, '');
  return st.comment ? block : block.slice(0, block.length - statementText(st).length);
}

// td-export 0.1.52 형식 헤더·트레일러 (TARGET 완전성의 양성 증거, 15회차). 손으로 쓴 SQL 을 완전한 td-export 출력으로 감싼다
const TD_EXPORT_HEADER = "SET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\n";
const TD_EXPORT_TRAILER = '\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n';
export const tdExport = (body: string, db = 'shop'): string => `/* Database : ${db} */\n${TD_EXPORT_HEADER}${body}${TD_EXPORT_TRAILER}`;
// td-export 헤더 SET·트레일러를 뺀 0.1.15 형식 (끝을 확인할 수 없는 덤프)
export const stripTdExport = (text: string): string => text.split('\n').filter((l) => !/^SET (NAMES|@OLD_|FOREIGN_KEY_CHECKS = @OLD|SQL_MODE = @OLD)/.test(l)).join('\n');
