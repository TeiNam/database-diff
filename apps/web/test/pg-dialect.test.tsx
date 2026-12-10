import { diffSchemas, parseSqlDump, pgDiffSchemas, pgParseDump } from '@tdm/core';
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { objectEntry, opOf } from '../src/lib/object-diff';
import { pgChangeCount, pgObjectEntry, pgOpOf } from '../src/lib/pg-object-diff';
import { buildReportHtml } from '../src/features/report/build-report';
import { HistoryPage } from '../src/pages/HistoryPage';
import { HomePage } from '../src/pages/HomePage';
import { SchemaPage } from '../src/pages/SchemaPage';
import { VersionPicker } from '../src/layout/VersionPicker';
import { Sidebar } from '../src/layout/Sidebar';
import { UploadDialog } from '../src/features/upload/UploadDialog';
import { mockApi, renderWithProviders } from './render';

const PG = 'postgresql';
const V = (id: number, versionNo: number, dialect?: string) => ({ id, versionNo, schemaId: 7, databaseId: 1, databaseName: 'db', schemaName: 'sales', uploadedAt: '2026-10-0' + versionNo, uploadedBy: 'admin', note: null, sourceFormat: 'sql', sourceFilename: 'a.sql', changedObjects: 1, ...(dialect ? { dialect } : {}) });
const TREE = [
  { id: 1, name: 'pg-01:5432/shop', dialect: PG, description: null, createdAt: '', schemas: [{ id: 7, name: 'sales', latestVersion: { id: 12, versionNo: 2, uploadedAt: '' } }] },
  { id: 2, name: 'prod-db-01', description: null, createdAt: '', schemas: [{ id: 8, name: 'shop', latestVersion: null }] },
  { id: 3, name: 'pg-02:5432/blog', dialect: PG, description: null, createdAt: '', schemas: [{ id: 9, name: 'sales', latestVersion: null }] },
];
const empty = parseSqlDump('').model;
const pgModel = {
  ...empty,
  dialect: PG,
  tables: [{ kind: 'table', name: 'Orders', columns: [] }, { kind: 'table', name: 'orders', columns: [] }],
  views: [{ kind: 'view', name: 'v1' }, { kind: 'materialized_view', name: 'mv1' }],
  routines: [{ kind: 'function', name: 'fn_total(bigint)' }, { kind: 'function', name: 'fn_total(text)' }, { kind: 'function', name: 'Fn_Total(bigint)' }],
  sequences: [{ kind: 'sequence', name: 'seq1' }],
  types: [{ kind: 'type', name: 'mood' }],
  extensions: [{ kind: 'extension', name: 'pgcrypto' }],
};
const PG_DIFF = { base: V(11, 1, PG), target: V(12, 2, PG), baseModel: pgModel, targetModel: pgModel, diff: diffSchemas(empty, empty), statements: [], ddl: '', renames: [] };

