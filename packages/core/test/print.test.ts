// 출력기 자체의 경우(정규화·컬럼 출력·파서 왕복)는 Rust 시험이 본다 (crates/tdm-core/src/normalize.rs·print.rs·parse_table/tests.rs·parse_view.rs)
import { describe, expect, it } from 'vitest';
import { parseSqlDump } from '../src';
import { sample } from './helpers';

describe('print 왕복', () => {
  it('실데이터 33개 테이블 모두 왕복이 일치한다', () => {
    const { warnings } = parseSqlDump(sample('sql'));
    expect(warnings).toEqual([]);
  });

  it('왕복 불일치는 경고와 rawDdl로 남긴다', () => {
    // TABLESPACE 는 '=' 없이 출력되어 재출력 형식이 다르다
    const { model, warnings } = parseSqlDump('CREATE TABLE `t` (\n  `a` int\n) TABLESPACE `ts`;');
    expect(warnings.map((w) => w.object)).toEqual(['t']);
    expect(model.tables[0].rawDdl).toBe('CREATE TABLE `t` (\n  `a` int\n) TABLESPACE `ts`');
  });
});

