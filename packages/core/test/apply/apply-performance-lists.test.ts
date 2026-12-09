import { describe, it } from 'vitest';
import { parseSqlDump, type SchemaModel } from '../../src';
import { tdExport } from '../helpers';
import { checkCase, fill, lines, MAX_SCRIPT, RE_EXPORT_ERRNO, tableNames, TEST_TIMEOUT_MS, type Case } from './perf-cases';

// 테이블이 많은 스키마 — 한 문장의 키·FK·이름 목록 (perf-cases.ts)
const CASES: Case[] = [
  ['CREATE TABLE 안의 키 많이', () => fill(() => 'KEY (a)', ', ', 'CREATE TABLE big (a INT, ', ');'), { index: 1, errno: '1069' }],
  ['CREATE TABLE 안의 FK 많이', () => fill(() => 'FOREIGN KEY (a) REFERENCES member (id)', ', ', 'CREATE TABLE big (a INT UNSIGNED, ', ');'), { index: 1, errno: RE_EXPORT_ERRNO }],
  ['CREATE TABLE 많이 + RENAME TABLE 한 문장', () => {
    const names = tableNames(Math.floor(MAX_SCRIPT / 52));
    return `${names.map((n) => `CREATE TABLE ${n} (id INT);`).join('\n')}\nRENAME TABLE ${names.map((n) => `${n} TO b${n}`).join(', ')};`;
  }, { ok: true }],
  ['CREATE TABLE 많이 + DROP TABLE 한 문장', () => {
    const names = tableNames(Math.floor(MAX_SCRIPT / 40));
    return `${names.map((n) => `CREATE TABLE ${n} (id INT);`).join('\n')}\nDROP TABLE ${names.join(', ')};`;
  }, { ok: true }],
];

describe('applyScript — 1,000,000자 스크립트의 계산량: 객체가 많은 스키마 — 한 문장', () => {
  it.each(CASES)('%s', (_name, make, expected) => checkCase(make, expected), TEST_TIMEOUT_MS);
});

// 큰 정의가 든 기준 테이블 (Task 14, carry §6): 문장마다 바뀌지 않는 CHECK 식·파티션 정의를 복사하거나 다시 읽으면 시간이 정의 크기 × 문장 수로 는다.
// TS 는 나눠 써서 파티션 수와 상관없었다 (파티션 4,000개 0.3 초). Rust 는 고치기 전 파티션 4,000개 6.8 초, CHECK 식 10,000자 5.2 초(TS 15.9 초 — CHECK 식은 TS 도 문장마다 다시 읽었다)
const TABLE_HEAD = '`id` int NOT NULL,\n  `a` int DEFAULT NULL,\n  PRIMARY KEY (`id`)';
const TABLE_TAIL = 'ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci';
const MAX_PARTITIONS = 8192; // MySQL 한도
const CHECK_CHARS = 30_000;
const partitioned = () => {
  const defs = Array.from({ length: MAX_PARTITIONS }, (_, i) => ` PARTITION p${i} VALUES LESS THAN (${(i + 1) * 10}) ENGINE = InnoDB`);
  return `CREATE TABLE \`t\` (\n  ${TABLE_HEAD}\n) ${TABLE_TAIL}\n/*!50100 PARTITION BY RANGE (\`id\`)\n(${defs.join(',\n')}) */;`;
};
const longCheck = () => {
  const values: number[] = [];
  for (let i = 0; values.join(',').length < CHECK_CHARS; i += 100) values.push(...Array.from({ length: 100 }, (_, k) => i + k));
  return `CREATE TABLE \`t\` (\n  ${TABLE_HEAD},\n  CONSTRAINT \`c1\` CHECK ((\`a\` in (${values.join(',')})))\n) ${TABLE_TAIL};`;
};
const BIG_DEFS: [string, () => string][] = [
  [`파티션 ${MAX_PARTITIONS.toLocaleString('en-US')}개`, partitioned],
  [`CHECK 식 ${CHECK_CHARS.toLocaleString('en-US')}자`, longCheck],
];

describe('applyScript — 1,000,000자 스크립트의 계산량: 큰 정의가 든 기준 테이블', () => {
  it.each(BIG_DEFS)('%s 테이블에 작은 ALTER 많이', (_name, ddl) => {
    const { model, warnings } = parseSqlDump(tdExport(ddl()));
    if (warnings.length) throw new Error(`기준 덤프 경고: ${JSON.stringify(warnings)}`);
    const on: SchemaModel = model;
    checkCase(() => lines(() => "ALTER TABLE t COMMENT 'x';"), { ok: true }, on);
  }, TEST_TIMEOUT_MS);
});
