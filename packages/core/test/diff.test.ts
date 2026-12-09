import { describe, expect, it } from 'vitest';
import { diffSchemas, parseSqlDump, type RenameMapping, type Table, type View } from '../src';
import { sample, scenario } from './helpers';

const run = (name: string, withRenames = false) => {
  const s = scenario(name);
  return diffSchemas(s.base, s.target, withRenames ? s.renames : []);
};

describe('diffSchemas', () => {
  it('같은 실데이터끼리는 변경이 없다', () => {
    const m = parseSqlDump(sample('sql')).model;
    expect(diffSchemas(m, m)).toEqual({ tables: [], views: [], renameCandidates: [], ignoredRenames: [], partial: false, routines: [], routinesUnknown: false, objectNames: [...m.tables, ...m.views].map((o) => o.name), manualTables: [], schemaNames: [m.name],
      targetEvidence: { level: 'unknown', reason: expect.stringContaining('0.1.15'), objects: [] } });
  });

  it('columns: 컬럼·인덱스·옵션 변경, AUTO_INCREMENT는 무시', () => {
    const [t] = run('columns').tables;
    expect(t.op).toBe('modify');
    expect(t.columns.map((c) => [c.op, c.name, c.fields])).toEqual([
      ['modify', 'status', ['type', 'comment']],
      ['drop', 'memo', []],
      ['add', 'discount_amt', []],
    ]);
    expect(t.moved).toEqual([]);
    expect(t.indexes.map((i) => [i.op, i.name])).toEqual([['drop', 'ix_user'], ['add', 'ix_orders_user_created']]);
    expect(t.options).toEqual([{ key: 'COMMENT', from: "'주문'", to: "'주문 정보'" }]);
  });

  it('tables: 테이블 추가·삭제와 FK 추가', () => {
    const d = run('tables');
    expect(d.tables.map((t) => [t.op, t.name])).toEqual([['drop', 'legacy_log'], ['modify', 'posts'], ['add', 'coupon']]);
    const posts = d.tables[1];
    expect(posts.indexes.map((i) => [i.op, i.name])).toEqual([['add', 'fk_posts_user']]);
    expect(posts.foreignKeys.map((f) => [f.op, f.name])).toEqual([['add', 'fk_posts_user']]);
    expect(d.renameCandidates).toEqual([]);
  });

  it('rename-table: 후보를 제시하고, 매핑하면 rename 하나로 합친다', () => {
    const plain = run('rename-table');
    expect(plain.tables.map((t) => [t.op, t.name])).toEqual([['drop', 'members'], ['add', 'member']]);
    expect(plain.renameCandidates).toEqual([{ kind: 'table', from: 'members', to: 'member' }]);
    const mapped = run('rename-table', true);
    expect(mapped.tables.map((t) => [t.op, t.name, t.oldName])).toEqual([['rename', 'member', 'members']]);
  });

  it('rename-column: 컬럼·인덱스 후보와 매핑', () => {
    const plain = run('rename-column');
    expect(plain.renameCandidates).toEqual([
      { kind: 'column', table: 'member', from: 'nick', to: 'nickname' },
      { kind: 'index', table: 'member', from: 'ix_old', to: 'ix_email' },
    ]);
    const [t] = run('rename-column', true).tables;
    expect(t.columns.map((c) => [c.op, c.name, c.oldName, c.fields])).toEqual([['rename', 'nickname', 'nick', []]]);
    expect(t.indexes.map((i) => [i.op, i.name, i.oldName])).toEqual([['rename', 'ix_email', 'ix_old']]);
  });

  it('partitions: 파티션 구성 변경', () => {
    const [t] = run('partitions').tables;
    expect(t.partition?.from?.partitions.map((p) => p.name)).toEqual(['p202510', 'p202511', 'pmax']);
    expect(t.partition?.to?.partitions.map((p) => p.name)).toEqual(['p202511', 'p202512', 'pmax']);
  });

  it('order-view: 컬럼 위치 변경과 뷰 본문 변경', () => {
    const d = run('order-view');
    expect(d.tables[0].moved).toEqual(['b']);
    expect(d.tables[0].columns).toEqual([]);
    expect(d.views.map((v) => [v.op, v.name, v.fields])).toEqual([['modify', 'v_a', ['body']]]);
  });

  it('mysql8: 인덱스 가시성, CHECK, 옵션 추가', () => {
    const [t] = run('mysql8').tables;
    expect(t.indexes.map((i) => [i.op, i.name, i.fields])).toEqual([['modify', 'ix_b', ['invisible']]]);
    expect(t.checks.map((c) => [c.op, c.name, c.fields])).toEqual([['modify', 'chk_a', ['expr']]]);
    expect(t.options).toEqual([{ key: 'ROW_FORMAT', to: 'DYNAMIC' }]);
  });
});

