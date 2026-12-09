import { diffSchemas, parseSqlDump } from '@tdm/core';
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { objectEntry, opOf } from '../src/lib/object-diff';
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
  { id: 3, name: 'pg-02:5432/blog', dialect: PG, description: null, createdAt: '', schemas: [{ id: 9, name: 'blog', latestVersion: null }] },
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
    await within(dialog).findByText('pg-02:5432/blog › blog');
    expect(within(dialog).queryByText('prod-db-01 › shop')).not.toBeInTheDocument();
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

  // 대소문자만 다른 PG 루틴: 한쪽만 변경돼도 다른 쪽에 변경 표시가 새지 않는다
  const caseDiff = { ...diffSchemas(empty, empty), routines: [{ kind: 'function', name: 'Fn_Total(bigint)', op: 'modify' }] } as unknown as ReturnType<typeof diffSchemas>;

  it('sidebar marks only the exact-case pg routine', async () => {
    mockApi({ '/api/tree': TREE, '/api/diff?base=11&target=12': { ...PG_DIFF, diff: caseDiff } });
    renderWithProviders(<Sidebar />, { route: '/db/1/schema/7?base=11&target=12' });
    const tree = await screen.findByRole('tree');
    const group = (await within(tree).findByText('Functions')).closest('[role=treeitem]')!;
    expect(within(group as HTMLElement).getByText('1 / 3')).toBeInTheDocument();
    expect(within(tree).getByText('fn_total(bigint)').previousSibling).not.toHaveTextContent(/[~+−]/);
  });

  it('opOf is exact for pg, case-insensitive for mysql, and undefined for pg-only kinds', () => {
    expect(opOf(caseDiff, 'function', 'fn_total(bigint)', true)).toBeUndefined();
    expect(opOf(caseDiff, 'function', 'Fn_Total(bigint)', true)).toBe('modify');
    expect(opOf(caseDiff, 'function', 'fn_total(bigint)')).toBe('modify');
    const viewDiff = { ...caseDiff, views: [{ kind: 'view', name: 'seq1', op: 'add' }] } as unknown as ReturnType<typeof diffSchemas>;
    for (const kind of ['materialized_view', 'sequence', 'type', 'extension'] as const) expect(opOf(viewDiff, kind, 'seq1', true)).toBeUndefined();
  });

  it('objectEntry keeps pg routine names exact', () => {
    const fn = (name: string) => ({ kind: 'function', name, params: '', characteristics: {}, body: '' });
    const m = { ...pgModel, routines: [fn('fn_total(bigint)'), fn('Fn_Total(bigint)')], dialect: PG } as never;
    expect(objectEntry('function', 'fn_total(bigint)', m, m, caseDiff)?.op).toBe('same');
    expect(objectEntry('function', 'Fn_Total(bigint)', m, m, caseDiff)?.op).toBe('modify');
  });
});
