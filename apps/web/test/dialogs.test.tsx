import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { MigrationRevisions } from '../src/features/migration/MigrationRevisions';
import { DialogHost } from '../src/layout/DialogHost';
import { confirmByName } from '../src/lib/confirm-name';
import { askConfirm, askText, notify } from '../src/lib/dialogs';
import { downloadBlob } from '../src/lib/download';
import { HistoryPage } from '../src/pages/HistoryPage';
import { UsersPage } from '../src/pages/UsersPage';
import { answerDialog, GoTo, mockApi, renderWithProviders } from './render';

const ADMIN = { '/api/auth/me': { id: 1, username: 'admin', role: 'admin' } };
const HISTORY = { route: '/db/1/schema/7/history', path: '/db/:dbId/schema/:schemaId/history' };
const v2 = (id: number) => ({ id, versionNo: 2, uploadedAt: '2026-10-02T09:00:00Z', uploadedBy: 'admin', note: null, sourceFormat: 'md', sourceFilename: 'shop.md', changedObjects: 1 });

// 호스트는 주소를 보므로 Router 안에 둔다 (앱은 BrowserRouter, 화면 시험은 renderWithProviders)
const renderHost = () => render(<MemoryRouter><DialogHost /></MemoryRouter>);

// 이벤트 처리기 밖에서 부른 요청을 act 안에서 보내 모달이 뜬 뒤에 돌려준다. 답 Promise 는 객체로 감싸야 여기서 기다리지 않는다
async function open<T>(request: () => Promise<T>) {
  let answer!: Promise<T>;
  await act(async () => { answer = request(); });
  return { answer };
}

