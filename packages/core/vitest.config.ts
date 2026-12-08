import { defineConfig } from 'vitest/config';

// TDM_CORE_SHADOW: Rust 로 옮긴 함수를 TS 구현과 함께 돌려 결과를 비교한다 (src/rust/shadow.ts)
export default defineConfig({ test: { testTimeout: 60_000, env: { TDM_CORE_SHADOW: '1' } } });
