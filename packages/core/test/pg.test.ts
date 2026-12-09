import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { pgDiffSchemas, pgGenerateDdl, pgObjectKey, pgParseDump, pgPrintModel, renderDdl } from '../src';
import { fixture } from './helpers';

const repoFile = (rel: string) => readFileSync(fileURLToPath(new URL(`../../../${rel}`, import.meta.url)), 'utf8');

describe('PostgreSQL WASM 래퍼', () => {
  const dump = repoFile('testdata/pg/td-export-0.1.59/pg17/v1/public(127.0.0.1_55417@shop).sql');

  it('덤프를 경고 없이 읽는다', () => {
    const { model, warnings } = pgParseDump(dump);
    expect(warnings).toEqual([]);
    expect(model.dialect).toBe('postgresql');
    expect(model.tables).toHaveLength(5);
  });

  it('pgPrintModel 의 테이블 글은 원문 블록으로 시작한다', () => {
    const printed = pgPrintModel(pgParseDump(dump).model);
    const text = printed[pgObjectKey('table', 'categories')];
    expect(text.startsWith('CREATE TABLE "public"."categories" (')).toBe(true);
    expect(dump).toContain(text.split('\n);')[0]); // 인덱스·코멘트 줄 앞까지 원문과 같다
  });

  it('pgObjectKey 는 대소문자를 구분한다', () => {
    expect(pgObjectKey('table', 'Orders')).not.toBe(pgObjectKey('table', 'orders'));
    expect(pgObjectKey('table', 'orders')).toBe('table:orders');
  });

  it('시나리오 drop-column-complete 의 DDL 이 expected.sql 과 같다', () => {
    const dir = 'pg-scenarios/drop-column-complete';
    const base = pgParseDump(fixture(`${dir}/base.sql`));
    const target = pgParseDump(fixture(`${dir}/target.sql`));
    expect([...base.warnings, ...target.warnings]).toEqual([]);
    const diff = pgDiffSchemas(base.model, target.model);
    expect(renderDdl(pgGenerateDdl(diff), false)).toBe(fixture(`${dir}/expected.sql`));
  });
});
