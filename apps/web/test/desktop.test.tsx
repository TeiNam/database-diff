import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { LAN_STATUS_POLL_MS } from '../src/api/hooks';
import { AppShell } from '../src/layout/AppShell';
import { UsersPage } from '../src/pages/UsersPage';
import { json, mockApi, renderWithProviders } from './render';

const RISK_NOTICE = '서버를 켜면 같은 네트워크의 누구나 로그인 화면에 접속할 수 있습니다. 로그인 비밀번호·세션 쿠키·.tdm 파일 암호·DDL 은 암호화되지 않은 HTTP 로 오갑니다. 믿을 수 있는 네트워크에서만 켜세요.';
const LOCAL_USER = { id: 1, username: 'teinam', role: 'admin' };
const addressOf = (port: number) => ({ name: 'en0', url: `http://192.168.0.10:${port}` });

// 로컬 리스너 흉내: PUT 이 성공하면 서버 상태와 me.desktop.lanOn 이 함께 바뀐다
function mockDesktop(initial: { on: boolean; port: number }) {
  let state = initial;
  const view = () => ({ ...state, addresses: state.on ? [addressOf(state.port)] : [] });
  return mockApi({
    '/api/auth/me': () => ({ ...LOCAL_USER, desktop: { lanOn: state.on } }),
    '/api/tree': [],
    '/api/desktop/server': view,
    'PUT /api/desktop/server': (init: RequestInit) => {
      const body = JSON.parse(String(init.body)) as { on: boolean; port?: number };
      state = { on: body.on, port: body.port ?? state.port };
      return view();
    },
  });
}

async function openServerDialog(user: ReturnType<typeof userEvent.setup>, label: '서버' | '서버 켜짐') {
  await user.click(await screen.findByRole('button', { name: label }));
  return screen.getByRole('dialog', { name: '서버' });
}

const putBodies = (calls: ReturnType<typeof mockApi>) =>
  calls.filter((c) => c.init.method === 'PUT' && c.url === '/api/desktop/server').map((c) => JSON.parse(String(c.init.body)));

describe('서버판 상단바', () => {
  it('로그아웃이 있고 서버 버튼이 없다', async () => {
    mockApi({ '/api/auth/me': { id: 1, username: 'boss', role: 'admin' }, '/api/tree': [] });
    renderWithProviders(<AppShell />);
    expect(await screen.findByRole('button', { name: '로그아웃' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /서버/ })).not.toBeInTheDocument();
    expect(screen.getByRole('link', { name: '계정 관리' })).toBeInTheDocument();
    // 서버판은 웹 그대로다 (OS 앱다운 커서 등은 데스크톱 창에서만)
    expect(document.documentElement).not.toHaveAttribute('data-desktop');
  });
});