describe('askConfirm·askText·notify', () => {
  it('askConfirm: 확인이면 true, 취소·Escape·바깥 클릭이면 false', async () => {
    renderHost();
    const user = userEvent.setup();
    const ok = await open(() => askConfirm('지울까요?'));
    const dialog = screen.getByRole('dialog', { name: '지울까요?' });
    expect(within(dialog).getAllByRole('button').map((b) => b.textContent)).toEqual(['취소', '확인']);
    await user.click(within(dialog).getByRole('button', { name: '확인' }));
    await expect(ok.answer).resolves.toBe(true);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

    const cancelled = await open(() => askConfirm('지울까요?'));
    await user.click(screen.getByRole('button', { name: '취소' }));
    await expect(cancelled.answer).resolves.toBe(false);

    const escaped = await open(() => askConfirm('지울까요?'));
    await user.keyboard('{Escape}');
    await expect(escaped.answer).resolves.toBe(false);

    const outside = await open(() => askConfirm('지울까요?'));
    await user.click(screen.getByRole('dialog').parentElement!);
    await expect(outside.answer).resolves.toBe(false);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('askText: 확인(Enter)이면 입력값, 취소면 null. password 면 입력칸이 type="password"', async () => {
    renderHost();
    const user = userEvent.setup();
    const typed = await open(() => askText('이름을 입력하세요'));
    const input = within(screen.getByRole('dialog', { name: '이름을 입력하세요' })).getByRole('textbox');
    expect(input).toHaveFocus();
    await user.type(input, ' shop {Enter}');
    await expect(typed.answer).resolves.toBe(' shop ');

    const cancelled = await open(() => askText('새 비밀번호', { password: true }));
    expect(within(screen.getByRole('dialog')).getByLabelText('새 비밀번호')).toHaveAttribute('type', 'password');
    await user.click(screen.getByRole('button', { name: '취소' }));
    await expect(cancelled.answer).resolves.toBeNull();
  });

  it('한 번에 하나만 띄우고 뒤 요청은 줄을 선다. notify 는 확인 하나다', async () => {
    renderHost();
    const user = userEvent.setup();
    const first = await open(() => askConfirm('첫 번째'));
    const second = await open(() => notify('두 번째'));
    expect(screen.getByRole('dialog')).toHaveAccessibleName('첫 번째');
    await user.click(screen.getByRole('button', { name: '확인' }));
    await expect(first.answer).resolves.toBe(true);
    const notice = screen.getByRole('dialog', { name: '두 번째' });
    expect(within(notice).getAllByRole('button').map((b) => b.textContent)).toEqual(['확인']);
    await user.click(within(notice).getByRole('button', { name: '확인' }));
    await expect(second.answer).resolves.toBeUndefined();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('DialogHost 가 없으면 조용히 넘어가지 않고 바로 예외를 던진다', () => {
    expect(() => askConfirm('지울까요?')).toThrow('DialogHost');
  });

  it('DialogHost 가 사라지면 남은 요청은 취소로 끝난다', async () => {
    const { unmount } = renderHost();
    const pending = await open(() => askConfirm('지울까요?'));
    unmount();
    await expect(pending.answer).resolves.toBe(false);
  });
});

describe('confirmByName', () => {
  it('이름이 다르면 notify 로 알리고 false, 취소하면 알림 없이 false', async () => {
    renderHost();
    const user = userEvent.setup();
    const wrong = await open(() => confirmByName('Schema', 'shop'));
    expect(screen.getByRole('dialog')).toHaveAccessibleName(/^Schema 'shop'과\(와\) 그 아래 모든 버전·객체 이력을 삭제합니다\. 되돌릴 수 없습니다\.\s확인하려면 이름을 입력하세요\.$/);
    await answerDialog(user, '확인', 'shop2');
    const notice = await screen.findByRole('dialog', { name: '이름이 일치하지 않아 삭제하지 않았습니다' });
    await user.click(within(notice).getByRole('button', { name: '확인' }));
    await expect(wrong.answer).resolves.toBe(false);

    const cancelled = await open(() => confirmByName('Schema', 'shop'));
    await answerDialog(user, '취소');
    await expect(cancelled.answer).resolves.toBe(false);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
});

describe('확인창을 거치는 요청', () => {
  it('버전 삭제: 취소하면 DELETE 가 없고, 확인하면 DELETE 가 한 번 나간다', async () => {
    const calls = mockApi({
      ...ADMIN,
      '/api/schemas/7': { id: 7, name: 'shop', databaseId: 1, databaseName: 'db' },
      '/api/schemas/7/versions': [v2(12)],
      'DELETE /api/versions/12': { ok: true },
    });
    renderWithProviders(<HistoryPage />, HISTORY);
    const user = userEvent.setup();
    const remove = await screen.findByRole('button', { name: 'v2 삭제' });
    await user.click(remove);
    expect(await screen.findByRole('dialog', { name: 'v2을(를) 삭제할까요? 다른 버전에는 영향이 없습니다.' })).toBeInTheDocument();
    await answerDialog(user, '취소');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(calls.some((c) => c.init.method === 'DELETE')).toBe(false);
    await user.click(remove);
    await answerDialog(user, '확인');
    await waitFor(() => expect(calls.filter((c) => c.init.method === 'DELETE').map((c) => c.url)).toEqual(['/api/versions/12']));
  });

  // 처리기는 클릭한 때의 id 를 잡고 있다. 확인창이 남으면 지금 화면(스키마 8)이 아니라 예전 화면(스키마 7)의 v2 가 지워진다
  it('버전 삭제 확인창을 연 채 다른 스키마의 이력으로 옮기면 확인창을 닫고 DELETE 하지 않는다', async () => {
    const calls = mockApi({
      ...ADMIN,
      '/api/schemas/7': { id: 7, name: 'shop', databaseId: 1, databaseName: 'db' },
      '/api/schemas/8': { id: 8, name: 'other', databaseId: 1, databaseName: 'db' },
      '/api/schemas/7/versions': [v2(12)],
      '/api/schemas/8/versions': [v2(22)],
      'DELETE /api/versions/12': { ok: true },
      'DELETE /api/versions/22': { ok: true },
    });
    renderWithProviders(<><HistoryPage /><GoTo to="/db/1/schema/8/history" /></>, HISTORY);
    const user = userEvent.setup();
    await user.click(await screen.findByRole('button', { name: 'v2 삭제' }));
    expect(await screen.findByRole('dialog', { name: 'v2을(를) 삭제할까요? 다른 버전에는 영향이 없습니다.' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '이동' }));
    expect(await screen.findByRole('heading', { name: '버전 이력 · db › other' })).toBeInTheDocument();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(calls.some((c) => c.init.method === 'DELETE')).toBe(false);
  });

  it('리비전 삭제 확인창을 연 채 주소가 바뀌면 확인창을 닫고 DELETE 하지 않는다', async () => {
    const mapping = { id: 5, fromSchemaId: 1, toSchemaId: 2, revision: 2, filename: 'mapping.json', ruleCount: 19, note: null, uploadedBy: 'admin', uploadedAt: '2026-10-08T00:00:00.000Z' };
    const calls = mockApi({ '/api/migrations?from=1&to=2': [mapping], 'DELETE /api/migrations/5': { ok: true } });
    renderWithProviders(<><MigrationRevisions from={1} to={2} canEdit /><GoTo to="/db/1/schema/8" /></>, { route: '/db/1/schema/7', path: '/db/:dbId/schema/:schemaId' });
    const user = userEvent.setup();
    await user.click(await screen.findByRole('button', { name: 'r2 삭제' }));
    expect(await screen.findByRole('dialog', { name: '전환 매핑 r2을(를) 삭제할까요? 최신 리비전을 지우면 바로 이전 리비전이 적용됩니다.' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '이동' }));
    await waitFor(() => expect(screen.getByTestId('location')).toHaveTextContent('/db/1/schema/8'));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(calls.some((c) => c.init.method === 'DELETE')).toBe(false);
  });

  it('비밀번호 재설정: 입력칸이 type="password" 이고, 빈 값이면 요청이 없고, 10자 이상이면 그 값으로 바꾼다', async () => {
    const kim = { id: 2, username: 'kim', role: 'viewer', disabled: false, createdAt: '' };
    const calls = mockApi({ ...ADMIN, '/api/users': [kim], 'PATCH /api/users/2': kim });
    renderWithProviders(<UsersPage />);
    const user = userEvent.setup();
    const reset = await screen.findByRole('button', { name: 'kim 비밀번호 재설정' });
    await user.click(reset);
    const dialog = await screen.findByRole('dialog', { name: '새 비밀번호 (10자 이상)' });
    expect(within(dialog).getByLabelText('새 비밀번호 (10자 이상)')).toHaveAttribute('type', 'password');
    await answerDialog(user, '확인');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(calls.some((c) => c.init.method === 'PATCH')).toBe(false);
    await user.click(reset);
    await answerDialog(user, '확인', 'long-password-1');
    await waitFor(() => expect(calls.filter((c) => c.init.method === 'PATCH').map((c) => JSON.parse(String(c.init.body)))).toEqual([{ password: 'long-password-1' }]));
  });
});

describe('downloadBlob', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('blob URL 은 60초 뒤에 해제한다 (웹뷰가 내려받기를 늦게 시작해도 URL 이 남아 있게)', () => {
    vi.useFakeTimers();
    const revoke = vi.fn();
    vi.stubGlobal('URL', Object.assign(class extends URL {}, { createObjectURL: () => 'blob:x', revokeObjectURL: revoke }));
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    downloadBlob('shop.sql', new Blob(['x']));
    expect((click.mock.contexts[0] as HTMLAnchorElement).download).toBe('shop.sql');
    vi.advanceTimersByTime(59_999);
    expect(revoke).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(revoke).toHaveBeenCalledWith('blob:x');
  });
});
