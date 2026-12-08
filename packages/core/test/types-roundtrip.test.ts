// Rust 경계 타입(crates/tdm-core 의 serde 타입)이 TS 값을 잃지 않는지 본다. TS 구현이 실제 픽스처로 만든 값을 __roundtrip_for_test 로
// 그 타입으로 읽고 다시 써서, 그림자 비교 기준(sameShadowValue)으로 같아야 한다. TS 구현은 index 의 래퍼가 아니라 모듈 경로로 부른다
// (Rust 로 옮긴 공개 함수 suggestTarget·diffSchemas·parseSqlDump·parseDmsMapping·buildMigrationFlow·flowRenameMappings 는 '../src' 래퍼로 불러 그림자 비교도 받는다).
// TS 구현을 지우는 Task 14 에서 이 파일도 지운다
import { readdirSync } from 'node:fs';
import { basename } from 'node:path';
import { describe, expect, it } from 'vitest';
import { buildMigrationFlow, diffSchemas, flowRenameMappings, MAPPING_CONFLICT, MAX_DMS_RULES, MYSQL_DEFAULTS, parseDmsMapping, parseSqlDump, type RenameMapping, suggestTarget, UNIDENTIFIED_NAME, UNVERIFIED_PREFIX } from '../src';
import { applyScript, type ApplyOptions, type ApplyResult } from '../src/apply';
import { generateDdl } from '../src/ddl';
import { holdAllStatements } from '../src/ddl-guard';
// NaN 경우만 TS 구현을 부른다: TS 메모리의 NaN 이 경계 타입에서 null 이 되는지 보려면 TS 값이 필요하다 (래퍼는 이미 null 을 돌려준다)
import { parseSqlDump as tsParseSqlDump } from '../src/parse-dump';
import { parseMdDump } from '../src/parse-md';
import { callRust } from '../src/rust/runtime';
import { sameShadowValue } from '../src/rust/shadow';
import { fixture, hasFixture, MD_SCENARIOS, SCENARIOS, tdExport } from './helpers';

// typeName 은 TS 타입 이름이다. 'T[]' 는 배열을 받아 원소마다 T 로 읽는다. 같으면 undefined, 다르면 첫 차이의 경로
const roundtrip = (typeName: string, value: unknown): string | undefined => sameShadowValue(value, callRust('__roundtrip_for_test', [typeName, value]));

it('__constants_for_test 가 TS 공개 상수 5개와 같다', () => {
  expect(callRust('__constants_for_test', [])).toEqual({ MAPPING_CONFLICT, MAX_DMS_RULES, MYSQL_DEFAULTS, UNIDENTIFIED_NAME, UNVERIFIED_PREFIX });
});

// 덤프 원본: alter-scenarios 밖의 .sql·.md 전부
const DUMPS = (readdirSync(new URL('./fixtures/', import.meta.url), { recursive: true }) as string[])
  .filter((rel) => /\.(sql|md)$/.test(rel) && !rel.startsWith('alter-scenarios'))
  .sort();