describe('데스크톱 상단바와 서버 설정', () => {
  it('로그아웃이 없고 서버 버튼이 있다. LAN 이 꺼져 있으면 계정 관리 아이콘이 없다', async () => {
    mockDesktop({ on: false, port: 3000 });
    renderWithProviders(<AppShell />);
    expect(await screen.findByRole('button', { name: '서버' })).toBeInTheDocument();
    expect(screen.getByText('teinam')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '로그아웃' })).not.toBeInTheDocument();
    expect(screen.queryByRole('link', { name: '계정 관리' })).not.toBeInTheDocument();
    expect(document.documentElement).toHaveAttribute('data-desktop');
  });

  it('켜기를 누르면 PUT { on: true, port: 3000 } 이 나가고, 켜지면 접속 주소를 복사할 수 있다', async () => {
    const calls = mockDesktop({ on: false, port: 3000 });
    renderWithProviders(<AppShell />);
    const user = userEvent.setup();
    // userEvent.setup() 이 clipboard 를 바꿔 끼우므로 그 뒤에 stub 한다
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    const dialog = await openServerDialog(user, '서버');
    expect(within(dialog).getByText(RISK_NOTICE)).toBeInTheDocument();
    expect(within(dialog).getByLabelText('포트')).toHaveValue(3000);
    const on = within(dialog).getByRole('button', { name: '켜기' });
    await waitFor(() => expect(on).toBeEnabled());
    await user.click(on);
    expect(await within(dialog).findByRole('button', { name: '끄기' })).toBeInTheDocument();
    expect(putBodies(calls)).toEqual([{ on: true, port: 3000 }]);
    expect(calls.find((c) => c.init.method === 'PUT')!.init.headers).toMatchObject({ 'X-Requested-With': 'tdm' });
    // me 를 다시 불러 상단바 표시와 계정 관리 아이콘이 바뀐다
    expect(await screen.findByRole('button', { name: '서버 켜짐' })).toBeInTheDocument();
    expect(screen.getByRole('link', { name: '계정 관리' })).toBeInTheDocument();
    const list = within(dialog).getByRole('list', { name: '접속 주소' });
    expect(within(list).getByText('http://192.168.0.10:3000')).toBeInTheDocument();
    const copy = within(list).getByRole('button', { name: 'http://192.168.0.10:3000 복사' });
    await user.click(copy);
    expect(writeText).toHaveBeenCalledWith('http://192.168.0.10:3000');
    await waitFor(() => expect(copy).toHaveTextContent('복사됨'));
  });

  it('대화상자의 설명은 위험 안내다: 로그인 비밀번호·세션 쿠키·.tdm 파일 암호·DDL 이 평문 HTTP 로 오간다', async () => {
    mockDesktop({ on: false, port: 3000 });
    renderWithProviders(<AppShell />);
    const dialog = await openServerDialog(userEvent.setup(), '서버');
    expect(dialog).toHaveAccessibleDescription(RISK_NOTICE);
  });

  it('켜지 못하면 서버 문구(409)를 그대로 보여 준다', async () => {
    mockApi({
      '/api/auth/me': { ...LOCAL_USER, desktop: { lanOn: false } },
      '/api/tree': [],
      '/api/desktop/server': { on: false, port: 3000, addresses: [] },
      'PUT /api/desktop/server': json({ error: '포트 3000 을(를) 열 수 없습니다' }, 409),
    });
    renderWithProviders(<AppShell />);
    const user = userEvent.setup();
    const dialog = await openServerDialog(user, '서버');
    const on = within(dialog).getByRole('button', { name: '켜기' });
    await waitFor(() => expect(on).toBeEnabled());
    await user.click(on);
    expect(await within(dialog).findByText('포트 3000 을(를) 열 수 없습니다')).toHaveAttribute('role', 'alert');
    expect(within(dialog).getByRole('button', { name: '켜기' })).toBeEnabled();
    expect(screen.getByRole('button', { name: '서버' })).toBeInTheDocument();
  });

  it('켜기가 실패해도 me 와 서버 상태를 다시 읽는다(LAN 이 열렸으면 상단바와 대화상자가 켜짐을 보인다)', async () => {
    let lanOn = false;
    mockApi({
      '/api/auth/me': () => ({ ...LOCAL_USER, desktop: { lanOn } }),
      '/api/tree': [],
      '/api/desktop/server': () => ({ on: lanOn, port: 3000, addresses: lanOn ? [addressOf(3000)] : [] }),
      // LAN 은 열었지만 그 뒤 단계에서 실패한 응답
      'PUT /api/desktop/server': () => {
        lanOn = true;
        return json({ error: '설정을 저장하지 못했습니다' }, 500);
      },
    });
    renderWithProviders(<AppShell />);
    const user = userEvent.setup();
    const dialog = await openServerDialog(user, '서버');
    const on = within(dialog).getByRole('button', { name: '켜기' });
    await waitFor(() => expect(on).toBeEnabled());
    await user.click(on);
    expect(await within(dialog).findByText('설정을 저장하지 못했습니다')).toHaveAttribute('role', 'alert');
    expect(await screen.findByRole('button', { name: '서버 켜짐' })).toBeInTheDocument();
    expect(await within(dialog).findByRole('button', { name: '끄기' })).toBeInTheDocument();
  });

  it('켜져 있으면 GET 의 포트를 보여 주고, 끄기를 누르면 PUT { on: false } 가 나간다', async () => {
    const calls = mockDesktop({ on: true, port: 4000 });
    renderWithProviders(<AppShell />);
    const user = userEvent.setup();
    const dialog = await openServerDialog(user, '서버 켜짐');
    await waitFor(() => expect(within(dialog).getByLabelText('포트')).toHaveValue(4000));
    await user.click(await within(dialog).findByRole('button', { name: '끄기' }));
    expect(await within(dialog).findByRole('button', { name: '켜기' })).toBeInTheDocument();
    expect(putBodies(calls)).toEqual([{ on: false }]);
    expect(within(dialog).queryByRole('list', { name: '접속 주소' })).not.toBeInTheDocument();
    expect(await screen.findByRole('button', { name: '서버' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: '계정 관리' })).not.toBeInTheDocument();
  });
});

