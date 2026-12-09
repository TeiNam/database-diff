import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, within } from '@testing-library/react';
import type userEvent from '@testing-library/user-event';
import type { ReactElement } from 'react';
import { MemoryRouter, Route, Routes, useLocation, useNavigate } from 'react-router';
import { vi } from 'vitest';
import { AboutHost } from '../src/features/desktop/AboutDialog';
import { DialogHost } from '../src/layout/DialogHost';

type Handler = unknown | ((init: RequestInit, url: string) => unknown);

// fetch 를 대체한다. 키는 "METHOD /api/path?query" 또는 경로만. 값이 Response 면 그대로 돌려준다
export function mockApi(routes: Record<string, Handler>) {
  const calls: { url: string; init: RequestInit }[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit = {}) => {
    calls.push({ url, init });
    const handler = routes[`${init.method ?? 'GET'} ${url}`] ?? routes[url];
    if (handler === undefined) return json({ error: '없는 경로' }, 404);
    const body = typeof handler === 'function' ? await (handler as (i: RequestInit, u: string) => unknown)(init, url) : handler;
    // Response 는 본문을 한 번만 읽을 수 있어 호출마다 복제본을 돌려준다
    return body instanceof Response ? body.clone() : json(body, 200);
  }));
  return calls;
}

export const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

// 누르면 to 로 옮긴다. 대화상자·확인창을 연 채 주소가 바뀌는 경우(브라우저 뒤로·앞으로)를 흉내 낸다
export function GoTo({ to }: { to: string }) {
  const navigate = useNavigate();
  return <button type="button" onClick={() => navigate(to)}>이동</button>;
}

export function LocationProbe() {
  const location = useLocation();
  return <output data-testid="location">{location.pathname + location.search}</output>;
}

// 앱(App.tsx)처럼 라우트 밖에 DialogHost 를 하나 둔다
export function renderWithProviders(ui: ReactElement, { route = '/', path = '*' }: { route?: string; path?: string } = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[route]}>
        <Routes>
          <Route path={path} element={<>{ui}<LocationProbe /></>} />
        </Routes>
        <DialogHost />
        <AboutHost />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

// 앱 안 확인창(DialogHost)에 답한다. text 가 있으면 입력칸에 먼저 넣는다
export async function answerDialog(user: ReturnType<typeof userEvent.setup>, button: '확인' | '취소', text?: string) {
  const dialog = await screen.findByRole('dialog');
  if (text !== undefined) await user.type(dialog.querySelector('input')!, text);
  await user.click(within(dialog).getByRole('button', { name: button }));
}
