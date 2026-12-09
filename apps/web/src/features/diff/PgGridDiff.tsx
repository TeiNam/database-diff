import type { Change, PgColumn, PgConstraint, PgIndex, PgPartition, PgTable, PgTableDiff } from '@tdm/core';
import { alignByKey } from '../../lib/align';
import type { ObjectEntry } from '../../lib/object-diff';
import s from './GridDiff.module.css';
import { GridTable, rowStatus, type GridRow } from './GridDiff';

interface Section<T> {
  title: string;
  headers: string[];
  pick: (t: PgTable) => T[];
  key: (x: T) => string;
  cells: (x: T) => string[];
  changes: (d: PgTableDiff) => Change<T>[];
}

const identity = (c: PgColumn) => (c.identity ? `${c.identity.always ? 'ALWAYS' : 'BY DEFAULT'}${c.identity.options ? ` (${c.identity.options})` : ''}` : '');
const generated = (c: PgColumn) => (c.generated ? `(${c.generated.expr}) ${c.generated.stored ? 'STORED' : 'VIRTUAL'}` : '');

const COLUMNS: Section<PgColumn> = {
  title: 'Columns', headers: ['Name', 'Type', 'Not null', 'Default', 'Identity', 'Generated', 'Collation', 'Comment'],
  pick: (t) => t.columns, key: (c) => c.name, changes: (d) => d.columns,
  cells: (c) => [c.name, c.type, c.notNull ? 'NOT NULL' : '', c.default ?? '', identity(c), generated(c), c.collation ?? '', c.comment ?? ''],
};
const CONSTRAINTS: Section<PgConstraint> = {
  title: 'Constraints', headers: ['Name', 'Kind', 'Definition'],
  pick: (t) => t.constraints, key: (c) => c.name, changes: (d) => d.constraints, cells: (c) => [c.name, c.kind, c.def],
};
const INDEXES: Section<PgIndex> = {
  title: 'Indexes', headers: ['Name', 'Definition'],
  pick: (t) => t.indexes, key: (i) => i.name, changes: (d) => d.indexes, cells: (i) => [i.name, i.def],
};
const PARTITIONS: Section<PgPartition> = {
  title: 'Partitions', headers: ['Name', 'Bound'],
  pick: (t) => t.partitions, key: (p) => p.name, changes: (d) => d.partitions, cells: (p) => [p.name, p.bound],
};

function sectionRows<T>(sec: Section<T>, from: PgTable | undefined, to: PgTable | undefined, diff: PgTableDiff | undefined): GridRow[] {
  const renamed = new Map((diff ? sec.changes(diff) : []).filter((c) => c.op === 'rename').map((c) => [c.name, c.oldName!]));
  const flagged = new Set((diff ? sec.changes(diff) : []).filter((c) => c.op === 'modify' || c.op === 'rename').map((c) => c.name));
  return alignByKey(from ? sec.pick(from) : [], to ? sec.pick(to) : [], sec.key, renamed).map((r) => {
    const a = r.base === undefined ? undefined : sec.cells(r.base);
    const b = r.target === undefined ? undefined : sec.cells(r.target);
    return { a, b, moved: false, status: rowStatus(a, b, r.target !== undefined && flagged.has(sec.key(r.target))) };
  });
}

// PG 테이블 표 보기: 컬럼·제약·인덱스·하위 파티션 (루틴·시퀀스·타입·확장은 SQL 보기만)
export function PgGridDiff({ entry }: { entry: ObjectEntry }) {
  const { from, to, table } = entry.pg ?? {};
  const sections = [COLUMNS, CONSTRAINTS, INDEXES, PARTITIONS] as Section<unknown>[];
  return (
    <div className={s.wrap}>
      {sections.map((sec) => {
        const rows = sectionRows(sec, from, to, table);
        if (rows.length === 0) return null;
        return (
          <section key={sec.title} className={s.section}>
            <h4 className={s.title}>{sec.title}</h4>
            <GridTable title={sec.title} headers={sec.headers} rows={rows} />
          </section>
        );
      })}
    </div>
  );
}