describe('덤프 픽스처의 parseSqlDump·parseMdDump·suggestTarget', () => {
  it('픽스처를 찾는다', () => {
    expect(DUMPS.length).toBeGreaterThan(200);
  });

  it.each(DUMPS)('%s', (rel) => {
    const text = fixture(rel);
    expect(roundtrip('ParsedDump', rel.endsWith('.md') ? parseMdDump(text) : parseSqlDump(text))).toBeUndefined();
    expect(roundtrip('TargetSuggestion', suggestTarget(basename(rel), text))).toBeUndefined();
  });

  it.each([
    ['sample-app(10.0.0.15_3309).sql', '/* Database : sample-app */'],
    ['shop(db-01).md', 'shop \n=============\n'],
    ['a/b/shop.md', '\uFEFFshop\n'],
    ['10.0.0.15.xlsx', ''],
  ])('suggestTarget(%j)', (filename, text) => {
    expect(roundtrip('TargetSuggestion', suggestTarget(filename, text))).toBeUndefined();
  });

  // 판정 4: 숫자가 아닌 SRID·KEY_BLOCK_SIZE·PARTITIONS 는 TS 에서 NaN 이고, JSON 경계를 지나면 null 이다
  it('StoredNum 필드의 NaN 을 null 로 왕복한다', () => {
    const parsed = tsParseSqlDump(
      tdExport(
        '/* Table : t */\nCREATE TABLE `t` (\n  `id` int NOT NULL,\n  `g` point NOT NULL /*!80003 SRID abc */,\n  KEY `ix` (`id`) KEY_BLOCK_SIZE=abc\n' +
          ') ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci\n/*!50100 PARTITION BY HASH (`id`)\nPARTITIONS abc */;\n',
      ),
    );
    const [table] = parsed.model.tables;
    expect([table.columns[1].srid, table.indexes[0].keyBlockSize, table.partition?.count]).toEqual([NaN, NaN, NaN]);
    expect(roundtrip('ParsedDump', parsed)).toBeUndefined();
  });
});

function scenarioOf(dir: string) {
  const isMd = dir.startsWith('scenarios-md/');
  return {
    base: parseSqlDump(fixture(`${dir}/base.sql`)).model,
    target: (isMd ? parseMdDump(fixture(`${dir}/target.md`)) : parseSqlDump(fixture(`${dir}/target.sql`))).model,
    renames: (hasFixture(`${dir}/renames.json`) ? JSON.parse(fixture(`${dir}/renames.json`)) : []) as RenameMapping[],
  };
}

describe('시나리오의 diffSchemas·generateDdl', () => {
  it.each([...SCENARIOS.map((n) => `scenarios/${n}`), ...MD_SCENARIOS.map((n) => `scenarios-md/${n}`)])('%s', (dir) => {
    const { base, target, renames } = scenarioOf(dir);
    const diff = diffSchemas(base, target, renames);
    const statements = generateDdl(diff);
    expect(roundtrip('SchemaDiff', diff)).toBeUndefined();
    expect(roundtrip('Statement[]', statements)).toBeUndefined();
    // generateDdl 이 내지 않는 staleHold 까지 본다
    expect(roundtrip('Statement[]', holdAllStatements(statements, '예전 파서로 저장한 모델 (v1)', '다시 올려 주세요'))).toBeUndefined();
  });

  // 픽스처가 내지 않는 필드: View.columnList·RoutineCharacteristics.language, 완전성 증거 없는 TARGET 의 Statement.evidenceHold
  it('픽스처가 내지 않는 뷰 컬럼 목록·LANGUAGE SQL·evidenceHold 도 지킨다', () => {
    const table = (name: string) => `/* Table : ${name} */\nCREATE TABLE \`${name}\` (\n  \`id\` int NOT NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;\n`;
    const objects = 'CREATE VIEW `v` (`x`) AS SELECT 1;\nDELIMITER ;;\nCREATE PROCEDURE `p`() LANGUAGE SQL SELECT 1;;\nDELIMITER ;\n';
    const base = parseSqlDump(tdExport(table('a') + table('b') + objects));
    const statements = generateDdl(diffSchemas(base.model, parseSqlDump(`/* Database : shop */\n${table('a')}`).model));
    expect([base.model.views[0].columnList, base.model.routines[0].characteristics.language]).toEqual(['`x`', 'SQL']);
    expect(statements.length).toBeGreaterThan(0);
    expect(statements.every((s) => s.evidenceHold)).toBe(true);
    expect(roundtrip('ParsedDump', base)).toBeUndefined();
    expect(roundtrip('Statement[]', statements)).toBeUndefined();
  });

  // 판정 6: 서버는 renames 에 source·reversed 를 붙여 넘기고, 적용하지 못한 매핑은 그 키 그대로 ignoredRenames[].mapping 으로 나간다
  it('renames 에 붙인 source·reversed 를 ignoredRenames 에서 지킨다', () => {
    const { base, target, renames } = scenarioOf('scenarios/rename-table-many-to-one');
    const diff = diffSchemas(base, target, renames.map((r, i) => ({ ...r, source: 'dms', reversed: i % 2 === 1 })));
    expect(diff.ignoredRenames.length).toBeGreaterThan(0);
    expect(diff.ignoredRenames[0].mapping).toHaveProperty('source', 'dms');
    expect(roundtrip('SchemaDiff', diff)).toBeUndefined();
  });
});