// 테이블 하나: 덤프로 읽는다. 한 테이블 비교(diffTable)·LCS 의 직접 시험은 Rust 로 옮겼다 (crates/tdm-core/src/diff/tests.rs)
const tbl = (body: string, tail = ''): Table =>
  parseSqlDump(`CREATE TABLE \`t\` (\n${body}\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4${tail};`).model.tables[0];
const model = (tables: Table[], views: View[] = []) => ({ name: 's', tables, views, routines: [] });

describe('ignoredRenames', () => {
  const a = tbl('  `a` int NOT NULL,\n  `b` int NOT NULL');
  const b = tbl('  `x` int NOT NULL,\n  `b` int NOT NULL');
  const col = (from: string, to: string, table = 't') => ({ kind: 'column' as const, table, from, to });
  const reasons = (renames: RenameMapping[]) =>
    diffSchemas(model([a]), model([b]), renames).ignoredRenames.map((r) => [r.mapping.from, r.mapping.to, r.reason]);

  it('적용된 매핑은 없고, 거부된 매핑은 이유와 함께 돌려준다', () => {
    expect(reasons([col('a', 'x')])).toEqual([]);
    expect(reasons([col('a', 'y')])).toEqual([['a', 'y', '대상 없음']]);
    expect(reasons([col('z', 'x')])).toEqual([['z', 'x', '원본 없음']]);
    expect(reasons([col('a', 'b')])).toEqual([['a', 'b', '이름 충돌']]);
    expect(reasons([col('a', 'x', 'nope')])).toEqual([['a', 'x', '테이블 없음']]);
  });

  // 17회차 2: 서로 다른 원본이 같은 목적지로 가거나(다대일) 한 원본이 여러 목적지로 가는(일대다) 매핑은 어느 것도 적용하지 않는다.
  // 하나만 고르면 다른 원본이 소리 없이 DROP 된다 (DMS 에서도 두 원본의 데이터가 한 대상에 합쳐지는 충돌이다)
  it('같은 목적지로 가는 서로 다른 원본 컬럼 매핑은 매핑 충돌 — 어느 것도 적용하지 않는다 (대소문자 무시)', () => {
    const two = tbl('  `a` int NOT NULL,\n  `c` int NOT NULL');
    const d = diffSchemas(model([two]), model([tbl('  `x` int NOT NULL')]), [col('a', 'x'), col('c', 'X')]);
    expect(d.tables[0].columns.map((c) => [c.op, c.name])).toEqual([['drop', 'a'], ['drop', 'c'], ['add', 'x']]);
    expect(d.ignoredRenames.map((r) => [r.mapping.from, r.reason])).toEqual([['a', '매핑 충돌'], ['c', '매핑 충돌']]);
  });

  it('테이블 매핑: 다대일·일대다 모두 매핑 충돌, 똑같은 매핑의 반복은 충돌이 아니다', () => {
    const t = (name: string) => ({ ...a, name });
    const d = diffSchemas(model([t('p'), t('q')]), model([t('r')]), [
      { kind: 'table', from: 'p', to: 'r' }, { kind: 'table', from: 'q', to: 'r' }, { kind: 'table', from: 'p', to: 's' },
    ]);
    expect(d.tables.map((x) => [x.op, x.name])).toEqual([['drop', 'p'], ['drop', 'q'], ['add', 'r']]);
    expect(d.ignoredRenames.map((r) => [r.mapping.from, r.mapping.to, r.reason])).toEqual([['p', 'r', '매핑 충돌'], ['q', 'r', '매핑 충돌'], ['p', 's', '매핑 충돌']]);
    const same = diffSchemas(model([t('p')]), model([t('r')]), [{ kind: 'table', from: 'p', to: 'r' }, { kind: 'table', from: 'p', to: 'r' }]);
    expect(same.tables.map((x) => [x.op, x.name])).toEqual([['rename', 'r']]);
    expect(same.ignoredRenames).toEqual([]);
  });

  it('범위(테이블)가 다르면 같은 이름으로 가도 충돌이 아니다', () => {
    const u = { ...b, name: 'u' };
    const d = diffSchemas(model([a, { ...a, name: 'u' }]), model([b, u]), [col('a', 'x'), col('a', 'x', 'u')]);
    expect(d.ignoredRenames).toEqual([]);
  });
});

