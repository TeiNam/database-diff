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

export function pgOpOf(diff: PgSchemaDiff, kind: ObjectKind, name: string): Op | undefined {
  for (const l of changeLists(diff)) {
    const hit = l.list.find((c) => kindOfChange(c, l.kind) === kind && (c.name === name || (kind === 'table' && c.op === 'rename' && c.oldName === name)));
    if (hit) return hit.op;
  }
  return undefined;
}

function entryOf(kind: ObjectKind, name: string, op: Op | 'same', base: PgSchemaModel, target: PgSchemaModel, oldName?: string): Omit<ObjectEntry, 'pg'> {
  return { key: `${kind}:${name}`, kind, name, oldName, op, baseText: textOf(base, kind, oldName ?? name), targetText: textOf(target, kind, name) };
}

export function pgChangedObjects(base: PgSchemaModel, target: PgSchemaModel, diff: PgSchemaDiff): ObjectEntry[] {
  return changeLists(diff).flatMap((l) => l.list.map((c): ObjectEntry => {
    const kind = kindOfChange(c, l.kind);
    const isTable = kind === 'table';
    const td = isTable ? (c as PgTableDiff) : undefined;
    return { ...entryOf(kind, c.name, c.op, base, target, c.oldName), pg: { table: td, from: td?.from, to: td?.to } };
  }));
}

const tableOf = (m: PgSchemaModel, name: string): PgTable | undefined => m.tables.find((t) => t.name === name);

// 변경 없는 객체 한 개 (TARGET 에 있는 것)
function sameEntry(kind: ObjectKind, name: string, base: PgSchemaModel, target: PgSchemaModel): ObjectEntry | undefined {
  const inTarget = pgObjectsOf(target, kind).some((o) => o.name === name);
  if (!inTarget && !pgObjectsOf(base, kind).some((o) => o.name === name)) return undefined;
  const entry = entryOf(kind, name, 'same', base, target);
  const from = kind === 'table' ? tableOf(base, name) : undefined;
  return { ...entry, baseText: entry.baseText || entry.targetText, pg: { from: from ?? tableOf(target, name), to: tableOf(target, name) } };
}

const ALL_KINDS: ObjectKind[] = ['table', 'view', 'materialized_view', 'function', 'procedure', 'sequence', 'type', 'extension'];

export function pgUnchangedObjects(base: PgSchemaModel, target: PgSchemaModel, diff: PgSchemaDiff): ObjectEntry[] {
  const changed = new Set(pgChangedObjects(base, target, diff).map((e) => e.key));
  return ALL_KINDS.flatMap((kind) => pgObjectsOf(target, kind).filter((o) => !changed.has(`${kind}:${o.name}`)).map((o) => sameEntry(kind, o.name, base, target)!));
}

export function pgObjectEntry(kind: ObjectKind, name: string, base: PgSchemaModel, target: PgSchemaModel, diff: PgSchemaDiff): ObjectEntry | undefined {
  return pgChangedObjects(base, target, diff).find((e) => e.kind === kind && e.name === name) ?? sameEntry(kind, name, base, target);
}
