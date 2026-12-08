// 확인·입력·알림 창. macOS WKWebView 는 브라우저 기본 confirm·prompt·alert 를 처리하지 않으므로(늘 false·null·무표시) 앱 안의 모달로 묻는다.
// 화면은 앱 루트의 DialogHost 가 그리고, 한 번에 하나씩 요청 순서대로 띄운다

export interface DialogRequest {
  readonly id: number;
  readonly message: string;
  readonly input?: 'text' | 'password'; // 없으면 입력칸 없이 묻는다
  readonly canCancel: boolean; // notify 는 확인 하나뿐이다
  readonly settle: (answer: string | null) => void; // 확인: 입력값(입력칸이 없으면 ''), 취소: null
}

let queue: readonly DialogRequest[] = [];
let nextId = 0;
const listeners = new Set<() => void>();

const emit = () => listeners.forEach((listener) => listener());

function ask(fields: Omit<DialogRequest, 'id' | 'settle'>): Promise<string | null> {
  // 호스트 없이 기다리면 버튼이 조용히 먹통이 된다. 그러지 않게 바로 실패한다
  if (listeners.size === 0) throw new Error('DialogHost 가 없습니다. 앱 루트(테스트는 renderWithProviders)에 <DialogHost /> 를 두세요');
  return new Promise((resolve) => {
    const request: DialogRequest = {
      ...fields,
      id: nextId++,
      settle: (answer) => {
        if (!queue.includes(request)) return; // 이미 답한 요청(두 번 누름 등)
        queue = queue.filter((r) => r !== request);
        emit();
        resolve(answer);
      },
    };
    queue = [...queue, request];
    emit();
  });
}

export function askConfirm(message: string): Promise<boolean> {
  return ask({ message, canCancel: true }).then((answer) => answer !== null);
}

export function askText(message: string, options: { password?: boolean } = {}): Promise<string | null> {
  return ask({ message, canCancel: true, input: options.password ? 'password' : 'text' });
}

export function notify(message: string): Promise<void> {
  return ask({ message, canCancel: false }).then(() => undefined);
}

// 남은 요청을 모두 취소로 끝낸다 (지우는 쪽으로 넘어가지 않게)
export function cancelDialogs(): void {
  queue.forEach((request) => request.settle(null));
}

// DialogHost 의 useSyncExternalStore 용
export function subscribeDialogs(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    // 답할 화면이 없어진 요청
    if (listeners.size === 0) cancelDialogs();
  };
}

export const currentDialog = (): DialogRequest | undefined => queue[0];
