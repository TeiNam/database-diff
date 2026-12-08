//! 통합 테스트 공용 도우미 (apps/server/test/helpers.ts). HTTP 도우미(testApp·login·as·multipart 등)는 HTTP 셸을 옮길 때 더한다
// 테스트 파일마다 쓰는 도우미가 달라 안 쓰는 항목 경고를 끈다
#![allow(dead_code)]

use std::path::PathBuf;
use std::time::Duration;

use tdm_server::config::{Config, TrustProxy};

/// helpers.ts `TEST_CONFIG`: 메모리 DB, 쿠키 Secure 끔. 프록시는 믿지 않고 웹 dist 는 없다(API 만)
pub fn test_config() -> Config {
    Config {
        host: "127.0.0.1".into(),
        port: 0,
        data_dir: PathBuf::from(":memory:"),
        cookie_secure: false,
        session_ttl: Duration::from_secs(12 * 60 * 60),
        trust_proxy: TrustProxy::Off,
        web_dist: None,
    }
}
