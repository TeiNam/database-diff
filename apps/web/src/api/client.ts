// 모든 API 호출의 단일 통로: 같은 출처 쿠키, 변경 요청 CSRF 헤더, 오류 응답 → ApiError
export class ApiError extends Error {
  constructor(readonly status: number, message: string, readonly details?: unknown) {
    super(message);
    this.name = 'ApiError';
  }
}

export const UNAUTHORIZED_EVENT = 'tdm:unauthorized';
// 데스크톱 macOS 셸이 내려받기에 실패하면 창에 보낸다 (apps/desktop/src-tauri/src/window.rs 의 DOWNLOAD_FAILED_SCRIPT)
export const DOWNLOAD_FAILED_EVENT = 'tdm:download-failed';
// 데스크톱 셸 메뉴 "정보" (menu.rs 의 ABOUT_SCRIPT). 화면이 듣기 전에 와도 놓치지 않게 셸이 window 에 표시를 남긴다
export const ABOUT_EVENT = 'tdm:about';
export const ABOUT_FLAG = '__tdmAbout';
// 데스크톱 셸이 찾은 새 버전 X.Y.Z (update.rs 의 update_script)
export const UPDATE_EVENT = 'tdm:update';
export const UPDATE_FLAG = '__tdmUpdate';
const MUTATING = new Set(['POST', 'PUT', 'PATCH', 'DELETE']);

export async function api<T>(path: string, init: { method?: string; json?: unknown; form?: FormData } = {}): Promise<T> {
  const method = init.method ?? 'GET';
  const headers: Record<string, string> = {};
  if (MUTATING.has(method)) headers['X-Requested-With'] = 'tdm';
  let body: BodyInit | undefined;
  if (init.json !== undefined) {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(init.json);
  } else if (init.form) {
    body = init.form;
  }
  const res = await fetch(`/api${path}`, { method, headers, body, credentials: 'same-origin' });
  const isJson = res.headers.get('content-type')?.includes('application/json') ?? false;
  const data = isJson ? await res.json() : undefined;
  if (!res.ok) throwApiError(res, data);
  return data as T;
}

// 오류 응답 → ApiError (401 이면 로그인 만료 이벤트도 보낸다)
function throwApiError(res: Response, data?: { error?: string; details?: unknown }): never {
  if (res.status === 401) window.dispatchEvent(new CustomEvent(UNAUTHORIZED_EVENT));
  throw new ApiError(res.status, data?.error ?? `요청을 처리하지 못했습니다 (${res.status})`, data?.details);
}

// content-disposition 의 파일 이름: filename*=UTF-8''… 우선, 없으면 filename="…"
function filenameOf(header: string | null): string {
  const star = /filename\*=UTF-8''([^;]+)/i.exec(header ?? '')?.[1];
  if (star) {
    try { return decodeURIComponent(star); } catch { /* 잘못된 인코딩이면 아래로 */ }
  }
  return /filename="([^"]*)"/i.exec(header ?? '')?.[1] ?? 'download';
}

// JSON 을 POST 하고 파일 응답을 받는다 (내보내기). 오류는 api() 와 같은 ApiError
export async function apiDownload(path: string, json: unknown): Promise<{ blob: Blob; filename: string }> {
  const res = await fetch(`/api${path}`, {
    method: 'POST',
    headers: { 'X-Requested-With': 'tdm', 'Content-Type': 'application/json' },
    body: JSON.stringify(json),
    credentials: 'same-origin',
  });
  if (!res.ok) {
    const isJson = res.headers.get('content-type')?.includes('application/json') ?? false;
    throwApiError(res, isJson ? await res.json() : undefined);
  }
  return { blob: await res.blob(), filename: filenameOf(res.headers.get('content-disposition')) };
}
