// CREATE TABLE 파서 자체의 경우(컬럼·인덱스·제약·옵션·파티션·오류)는 Rust 시험이 본다 (crates/tdm-core/src/parse_table/tests.rs). 여기는 덤프 파서로 읽는 경우다
import { describe, expect, it } from 'vitest';
import { parseSqlDump, printTable } from '../src';
import { fixture } from './helpers';

describe('MySQL 8.4 SHOW CREATE 속성 (9회차 6·7·8·9)', () => {
  const dump = parseSqlDump(fixture('show-create-84.sql'));
  const t = dump.model.tables[0];
  const c = (name: string) => t.columns.find((x) => x.name === name)!;

  it('파싱·왕복 경고 없이 읽는다', () => {
    expect(dump.warnings).toEqual([]);
  });

  it('16진수·비트 기본값', () => {
    expect([c('bin2').default, c('flags').default, c('mask').default]).toEqual(['0x00FF', "b'101'", "b'1010'"]);
  });

  it('COLUMN_FORMAT·STORAGE 컬럼 속성', () => {
    expect(c('fixed_col')).toMatchObject({ storage: 'DISK', columnFormat: 'FIXED', default: "'1'" });
    expect(c('mem_col')).toMatchObject({ storage: 'MEMORY' });
    expect(c('dyn_col')).toMatchObject({ columnFormat: 'DYNAMIC' });
  });

  it('INVISIBLE 은 DEFAULT·ON UPDATE 뒤, COMMENT 앞', () => {
    expect(c('touched')).toMatchObject({ invisible: true, onUpdate: 'CURRENT_TIMESTAMP', comment: 't' });
  });

  it('인덱스 KEY_BLOCK_SIZE', () => {
    expect(t.indexes.find((i) => i.name === 'ix_vb')).toMatchObject({ keyBlockSize: 4, comment: 'k' });
  });

  it('td-export escapes.sql 의 INVISIBLE 컬럼도 왕복 경고가 없다', () => {
    for (const v of ['0136', '0152']) expect(parseSqlDump(fixture(`td-export-${v}/escapes.sql`)).warnings).toEqual([]);
  });
});

describe('binary 기본값의 따옴표 형식 (10회차 5)', () => {
  // 8.4 SHOW CREATE 는 UTF-8 로 유효한 바이트면 0x… 대신 따옴표 문자열을 낸다 (제어 바이트는 그대로, NUL·개행·\·' 는 이스케이프)
  const RAW = '\u0001\u0002';
  const ddl = [
    'CREATE TABLE `lit` (',
    '  `id` int NOT NULL,',
    `  \`b1\` binary(2) DEFAULT '${RAW}',`,
    "  `b2` binary(2) DEFAULT 'A\\0',",
    "  `b4` varbinary(4) DEFAULT 'A''\\n\\\\',",
    '  `b3` binary(2) DEFAULT 0x00FF,',
    '  PRIMARY KEY (`id`)',
    ') ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci',
  ].join('\n');

  it('파싱 → 출력이 원문과 같고 경고가 없다', () => {
    const { model, warnings } = parseSqlDump(`${ddl};`);
    expect(warnings).toEqual([]);
    const t = model.tables[0];
    expect(t.parseError).toBeUndefined();
    expect(t.columns.map((c) => c.default)).toEqual([undefined, `'${RAW}'`, "'A\\0'", "'A''\\n\\\\'", '0x00FF']);
    expect(printTable(t)).toBe(ddl);
  });
});
