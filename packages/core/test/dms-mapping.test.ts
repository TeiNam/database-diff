import { describe, expect, it } from 'vitest';
import { DmsParseError, MAX_DMS_RULES, parseDmsMapping } from '../src';
import { compileSelection, likeMatch } from '../src/dms-mapping';
import { fixture } from './helpers';

// 룰 하나를 DMS 형식으로 만든다 (object-locator 의 schema-name 기본값 legacy)
const rule = (id: number, body: Record<string, unknown>) => ({ 'rule-id': String(id), 'rule-name': String(id), ...body });
const sel = (id: number, table: string, action = 'include') =>
  rule(id, { 'rule-type': 'selection', 'object-locator': { 'schema-name': 'legacy', 'table-name': table }, 'rule-action': action });
const tableRename = (id: number, table: string, value: string) =>
  rule(id, { 'rule-type': 'transformation', 'rule-target': 'table', 'object-locator': { 'schema-name': 'legacy', 'table-name': table }, 'rule-action': 'rename', value });
const parse = (rules: unknown[]) => parseDmsMapping(JSON.stringify({ rules }));

describe('parseDmsMapping: 픽스처', () => {
  const { mapping, warnings } = parseDmsMapping(fixture('dms/mapping.json'));

  it('action 별로 나눈다', () => {
    expect(mapping.fromSchema).toBe('legacy');
    expect(mapping.toSchema).toBe('newapp');
    expect(mapping.ruleCount).toBe(19);
    expect(mapping.selection).toEqual({ include: ['tb_prm', 'tb_prm_cnd', 'tb_cust'], exclude: [] });
    expect(mapping.tables.map((t) => [t.from, t.to])).toEqual([['tb_prm', 'promotion'], ['tb_prm_cnd', 'promotion_condition'], ['tb_cust', 'customer']]);
    expect(mapping.columns).toHaveLength(9);
    expect(mapping.columns[0]).toEqual({ ruleId: '20', table: 'tb_prm', from: 'PRM_ID', to: 'promotion_id' });
    expect(mapping.removedColumns.map((r) => `${r.table}.${r.column}`)).toEqual(['tb_prm.MAX_DC_CNT', 'tb_cust.OLD_ADDR']);
  });

  it('미지원 action 은 경고로 남긴다', () => {
    expect(warnings).toEqual([{ ruleId: '50', code: 'unsupported', message: 'column / convert-lowercase 룰은 반영하지 않습니다' }]);
  });
});

