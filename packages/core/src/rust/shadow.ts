// 옮긴 공개 함수를 Rust 로 돌린다. 그림자 모드(TDM_CORE_SHADOW=1, vitest 설정)에서는 TS 구현도 함께 돌려
// 결과나 던진 오류(클래스 이름·문구·추가 필드)가 다르면 실패시킨다. 어느 쪽이든 돌려주는 것은 Rust 결과다
import { callRust } from './runtime';

// src 타입 검사(tsconfig.src.json)에는 DOM·node 타입이 없어 전역 structuredClone 선언만 둔다 (apply/state.ts 와 같다)
declare function structuredClone<T>(value: T): T;

// 불일치 문구에 넣는 값의 최대 길이 (모델 전체가 찍히지 않게)
const MAX_SHOWN = 300;

// 호출마다 읽는다 (테스트가 vi.stubEnv 로 바꾼다). 브라우저에는 process 가 없다
const isShadow = () => (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env?.TDM_CORE_SHADOW === '1';

interface RoutedOptions<A extends unknown[], R> {
  toArgs?: (...args: A) => unknown[]; // JSON 으로 그대로 넘길 수 없는 인자(Map 등)를 바꾼다
  revive?: (value: unknown, ...args: A) => R; // Rust 결과를 TS 값으로 되돌린다 (원래 인자를 받는다)
}

type Outcome = { value: unknown } | { error: unknown };

function attempt(run: () => unknown): Outcome {
  try {
    return { value: run() };
  } catch (error) {
    return { error };
  }
}

export function routed<A extends unknown[], R>(name: string, tsImpl: (...args: A) => R, opts: RoutedOptions<A, R> = {}): (...args: A) => R {
  const viaRust = (...args: A): R => {
    const value = callRust(name, opts.toArgs ? opts.toArgs(...args) : args);
    return opts.revive ? opts.revive(value, ...args) : (value as R);
  };
  return (...args: A): R => {
    if (!isShadow()) return viaRust(...args);
    // TS 구현이 인자를 바꾸거나 인자 객체를 결과에 담아도 Rust 쪽에 번지지 않게 사본을 준다
    const ts = attempt(() => tsImpl(...structuredClone(args)));
    const rust = attempt(() => viaRust(...args));
    const diff = firstDiff(shape(ts), shape(rust), '$');
    if (diff) throw new Error(`core 그림자 불일치: ${name} ${diff.path}: ts=${show(diff.ts)} rust=${show(diff.rust)}`);
    if ('error' in rust) throw rust.error;
    return rust.value as R;
  };
}

const shape = (o: Outcome) => ('error' in o ? { throws: normalize(o.error) } : { value: normalize(o.value) });

// 그림자 비교와 같은 기준으로 두 값을 견준다: 첫 차이의 경로('$…'), 같으면 undefined (test/types-roundtrip.test.ts)
export function sameShadowValue(a: unknown, b: unknown): string | undefined {
  return firstDiff(normalize(a), normalize(b), '$')?.path;
}

// 외짝 서로게이트 (u 플래그 없이 코드 단위로 본다)
const LONE_SURROGATE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g;

// 비교용 정규화: undefined 속성은 없는 것으로, Map·Set 은 항목 배열로, Date 는 시각, RegExp 는 원문, 오류는 클래스 이름·문구·추가 필드로 본다.
// 문자열의 외짝 서로게이트는 U+FFFD 로 본다 (판정 5: Rust 문자열은 외짝을 담지 못해 U+FFFD 로 낸다).
// 유한하지 않은 수(NaN·±Infinity)는 null 로 본다 (JSON 경계와 같다: Rust 결과에서는 null 로 온다).
// 순환 참조는 표시로 바꾼다 (지금 경로에 있는 객체만 본다 — 여러 곳에서 같은 객체를 가리키는 것은 순환이 아니다)
function normalize(v: unknown, path: Set<object> = new Set()): unknown {
  if (typeof v === 'string') return v.replace(LONE_SURROGATE, '\ufffd');
  if (typeof v === 'number') return Number.isFinite(v) ? v : null;
  if (v === null || typeof v !== 'object') return v;
  if (path.has(v)) return { $circular: true };
  path.add(v);
  try {
    return normalizeObject(v, (x) => normalize(x, path));
  } finally {
    path.delete(v);
  }
}

function normalizeObject(v: object, inner: (x: unknown) => unknown): unknown {
  if (v instanceof Map || v instanceof Set || Array.isArray(v)) return [...v].map(inner);
  if (v instanceof Date) return { $date: Number.isNaN(v.getTime()) ? 'Invalid Date' : v.toISOString() };
  if (v instanceof RegExp) return { $regexp: String(v) };
  if (v instanceof Error) return { class: v.constructor.name, message: inner(v.message), ...(inner({ ...v }) as object) };
  return Object.fromEntries(
    Object.entries(v)
      .filter(([, x]) => x !== undefined)
      .map(([k, x]) => [k, inner(x)]),
  );
}

interface Diff {
  path: string;
  ts: unknown;
  rust: unknown;
}

const isRecord = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === 'object' && !Array.isArray(v);

// 첫 차이의 경로와 두 값. 배열은 순서대로, 객체는 키 이름순으로 본다 (객체 키 순서는 무시)
function firstDiff(ts: unknown, rust: unknown, path: string): Diff | undefined {
  if (Array.isArray(ts) && Array.isArray(rust)) {
    if (ts.length !== rust.length) return { path: `${path}.length`, ts: ts.length, rust: rust.length };
    for (let i = 0; i < ts.length; i++) {
      const d = firstDiff(ts[i], rust[i], `${path}[${i}]`);
      if (d) return d;
    }
    return undefined;
  }
  if (isRecord(ts) && isRecord(rust)) {
    for (const k of [...new Set([...Object.keys(ts), ...Object.keys(rust)])].sort()) {
      const d = firstDiff(ts[k], rust[k], `${path}.${k}`);
      if (d) return d;
    }
    return undefined;
  }
  return Object.is(ts, rust) || ts === rust ? undefined : { path, ts, rust };
}

// 불일치 문구용 표시. 어떤 값이 와도 던지지 않는다 (BigInt 는 "10n", 직렬화할 수 없으면 String·객체 태그)
function show(v: unknown): string {
  const text =
    textOrUndefined(() => JSON.stringify(v, (_key, x: unknown) => (typeof x === 'bigint' ? `${x}n` : x))) ??
    textOrUndefined(() => String(v)) ??
    Object.prototype.toString.call(v);
  return text.length > MAX_SHOWN ? `${text.slice(0, MAX_SHOWN)}…` : text;
}

function textOrUndefined(run: () => string | undefined): string | undefined {
  try {
    return run();
  } catch {
    return undefined;
  }
}