it('DMS 픽스처의 parseDmsMapping·buildMigrationFlow·flowRenameMappings', () => {
  const { mapping, warnings } = parseDmsMapping(fixture('dms/mapping.json'));
  const flow = buildMigrationFlow(parseSqlDump(fixture('dms/as-is.sql')).model, parseSqlDump(fixture('dms/to-be.sql')).model, mapping);
  expect(warnings.length).toBeGreaterThan(0);
  expect(roundtrip('DmsMapping', mapping)).toBeUndefined();
  expect(roundtrip('DmsWarning[]', warnings)).toBeUndefined();
  expect(roundtrip('MigrationFlow', flow)).toBeUndefined();
  for (const direction of ['forward', 'reverse'] as const) expect(roundtrip('RenameMapping[]', flowRenameMappings(flow, direction))).toBeUndefined();
});

// apply.int.test.ts 와 같은 입력: base.sql(없으면 _base.sql)·script.sql 의 __DB__ 를 스키마 이름으로 바꾸고, defaults.json 은 ApplyOptions.defaults 로 넘긴다
function alterCase(name: string): { name: string; opts: ApplyOptions; result: ApplyResult } {
  const at = (file: string) => `alter-scenarios/${name}/${file}`;
  const db = `ap_${name.replace(/-/g, '_')}`;
  const baseText = (hasFixture(at('base.sql')) ? fixture(at('base.sql')) : fixture('alter-scenarios/_base.sql')).replaceAll('__DB__', db);
  const opts: ApplyOptions = { schemaName: db, ...(hasFixture(at('defaults.json')) ? { defaults: JSON.parse(fixture(at('defaults.json'))) } : {}) };
  return { name, opts, result: applyScript(parseSqlDump(baseText).model, fixture(at('script.sql')).replaceAll('__DB__', db), opts) };
}

const ALTER_CASES = readdirSync(new URL('./fixtures/alter-scenarios/', import.meta.url), { withFileTypes: true })
  .filter((d) => d.isDirectory())
  .map((d) => alterCase(d.name));

describe('ALTER 시나리오의 ApplyOptions·applyScript', () => {
  it('성공과 실패가 모두 있다', () => {
    expect(new Set(ALTER_CASES.map((c) => c.result.ok))).toEqual(new Set([true, false]));
  });

  // ApplyResult 는 출력 전용이라 Rust 가 읽지 않는다. 갈래의 부분을 왕복한다 (ok 리터럴은 apply/types.rs 테스트가 본다)
  it.each(ALTER_CASES)('$name', ({ opts, result }) => {
    expect(roundtrip('ApplyOptions', opts)).toBeUndefined();
    const parts = result.ok ? { SchemaModel: result.model, 'RenameMapping[]': result.renames, ApplyDefaults: result.defaults } : { ApplyError: result.error };
    for (const [typeName, value] of Object.entries(parts)) expect(roundtrip(typeName, value), typeName).toBeUndefined();
  });

  // 시나리오는 sqlMode 와 일부만 준 defaults 를 쓰지 않는다 (서버는 비운 값을 undefined 로 담아 보낸다)
  it.each<ApplyOptions>([
    { schemaName: 'shop', sqlMode: 'STRICT_TRANS_TABLES', defaults: { charset: 'utf8mb4' } },
    { schemaName: 'shop', defaults: { charset: undefined, collation: 'utf8mb4_bin' } },
    { schemaName: 'shop', defaults: {} },
  ])('ApplyOptions %j', (opts) => {
    expect(roundtrip('ApplyOptions', opts)).toBeUndefined();
  });
});
