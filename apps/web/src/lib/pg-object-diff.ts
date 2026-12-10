import { pgObjectKey, pgPrintModel, type Change, type Op, type PgSchemaDiff, type PgSchemaModel, type PgTable, type PgTableDiff, type SchemaDiff, type SchemaModel } from '@tdm/core';
import type { AnyDiffResponse, ObjectKind, PgDiffResponse } from '../api/types';
import type { ObjectEntry } from './object-diff';

type AnyModel = SchemaModel | PgSchemaModel;
type AnyDiff = SchemaDiff | PgSchemaDiff;
interface Named { kind: string; name: string }

export const isPgDiff = (diff: AnyDiff): diff is PgSchemaDiff => 'dialect' in diff && diff.dialect === 'postgresql';
export const isPgResponse = (data: AnyDiffResponse): data is PgDiffResponse => isPgDiff(data.diff);

// 모델마다 한 번만 출력한다 (렌더마다 WASM 을 부르지 않는다)
const printCache = new WeakMap<PgSchemaModel, Record<string, string>>();
const printed = (model: PgSchemaModel) => {
  const hit = printCache.get(model);
  if (hit) return hit;
  const texts = pgPrintModel(model);
  printCache.set(model, texts);
  return texts;
};
const textOf = (model: PgSchemaModel, kind: string, name: string) => printed(model)[pgObjectKey(kind, name)] ?? '';

// 모델에서 한 종류의 객체 (뷰 목록은 뷰와 MV 가 섞여 있다)
export function pgObjectsOf(model: PgSchemaModel, kind: ObjectKind): Named[] {
  switch (kind) {
    case 'table': return model.tables;
    case 'view': case 'materialized_view': return model.views.filter((v) => v.kind === kind);
    case 'function': case 'procedure': return model.routines.filter((r) => r.kind === kind);
    case 'sequence': return model.sequences;
    case 'type': return model.types;
    case 'extension': return model.extensions;
  }
}

export const isPgModel = (model: AnyModel): model is PgSchemaModel => 'dialect' in model && model.dialect === 'postgresql';

// 종류별 변경 목록 (표시 순서: 테이블 → 뷰·MV → 루틴 → 시퀀스 → 타입 → 확장)
function changeLists(diff: PgSchemaDiff): { kind?: ObjectKind; list: (Change<Named & { kind: string }> | PgTableDiff)[] }[] {
  return [
    { kind: 'table', list: diff.tables },
    { list: diff.views as Change<Named>[] },
    { list: diff.routines as Change<Named>[] },
    { kind: 'sequence', list: diff.sequences as Change<Named>[] },
    { kind: 'type', list: diff.types as Change<Named>[] },
    { kind: 'extension', list: diff.extensions as Change<Named>[] },
  ];
}

const kindOfChange = (c: { from?: Named; to?: Named }, fallback?: ObjectKind) => (fallback ?? (c.to ?? c.from)?.kind) as ObjectKind;

export const pgChangeCount = (diff: PgSchemaDiff): number => changeLists(diff).reduce((n, l) => n + l.list.length, 0);

// 종류가 바뀐 객체(뷰↔MV, 함수↔프로시저)는 BASE 쪽 종류로도 찾는다
const fromKindOf = (c: { from?: Named }, fallback: ObjectKind) => (c.from?.kind ?? fallback) as ObjectKind;

// 그룹(종류 묶음)에 드는 변경 수. 목록 길이로 세므로 rename·종류 바뀜을 두 번 세지 않는다
export const pgGroupChangeCount = (diff: PgSchemaDiff, kinds: ObjectKind[]): number =>
  changeLists(diff).reduce((n, l) => n + l.list.filter((c) => kinds.includes(kindOfChange(c, l.kind))).length, 0);

export function pgOpOf(diff: PgSchemaDiff, kind: ObjectKind, name: string): Op | undefined {
  for (const l of changeLists(diff)) {
    const hit = l.list.find((c) => (kindOfChange(c, l.kind) === kind || fromKindOf(c, kindOfChange(c, l.kind)) === kind) && (c.name === name || (kind === 'table' && c.op === 'rename' && c.oldName === name)));
    if (hit) return hit.op;
  }
  return undefined;
}

