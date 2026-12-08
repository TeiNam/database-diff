import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ImportDialog } from '../src/features/transfer/ImportDialog';
import { PASSPHRASE_CHARSET_HINT } from '../src/features/transfer/passphrase';
import { json, mockApi, renderWithProviders } from './render';

const PREVIEW = '/api/databases/import/preview';
const APPLY = '/api/databases/import';
const PASS = 'abcd1234!';
const schema = (schemaName: string, status: string, addedVersions: number[] = []) => ({ schemaName, status, addedVersions });
const dbReport = (over: object = {}) => ({ uid: 'u1', name: 'shop', targetName: 'shop', mode: 'append', status: 'ok', schemas: [schema('app', 'appended', [3, 4])], ...over });
const report = (databases: object[], over: object = {}) => ({ databases, dropped: [], warnings: [], addedRefs: 0, applied: false, ...over });
const choicesOf = (init: RequestInit) => (init.body as FormData).get('choices');
const passphraseOf = (init: RequestInit) => (init.body as FormData).get('passphrase');
const chooseFile = (user: ReturnType<typeof userEvent.setup>, name = 'shop.tdm') =>
  user.upload(screen.getByLabelText('파일 선택'), new File(['x'], name));
// 암호를 먼저 넣고 파일을 고른다 (파일을 고를 때 미리보기가 간다)
const pickFile = async (user: ReturnType<typeof userEvent.setup>) => {
  await user.type(screen.getByLabelText('파일 암호'), PASS);
  await chooseFile(user);
};
const previewCalls = (calls: { url: string; init: RequestInit }[]) => calls.filter((c) => c.url === PREVIEW);

