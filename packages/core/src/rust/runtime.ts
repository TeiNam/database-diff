// Rust core(WASM) 호출 경계. Node 서버(tsx)·vitest(jsdom 포함)·브라우저가 같은 경로로 불러온다:
// base64 로 담은 WASM 바이트를 풀어 최상위 await 로 인스턴스를 만든다 (../../wasm 은 npm run build:wasm 이 만든다).
// core 입력 범위는 JSON 으로 나타낼 수 있는 값이다: 짝이 맞지 않는 서로게이트가 없는 문자열, 중첩 126 단 이하, 함수·Date·구멍 난 배열·클래스 인스턴스 없음.
// 범위 밖 값은 경계 오류('core 인자 JSON 을 읽을 수 없습니다: …')가 나거나 JSON.stringify 가 바꾼 값(Date 는 문자열, 함수는 빠짐 등)으로 계산된다.
// 서버는 신뢰 경계에서 짝 없는 서로게이트를 거른다
import { WASM_BASE64 } from '../../wasm/bytes.js';
import init, { __wbg_reset_state, call } from '../../wasm/tdm_core_wasm.js';
import { ApplyFailure, DigitLeadingNameError, DmsParseError, LexError, ParseError, UnsafeValueError } from '../errors';

// src 타입 검사(tsconfig.src.json)는 DOM·node 타입 없이 ES2023 lib 만 쓰므로 전역 atob 이 선언되어 있지 않다.
// 실행 환경(Node 16+·브라우저)은 전역으로 제공하므로 선언만 둔다
declare function atob(data: string): string;

// base64 → WASM 바이트. Uint8Array.from(문자열, 콜백)은 약 200만 자를 반복자·콜백으로 돌아 80 ms 넘게 걸려 인덱스로 채운다 (3 ms 안팎, 최종 리뷰 M-2)
function wasmBytes(): Uint8Array {
  const text = atob(WASM_BASE64);
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
  return bytes;
}

await init({ module_or_path: wasmBytes() });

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

// 인자는 JSON 으로 넘긴다 (undefined 속성은 빠지고 배열 항목은 null 이 된다)
export function callRust(name: string, args: unknown[]): unknown {
  const argsJson = JSON.stringify(args);
  let out: string;
  try {
    out = call(name, argsJson);
  } catch (trap) {
    throw trapped(name, trap);
  }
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