describe('parseDmsMapping: 규칙', () => {
  it('JSON 이 아니거나 rules 가 없거나 너무 많으면 DmsParseError', () => {
    expect(() => parseDmsMapping('{')).toThrow(new DmsParseError('JSON 형식이 아닙니다'));
    expect(() => parseDmsMapping('{"rule":[]}')).toThrow('rules 배열이 없습니다');
    expect(() => parseDmsMapping('[]')).toThrow('rules 배열이 없습니다');
    const many = JSON.stringify({ rules: Array.from({ length: MAX_DMS_RULES + 1 }, (_, i) => sel(i, 't')) });
    expect(() => parseDmsMapping(many)).toThrow('룰은 최대 20,000개까지 올릴 수 있습니다 (현재 20,001개)');
  });

  // 판정 7: Rust core 의 JSON 파서(serde_json)는 짝 없는 서로게이트 이스케이프를 받지 않는다. TS 도 같은 오류로 거부한다
  it('짝 없는 서로게이트 이스케이프(키·값)는 JSON 형식 오류이고, 짝을 이룬 이스케이프는 받는다', () => {
    for (const text of ['{"rules":[{"rule-id":"\\ud800"}]}', '{"rules":[{"\\udc00":1}]}', '{"rules":["\\ude00\\ud83d"]}']) {
      expect(() => parseDmsMapping(text)).toThrow(new DmsParseError('JSON 형식이 아닙니다'));
    }
    expect(parseDmsMapping('{"rules":[{"rule-id":"\\ud83d\\ude00"}]}').warnings[0].ruleId).toBe('😀');
  });

  it('BOM 을 무시하고, 숫자 rule-id 도 받는다', () => {
    const { mapping } = parseDmsMapping(`\uFEFF${JSON.stringify({ rules: [{ ...tableRename(1, 'a', 'b'), 'rule-id': 7 }] })}`);
    expect(mapping.tables).toEqual([{ ruleId: '7', from: 'a', to: 'b' }]);
  });

  it('같은 대상의 rename 이 겹치면 AWS DMS 처럼 rule-id 가 낮은 쪽을 쓰고 경고 (대소문자 무시)', () => {
    const { mapping, warnings } = parse([tableRename(9, 'tb_a', 'new_a'), tableRename(3, 'TB_A', 'old_a')]);
    expect(mapping.tables).toEqual([{ ruleId: '3', from: 'TB_A', to: 'old_a' }]);
    expect(warnings).toEqual([{ ruleId: '9', code: 'duplicate', message: '같은 대상의 룰이 겹쳐 rule-id 가 낮은 rule 3 만 적용합니다' }]);
  });

  it('transformation 의 와일드카드, 필수 값 누락, 다른 스키마는 경고', () => {
    const { mapping, warnings } = parse([
      tableRename(1, 'tb_%', 'x'),
      tableRename(2, 'tb_a', ''),
      { 'rule-id': '3', 'rule-type': 'transformation' },
      rule(4, { 'rule-type': 'transformation', 'rule-target': 'table', 'object-locator': { 'schema-name': 'other', 'table-name': 't' }, 'rule-action': 'rename', value: 'u' }),
      rule(5, { 'rule-type': 'table-settings', 'object-locator': { 'schema-name': 'legacy', 'table-name': 't' }, 'rule-action': 'parallel-load' }),
    ]);
    expect(mapping.tables).toEqual([]);
    expect(warnings.map((w) => [w.ruleId, w.code])).toEqual([
      ['3', 'invalid'], ['1', 'unsupported'], ['2', 'invalid'], ['4', 'invalid'], ['5', 'unsupported'],
    ]);
  });
});

describe('selection', () => {
  it('% 는 LIKE 처럼 아무 문자열, _ 는 글자 그대로, 대소문자 무시', () => {
    expect(likeMatch('tb_%', 'TB_PRM')).toBe(true);
    expect(likeMatch('tb_prm', 'tbxprm')).toBe(false);
    expect(likeMatch('%', 'anything')).toBe(true);
  });

  it('룰이 없으면 전부 대상, exclude 가 include 보다 우선', () => {
    expect(compileSelection(parse([]).mapping)('any')).toBe(true);
    const { mapping } = parse([sel(1, 'tb_%'), sel(2, 'tb_tmp%', 'exclude')]);
    expect(['tb_prm', 'tb_tmp_bak', 'audit'].map((t) => compileSelection(mapping)(t))).toEqual([true, false, false]);
  });

  it('exclude 만 있으면 나머지는 전부 대상', () => {
    const { mapping } = parse([sel(1, 'tb_tmp%', 'exclude')]);
    expect(['tb_prm', 'TB_TMP_BAK'].map((t) => compileSelection(mapping)(t))).toEqual([true, false]);
  });

  it('table-name 이 없는 selection 은 % 로 본다', () => {
    const { mapping } = parse([rule(1, { 'rule-type': 'selection', 'object-locator': { 'schema-name': 'legacy' }, 'rule-action': 'include' })]);
    expect(mapping.selection.include).toEqual(['%']);
    expect(compileSelection(mapping)('x')).toBe(true);
  });

  it('% 가 많은 패턴도 긴 이름에서 바로 끝난다', () => {
    const pattern = Array.from({ length: 60 }, () => 'a').join('%') + '%b';
    expect(likeMatch(pattern, 'a'.repeat(5000))).toBe(false);
    expect(likeMatch('a%%%b', 'aXb')).toBe(true);
  });

  it('너무 긴 패턴의 룰은 invalid 경고로 무시한다', () => {
    const { mapping, warnings } = parse([sel(1, 'a'.repeat(257))]);
    expect(mapping.selection.include).toEqual([]);
    expect(warnings.map((w) => [w.ruleId, w.code])).toEqual([['1', 'invalid']]);
  });
});

