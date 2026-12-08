#!/usr/bin/env node
// Rust core(crates/tdm-core-wasm)를 WASM 으로 빌드해 packages/core/wasm 에 둔다 (npm run build:wasm).
//   1. cargo build --release --target wasm32-unknown-unknown -p tdm-core-wasm
//   2. wasm-bindgen --target web: JS 경계 코드. 트랩 뒤 인스턴스를 다시 만드는 __wbg_reset_state 를 함께 만든다
//   3. bytes.js: WASM 바이트를 base64 로 담는다. Node 서버·vitest·브라우저가 파일 읽기·fetch 없이 같은 경로로 불러온다
// 산출물에 로컬 절대 경로가 남지 않게 저장소·CARGO_HOME 경로를 바꿔 적는다 (panic 위치 문자열 등)
import { execFileSync } from 'node:child_process';
import { readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

// crates/tdm-core-wasm/Cargo.toml 의 wasm-bindgen 크레이트와 같은 판이어야 한다
const WASM_BINDGEN_VERSION = '0.2.130';

const root = join(import.meta.dirname, '..');
const outDir = join(root, 'packages/core/wasm');
const cargoHome = process.env.CARGO_HOME || join(homedir(), '.cargo');

function installedWasmBindgen() {
  try {
    return execFileSync('wasm-bindgen', ['--version'], { encoding: 'utf8' }).trim();
  } catch {
    return undefined; // 없음
  }
}

const found = installedWasmBindgen();
if (found !== `wasm-bindgen ${WASM_BINDGEN_VERSION}`) {
  console.error(`wasm-bindgen ${WASM_BINDGEN_VERSION} 이 필요합니다 (지금: ${found ?? '없음'}).`);
  console.error(`설치: cargo install wasm-bindgen-cli --version ${WASM_BINDGEN_VERSION} --locked`);
  process.exit(1);
}

execFileSync('cargo', ['build', '--release', '--target', 'wasm32-unknown-unknown', '-p', 'tdm-core-wasm'], {
  cwd: root,
  stdio: 'inherit',
  // RUSTFLAGS 와 같지만 경로에 공백이 있어도 안전하다 (0x1f 로 구분)
  env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: [`--remap-path-prefix=${root}=.`, `--remap-path-prefix=${cargoHome}=cargo`].join('\x1f') },
});
execFileSync(
  'wasm-bindgen',
  ['--target', 'web', '--omit-default-module-path', '--experimental-reset-state-function', '--out-dir', outDir, join(root, 'target/wasm32-unknown-unknown/release/tdm_core_wasm.wasm')],
  { stdio: 'inherit' },
);

// 바이트는 bytes.js 에 담았으니 .wasm 파일은 지운다 (웹 dist·Docker 이미지에 두 벌 들어가지 않게)
const wasmFile = join(outDir, 'tdm_core_wasm_bg.wasm');
const base64 = readFileSync(wasmFile).toString('base64');
rmSync(wasmFile);
rmSync(`${wasmFile}.d.ts`);
writeFileSync(join(outDir, 'bytes.js'), `// npm run build:wasm 이 만든다 (scripts/build-wasm.mjs)\nexport const WASM_BASE64 = '${base64}';\n`);
writeFileSync(join(outDir, 'bytes.d.ts'), 'export declare const WASM_BASE64: string;\n');