describe('PostgreSQL dialect', () => {
  it('sidebar shows PG groups and badge', async () => {
    mockApi({ '/api/tree': TREE, '/api/diff?base=11&target=12': PG_DIFF });
    renderWithProviders(<Sidebar />, { route: '/db/1/schema/7?base=11&target=12' });
    const tree = await screen.findByRole('tree');
    expect(within(tree).getAllByText('PostgreSQL')).toHaveLength(2);
    for (const g of ['Tables', 'Views', 'Materialized Views', 'Functions', 'Procedures', 'Sequences', 'Types', 'Extensions']) {
      if (g !== 'Procedures') expect(await within(tree).findByText(g)).toBeInTheDocument();
    }
    expect(within(tree).queryByText('Procedures')).not.toBeInTheDocument();
    expect(within(tree).getByText('mv1')).toBeInTheDocument();
    expect(within(tree).getByText('seq1')).toBeInTheDocument();
    // 대소문자만 다른 이름은 서로 다른 객체
    expect(within(tree).getByText('Orders')).toBeInTheDocument();
    expect(within(tree).getByText('orders')).toBeInTheDocument();
    expect(within(tree).getByText('Fn_Total(bigint)')).toBeInTheDocument();
    expect(within(tree).getByText('fn_total(bigint)')).toBeInTheDocument();
    expect(within(tree).getByText('fn_total(text)')).toBeInTheDocument();
  });

  it('home lists PostgreSQL badge', async () => {
    mockApi({ '/api/auth/me': { id: 1, username: 'a', role: 'admin' }, '/api/tree': TREE });
    renderWithProviders(<HomePage />);
    const table = await screen.findByRole('table', { name: 'Database 목록' });
    expect(within(within(table).getByText('pg-01:5432/shop').closest('tr')!).getByText('PostgreSQL')).toBeInTheDocument();
    expect(within(within(table).getByText('prod-db-01').closest('tr')!).queryByText('PostgreSQL')).not.toBeInTheDocument();
  });

  it('version picker lists only same-dialect schemas', async () => {
    mockApi({ '/api/tree': TREE, '/api/schemas/7/versions': [V(12, 2, PG), V(11, 1, PG)], '/api/diff?base=11&target=12': PG_DIFF });
    renderWithProviders(<VersionPicker schemaId={7} />, { route: '/db/1/schema/7?base=11&target=12' });
    await userEvent.setup().selectOptions(await screen.findByLabelText('BASE 버전'), 'other');
    const dialog = await screen.findByRole('dialog');
    await within(dialog).findByText('pg-02:5432/blog › sales');
    expect(within(dialog).queryByText('prod-db-01 › shop')).not.toBeInTheDocument();
  });

  it('version picker offers only the same-named pg schema', async () => {
    const tree = [{ ...TREE[0], schemas: [...TREE[0].schemas, { id: 10, name: 'public', latestVersion: null }] }, TREE[2]];
    mockApi({ '/api/tree': tree, '/api/schemas/7/versions': [V(12, 2, PG), V(11, 1, PG)], '/api/diff?base=11&target=12': PG_DIFF });
    renderWithProviders(<VersionPicker schemaId={7} />, { route: '/db/1/schema/7?base=11&target=12' });
    await userEvent.setup().selectOptions(await screen.findByLabelText('BASE 버전'), 'other');
    const dialog = await screen.findByRole('dialog');
    await within(dialog).findByText('pg-02:5432/blog › sales');
    expect(within(dialog).queryByText('pg-01:5432/shop › public')).not.toBeInTheDocument();
  });

  it('pg schema page treats ?tab=migration as the diff tab', async () => {
    mockApi({ '/api/auth/me': { id: 1, username: 'a', role: 'viewer' }, '/api/schemas/7/versions': [V(12, 2, PG), V(11, 1, PG)], '/api/diff?base=11&target=12': PG_DIFF });
    renderWithProviders(<SchemaPage />, { route: '/db/1/schema/7?base=11&target=12&tab=migration', path: '/db/:dbId/schema/:schemaId' });
    expect(await screen.findByRole('tab', { name: '객체 diff', selected: true })).toBeInTheDocument();
  });

  it('history page hides ALTER for pg', async () => {
    const api = { '/api/auth/me': { id: 1, username: 'a', role: 'dba' }, '/api/schemas/7': { id: 7, name: 'sales', databaseId: 1, databaseName: 'pg-01:5432/shop' } };
    mockApi({ ...api, '/api/schemas/7/versions': [V(12, 2, PG)] });
    renderWithProviders(<HistoryPage />, { route: '/db/1/schema/7/history', path: '/db/:dbId/schema/:schemaId/history' });
    await screen.findByRole('button', { name: 'Schema 삭제' });
    expect(screen.queryByRole('button', { name: 'ALTER 적용' })).not.toBeInTheDocument();
  });

  it('schema page hides migration tab for pg', async () => {
    mockApi({ '/api/auth/me': { id: 1, username: 'a', role: 'viewer' }, '/api/schemas/7/versions': [V(12, 2, PG), V(11, 1, PG)], '/api/diff?base=11&target=12': PG_DIFF });
    renderWithProviders(<SchemaPage />, { route: '/db/1/schema/7?base=11&target=12', path: '/db/:dbId/schema/:schemaId' });
    await screen.findByRole('tab', { name: 'DDL' });
    expect(screen.queryByRole('tab', { name: '전환' })).not.toBeInTheDocument();
  });

  it('upload shows PostgreSQL for pg file and suggests host:port/db', async () => {
    mockApi({ '/api/tree': [{ id: 1, name: 'db-01_5432/shop', description: null, createdAt: '', schemas: [] }] });
    renderWithProviders(<UploadDialog onClose={() => undefined} />);
    const pgSql = "/* Database : sales */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\nSET search_path = '';\nSET check_function_bodies = false;\nCREATE TABLE \"sales\".\"a\" (\n  \"x\" integer\n);\n";
    await userEvent.setup().upload(screen.getByLabelText('파일 선택'), new File([pgSql], 'sales(db-01_5432@shop).sql'));
    const row = await screen.findByRole('group', { name: 'sales(db-01_5432@shop).sql' });
    expect(within(row).getByLabelText('Database')).toHaveValue('db-01:5432/shop');
    expect(within(row).getByLabelText('Schema')).toHaveValue('sales');
    expect(within(row).getByLabelText('Schema')).toHaveAttribute('readonly');
    expect(within(row).getByText('PostgreSQL')).toBeInTheDocument();
    expect(await within(row).findByText(/미리보기/)).toBeInTheDocument(); // PG 파서 경고도 센다
  });

  // 진짜 PG 응답: 덤프를 파싱해 pgDiffSchemas 로 만든다 (dialect 키가 diff 에 실린다)
  const dump = (body: string) => pgParseDump(`/* Database : sales */\nSET client_encoding = 'UTF8';\nSET search_path = '';\nCREATE SCHEMA IF NOT EXISTS "sales";\n${body}\n`).model;
  const T = (name: string) => `CREATE TABLE "sales"."${name}" (\n  "id" bigint NOT NULL\n);`;
  const F = (name: string) => `CREATE OR REPLACE FUNCTION sales."${name}"()\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT 1 $function$;`;
  const pgResponse = (b: string, t: string, renames: { kind: 'table'; from: string; to: string }[] = []) => {
    const bm = dump(b);
    const tm = dump(t);
    return { ...PG_DIFF, baseModel: bm, targetModel: tm, diff: pgDiffSchemas(bm, tm, renames as never), renames };
  };
  const item = (tree: HTMLElement, label: string) => within(tree).getByText(label).closest('[role=treeitem]') as HTMLElement;
  const groupHead = async (label: string) => {
    const tree = await screen.findByRole('tree');
    return { tree, head: (await within(tree).findByText(label)).closest('[role=treeitem]') as HTMLElement };
  };

  it('pg sidebar counts a rename once and hides the old name', async () => {
    const data = pgResponse(`${T('wishlists')}\n${T('keep')}`, `${T('favorites')}\n${T('keep')}`, [{ kind: 'table', from: 'wishlists', to: 'favorites' }]);
    mockApi({ '/api/tree': TREE, '/api/diff?base=11&target=12': data });
    renderWithProviders(<Sidebar />, { route: '/db/1/schema/7?base=11&target=12' });
    const { tree, head } = await groupHead('Tables');
    expect(within(head).getByText("1 / 2")).toBeInTheDocument(); // 변경 1 (rename 은 하나)
    expect(within(item(tree, 'favorites')).getByRole('img', { name: '이름 변경' })).toBeInTheDocument();
    expect(within(tree).queryByText('wishlists')).not.toBeInTheDocument();
  });

  it('pg sidebar marks only the exact-case routine', async () => {
    const data = pgResponse(`${F('Fn_Total')}\n${F('fn_total')}`, `${F('Fn_Total').replace('SELECT 1', 'SELECT 2')}\n${F('fn_total')}`);
    mockApi({ '/api/tree': TREE, '/api/diff?base=11&target=12': data });
    renderWithProviders(<Sidebar />, { route: '/db/1/schema/7?base=11&target=12' });
    const { tree, head } = await groupHead('Functions');
    expect(within(head).getByText('1 / 2')).toBeInTheDocument();
    expect(within(item(tree, 'fn_total()')).getByRole('img', { name: '변경 없음' })).toBeInTheDocument();
    expect(within(item(tree, 'Fn_Total()')).getByRole('img', { name: '변경' })).toBeInTheDocument();
  });

  it('same name, view becomes materialized view: one change, card diffs against the old text', () => {
    const base = dump('CREATE VIEW "sales"."v" AS\n SELECT 1 AS a;');
    const target = dump('CREATE MATERIALIZED VIEW "sales"."v" AS\n SELECT 1 AS a;');
    const diff = pgDiffSchemas(base, target);
    expect(pgChangeCount(diff)).toBe(1);
    expect(pgOpOf(diff, 'view', 'v')).toBe('modify');
    expect(pgOpOf(diff, 'materialized_view', 'v')).toBe('modify');
    const fromView = pgObjectEntry('view', 'v', base, target, diff)!;
    expect(fromView).toMatchObject({ op: 'modify', kind: 'materialized_view' });
    expect(fromView.baseText).toContain('CREATE VIEW');
    expect(fromView.baseText).not.toBe('');
  });

  it('report legend explains the SQL sides when a pg non-table object is drawn as SQL', () => {
    const base = dump(F('f'));
    const target = dump(F('f').replace('SELECT 1', 'SELECT 2'));
    const data = { ...PG_DIFF, baseModel: base, targetModel: target, diff: pgDiffSchemas(base, target) };
    const html = buildReportHtml(data as never, { mode: 'grid', layout: 'unified', generatedAt: new Date(2026, 9, 16), generatedBy: 'x', appVersion: '1' } as never);
    expect(html).toContain('BASE (SQL −)');
  });

  it('opOf is case-insensitive for mysql routines and objectEntry keeps names exact for pg', () => {
    const mysql = { ...diffSchemas(empty, empty), routines: [{ kind: 'function', name: 'Fn_Total', op: 'modify' }] } as unknown as ReturnType<typeof diffSchemas>;
    expect(opOf(mysql, 'function', 'fn_total')).toBe('modify');
    const m = dump(`${F('Fn_Total')}\n${F('fn_total')}`);
    const d = pgDiffSchemas(m, dump(`${F('Fn_Total').replace('SELECT 1', 'SELECT 2')}\n${F('fn_total')}`));
    const t = dump(`${F('Fn_Total').replace('SELECT 1', 'SELECT 2')}\n${F('fn_total')}`);
    expect(objectEntry('function', 'fn_total()', m, t, d)?.op).toBe('same');
    expect(objectEntry('function', 'Fn_Total()', m, t, d)?.op).toBe('modify');
  });
});
