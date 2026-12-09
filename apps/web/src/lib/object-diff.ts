import { printRoutine, printTable, routineNameKey, printView, type Op, type Routine, type RoutineDiff, type SchemaDiff, type SchemaModel, type Table, type TableDiff, type View, type ViewDiff } from '@tdm/core';
import type { ObjectKind } from '../hooks/useSchemaContext';

export type DiffObject = Table | View | Routine;
// MySQL diff 카드가 다루는 종류 (PG 종류의 카드는 PG diff 화면에서 따로 다룬다)
export type CardKind = DiffObject['kind'];

export interface ObjectEntry {
  key: string;
  kind: CardKind;
  name: string;
  oldName?: string;
  op: Op | 'same';
  baseText: string;
  targetText: string;
  table?: TableDiff;
  view?: ViewDiff;
  routine?: RoutineDiff;
  from?: DiffObject;
  to?: DiffObject;
}

const isCardKind = (kind: ObjectKind): kind is CardKind => kind === 'table' || kind === 'view' || kind === 'function' || kind === 'procedure';

export const isRoutineKind = (kind: ObjectKind): kind is Routine['kind'] => kind === 'function' || kind === 'procedure';

const print = (obj?: DiffObject) => {
  if (!obj) return '';
  if (obj.kind === 'table') return printTable(obj);
  return obj.kind === 'view' ? printView(obj) : printRoutine(obj);
};

export const objectAnchor = (kind: ObjectKind, name: string) => `obj-${kind}-${encodeURIComponent(name)}`;

const fromTable = (d: TableDiff): ObjectEntry => ({
  key: `table:${d.name}`, kind: 'table', name: d.name, oldName: d.oldName, op: d.op,
  baseText: print(d.from), targetText: print(d.to), table: d, from: d.from, to: d.to,
});

const fromView = (d: ViewDiff): ObjectEntry => ({
  key: `view:${d.name}`, kind: 'view', name: d.name, op: d.op,
  baseText: print(d.from), targetText: print(d.to), view: d, from: d.from, to: d.to,
});

const fromRoutine = (d: RoutineDiff): ObjectEntry => ({
  key: `${d.kind}:${d.name}`, kind: d.kind, name: d.name, op: d.op,
  baseText: print(d.from), targetText: print(d.to), routine: d, from: d.from, to: d.to,
});

// MySQL 루틴 이름은 대소문자를 구분하지 않는다
const sameRoutineName = (a: string, b: string) => routineNameKey(a) === routineNameKey(b);

// 변경 객체 목록 (core diff 순서: 테이블 → 뷰 → 루틴). 옛 응답에 routines 가 없으면 빈 목록
export function changedObjects(diff: SchemaDiff): ObjectEntry[] {
  return [...diff.tables.map(fromTable), ...diff.views.map(fromView), ...(diff.routines ?? []).map(fromRoutine)];
}

// 변경 객체 수 (테이블·뷰·루틴). 요약 탭 배지와 사이드바 [변경] 이 같은 값을 쓴다
export const changeCount = (diff: SchemaDiff): number => diff.tables.length + diff.views.length + (diff.routines ?? []).length;

// isPg: PG 이름은 대소문자를 구분하므로 루틴도 정확히 일치할 때만 같은 객체다
export function opOf(diff: SchemaDiff, kind: ObjectKind, name: string, isPg = false): Op | undefined {
  if (isRoutineKind(kind)) return (diff.routines ?? []).find((d) => d.kind === kind && (isPg ? d.name === name : sameRoutineName(d.name, name)))?.op;
  // PG 전용 종류의 diff 는 PG diff 화면(별도 작업)에서 채운다
  if (!isCardKind(kind)) return undefined;
  const list = kind === 'table' ? diff.tables : diff.views;
  return list.find((d) => d.name === name || (kind === 'table' && (d as TableDiff).oldName === name && d.op === 'rename'))?.op;
}

// 모델에서 한 종류의 객체 목록
export function objectsOf(model: SchemaModel, kind: ObjectKind): DiffObject[] {
  if (kind === 'table') return model.tables;
  if (kind === 'view' || kind === 'materialized_view') return model.views.filter((v) => (v.kind as string) === kind);
  if (kind === 'function' || kind === 'procedure') return (model.routines ?? []).filter((r) => r.kind === kind);
  // PG 전용 종류: 모델의 sequences·types·extensions (diff 화면은 11회차)
  const pg = model as unknown as Record<string, DiffObject[] | undefined>;
  return pg[`${kind}s`] ?? [];
}

// 변경 없는 객체 (TARGET 에 있고 변경 목록에 없는 것, 테이블 → 뷰 → 루틴). 리포트의 "전체" 범위가 쓴다
export function unchangedObjects(base: SchemaModel, target: SchemaModel, diff: SchemaDiff): ObjectEntry[] {
  const keyOf = (kind: ObjectKind, name: string) => `${kind}:${isRoutineKind(kind) ? routineNameKey(name) : name}`;
  const changed = new Set(changedObjects(diff).map((e) => keyOf(e.kind, e.name)));
  const baseByKey = new Map<string, DiffObject>([...base.tables, ...base.views, ...(base.routines ?? [])].map((o) => [keyOf(o.kind, o.name), o]));
  return [...target.tables, ...target.views, ...(target.routines ?? [])]
    .filter((o) => !changed.has(keyOf(o.kind, o.name)))
    .map((to) => {
      const from = baseByKey.get(keyOf(to.kind, to.name)) ?? to;
      return { key: `${to.kind}:${to.name}`, kind: to.kind, name: to.name, op: 'same', baseText: print(from), targetText: print(to), from, to };
    });
}

// 변경 여부와 관계없이 한 객체를 보여 줄 때 (트리에서 변경 없는 객체를 선택한 경우)
export function objectEntry(kind: ObjectKind, name: string, base: SchemaModel, target: SchemaModel, diff: SchemaDiff): ObjectEntry | undefined {
  if (!isCardKind(kind)) return undefined; // PG 종류는 PG diff 화면(별도 작업)이 다룬다
  const isPg = (target as { dialect?: string }).dialect === 'postgresql';
  const matches = (n: string) => (isRoutineKind(kind) && !isPg ? sameRoutineName(n, name) : n === name);
  const changed = changedObjects(diff).find((e) => e.kind === kind && matches(e.name));
  if (changed) return changed;
  const pick = (m: SchemaModel) => objectsOf(m, kind).find((o) => matches(o.name));
  const from = pick(base);
  const to = pick(target);
  if (!from && !to) return undefined;
  return { key: `${kind}:${name}`, kind, name, op: 'same', baseText: print(from), targetText: print(to ?? from), from, to: to ?? from };
}