describe('diffSchemas 건너뛰기와 동등성', () => {
  it('파싱 실패 테이블: rawDdl이 다르면 unparsed', () => {
    const bad = (raw: string): Table => ({ ...tbl('  `a` int'), parseError: 'x', rawDdl: raw });
    const d = diffSchemas(model([bad('A')]), model([bad('B')])).tables[0];
    expect([d.op, d.unparsed]).toEqual(['modify', true]);
    expect(diffSchemas(model([bad('A')]), model([bad('A')])).tables).toEqual([]);
  });

  it('파싱 실패 테이블은 테이블 rename 후보에서 뺀다', () => {
    const bad = (name: string): Table => ({ ...tbl('  `a` int'), name, columns: [], parseError: 'x', rawDdl: name });
    expect(diffSchemas(model([bad('a1')]), model([bad('a2')])).renameCandidates).toEqual([]);
  });

  it('뷰 추가와 삭제', () => {
    const v = (name: string): View => ({ kind: 'view', name, body: 'select 1', fidelity: 'full' });
    const d = diffSchemas(model([], [v('old')]), model([], [v('new')]));
    expect(d.views.map((x) => [x.op, x.name])).toEqual([['drop', 'old'], ['add', 'new']]);
  });
});

describe('컬럼 문자셋 표기 차이', () => {
  it('COLLATE 만 쓴 컬럼과 CHARACTER SET + COLLATE 를 쓴 같은 컬럼은 차이가 없다 (SHOW CREATE 표기 차이)', () => {
    const a = parseSqlDump('CREATE TABLE `t` (\n  `c` varchar(20) COLLATE utf8mb4_general_ci DEFAULT NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_general_ci;').model;
    const b = parseSqlDump('CREATE TABLE `t` (\n  `c` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci DEFAULT NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_general_ci;').model;
    expect(diffSchemas(a, b).tables).toEqual([]);
    expect(diffSchemas(b, a).tables).toEqual([]);
  });

  it('문자셋이 실제로 다르면 여전히 차이로 본다', () => {
    const a = parseSqlDump('CREATE TABLE `t` (\n  `c` varchar(20) COLLATE latin1_swedish_ci DEFAULT NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;').model;
    const b = parseSqlDump('CREATE TABLE `t` (\n  `c` varchar(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci DEFAULT NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;').model;
    expect(diffSchemas(a, b).tables.map((t) => t.columns.map((c) => c.name))).toEqual([['c']]);
  });
});

describe('rename 된 테이블의 자동 FK 이름', () => {
  const child = (name: string, fk: string) => `CREATE TABLE \`${name}\` (\n  \`id\` int NOT NULL,\n  \`pid\` int NOT NULL,\n  PRIMARY KEY (\`id\`),\n  KEY \`pid\` (\`pid\`),\n  CONSTRAINT \`${fk}\` FOREIGN KEY (\`pid\`) REFERENCES \`p\` (\`id\`)\n) ENGINE=InnoDB;`;
  const P = 'CREATE TABLE `p` (\n  `id` int NOT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB;';

  it('연쇄 rename(log→log_old, log_new→log)도 <옛>_ibfk_N 을 <새>_ibfk_N 으로 보고 FK 변경이 없다', () => {
    const base = parseSqlDump([P, child('log', 'log_ibfk_1'), child('log_new', 'log_new_ibfk_1')].join('\n')).model;
    const target = parseSqlDump([P, child('log_old', 'log_old_ibfk_1'), child('log', 'log_ibfk_1')].join('\n')).model;
    const renames: RenameMapping[] = [{ kind: 'table', from: 'log', to: 'log_old' }, { kind: 'table', from: 'log_new', to: 'log' }];
    const d = diffSchemas(base, target, renames);
    expect(d.tables.map((t) => [t.op, t.oldName, t.name, t.foreignKeys.length])).toEqual([['rename', 'log', 'log_old', 0], ['rename', 'log_new', 'log', 0]]);
  });

  it('자동 이름 형태가 아닌 FK 이름은 그대로 비교한다', () => {
    const base = parseSqlDump([P, child('c', 'c_ibfk_x')].join('\n')).model;
    const target = parseSqlDump([P, child('c2', 'c2_ibfk_x')].join('\n')).model;
    const [t] = diffSchemas(base, target, [{ kind: 'table', from: 'c', to: 'c2' }]).tables;
    expect(t.foreignKeys.map((f) => [f.op, f.name])).toEqual([['drop', 'c_ibfk_x'], ['add', 'c2_ibfk_x']]);
  });
});
