// Rust core(WASM) 호출 경계. Node 서버(tsx)·vitest(jsdom 포함)·브라우저가 같은 경로로 불러온다:
// base64 로 담은 WASM 바이트를 풀어 최상위 await 로 인스턴스를 만든다 (../../wasm 은 npm run build:wasm 이 만든다).
// core 입력 범위는 JSON 으로 나타낼 수 있는 값이다: 짝이 맞지 않는 서로게이트가 없는 문자열, 중첩 126 단 이하, 함수·Date·구멍 난 배열·클래스 인스턴스 없음.
// 범위 밖 값은 경계 오류('core 인자 JSON 을 읽을 수 없습니다: …')가 나거나 JSON.stringify 가 바꾼 값(Date 는 문자열, 함수는 빠짐 등)으로 계산된다.
// 서버는 신뢰 경계에서 짝 없는 서로게이트를 거른다
import { WASM_BASE64 } from '../../wasm/bytes.js';
import init, { __wbg_reset_state, call, initSync } from '../../wasm/tdm_core_wasm.js';
import { ApplyFailure, DigitLeadingNameError, DmsParseError, LexError, ParseError, UnsafeValueError } from '../errors';

// src 타입 검사(tsconfig.src.json)는 DOM·node 타입 없이 ES2023 lib 만 쓰므로 전역 atob 이 선언되어 있지 않다.
// 실행 환경(Node 16+·브라우저)은 전역으로 제공하므로 선언만 둔다
declare function atob(data: string): string;
// WebAssembly 전역도 같은 까닭으로 선언되어 있지 않다. 쓰는 것만 선언한다
declare const WebAssembly: { compile(bytes: Uint8Array): Promise<object> };

// base64 → WASM 바이트. Uint8Array.from(문자열, 콜백)은 약 200만 자를 반복자·콜백으로 돌아 80 ms 넘게 걸려 인덱스로 채운다 (3 ms 안팎, 최종 리뷰 M-2)
function wasmBytes(): Uint8Array {
  const text = atob(WASM_BASE64);
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
  return bytes;
}

// 모듈은 한 번만 컴파일한다. 인스턴스를 새로 만들 때(트랩 뒤·메모리가 클 때) __wbg_reset_state 는 이 모듈로 인스턴스만 만든다 — base64 를 다시 풀지 않는다
const wasmModule = await WebAssembly.compile(wasmBytes());
await init({ module_or_path: wasmModule });

// WASM 메모리는 늘기만 하고 줄지 않는다. 호출이 끝났을 때 이보다 크면 인스턴스를 새로 만들어, 큰 호출 한 번의 최고점이 프로세스·탭에 남지 않게 한다 (최종 리뷰 I-2).
// shortcut: 버린 인스턴스의 메모리는 GC 가 거둘 때까지 남고 문턱을 넘는 호출은 메모리를 처음부터 다시 늘린다 — 큰 호출이 잇따르면 GC 전까지 RSS 가 더 높고
// 호출이 느리다(final-fix-report I-2). 그것이 문제가 되면 호출이 없는 동안에만 새로 만들게 바꾼다
const WASM_MEMORY_RESET_BYTES = 256 * 1024 * 1024;

// 지금 인스턴스의 메모리 바이트 수. 인스턴스를 새로 만들면 exports 가 바뀌므로 init 결과를 들고 있지 않고 initSync 로 받는다 (인스턴스가 있으면 만들지 않고 그것을 돌려준다)
export const wasmMemoryBytes = (): number => initSync({ module: wasmModule }).memory.buffer.byteLength;

type MakeError = (message: string, extra: Record<string, unknown>) => Error;
type Envelope = { ok: unknown } | { err: { kind: string; message: string; [field: string]: unknown } };

// 결과 봉투의 err.kind(TS 오류 클래스 이름) → 그 클래스. 추가 필드는 만든 오류에 붙인다.
// 이름은 문자열로 적는다 (웹 빌드는 클래스 이름을 줄인다). 생성자가 다른 오류는 registerErrorClass 로 더한다
const ERROR_CLASSES: [string, new (message: string) => Error][] = [
  ['Error', Error],
  ['ParseError', ParseError],
  ['DigitLeadingNameError', DigitLeadingNameError],
  ['LexError', LexError],
  ['UnsafeValueError', UnsafeValueError],
  ['DmsParseError', DmsParseError],
  ['ApplyFailure', ApplyFailure],
];
const errorClasses = new Map<string, MakeError>(ERROR_CLASSES.map(([kind, Class]) => [kind, (message, extra) => Object.assign(new Class(message), extra)]));

export function registerErrorClass(kind: string, make: MakeError): void {
  errorClasses.set(kind, make);
}

// 인자는 JSON 으로 넘긴다 (undefined 속성은 빠지고 배열 항목은 null 이 된다). memoryResetBytes 는 시험이 낮춘다
export function callRust(name: string, args: unknown[], memoryResetBytes = WASM_MEMORY_RESET_BYTES): unknown {
  const argsJson = JSON.stringify(args);
  let out: string;
  try {
    out = call(name, argsJson);
  } catch (trap) {
    throw trapped(name, trap);
  }
  if (wasmMemoryBytes() > memoryResetBytes) releaseMemory();
  const envelope = JSON.parse(out) as Envelope;
  if ('ok' in envelope) return envelope.ok;
  const { kind, message, ...extra } = envelope.err;
  const make = errorClasses.get(kind);
  if (!make) throw new Error(`등록되지 않은 core 오류 종류: ${kind}: ${message}`);
  throw make(message, extra);
}

// 공개 함수 하나의 래퍼: 인자를 그대로 Rust 로 넘긴다. revive 는 Rust 결과를 TS 값으로 되돌린다 (원래 인자를 받는다 — 입력 객체 그대로 돌려줄 때)
export function routed<A extends unknown[], R>(name: string, revive?: (value: unknown, ...args: A) => R): (...args: A) => R {
  return (...args: A): R => {
    const value = callRust(name, args);
    return revive ? revive(value, ...args) : (value as R);
  };
}

// 큰 호출 뒤 메모리를 돌려준다: 트랩 복구와 같은 길(__wbg_reset_state)로 인스턴스를 새로 만든다. 결과(out)는 이미 JS 문자열이라 그대로다.
// 다시 만들지 못해도 옛 인스턴스는 멀쩡하므로(메모리만 크다) 이 호출의 결과를 버리지 않는다 — 다음 호출이 다시 해 본다
function releaseMemory(): void {
  try {
    __wbg_reset_state();
  } catch {
    // 위의 까닭으로 오류를 올리지 않는다: 올리면 메모리를 돌려주지 못한 뒤의 호출이 모두 실패한다
  }
}

// panic 은 트랩으로 끝나 인스턴스(메모리·스택)를 더 믿을 수 없다. 새로 만들어 다음 호출에 쓴다
function trapped(name: string, trap: unknown): Error {
  const error = new Error(`core 내부 오류: ${name}`, { cause: trap });
  try {
    __wbg_reset_state();
  } catch (resetError) {
    // 다시 만들지 못하면 다음 호출도 실패한다. 트랩(cause)과 함께 남긴다
    return Object.assign(error, { resetError });
  }
  return error;
}
