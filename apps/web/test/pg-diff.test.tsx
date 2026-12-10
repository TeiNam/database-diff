import { objectStatements, pgDiffSchemas, pgGenerateDdl, pgParseDump } from '@tdm/core';
import { render, screen, within } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { PgDiffResponse, VersionMeta } from '../src/api/types';
import { ObjectBody } from '../src/features/diff/ObjectBody';
import { ObjectCard } from '../src/features/diff/ObjectCard';
import { SummaryView } from '../src/features/diff/SummaryView';
import { buildReportHtml } from '../src/features/report/build-report';
import { changedEntries } from '../src/lib/object-diff';
import { UploadDialog } from '../src/features/upload/UploadDialog';
import { ObjectHistoryPage } from '../src/pages/ObjectHistoryPage';
import userEvent from '@testing-library/user-event';
import { mockApi, renderWithProviders } from './render';

const load = (v: string) => pgParseDump(readFileSync(resolve(dirname(fileURLToPath(import.meta.url)), `../../../testdata/pg/td-export-0.1.59/pg17/${v}/sales(127.0.0.1_55417@shop).sql`), 'utf8')).model;
const meta = (id: number, versionNo: number): VersionMeta => ({
  id, schemaId: 7, databaseId: 1, databaseName: 'shop', schemaName: 'sales', versionNo, sourceFormat: 'sql', sourceFilename: `sales_v${versionNo}.sql`,
  note: null, uploadedBy: 'kim', uploadedAt: '2026-10-15T01:02:00.000Z', dialect: 'postgresql',
});
const base = load('v1');
const target = load('v2');
const diff = pgDiffSchemas(base, target);
const DATA: PgDiffResponse = { base: meta(11, 1), target: meta(12, 2), baseModel: base, targetModel: target, diff, statements: pgGenerateDdl(diff), ddl: '', renames: [] };
const entry = (kind: string, name: string) => changedEntries(DATA).find((e) => e.kind === kind && e.name === name)!;
const OPTIONS = { mode: 'sql', layout: 'split', generatedAt: new Date(2026, 9, 16, 14, 5), generatedBy: 'park', appVersion: '9.9.9-test' } as const;