describe('ImportDialog', () => {
  it('미리보기 요약을 보여 주고 가져온다', async () => {
    const dropped = '`a › s` → `shop › app` DMS 매핑';
    const calls = mockApi({
      [PREVIEW]: report([dbReport()], { dropped: [dropped] }),
      [APPLY]: report([dbReport()], { applied: true }),
    });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    expect(await screen.findByText('app: v3, v4 추가')).toBeInTheDocument();
    expect(screen.getByText(dropped)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '가져오기' }));
    expect(await screen.findByText('가져왔습니다')).toHaveAttribute('role', 'status'); // 화면 읽기 프로그램이 끝났음을 알린다
    expect(screen.getByText('shop: app: v3, v4 추가했습니다')).toBeInTheDocument();
    expect(choicesOf(calls.find((c) => c.url === APPLY)!.init)).toBe('{}');
    expect(screen.getAllByRole('button', { name: '닫기' })).toHaveLength(2); // 머리글 X 와 하단 버튼
  });

  it('덮어쓰기는 이름을 맞게 입력해야 켜진다', async () => {
    const overwrite = dbReport({ mode: 'overwrite', schemas: [schema('app', 'created', [1, 2])], removed: { schemas: 2, versions: 5 } });
    const calls = mockApi({
      [PREVIEW]: (init: RequestInit) => (choicesOf(init) === '{}' ? report([dbReport()]) : report([overwrite])),
      [APPLY]: report([overwrite], { applied: true }),
    });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    await screen.findByText('app: v3, v4 추가');
    await user.click(screen.getByRole('radio', { name: '덮어쓰기' }));
    expect(await screen.findByText('Schema 2개 · 버전 5개가 지워집니다')).toBeInTheDocument();
    const previews = previewCalls(calls);
    expect(previews).toHaveLength(2);
    expect(choicesOf(previews[1]!.init)).toBe('{"u1":{"mode":"overwrite"}}');
    const apply = screen.getByRole('button', { name: '가져오기' });
    expect(apply).toBeDisabled();
    await user.type(screen.getByLabelText('확인할 이름'), 'sho');
    expect(apply).toBeDisabled();
    await user.type(screen.getByLabelText('확인할 이름'), 'p');
    expect(apply).toBeEnabled();
    expect(previewCalls(calls)).toHaveLength(2); // 확인 이름은 미리보기를 다시 보내지 않는다
    await user.click(apply);
    await screen.findByText('가져왔습니다');
    expect(screen.getByText('`shop` 을(를) 덮어썼습니다 — Schema 2개 · 버전 5개를 지우고 Schema 1개 · 버전 2개를 넣었습니다')).toBeInTheDocument();
    expect(choicesOf(calls.find((c) => c.url === APPLY)!.init)).toBe('{"u1":{"mode":"overwrite","confirmName":"shop"}}');
  });

  it('거부 사유를 alert 로 보이고 가져오기를 막는다', async () => {
    mockApi({ [PREVIEW]: report([dbReport({ status: 'rejected', reason: '다른 서버의 파일입니다', schemas: [] })]) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    expect(await screen.findByRole('alert')).toHaveTextContent('다른 서버의 파일입니다');
    expect(screen.getByRole('button', { name: '가져오기' })).toBeDisabled();
  });

  it('이름이 겹치면 새 이름을 받는다', async () => {
    const calls = mockApi({
      [PREVIEW]: (init: RequestInit) => (choicesOf(init) === '{}'
        ? report([dbReport({ targetName: null, mode: 'create', status: 'needs-name', reason: '같은 이름의 다른 Database 가 있습니다', schemas: [schema('app', 'created', [1])] })])
        : report([dbReport({ targetName: null, mode: 'create', status: 'ok', schemas: [schema('app', 'created', [1])] })])),
      [APPLY]: report([dbReport({ targetName: null, mode: 'create', status: 'ok', schemas: [schema('app', 'created', [1])] })], { applied: true }),
    });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    const input = await screen.findByLabelText('새 이름');
    expect(screen.getByText('새 Database `shop` (Schema 1개, 버전 1개)')).toBeInTheDocument();
    expect(screen.getByText('같은 이름의 다른 Database 가 있습니다')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '가져오기' })).toBeDisabled();
    await user.type(input, 'shop-2');
    await user.tab();
    await waitFor(() => expect(previewCalls(calls)).toHaveLength(2));
    expect(choicesOf(previewCalls(calls)[1]!.init)).toBe('{"u1":{"mode":"create","name":"shop-2"}}');
    expect(await screen.findByText('새 Database `shop-2` (Schema 1개, 버전 1개)')).toBeInTheDocument();
    expect(screen.getByLabelText('새 이름')).toHaveValue('shop-2');
    await user.click(screen.getByRole('button', { name: '가져오기' }));
    expect(await screen.findByText('새 Database `shop-2` 을(를) 만들었습니다 — Schema 1개 · 버전 1개를 넣었습니다')).toBeInTheDocument();
  });

  it('덮어쓰기 미리보기가 실패하면 옛 보고서로 적용하지 못한다', async () => {
    mockApi({
      [PREVIEW]: (init: RequestInit) => (choicesOf(init) === '{}' ? report([dbReport()]) : json({ error: '서버 오류' }, 500)),
    });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    await screen.findByText('app: v3, v4 추가');
    await user.click(screen.getByRole('radio', { name: '덮어쓰기' }));
    expect(await screen.findByText('서버 오류')).toBeInTheDocument();
    await user.type(screen.getByLabelText('확인할 이름'), 'shop');
    expect(screen.queryByText(/지워집니다/)).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '가져오기' })).toBeDisabled();
  });

  it('덮어쓰기에서 입력할 대상 이름을 보여 준다', async () => {
    const overwrite = dbReport({ name: 'shop', targetName: 'shop-2', mode: 'overwrite', removed: { schemas: 1, versions: 1 } });
    mockApi({ [PREVIEW]: (init: RequestInit) => (choicesOf(init) === '{}' ? report([dbReport({ targetName: 'shop-2' })]) : report([overwrite])) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    await screen.findByText('app: v3, v4 추가');
    await user.click(screen.getByRole('radio', { name: '덮어쓰기' }));
    expect(await screen.findByText('`shop-2` 을(를) 입력하세요')).toBeInTheDocument();
  });

  it('모두 최신이어도 새로 이어질 매핑이 있으면 켜지고, 미리보기·결과에 매핑 수를 보인다', async () => {
    const upToDate = dbReport({ status: 'up-to-date', schemas: [schema('app', 'up-to-date')] });
    mockApi({
      [PREVIEW]: (init: RequestInit) => json(report([upToDate], { addedRefs: (init.body as FormData).get('choices') === '{}' ? 1 : 0 })),
      [APPLY]: report([upToDate], { addedRefs: 1, applied: true }),
    });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    await screen.findByText('app: 최신');
    expect(screen.getByText('새로 이을 매핑 1개')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '가져오기' }));
    expect(await screen.findByText('매핑 1개를 이었습니다')).toBeInTheDocument();
    expect(screen.getByText('shop: app: 이미 최신이라 그대로 두었습니다')).toBeInTheDocument();
  });

  it('모두 최신이고 매핑도 없으면 꺼진다', async () => {
    mockApi({ [PREVIEW]: report([dbReport({ status: 'up-to-date', schemas: [schema('app', 'up-to-date')] })]) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    await screen.findByText('app: 최신');
    expect(screen.queryByText(/새로 이을 매핑/)).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '가져오기' })).toBeDisabled();
  });

  it('적용이 409 면 보고서를 갱신하고 대화상자를 유지한다', async () => {
    const rejected = dbReport({ status: 'rejected', reason: '확인용 이름이 일치하지 않습니다' });
    mockApi({
      [PREVIEW]: report([dbReport()]),
      [APPLY]: json({ error: '가져올 수 없는 Database 가 있습니다', details: report([rejected]) }, 409),
    });
    const onClose = vi.fn();
    renderWithProviders(<ImportDialog onClose={onClose} />);
    const user = userEvent.setup();
    await pickFile(user);
    await user.click(await screen.findByRole('button', { name: '가져오기' }));
    expect((await screen.findAllByRole('alert')).map((e) => e.textContent).join('|')).toContain('확인용 이름이 일치하지 않습니다');
    expect(screen.getByText('가져올 수 없는 Database 가 있습니다')).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it('파일과 규칙에 맞는 암호가 있어야 미리보기를 보낸다', async () => {
    const calls = mockApi({ [PREVIEW]: report([dbReport()]) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    const pass = screen.getByLabelText('파일 암호');
    expect(pass).toHaveAttribute('type', 'password');
    expect(pass).not.toHaveAccessibleDescription(); // 파일을 고르기 전에는 암호를 청하지 않는다
    await chooseFile(user);
    expect(pass).toHaveAccessibleDescription('파일 암호를 입력하세요 (8자 이상)');
    await user.type(pass, '한글암호12345678');
    await user.tab();
    expect(pass).toHaveAccessibleDescription(PASSPHRASE_CHARSET_HINT);
    expect(previewCalls(calls)).toHaveLength(0);
    await user.clear(pass);
    await user.type(pass, PASS);
    await user.tab();
    expect(await screen.findByText('app: v3, v4 추가')).toBeInTheDocument();
    await user.click(pass);
    await user.tab(); // 바뀌지 않은 암호로 칸을 벗어나면 다시 보내지 않는다
    expect(previewCalls(calls).map((c) => passphraseOf(c.init))).toEqual([PASS]);
  });

  it('암호를 바꾸면 다시 미리보기하고 그 전에는 가져오기가 꺼진다', async () => {
    const calls = mockApi({ [PREVIEW]: report([dbReport()]), [APPLY]: report([dbReport()], { applied: true }) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    await screen.findByText('app: v3, v4 추가');
    const apply = screen.getByRole('button', { name: '가져오기' });
    expect(apply).toBeEnabled();
    await user.type(screen.getByLabelText('파일 암호'), '9');
    expect(apply).toBeDisabled();
    expect(screen.getByText('app: v3, v4 추가')).toBeInTheDocument(); // 다시 미리보기할 때까지 옛 보고서를 그대로 보인다
    await user.tab();
    await waitFor(() => expect(apply).toBeEnabled());
    expect(previewCalls(calls).map((c) => passphraseOf(c.init))).toEqual([PASS, `${PASS}9`]);
    await user.click(apply);
    await screen.findByText('가져왔습니다');
    expect(passphraseOf(calls.find((c) => c.url === APPLY)!.init)).toBe(`${PASS}9`);
  });

  it('미리보기가 실패한 뒤 같은 암호로 칸을 벗어나면 다시 미리보기한다', async () => {
    const busy = '다른 내보내기·가져오기를 처리하는 중입니다 — 잠시 뒤 다시 시도하세요';
    let count = 0;
    const calls = mockApi({ [PREVIEW]: () => (++count === 1 ? json({ error: busy }, 503) : report([dbReport()])) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    expect(await screen.findByRole('alert')).toHaveTextContent(busy);
    await user.click(screen.getByLabelText('파일 암호'));
    await user.tab(); // 값은 그대로 두고 칸을 벗어난다
    expect(await screen.findByText('app: v3, v4 추가')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '가져오기' })).toBeEnabled();
    expect(previewCalls(calls).map((c) => passphraseOf(c.init))).toEqual([PASS, PASS]);
  });

  it('틀린 암호(400) 뒤 같은 암호로 칸을 벗어나면 다시 보내지 않는다', async () => {
    const calls = mockApi({ [PREVIEW]: json({ error: '암호가 틀렸거나 파일이 손상되었습니다' }, 400) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    expect(await screen.findByRole('alert')).toHaveTextContent('암호가 틀렸거나 파일이 손상되었습니다');
    expect(screen.queryByRole('button', { name: '다시 시도' })).not.toBeInTheDocument(); // 같은 입력이면 늘 다시 나는 오류다
    await user.click(screen.getByLabelText('파일 암호'));
    await user.tab(); // 값은 그대로 두고 칸을 벗어난다
    expect(previewCalls(calls).map((c) => passphraseOf(c.init))).toEqual([PASS]);
  });

  it('503 뒤에는 다시 시도 버튼이 보이고, 누르면 다시 미리보기한다', async () => {
    const busy = '다른 내보내기·가져오기를 처리하는 중입니다 — 잠시 뒤 다시 시도하세요';
    let count = 0;
    const calls = mockApi({ [PREVIEW]: () => (++count === 1 ? json({ error: busy }, 503) : report([dbReport()])) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    expect(await screen.findByRole('alert')).toHaveTextContent(busy);
    await user.click(screen.getByRole('button', { name: '다시 시도' }));
    expect(await screen.findByText('app: v3, v4 추가')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '다시 시도' })).not.toBeInTheDocument();
    expect(previewCalls(calls).map((c) => passphraseOf(c.init))).toEqual([PASS, PASS]);
  });

  it('틀린 암호는 alert 로 보인다', async () => {
    mockApi({ [PREVIEW]: json({ error: '암호가 틀렸거나 파일이 손상되었습니다' }, 400) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    expect(await screen.findByRole('alert')).toHaveTextContent('암호가 틀렸거나 파일이 손상되었습니다');
    expect(screen.getByRole('button', { name: '가져오기' })).toBeDisabled();
  });

  it('암호가 규칙에 맞지 않을 때 고른 파일은 암호를 고친 뒤 칸을 벗어나면 미리보기한다', async () => {
    const calls = mockApi({ [PREVIEW]: report([dbReport()]) });
    renderWithProviders(<ImportDialog onClose={() => undefined} />);
    const user = userEvent.setup();
    await pickFile(user);
    await screen.findByText('app: v3, v4 추가');
    const pass = screen.getByLabelText('파일 암호');
    await user.type(pass, ' '); // 공백은 쓸 수 없다
    await chooseFile(user, 'other.tdm');
    expect(screen.queryByText('app: v3, v4 추가')).not.toBeInTheDocument();
    await user.type(pass, '{Backspace}'); // 마지막으로 보낸 암호로 되돌린다
    await user.tab();
    expect(await screen.findByText('app: v3, v4 추가')).toBeInTheDocument();
    const previews = previewCalls(calls);
    expect(previews.map((c) => passphraseOf(c.init))).toEqual([PASS, PASS]);
    expect((previews[1]!.init.body as FormData).get('files')).toHaveProperty('name', 'other.tdm');
  });
});
