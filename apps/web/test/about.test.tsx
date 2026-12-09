import { act, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it } from 'vitest';
import { ABOUT_EVENT, ABOUT_FLAG, UPDATE_EVENT, UPDATE_FLAG } from '../src/api/client';
import { AppShell } from '../src/layout/AppShell';
import { mockApi, renderWithProviders } from './render';

type ShellWindow = Window & Record<string, unknown>;
const shell = window as unknown as ShellWindow;

function renderShell() {
  mockApi({
    '/api/auth/me': { id: 1, username: 'teinam', role: 'admin', desktop: { lanOn: false } },
    '/api/tree': [],
    '/api/desktop/server': { on: false, port: 3000, addresses: [] },
  });
  renderWithProviders(<AppShell />);
}

afterEach(() => {
  delete shell[ABOUT_FLAG];
  delete shell[UPDATE_FLAG];
});

describe('푸터', () => {
  it('버전·만든 이·홈·GitHub 링크가 있고, 새 버전 알림은 없다', async () => {
    renderShell();
    const footer = await screen.findByRole('contentinfo');
    expect(within(footer).getByText('Created by teinam')).toBeInTheDocument();
    expect(within(footer).getByRole('link', { name: 'rastalion.dev' })).toHaveAttribute('href', 'https://rastalion.dev');
    expect(within(footer).getByRole('link', { name: 'GitHub' })).toHaveAttribute('href', 'https://github.com/TeiNam/database-diff');
    expect(within(footer).queryByRole('link', { name: /새 버전/ })).not.toBeInTheDocument();
  });

  it('셸이 새 버전을 알리면 오른쪽 끝에 릴리즈 링크가 뜬다. X.Y.Z 가 아니면 무시한다', async () => {
    renderShell();
    const footer = await screen.findByRole('contentinfo');
    act(() => {
      shell[UPDATE_FLAG] = '0.2.3<script>';
      window.dispatchEvent(new CustomEvent(UPDATE_EVENT));
    });
    expect(within(footer).queryByRole('link', { name: /새 버전/ })).not.toBeInTheDocument();
    act(() => {
      shell[UPDATE_FLAG] = '0.2.3';
      window.dispatchEvent(new CustomEvent(UPDATE_EVENT));
    });
    expect(within(footer).getByRole('link', { name: '새 버전 v0.2.3' }))
      .toHaveAttribute('href', 'https://github.com/TeiNam/database-diff/releases/tag/desktop-v0.2.3');
  });

  it('화면이 뜨기 전에 온 새 버전도 보인다', async () => {
    shell[UPDATE_FLAG] = '1.0.0';
    renderShell();
    expect(await screen.findByRole('link', { name: '새 버전 v1.0.0' })).toBeInTheDocument();
  });
});

describe('정보 창', () => {
  it('메뉴 "정보"를 누르면 열리고 닫기로 닫힌다', async () => {
    renderShell();
    await screen.findByRole('contentinfo');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    act(() => {
      shell[ABOUT_FLAG] = true;
      window.dispatchEvent(new CustomEvent(ABOUT_EVENT));
    });
    const dialog = screen.getByRole('dialog', { name: 'Database Diff' });
    expect(within(dialog).getByText('Created by teinam · PolyForm Noncommercial / Internal Use')).toBeInTheDocument();
    expect(within(dialog).getByRole('link', { name: 'GitHub' })).toHaveAttribute('target', '_blank');
    expect(within(dialog).getByRole('button', { name: '닫기' })).toHaveFocus();
    await userEvent.setup().click(within(dialog).getByRole('button', { name: '닫기' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('화면이 뜨기 전에 누른 것도 한 번만 연다', async () => {
    shell[ABOUT_FLAG] = true;
    renderShell();
    expect(await screen.findByRole('dialog', { name: 'Database Diff' })).toBeInTheDocument();
    expect(shell[ABOUT_FLAG]).toBe(false);
  });

  it('다른 모달 위에 열리면 Escape 는 정보 창만 닫는다', async () => {
    renderShell();
    const user = userEvent.setup();
    await user.click(await screen.findByRole('button', { name: '서버' }));
    act(() => {
      shell[ABOUT_FLAG] = true;
      window.dispatchEvent(new CustomEvent(ABOUT_EVENT));
    });
    expect(screen.getByRole('dialog', { name: 'Database Diff' })).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog', { name: 'Database Diff' })).not.toBeInTheDocument();
    expect(screen.getByRole('dialog', { name: '서버' })).toBeInTheDocument();
  });
});