// 트레이(창 밖)는 LAN 을 끌 수만 있다. 켜져 있는 동안만 me 를 다시 읽어 상단바가 실제 상태를 따른다
describe('LAN 상태 다시 읽기', () => {
  // 주기 재조회(setInterval)만 가짜 시계로 돌린다. react-query 의 화면 알림과 findBy 는 실제 시간으로 둔다
  beforeEach(() => vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] }));
  afterEach(() => vi.useRealTimers());
  const meCalls = (calls: ReturnType<typeof mockApi>) => calls.filter((c) => c.url === '/api/auth/me').length;
  const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

  it('LAN 이 켜져 있으면 주기마다 me 를 다시 읽어, 창 밖에서 끈 것을 상단바가 따른다', async () => {
    let lanOn = true;
    mockApi({ '/api/auth/me': () => ({ ...LOCAL_USER, desktop: { lanOn } }), '/api/tree': [] });
    renderWithProviders(<AppShell />);
    expect(await screen.findByRole('button', { name: '서버 켜짐' })).toBeInTheDocument();
    expect(screen.getByRole('link', { name: '계정 관리' })).toBeInTheDocument();
    lanOn = false; // 트레이의 "서버 끄기"
    await advance(LAN_STATUS_POLL_MS);
    expect(await screen.findByRole('button', { name: '서버' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: '계정 관리' })).not.toBeInTheDocument();
  });

  it('열린 서버 대화상자도 켜져 있는 동안 다시 읽어, 창 밖에서 끈 것을 따른다', async () => {
    let lanOn = true;
    mockApi({
      '/api/auth/me': () => ({ ...LOCAL_USER, desktop: { lanOn } }),
      '/api/tree': [],
      '/api/desktop/server': () => ({ on: lanOn, port: 3000, addresses: lanOn ? [addressOf(3000)] : [] }),
    });
    renderWithProviders(<AppShell />);
    const dialog = await openServerDialog(userEvent.setup(), '서버 켜짐');
    expect(await within(dialog).findByRole('button', { name: '끄기' })).toBeInTheDocument();
    expect(within(dialog).getByRole('list', { name: '접속 주소' })).toBeInTheDocument();
    lanOn = false; // 트레이의 "서버 끄기"
    await advance(LAN_STATUS_POLL_MS);
    expect(await within(dialog).findByRole('button', { name: '켜기' })).toBeInTheDocument();
    expect(within(dialog).queryByRole('list', { name: '접속 주소' })).not.toBeInTheDocument();
  });

  it.each([
    ['데스크톱에서 LAN 이 꺼져 있으면', { ...LOCAL_USER, desktop: { lanOn: false } }],
    ['서버판이면', { id: 1, username: 'boss', role: 'admin' }],
  ])('%s me 를 다시 읽지 않는다', async (_label, me) => {
    const calls = mockApi({ '/api/auth/me': me, '/api/tree': [] });
    renderWithProviders(<AppShell />);
    expect(await screen.findByText(me.username)).toBeInTheDocument();
    expect(meCalls(calls)).toBe(1);
    await advance(LAN_STATUS_POLL_MS * 3);
    expect(meCalls(calls)).toBe(1);
  });
});