describe('PostgreSQL 비교 화면', () => {
  it('pg diff summary counts kinds', () => {
    render(<SummaryView data={DATA} renderItem={({ entry: e, className, children }) => <a key={e.key} href={`#${e.key}`} className={className}>{children}</a>} />);
    const stats = screen.getByRole('list', { name: '변경 통계' });
    expect(within(stats).getByText('테이블 추가/삭제/변경').previousSibling).toHaveTextContent('+1 −0 ~3');
    expect(within(stats).getByText('뷰 추가/삭제/변경').previousSibling).toHaveTextContent('+0 −0 ~1');
    expect(within(stats).getByText('타입 추가/삭제/변경').previousSibling).toHaveTextContent('+0 −0 ~1');
    expect(within(stats).getByText('컬럼·제약·인덱스·파티션 변경').previousSibling).toHaveTextContent('4');
    expect(within(stats).queryByText(/확장/)).not.toBeInTheDocument(); // 모델에도 diff 에도 없는 종류는 숨긴다
    // 끝 표시가 없는 TARGET: 서버가 보낸 이유를 MySQL 과 같은 안내에 보인다
    expect(screen.getByRole('note')).toHaveTextContent(/끝 표시\(\/\* PostgreSQL database dump complete \*\/\)/);
    expect(screen.getByRole('link', { name: /order_status/ })).toHaveTextContent('type');
    expect(screen.getByRole('link', { name: /orders/ })).toHaveTextContent('col 1');
  });

  it('pg table card grid shows columns constraints indexes partitions', () => {
    const grid = (name: string) => within(render(<ObjectBody entry={entry('table', name)} mode="grid" layout="split" expanded />).container);
    const events = grid('order_events');
    expect(events.getByRole('table', { name: 'Partitions' })).toHaveTextContent('order_events_2027_01');
    expect(events.getByRole('table', { name: 'Indexes' })).toHaveTextContent('order_events_2027_01_order_id_occurred_at_idx');
    expect(events.getByRole('table', { name: 'Columns' })).toHaveTextContent('occurred_at');
    const payments = grid('payments');
    expect(payments.getByRole('table', { name: 'Constraints' })).toHaveTextContent('payments_order_id_fkey');
    const columns = grid('orders').getByRole('table', { name: 'Columns' });
    expect(columns).toHaveTextContent(/KRW/);
    expect(within(columns).getAllByRole('columnheader', { name: 'Identity' }).length).toBeGreaterThan(0);
  });

  it('pg object card sql view diffs printed text', () => {
    renderWithProviders(<ObjectCard entry={entry('type', 'order_status')} mode="grid" layout="unified" defaultOpen own={{ statements: [], dependencies: [] }} refresh={() => Promise.reject(new Error('x'))} />);
    // 타입은 표 보기가 없어 SQL diff 로 그린다
    expect(screen.getByRole('region', { name: 'type order_status' })).toHaveTextContent("'refunded'");
    expect(screen.getByRole('table', { name: 'SQL diff' })).toBeInTheDocument();
  });

  it('report renders pg objects', () => {
    const html = buildReportHtml(DATA, OPTIONS);
    const doc = new DOMParser().parseFromString(html, 'text/html');
    expect(doc.querySelector('details[aria-label="type order_status"]')?.textContent).toContain('refunded');
    expect(doc.querySelector('details[aria-label="table shipments"]')).not.toBeNull();
    expect(doc.body.textContent).toContain('끝 표시');
    const grid = new DOMParser().parseFromString(buildReportHtml(DATA, { ...OPTIONS, mode: 'grid' }), 'text/html');
    expect(grid.querySelector('details[aria-label="table order_events"] table[aria-label="Partitions"]')).not.toBeNull();
    const all = new DOMParser().parseFromString(buildReportHtml(DATA, { ...OPTIONS, scope: 'all' }), 'text/html');
    const changed = new Set(changedEntries(DATA).map((e) => e.name));
    const same = target.tables.find((t) => !changed.has(t.name))!;
    expect(all.querySelector(`details[aria-label="table ${same.name}"]`)).not.toBeNull();
    expect(doc.querySelector(`details[aria-label="table ${same.name}"]`)).toBeNull();
  });

  it('object history prints pg revision', async () => {
    mockApi({
      '/api/objects/9/history': { object: { id: 9, kind: 'materialized_view', name: 'Mv Sales(bigint)', schemaId: 7 }, revisions: [
        { revisionNo: 1, fidelity: 'full', parseError: null, firstVersion: { id: 11, versionNo: 1, uploadedAt: '2026-10-01' } },
        { revisionNo: 2, fidelity: 'full', parseError: null, firstVersion: { id: 12, versionNo: 2, uploadedAt: '2026-10-02' } },
      ] },
      '/api/schemas/7': { id: 7, name: 'sales', databaseId: 1, databaseName: 'shop' },
    });
    renderWithProviders(<ObjectHistoryPage />, { route: '/objects/9', path: '/objects/:objectId' });
    expect(await screen.findByRole('heading', { name: /materialized_view Mv Sales\(bigint\)/ })).toBeInTheDocument();
    expect(await screen.findByRole('link', { name: 'r1 → r2 비교' })).toHaveAttribute('href', '/db/1/schema/7?base=11&target=12&obj=Mv%20Sales(bigint)&kind=materialized_view');
  });

  it('upload preview counts pg warnings', async () => {
    mockApi({ '/api/tree': [] });
    renderWithProviders(<UploadDialog onClose={() => undefined} />);
    const head = "/* Database : sales */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\nSET search_path = '';\nSET check_function_bodies = false;\n";
    const input = screen.getByLabelText('파일 선택');
    await userEvent.setup().upload(input, [new File([head + 'CREATE FOO "sales"."a" (x);\n'], 'bad(db-01_5432@shop).sql'), new File([head], 'ok(db-01_5432@shop).sql')]);
    expect(await within(await screen.findByRole('group', { name: 'bad(db-01_5432@shop).sql' })).findByText('미리보기 경고 1건')).toBeInTheDocument();
    expect(within(screen.getByRole('group', { name: 'ok(db-01_5432@shop).sql' })).getByText('미리보기 이상 없음')).toBeInTheDocument();
  });

  // 카드 복사는 MySQL 과 같은 objectStatements 를 쓴다: 다른 객체 문장(의존)을 함께 고르고, 대소문자만 다른 이름은 섞지 않는다
  const HEAD = "/* Database : sales */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\nSET search_path = '';\nSET check_function_bodies = false;\n";
  const dump = (unique: string, extra = '') => `${HEAD}CREATE TABLE "sales"."Orders" (\n    "id" bigint NOT NULL,\n    "code" text NOT NULL,\n    CONSTRAINT "Orders_pkey" PRIMARY KEY (id),\n    CONSTRAINT "Orders_code_key" UNIQUE (${unique})\n);\nCREATE TABLE "sales"."orders" (\n    "id" bigint NOT NULL,\n    CONSTRAINT "orders_pkey" PRIMARY KEY (id)\n);\nCREATE TABLE "sales"."items" (\n    "id" bigint NOT NULL,\n    "order_code" text NOT NULL${extra}\n);\nALTER TABLE "sales"."items" ADD CONSTRAINT "items_fk" FOREIGN KEY (order_code) REFERENCES sales."Orders"(code);\n`;

  it('pg card copy bundles dependent statements and keeps case-distinct names apart', () => {
    const b = pgParseDump(dump('code')).model;
    const t = pgParseDump(dump('code, id', ',\n    "note" text')).model;
    const statements = pgGenerateDdl(pgDiffSchemas(b, t));
    const picked = objectStatements(statements, 'table', 'Orders');
    expect(picked.statements.length).toBeGreaterThan(0);
    expect(picked.statements.every((st) => st.object !== 'orders')).toBe(true); // 대소문자만 다른 orders 는 섞이지 않는다
    expect(objectStatements(statements, 'table', 'orders').statements).toEqual([]);
    // 키를 바꾸면 그 키를 참조하는 items 의 FK 해제·재추가 문장이 같은 묶음에 들어온다
    expect(picked.statements.filter((st) => st.object === 'items').length).toBeGreaterThanOrEqual(2);
    expect(picked.dependencies).toContain('items');
  });
});