describe('parseDmsMapping: 중복', () => {
  const col = (id: number, name: string, value: string) =>
    rule(id, { 'rule-type': 'transformation', 'rule-target': 'column', 'object-locator': { 'schema-name': 'legacy', 'table-name': 't', 'column-name': name }, 'rule-action': 'rename', value });
  const rm = (id: number, name: string) =>
    rule(id, { 'rule-type': 'transformation', 'rule-target': 'column', 'object-locator': { 'schema-name': 'legacy', 'table-name': 't', 'column-name': name }, 'rule-action': 'remove-column' });
  const schema = (id: number, value: string) =>
    rule(id, { 'rule-type': 'transformation', 'rule-target': 'schema', 'object-locator': { 'schema-name': 'legacy' }, 'rule-action': 'rename', value });
  const dup = (loser: string, winner: string) => [{ ruleId: loser, code: 'duplicate', message: `같은 대상의 룰이 겹쳐 rule-id 가 낮은 rule ${winner} 만 적용합니다` }];

  it('column rename', () => {
    const { mapping, warnings } = parse([col(2, 'A', 'x'), col(8, 'a', 'y')]);
    expect(mapping.columns).toEqual([{ ruleId: '2', table: 't', from: 'A', to: 'x' }]);
    expect(warnings).toEqual(dup('8', '2'));
  });

  it('remove-column', () => {
    const { mapping, warnings } = parse([rm(5, 'c'), rm(4, 'C')]);
    expect(mapping.removedColumns).toEqual([{ ruleId: '4', table: 't', column: 'C' }]);
    expect(warnings).toEqual(dup('5', '4'));
  });

  it('같은 컬럼의 rename 과 remove-column 은 action 을 가로질러 rule-id 가 낮은 쪽 하나만 (7회차 3)', () => {
    const renameWins = parse([col(2, 'c', 'x'), rm(9, 'C')]);
    expect(renameWins.mapping.columns).toEqual([{ ruleId: '2', table: 't', from: 'c', to: 'x' }]);
    expect(renameWins.mapping.removedColumns).toEqual([]);
    expect(renameWins.warnings).toEqual(dup('9', '2'));

    const removeWins = parse([col(9, 'c', 'x'), rm(2, 'C')]);
    expect(removeWins.mapping.columns).toEqual([]);
    expect(removeWins.mapping.removedColumns).toEqual([{ ruleId: '2', table: 't', column: 'C' }]);
    expect(removeWins.warnings).toEqual(dup('9', '2'));
  });

  it('schema rename', () => {
    const { mapping, warnings } = parse([schema(1, 'old'), schema(2, 'new')]);
    expect(mapping.toSchema).toBe('old');
    expect(warnings).toEqual(dup('2', '1'));
  });
});

