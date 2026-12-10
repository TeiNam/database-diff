// 실증: 실제 PostgreSQL 13·17·18 에서 v1 ↔ v2 생성 DDL 을 실행하고, td-export 로 다시 내보내 TARGET 과 같은지 확인한다 (설계 §10)
import { describe, expect, it } from 'vitest';
import { pgDiffSchemas, pgGenerateDdl, pgParseDump, renderDdl, type PgSchemaDiff, type PgSchemaModel, type RenameMapping } from '../src';
import { exportSchemas, PG_TARGETS, psql, sample, script } from './pg-it';

// 이 순서로 실행한다: sales 의 뷰가 public.customers 를 읽는다
const SCHEMAS = ['public', 'sales'];
const FORWARD: RenameMapping[] = [{ kind: 'table', from: 'wishlists', to: 'favorites' }, { kind: 'column', table: 'customers', from: 'full_name', to: 'display_name' }];
const REVERSE: RenameMapping[] = FORWARD.map((r) => ({ ...r, from: r.to, to: r.from }));

// TARGET 은 끝 표시를 붙여 complete 로 읽는다 — 없어진 객체의 DROP 까지 실행 문장이 되어 함께 확인된다
const TRAILER = '/* PostgreSQL database dump complete */';
function parse(text: string): PgSchemaModel {
  const { model, warnings } = pgParseDump(text);
  expect(warnings).toEqual([]);
  return model;
}
function completeTarget(text: string): PgSchemaModel {
  const model = parse(`${text}${text.endsWith('\n') ? '' : '\n'}${TRAILER}\n`);
  expect(model.evidence?.level).toBe('complete');
  return model;
}

// 남은 차이를 종류별로 읽기 쉽게 줄인다: `op name (바뀐 속성)`, 테이블은 바뀐 컬럼·제약·인덱스·파티션까지
const brief = (c: { op: string; name: string; fields: string[] }) => `${c.op} ${c.name}${c.fields.length ? ` (${c.fields.join(', ')})` : ''}`;
const changes = (d: PgSchemaDiff) => ({
  tables: d.tables.map((t) => ({ table: brief(t), columns: t.columns.map(brief), constraints: t.constraints.map(brief), indexes: t.indexes.map(brief), partitions: t.partitions.map(brief) })),
  views: d.views.map(brief), routines: d.routines.map(brief), sequences: d.sequences.map(brief), types: d.types.map(brief), extensions: d.extensions.map(brief),
});
const NONE = { tables: [], views: [], routines: [], sequences: [], types: [], extensions: [] };

describe.skipIf(process.env.PG_IT !== '1').each(PG_TARGETS)('$name', ({ major, port, container }) => {
  // DB 를 새로 만들고 testdata/pg/scripts 의 스크립트를 차례로 실행한다
  const freshDb = (db: string, scripts: string[]) => {
    psql(container, 'postgres', `DROP DATABASE IF EXISTS ${db};\nCREATE DATABASE ${db};\n`);
    for (const name of scripts) psql(container, db, script(name));
  };

  // from 판 샘플에서 to 판 샘플로 가는 DDL 을 스키마마다 실행하고, 다시 내보낸 모델과 to 판(TARGET)의 차이를 스키마별로 돌려준다.
  // 이름 바꾸기는 public 의 것이다 (wishlists·customers)
  const migrate = (db: string, from: 'v1' | 'v2', to: 'v1' | 'v2', renames: RenameMapping[]) => {
    const targets = new Map(SCHEMAS.map((schema) => [schema, completeTarget(sample(major, to, schema))]));
    for (const schema of SCHEMAS) {
      const diff = pgDiffSchemas(parse(sample(major, from, schema)), targets.get(schema)!, schema === 'public' ? renames : []);
      expect(diff.ignoredRenames).toEqual([]);
      // 수동 확인 문장은 `--` 주석으로 렌더되어 psql 이 건너뛴다
      psql(container, db, renderDdl(pgGenerateDdl(diff), false));
    }
    const dumped = exportSchemas(port, db);
    expect([...dumped.keys()].sort()).toEqual(SCHEMAS);
    return Object.fromEntries(SCHEMAS.map((schema) => {
      const { model, warnings } = dumped.get(schema)!;
      expect(warnings).toEqual([]);
      return [schema, changes(pgDiffSchemas(model, targets.get(schema)!))];
    }));
  };

  it('정방향 v1 → v2: 생성 DDL 을 실행하면 v2 와 같다', () => {
    freshDb('fwd', ['v1-setup.sql']);
    expect(migrate('fwd', 'v1', 'v2', FORWARD)).toEqual({ public: NONE, sales: NONE });
  });

  it('역방향 v2 → v1: enum 값 삭제(수동 확인)만 남는다', () => {
    freshDb('rev', ['v1-setup.sql', 'v2-migration.sql']);
    expect(migrate('rev', 'v2', 'v1', REVERSE)).toEqual({ public: NONE, sales: { ...NONE, types: ['modify order_status (labels)'] } });
  });
});
