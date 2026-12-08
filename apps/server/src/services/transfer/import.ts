// 받은 .tdm 파일의 Database 들을 대상에 가져온다 (설계 6.1–6.5). Database 마다 새로 만들기·이어 붙이기·덮어쓰기 중 하나로 처리하고
// 가져오는 쓰기는 모두 한 트랜잭션에서 한다 (완전성 증거 재판정만 커밋 뒤). 미리보기(dryRun)도 실제로 써 본 뒤 되돌리므로 적용과 같은 판정·매핑 결과가 나온다
import { z } from 'zod';
import { all, one, run, tx, type Db } from '../../db/connection';
import { AppError } from '../../errors';
import { deleteDatabase } from '../../repos/catalog';
import { NameSchema } from '../../schemas';
import { backfillEvidence } from '../evidence-backfill';
import { openBundle, type Bundle } from './bundle';
import { DatabaseUidSchema, refDbUids, sameSchema, type MappingRef } from './format';
import { checkDatabase, mergeDatabase, type SchemaMergeReport } from './merge';
import { applyMappingRefs, collectMappingRefs, migrationPairLabel, type RefReport } from './refs';

export type ImportMode = 'create' | 'append' | 'overwrite';
// name: 새로 만들 때의 이름 (덮어쓰기는 없으면 대상 이름을 유지한다), confirmName: 덮어쓸 때 입력한 대상 Database 이름
export interface ImportChoice { mode: ImportMode; name?: string; confirmName?: string }
// 키: 파일 속 Database uid
export const ImportChoicesSchema: z.ZodType<Record<string, ImportChoice>> = z.record(
  DatabaseUidSchema,
  z.object({ mode: z.enum(['create', 'append', 'overwrite']), name: NameSchema.optional(), confirmName: z.string().optional() }),
);

export interface DatabaseImportReport {
  uid: string; name: string; targetName: string | null; mode: ImportMode;
  status: 'ok' | 'up-to-date' | 'rejected' | 'needs-name';
  schemas: SchemaMergeReport[]; removed?: { schemas: number; versions: number }; reason?: string;
}
// addedRefs: 새로 이은 매핑 수 — 버전은 모두 최신이어도 매핑만 새로 생길 수 있다
export interface ImportReport { databases: DatabaseImportReport[]; dropped: string[]; warnings: string[]; addedRefs: number; applied: boolean }
export interface ImportOptions { choices: Record<string, ImportChoice>; importerId: number; dryRun: boolean }

interface SourceDatabase { id: number; uid: string; name: string; description: string | null; created_at: string }
interface TargetDatabase { id: number; name: string }
// target 은 create 일 때만 없다 (planAll 이 보장한다)
interface Plan { source: SourceDatabase; mode: ImportMode; choice: ImportChoice | undefined; target: TargetDatabase | undefined }
type ReportHead = Pick<DatabaseImportReport, 'uid' | 'name' | 'targetName' | 'mode'>;
interface Ctx { db: Db; bundle: Db; dryRun: boolean; userIdFor: (username: string) => number }

// 써 본 것을 되돌리는 내부 신호. 되돌린 보고를 싣는다
class Rollback extends Error {
  constructor(readonly report: ImportReport) {
    super('rollback');
  }
}

const BLOCKED = '가져오지 못했습니다 — 미리보기에서 사유를 확인하세요';
// 대상에 없는 Database id — 이 id 로 판정하면 파일의 Schema 가 모두 created 다 (만들지 못한 Database 의 요약)
const NO_TARGET = 0;
const REMOVED = `
  SELECT count(DISTINCT s.id) AS schemas, count(v.id) AS versions
    FROM schemas s LEFT JOIN schema_versions v ON v.schema_id = s.id WHERE s.database_id = ?`;

