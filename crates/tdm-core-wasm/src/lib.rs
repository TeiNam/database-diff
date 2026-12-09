//! tdm-core 의 WASM 경계. JS 래퍼는 packages/core/src/rust/runtime.ts
#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};

use wasm_bindgen::prelude::wasm_bindgen;

/// 테스트 전용 이름 (`@tdm/core` 에서 내보내지 않는다): 이 인스턴스를 못 쓰게 표시하고 트랩을 낸다.
/// 래퍼가 인스턴스를 새로 만들어야 다음 호출이 동작한다 (packages/core/test/runtime.test.ts)
const PANIC_FOR_TEST: &str = "__panic_for_test";
static BROKEN: AtomicBool = AtomicBool::new(false);

/// `name` 함수를 `args_json`(인자 배열 JSON)으로 불러 결과 봉투 JSON 을 돌려준다 (`tdm_core::api::call`)
#[wasm_bindgen]
pub fn call(name: &str, args_json: &str) -> String {
    if name == PANIC_FOR_TEST {
        BROKEN.store(true, Ordering::Relaxed);
    }
    assert!(
        !BROKEN.load(Ordering::Relaxed),
        "트랩 뒤 다시 만들지 않은 인스턴스"
    );
    tdm_core::api::call(name, args_json)
}
