import { configure, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ExportDialog } from '../src/features/transfer/ExportDialog';
import { PASSPHRASE_CHARSET_HINT, PASSPHRASE_NOTICE } from '../src/features/transfer/passphrase';
import { downloadBlob } from '../src/lib/download';
import { json, mockApi, renderWithProviders } from './render';

// jsdom 에는 URL.createObjectURL 이 없다
vi.mock('../src/lib/download', () => ({ downloadBlob: vi.fn(), downloadText: vi.fn() }));

const db = (id: number, name: string) => ({ id, name, description: null, createdAt: '2026-10-08T00:00:00.000Z', schemas: [] });
const TREE = [db(1, 'A'), db(2, 'B'), db(3, 'C')];
const PASS = 'abcd1234!';
const BASE = { '/api/tree': TREE, '/api/databases/links': [] as unknown[] };

const btn = (n: number) => screen.getByRole('button', { name: `내보내기 (${n}개)` });
async function fill(user: ReturnType<typeof userEvent.setup>, pass: string, confirm = pass) {
  await user.type(await screen.findByLabelText('암호'), pass);
  await user.type(screen.getByLabelText('암호 확인'), confirm);
}

beforeEach(() => vi.mocked(downloadBlob).mockClear());

describe('ExportDialog', () => {
  it('이어진 미선택 Database 안내 → 함께 내보내기 → 개수 갱신', async () => {
    mockApi({ ...BASE, '/api/databases/links': [[1, 3]] });
    renderWithProviders(<ExportDialog initialIds={[1]} onClose={() => undefined} />);
    const user = userEvent.setup();
    expect(screen.getByRole('dialog', { name: 'Database 내보내기' })).toBeInTheDocument();
    expect(await screen.findByText(/와 매핑이 있습니다/)).toHaveTextContent('C 와 매핑이 있습니다');
    expect(await screen.findByRole('button', { name: '내보내기 (1개)' })).toBeDisabled();
    await user.click(screen.getByRole('button', { name: '함께 내보내기' }));
    expect(btn(2)).toBeInTheDocument();
    expect(screen.queryByText(/와 매핑이 있습니다/)).not.toBeInTheDocument();
  });

  it('암호가 8자 이상이고 확인이 같아야 내보내기가 켜진다', async () => {
    mockApi(BASE);
    renderWithProviders(<ExportDialog initialIds={[1]} onClose={() => undefined} />);
    const user = userEvent.setup();
    const pass = await screen.findByLabelText('암호');
    const confirm = screen.getByLabelText('암호 확인');
    expect(await screen.findByRole('button', { name: '내보내기 (1개)' })).toBeDisabled();
    await user.type(pass, 'abc1234');
    expect(screen.getByText('암호는 8자 이상이어야 합니다')).toBeInTheDocument();
    expect(btn(1)).toBeDisabled();
    await user.type(pass, '5');
    await user.type(confirm, 'abc');
    expect(screen.getByText('암호가 서로 다릅니다')).toBeInTheDocument();
    expect(btn(1)).toBeDisabled();
    await user.type(confirm, '12345');
    expect(btn(1)).toBeEnabled();
    await user.click(screen.getByRole('checkbox', { name: 'A' }));
    expect(screen.getByRole('button', { name: '내보내기 (0개)' })).toBeDisabled();
  });

  it('한글이 든 암호는 안내를 보이고 내보내기를 켜지 않는다', async () => {
    mockApi(BASE);
    renderWithProviders(<ExportDialog initialIds={[1]} onClose={() => undefined} />);
    await fill(userEvent.setup(), '한글암호12345678');
    expect(screen.getByText(PASSPHRASE_CHARSET_HINT)).toBeInTheDocument();
    expect(btn(1)).toBeDisabled();
  });

  it('안내 문구를 보여 준다', async () => {
    mockApi(BASE);
    renderWithProviders(<ExportDialog initialIds={[1]} onClose={() => undefined} />);
    expect(await screen.findByText(PASSPHRASE_NOTICE)).toBeInTheDocument();
  });

  it('내보내기는 ids 와 암호를 POST 본문으로 보내고 서버 파일명으로 저장한 뒤 닫는다', async () => {
    const file = new Response('enc', {
      status: 200,
      headers: {
        'content-type': 'application/octet-stream',
        'content-disposition': `attachment; filename="DB-20261208-1200.tdm"; filename*=UTF-8''${encodeURIComponent('고객 DB-20261208-1200.tdm')}`,
      },
    });
    const calls = mockApi({ ...BASE, 'POST /api/databases/export': file });
    const onClose = vi.fn();
    // main.tsx 처럼 루트를 StrictMode 로 그린다 — effect 를 두 번 돌려도 열려 있는 동안에는 내려받아야 한다
    // (Route 안에 둔 StrictMode 는 effect 를 두 번 돌리지 않아 이 확인이 되지 않는다)
    configure({ reactStrictMode: true });
    renderWithProviders(<ExportDialog initialIds={[1]} onClose={onClose} />);
    configure({ reactStrictMode: false });
    const user = userEvent.setup();
    await fill(user, PASS);
    await user.click(btn(1));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    const req = calls.find((c) => c.url === '/api/databases/export')!;
    expect(req.init.method).toBe('POST');
    expect((req.init.headers as Record<string, string>)['X-Requested-With']).toBe('tdm');
    expect(JSON.parse(req.init.body as string)).toEqual({ ids: [1], passphrase: PASS });
    expect(downloadBlob).toHaveBeenCalledWith('고객 DB-20261208-1200.tdm', expect.any(Blob));
  });

  it('내보내기 실패는 alert 로 보이고 대화상자를 닫지 않는다', async () => {
    mockApi({ ...BASE, 'POST /api/databases/export': json({ error: '내보낼 파일이 가져오기 한도보다 큽니다 — Database 를 나눠서 내보내세요' }, 413) });
    const onClose = vi.fn();
    renderWithProviders(<ExportDialog initialIds={[1]} onClose={onClose} />);
    const user = userEvent.setup();
    await fill(user, PASS);
    await user.click(btn(1));
    expect(await screen.findByRole('alert')).toHaveTextContent('내보낼 파일이 가져오기 한도보다 큽니다');
    expect(onClose).not.toHaveBeenCalled();
    expect(downloadBlob).not.toHaveBeenCalled();
    expect(btn(1)).toBeEnabled();
  });

  it('요청 중에 닫으면 늦게 온 응답은 내려받지 않고 onClose 를 다시 부르지 않는다', async () => {
    let release!: () => void;
    const held = new Promise<void>((resolve) => { release = resolve; });
    const late = new Response('enc', { status: 200, headers: { 'content-type': 'application/octet-stream', 'content-disposition': 'attachment; filename="old.tdm"' } });
    mockApi({ ...BASE, 'POST /api/databases/export': async () => { await held; return late; } });
    const onClose = vi.fn();
    const view = renderWithProviders(<ExportDialog initialIds={[1]} onClose={onClose} />);
    const user = userEvent.setup();
    await fill(user, PASS);
    await user.click(btn(1));
    await user.click(screen.getAllByRole('button', { name: '닫기' })[0]!); // 응답이 오기 전에 머리글 X 로 닫는다
    expect(onClose).toHaveBeenCalledTimes(1);
    view.unmount(); // 부모가 대화상자를 내린다 (HomePage 의 setExportIds(undefined))
    release();
    await new Promise((r) => setTimeout(r, 0));
    expect(downloadBlob).not.toHaveBeenCalled();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('Tab 순환에 내보내기 버튼이 마지막 요소로 포함된다', async () => {
    mockApi(BASE);
    renderWithProviders(<ExportDialog initialIds={[1]} onClose={() => undefined} />);
    const user = userEvent.setup();
    await fill(user, PASS);
    const last = btn(1);
    const first = screen.getAllByRole('button', { name: '닫기' })[0]!; // DOM 순서상 첫 요소는 머리글 X 버튼
    last.focus();
    await user.tab();
    expect(first).toHaveFocus();
    await user.tab({ shift: true });
    expect(last).toHaveFocus();
  });
});