// 미리보기(dryRun)는 늘 되돌리고 applied:false 를 돌려준다. 적용은 거부·새 이름 필요가 하나라도 있으면 되돌리고 409 (details: 보고)
export function importBundle(db: Db, bundlePath: string, opts: ImportOptions): ImportReport {
  const bundle = openBundle(bundlePath);
  try {
    const report = commitIf(db, () => importAll(db, bundle, opts), (r) => !opts.dryRun && !isBlocked(r));
    if (report.applied) return refreshEvidence(db, report);
    if (!opts.dryRun) throw new AppError(409, BLOCKED, report);
    return report;
  } finally {
    bundle.db.close();
  }
}

const isBlockedDatabase = (d: DatabaseImportReport) => d.status === 'rejected' || d.status === 'needs-name';
const isBlocked = (report: ImportReport) => report.databases.some(isBlockedDatabase);

// 가져온 증거가 옛 규칙의 판정이면 다시 판정한다. 버전마다 트랜잭션을 열므로 커밋 뒤에 부른다 (Ruling 2).
// 가져오기는 이미 커밋됐으므로 실패해도 가져오기 실패로 보이지 않게 경고만 남긴다 — 재판정은 멱등이라 다음 기동 때 다시 한다
function refreshEvidence(db: Db, report: ImportReport): ImportReport {
  try {
    backfillEvidence(db);
    return report;
  } catch (e) {
    console.warn('가져온 버전의 완전성 증거 재판정 실패 (가져오기는 완료됨):', e);
    return { ...report, warnings: [...report.warnings, '완전성 증거 재판정은 다음 기동 때 다시 합니다'] };
  }
}

// work 를 한 트랜잭션에서 실행해 keep 이면 커밋하고(applied:true), 아니면 되돌리고 보고만 돌려준다
function commitIf(db: Db, work: () => ImportReport, keep: (report: ImportReport) => boolean): ImportReport {
  try {
    return tx(db, () => {
      const report = work();
      if (!keep(report)) throw new Rollback(report);
      return { ...report, applied: true };
    });
  } catch (e) {
    if (e instanceof Rollback) return e.report;
    throw e;
  }
}

function importAll(db: Db, bundle: Bundle, opts: ImportOptions): ImportReport {
  const plans = planAll(db, bundle.db, opts.choices);
  const ctx: Ctx = { db, bundle: bundle.db, dryRun: opts.dryRun, userIdFor: userLookup(db, opts.importerId) };
  const preserved = preservedRefs(db, plans); // 덮어쓰며 지우기 전에 기억해 둔다
  const databases = plans.map((plan) => importDatabase(ctx, plan));
  // 막힌 Database(새 이름 필요·Schema 거부)에 닿는 ref 는 판정하지 않는다 — 적용되지 않을 매핑이 빠질 매핑·경고로 보이지 않게 한다
  const blocked = new Set(databases.filter(isBlockedDatabase).map((d) => d.uid));
  const isLive = (ref: MappingRef) => !refDbUids(ref).some((uid) => blocked.has(uid));
  // 보존한 ref 를 먼저 붙인다 (Ruling 9) — 충돌하면 먼저 들어간 쪽이 남으므로 덮어쓰지 않은 Database 쪽의 이 서버 매핑이 유지된다.
  // ref 마다 따로 적용해 거부가 어느 Database 의 것인지 안다
  const applyRef = (ref: MappingRef) => ({ owner: ownerOf(databases, ref), ...applyMappingRefs(db, [ref], ctx.userIdFor) });
  const refs = [
    ...preserved.filter(isLive).map(applyRef),
    ...bundle.refs.filter(isLive).map((ref) => keptServerPair(preserved, ref, applyRef(ref))),
  ];
  return {
    databases: databases.map((d) => rejectedBy(d, refs.filter((r) => r.owner === d.uid).flatMap((r) => r.rejections))),
    dropped: refs.flatMap((r) => r.dropped),
    warnings: [...plans.flatMap(renamedWarning), ...refs.flatMap((r) => r.warnings)],
    addedRefs: refs.reduce((n, r) => n + r.added, 0),
    applied: false,
  };
}

