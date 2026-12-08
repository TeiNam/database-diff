//! proxy-ratelimit.test.ts. 지금은 `TRUST_PROXY 파싱` 만 옮겼다. `로그인 rate limit 키`(HTTP) 경우는 HTTP 셸을 옮길 때 이 파일에 더한다
// HTTP 경우가 쓸 도우미 (지금은 뼈대가 컴파일되는지만 본다)
mod common;

use tdm_server::config::{Config, TrustProxy, parse_trust_proxy};

/// `loadConfig({})`
const NO_ENV: [(&str, &str); 0] = [];

// describe('TRUST_PROXY 파싱')

/// 기본값과 false는 꺼짐
#[test]
fn default_and_false_are_off() {
    assert_eq!(
        Config::from_env(NO_ENV).unwrap().trust_proxy,
        TrustProxy::Off
    );
    assert_eq!(parse_trust_proxy("false"), TrustProxy::Off);
    assert_eq!(parse_trust_proxy("  "), TrustProxy::Off);
}

/// true, 정수 홉 수, IP/CIDR 목록
#[test]
fn true_integer_hops_and_ip_cidr_list() {
    assert_eq!(parse_trust_proxy("true"), TrustProxy::All);
    assert_eq!(parse_trust_proxy("2"), TrustProxy::Hops(2.0));
    assert_eq!(
        Config::from_env([("TRUST_PROXY", "10.0.0.0/8, 127.0.0.1")])
            .unwrap()
            .trust_proxy,
        TrustProxy::List("10.0.0.0/8,127.0.0.1".into())
    );
}