describe('데스크톱 계정 관리', () => {
  it('역할 선택지에 admin 이 없다(로컬 사용자 줄은 지금 역할을 그대로 보인다)', async () => {
    mockApi({
      '/api/auth/me': { ...LOCAL_USER, desktop: { lanOn: true } },
      '/api/users': [{ ...LOCAL_USER, disabled: false, createdAt: '' }, { id: 2, username: 'kim', role: 'viewer', disabled: false, createdAt: '' }],
    });
    renderWithProviders(<UsersPage />);
    const options = (select: HTMLElement) => within(select).getAllByRole('option').map((o) => o.textContent);
    expect(options(await screen.findByLabelText('kim 역할'))).toEqual(['viewer', 'dba']);
    expect(options(screen.getByLabelText('역할'))).toEqual(['viewer', 'dba']);
    expect(screen.getByLabelText('teinam 역할')).toHaveValue('admin');
  });

  it('LAN 이 꺼져 있으면 안내를 보여 주고 목록을 부르지 않는다', async () => {
    const calls = mockApi({ '/api/auth/me': { ...LOCAL_USER, desktop: { lanOn: false } } });
    renderWithProviders(<UsersPage />);
    expect(await screen.findByText('서버를 켜면 계정을 관리할 수 있습니다.')).toBeInTheDocument();
    expect(calls.some((c) => c.url === '/api/users')).toBe(false);
  });
});

describe('데스크톱 내려받기 실패', () => {
  it('셸이 실패 이벤트를 보내면 배너로 알리고, 닫기를 누르면 사라진다', async () => {
    mockDesktop({ on: false, port: 3000 });
    renderWithProviders(<AppShell />);
    await screen.findByRole('button', { name: '서버' });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    // 셸(apps/desktop window.rs 의 DOWNLOAD_FAILED_SCRIPT)이 eval 하는 것과 같은 JS
    act(() => {
      window.dispatchEvent(new CustomEvent('tdm:download-failed'));
    });
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('내려받기에 실패했습니다. 다운로드 폴더의 권한과 남은 공간을 확인하세요');
    await userEvent.setup().click(within(alert).getByRole('button', { name: '닫기' }));
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
});

describe('서버 대화상자 포트 검사', () => {
  const PORT_INVALID = '포트는 1–65535 사이의 정수입니다';

  it.each(['', '0', '70000', '3.5'])('포트가 %j 이면 PUT 을 보내지 않고 조건을 보인다. 3000 으로 고치면 보낸다', async (value) => {
    const calls = mockDesktop({ on: false, port: 3000 });
    renderWithProviders(<AppShell />);
    const user = userEvent.setup();
    const dialog = await openServerDialog(user, '서버');
    const on = within(dialog).getByRole('button', { name: '켜기' });
    await waitFor(() => expect(on).toBeEnabled());
    const input = within(dialog).getByLabelText<HTMLInputElement>('포트');
    await user.clear(input);
    if (value) await user.type(input, value);
    expect(input.value).toBe(value);
    await user.click(on);
    expect(within(dialog).getByRole('alert')).toHaveTextContent(PORT_INVALID);
    expect(putBodies(calls)).toEqual([]);
    await user.clear(input);
    await user.type(input, '3000');
    await user.click(on);
    expect(await within(dialog).findByRole('button', { name: '끄기' })).toBeInTheDocument();
    expect(putBodies(calls)).toEqual([{ on: true, port: 3000 }]);
    expect(within(dialog).queryByText(PORT_INVALID)).not.toBeInTheDocument();
  });
});