// Database 마다 처리 방식을 정한다. 고른 방식이 대상과 맞지 않으면 쓰기 전에 400
function planAll(db: Db, bundle: Db, choices: Record<string, ImportChoice>): Plan[] {
  const sources = all<SourceDatabase>(bundle, 'SELECT id, uid, name, description, created_at FROM databases ORDER BY name');
  const uids = new Set(sources.map((s) => s.uid));
  if (Object.keys(choices).some((uid) => !uids.has(uid))) throw new AppError(400, '파일에 없는 Database 를 골랐습니다');
  return sources.map((source) => {
    const found = one<TargetDatabase>(db, 'SELECT id, name FROM databases WHERE uid = ?', source.uid);
    const target = found && { id: Number(found.id), name: found.name };
    const choice = Object.hasOwn(choices, source.uid) ? choices[source.uid] : undefined; // 파일 속 uid 로 프로토타입 속성을 읽지 않는다
    const mode = choice?.mode ?? (target ? 'append' : 'create');
    if (mode !== 'create' && !target) throw new AppError(400, `파일의 \`${source.name}\` 가 이 서버에 없어 이어 붙이거나 덮어쓸 수 없습니다`);
    if (mode === 'create' && target) throw new AppError(400, `파일의 \`${source.name}\` 는 이 서버의 \`${target.name}\` 와 같은 Database 라 새로 만들 수 없습니다`);
    return { source, mode, choice, target };
  });
}

// 파일 속 사용자 이름 → 대상의 같은 이름 계정(username 은 COLLATE NOCASE 라 대소문자를 무시한다), 없으면 가져온 사람. 가져오기 한 번 동안 기억한다
function userLookup(db: Db, importerId: number): Ctx['userIdFor'] {
  const ids = new Map<string, number>();
  return (username) => {
    const id = ids.get(username) ?? Number(one<{ id: number }>(db, 'SELECT id FROM users WHERE username = ?', username)?.id ?? importerId);
    ids.set(username, id);
    return id;
  };
}

// 덮어쓸 Database 와 덮어쓰지 않는 다른 Database 를 잇는 매핑 (설계 6.4). 덮어쓸 Database 안이나 그들끼리의 매핑은 파일의 것을 받는다
function preservedRefs(db: Db, plans: readonly Plan[]): MappingRef[] {
  const overwritten = plans.flatMap((p) => (p.mode === 'overwrite' && p.target ? [{ uid: p.source.uid, id: p.target.id }] : []));
  if (overwritten.length === 0) return [];
  const uids = new Set(overwritten.map((o) => o.uid));
  return collectMappingRefs(db, overwritten.map((o) => o.id)).filter((ref) => refDbUids(ref).some((uid) => !uids.has(uid)));
}

// Ruling 21: 덮어쓰며 보존한 이 서버의 DMS 매핑과 같은 쌍의 파일 매핑이 거부되면(갈라짐·지운 리비전) 거부가 아니라 경고다 — rename 매핑처럼 이 서버의 것을 유지한다.
// 거부한 ref 는 아무것도 쓰지 않으므로(applyMappingRefs) 파일의 리비전은 붙지 않는다
function keptServerPair<T extends RefReport>(preserved: readonly MappingRef[], ref: MappingRef, applied: T): T {
  if (ref.kind !== 'migration_pair' || applied.rejections.length === 0) return applied;
  const isPreserved = preserved.some((p) => p.kind === 'migration_pair' && sameSchema(p.from, ref.from) && sameSchema(p.to, ref.to));
  if (!isPreserved) return applied;
  return { ...applied, rejections: [], warnings: [...applied.warnings, `이 서버의 ${migrationPairLabel(ref)} DMS 매핑을 유지했습니다 (파일의 것과 갈라짐)`] };
}

