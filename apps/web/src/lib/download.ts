// 웹뷰(macOS WKDownload)는 내려받기를 클릭 뒤 비동기로 시작한다. 그보다 먼저 해제하면 받을 URL 이 사라진다
const REVOKE_DELAY_MS = 60_000;

// Blob 을 파일로 내려받는다
export function downloadBlob(filename: string, blob: Blob): void {
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), REVOKE_DELAY_MS);
}

// 텍스트를 파일로 내려받는다. type: Blob MIME (기본은 일반 텍스트)
export function downloadText(filename: string, text: string, type = 'text/plain;charset=utf-8'): void {
  downloadBlob(filename, new Blob([text], { type }));
}
