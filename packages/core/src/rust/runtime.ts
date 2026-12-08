// Rust core(WASM) 호출 경계. Node 서버(tsx)·vitest(jsdom 포함)·브라우저가 같은 경로로 불러온다:
// base64 로 담은 WASM 바이트를 풀어 최상위 await 로 인스턴스를 만든다 (../../wasm 은 npm run build:wasm 이 만든다)
import { WASM_BASE64 } from '../../wasm/bytes.js';
import init, { __wbg_reset_state, call } from '../../wasm/tdm_core_wasm.js';

// src 타입 검사(tsconfig.src.json)는 DOM·node 타입 없이 ES2023 lib 만 쓰므로 전역 atob 이 선언되어 있지 않다.
// 실행 환경(Node 16+·브라우저)은 전역으로 제공하므로 선언만 둔다
declare function atob(data: string): string;

await init({ module_or_path: Uint8Array.from(atob(WASM_BASE64), (c) => c.charCodeAt(0)) });

type MakeError = (message: string, extra: Record<string, unknown>) => Error;
type Envelope = { ok: unknown } | { err: { kind: string; message: string; [field: string]: unknown } };

// 결과 봉투의 err.kind(TS 오류 클래스 이름) → 그 클래스로 다시 만드는 함수. 영역 래퍼(rust/<영역>.ts)가 등록한다
const errorClasses = new Map<string, MakeError>([['Error', (message, extra) => Object.assign(new Error(message), extra)]]);

export function registerErrorClass(kind: string, make: MakeError): void {
  errorClasses.set(kind, make);
}

// 인자는 JSON 으로 넘긴다 (undefined 속성은 빠지고 배열 항목은 null 이 된다)
export function callRust(name: string, args: unknown[]): unknown {
  const argsJson = JSON.stringify(args);
  let out: string;
  try {
    out = call(name, argsJson);
  } catch (cause) {
    // panic 은 트랩으로 끝나 인스턴스(메모리·스택)를 더 믿을 수 없다. 새로 만들어 다음 호출에 쓴다
    __wbg_reset_state();
    throw new Error(`core 내부 오류: ${name}`, { cause });
  }
  const envelope = JSON.parse(out) as Envelope;
  if ('ok' in envelope) return envelope.ok;
  const { kind, message, ...extra } = envelope.err;
  const make = errorClasses.get(kind);
  if (!make) throw new Error(`등록되지 않은 core 오류 종류: ${kind}: ${message}`);
  throw make(message, extra);
}