// ref 가 닿는 Database 가운데 보고 순서로 첫 Database. 파일 ref 는 openBundle 이, 보존 ref 는 덮어쓰는 Database 가 늘 한쪽에 있게 한다
function ownerOf(databases: readonly DatabaseImportReport[], ref: MappingRef): string {
  const uids = refDbUids(ref);
  const owner = databases.find((d) => uids.includes(d.uid));
  // 불변식이 깨졌으면 거부를 엉뚱한 Database 에 붙이지 않고 멈춘다 (트랜잭션이 되돌린다)
  if (!owner) throw new Error('가져오는 Database 와 닿지 않는 매핑 ref 입니다');
  return owner.uid;
}

function importDatabase(ctx: Ctx, plan: Plan): DatabaseImportReport {
  const { source, mode, choice, target } = plan;
  const head: ReportHead = { uid: source.uid, name: source.name, targetName: target?.name ?? null, mode };
  if (!target) return createCopy(ctx, source, choice?.name ?? source.name, head);
  if (mode === 'append') {
    const schemas = mergeDatabase(ctx.db, ctx.bundle, { bundleDbId: source.id, targetDbId: target.id }, ctx.userIdFor);
    const rejected = schemas.find((s) => s.status === 'rejected');
    if (rejected) return { ...head, status: 'rejected', schemas, reason: rejected.reason };
    return { ...head, status: schemas.some((s) => s.status !== 'up-to-date') ? 'ok' : 'up-to-date', schemas };
  }
  // 덮어쓰기 (설계 6.4): 지워질 수를 세고, 적용할 때만 대상 이름을 확인한 뒤 지우고 새로 만든다. 확인이 틀리면 지우지 않는다.
  // 이름은 고른 것이 없으면 대상 이름을 유지한다 — 그래서 새 이름 요구는 고른 이름이 다른 Database 와 겹칠 때만 생긴다
  const counted = one<{ schemas: number; versions: number }>(ctx.db, REMOVED, target.id)!;
  const removed = { schemas: Number(counted.schemas), versions: Number(counted.versions) };
  if (!ctx.dryRun && choice?.confirmName !== target.name) {
    return { ...head, status: 'rejected', schemas: wouldCreate(ctx, source), removed, reason: '확인용 이름이 일치하지 않습니다' };
  }
  deleteDatabase(ctx.db, target.id, target.name);
  return { ...createCopy(ctx, source, choice?.name ?? target.name, head), removed };
}

// 새로 만들기 (설계 6.2): uid·이름·설명·만든 시각을 보존해 행을 만들고 Schema 를 통째로 옮긴다. 이름은 databases.name UNIQUE 라 겹치면 새 이름을 받는다
function createCopy(ctx: Ctx, source: SourceDatabase, name: string, head: ReportHead): DatabaseImportReport {
  if (one(ctx.db, 'SELECT 1 AS taken FROM databases WHERE name = ?', name)) {
    return { ...head, status: 'needs-name', schemas: wouldCreate(ctx, source), reason: `같은 이름의 다른 Database \`${name}\` 가 있습니다 — 새 이름을 입력하세요` };
  }
  const targetDbId = run(ctx.db, 'INSERT INTO databases (uid, name, description, created_at) VALUES (?, ?, ?, ?)',
    source.uid, name, source.description, source.created_at).lastInsertRowid;
  return { ...head, status: 'ok', schemas: mergeDatabase(ctx.db, ctx.bundle, { bundleDbId: source.id, targetDbId }, ctx.userIdFor) };
}

const wouldCreate = (ctx: Ctx, source: SourceDatabase) => checkDatabase(ctx.db, ctx.bundle, { bundleDbId: source.id, targetDbId: NO_TARGET });

// ref 거부를 그 Database 의 거부로 올린다. 사유가 이미 있으면 처음 것을 둔다
const rejectedBy = (d: DatabaseImportReport, messages: readonly string[]): DatabaseImportReport =>
  messages.length === 0 ? d : { ...d, status: 'rejected', reason: d.reason ?? messages[0] };

const renamedWarning = ({ mode, source, target }: Plan): string[] =>
  mode === 'append' && target && target.name !== source.name ? [`파일의 \`${source.name}\` 를 이 서버의 \`${target.name}\` 에 이어 붙였습니다`] : [];