function entryOf(kind: ObjectKind, name: string, op: Op | 'same', base: PgSchemaModel, target: PgSchemaModel, oldName?: string, baseKind: ObjectKind = kind): Omit<ObjectEntry, 'pg'> {
  return { key: `${kind}:${name}`, kind, name, oldName, op, baseText: textOf(base, baseKind, oldName ?? name), targetText: textOf(target, kind, name) };
}

// 변경 항목마다 (카드 항목, BASE 쪽 종류). 종류가 바뀐 객체는 두 종류가 다르다
function changedWithBaseKind(base: PgSchemaModel, target: PgSchemaModel, diff: PgSchemaDiff): { entry: ObjectEntry; baseKind: ObjectKind }[] {
  return changeLists(diff).flatMap((l) => l.list.map((c) => {
    const kind = kindOfChange(c, l.kind);
    const baseKind = fromKindOf(c, kind);
    const td = kind === 'table' ? (c as PgTableDiff) : undefined;
    const entry: ObjectEntry = { ...entryOf(kind, c.name, c.op, base, target, c.oldName, baseKind), pg: { table: td, from: td?.from, to: td?.to } };
    return { entry, baseKind };
  }));
}

export const pgChangedObjects = (base: PgSchemaModel, target: PgSchemaModel, diff: PgSchemaDiff): ObjectEntry[] =>
  changedWithBaseKind(base, target, diff).map((x) => x.entry);

const tablesByName = (m: PgSchemaModel): Map<string, PgTable> => new Map(m.tables.map((t) => [t.name, t]));

// 변경 없는 객체 한 개. 테이블 조회는 이름→테이블 Map 으로 한다
function sameOf(kind: ObjectKind, name: string, base: PgSchemaModel, target: PgSchemaModel, baseTables: Map<string, PgTable>, targetTables: Map<string, PgTable>): ObjectEntry {
  const entry = entryOf(kind, name, 'same', base, target);
  const from = kind === 'table' ? baseTables.get(name) : undefined;
  const to = targetTables.get(name);
  return { ...entry, baseText: entry.baseText || entry.targetText, pg: { from: from ?? to, to } };
}

// TARGET 이나 BASE 에 있는 객체 한 개 (변경 없는 쪽)
function sameEntry(kind: ObjectKind, name: string, base: PgSchemaModel, target: PgSchemaModel): ObjectEntry | undefined {
  const exists = (m: PgSchemaModel) => pgObjectsOf(m, kind).some((o) => o.name === name);
  if (!exists(target) && !exists(base)) return undefined;
  return sameOf(kind, name, base, target, tablesByName(base), tablesByName(target));
}

const ALL_KINDS: ObjectKind[] = ['table', 'view', 'materialized_view', 'function', 'procedure', 'sequence', 'type', 'extension'];

export function pgUnchangedObjects(base: PgSchemaModel, target: PgSchemaModel, diff: PgSchemaDiff): ObjectEntry[] {
  const changed = new Set(pgChangedObjects(base, target, diff).map((e) => e.key));
  const baseTables = tablesByName(base);
  const targetTables = tablesByName(target);
  return ALL_KINDS.flatMap((kind) => pgObjectsOf(target, kind).filter((o) => !changed.has(`${kind}:${o.name}`)).map((o) => sameOf(kind, o.name, base, target, baseTables, targetTables)));
}

export function pgObjectEntry(kind: ObjectKind, name: string, base: PgSchemaModel, target: PgSchemaModel, diff: PgSchemaDiff): ObjectEntry | undefined {
  const hit = changedWithBaseKind(base, target, diff).find((x) => x.entry.name === name && (x.entry.kind === kind || x.baseKind === kind));
  return hit?.entry ?? sameEntry(kind, name, base, target);
}