describe('parseDmsMapping: fromSchema 지정 (다중 스키마)', () => {
  const inSchema = (id: number, schema: string, table: string, value: string) =>
    rule(id, { 'rule-type': 'transformation', 'rule-target': 'table', 'object-locator': { 'schema-name': schema, 'table-name': table }, 'rule-action': 'rename', value });
  const text = JSON.stringify({ rules: [inSchema(1, 'other', 'o1', 'p1'), inSchema(2, 'Legacy', 't1', 'u1'), inSchema(3, 'legacy', 't2', 'u2')] });

  it('지정한 스키마의 룰만 쓴다 (대소문자 무시, 앞에 다른 스키마 룰이 있어도)', () => {
    const { mapping, warnings } = parseDmsMapping(text, { fromSchema: 'LEGACY' });
    expect(mapping.tables.map((t) => t.from)).toEqual(['t1', 't2']);
    expect(mapping.fromSchema).toBe('Legacy');
    expect(warnings.map((w) => [w.ruleId, w.code])).toEqual([['1', 'invalid']]);
  });

  it('지정하지 않으면 기존처럼 첫 non-wildcard 스키마를 쓴다', () => {
    expect(parseDmsMapping(text).mapping.tables.map((t) => t.from)).toEqual(['o1']);
  });

  it('지정 스키마의 룰이 없고 파일에 여러 스키마가 있으면 DmsParseError', () => {
    expect(() => parseDmsMapping(text, { fromSchema: 'nope' })).toThrow(new DmsParseError("매핑에 'nope' 스키마 룰이 없습니다"));
    expect(() => parseDmsMapping(JSON.stringify({ rules: [] }), { fromSchema: 'legacy' })).toThrow(DmsParseError);
  });

  // 판정 5: 64 단위 자르기가 대리 쌍을 가르면 남은 반쪽은 U+FFFD 다 (Rust 문자열은 외짝 서로게이트를 담지 못한다)
  it('문구에 넣는 스키마 이름을 64 단위로 자를 때 대리 쌍을 가르면 U+FFFD 를 남긴다', () => {
    const a63 = 'a'.repeat(63);
    expect(() => parseDmsMapping(text, { fromSchema: `${a63}😀` })).toThrow(new DmsParseError(`매핑에 '${a63}\ufffd…' 스키마 룰이 없습니다`));
  });

  it('파일의 스키마가 하나뿐이면 이름이 달라도 그 스키마로 본다 (Schema 이름을 바꿔 올리는 경우)', () => {
    const one = JSON.stringify({ rules: [inSchema(1, 'astore', 't1', 'u1')] });
    const { mapping } = parseDmsMapping(one, { fromSchema: 'legacy' });
    expect([mapping.fromSchema, mapping.tables.length]).toEqual(['astore', 1]);
  });
});

describe('parseDmsMapping: 길이 상한 (DoS 방지)', () => {
  const huge = 'x'.repeat(1_000_000);

  it('거대한 schema-name 룰은 fromSchema 후보가 되지 않고 invalid 로 버린다', () => {
    const rules = [rule(1, { 'rule-type': 'selection', 'object-locator': { 'schema-name': huge, 'table-name': 't' }, 'rule-action': 'include' }),
      ...Array.from({ length: 2000 }, (_, i) => sel(i + 2, `t${i}`))];
    const started = Date.now();
    const { mapping, warnings } = parse(rules);
    expect(Date.now() - started).toBeLessThan(1000);
    expect(mapping.fromSchema).toBe('legacy');
    expect(mapping.selection.include).toHaveLength(2000);
    expect(warnings.map((w) => [w.ruleId, w.code])).toEqual([['1', 'invalid']]);
  });

  it('value·column·rule-id·rule-type 도 길이를 검사하고, 경고 메시지는 짧게 자른다', () => {
    const { mapping, warnings } = parse([
      tableRename(1, 't', huge),
      rule(2, { 'rule-type': 'transformation', 'rule-target': 'column', 'object-locator': { 'schema-name': 'legacy', 'table-name': 't', 'column-name': huge }, 'rule-action': 'rename', value: 'c' }),
      { ...tableRename(3, 't', 'u'), 'rule-id': huge },
      rule(4, { 'rule-type': huge, 'object-locator': { 'schema-name': 'legacy' }, 'rule-action': 'x' }),
    ]);
    expect(mapping.tables).toEqual([]);
    expect(mapping.columns).toEqual([]);
    expect(warnings).toHaveLength(4);
    for (const w of warnings) expect(w.ruleId.length + w.message.length).toBeLessThan(200);
  });
});
