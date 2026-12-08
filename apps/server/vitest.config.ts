import { defineConfig } from 'vitest/config';

// TDM_CORE_SHADOW: @tdm/core 의 Rust 로 옮긴 함수를 TS 구현과 함께 돌려 결과를 비교한다
export default defineConfig({ test: { testTimeout: 20_000, env: { TDM_CORE_SHADOW: '1' } } });
