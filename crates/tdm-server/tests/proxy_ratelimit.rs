//! proxy-ratelimit.test.ts: TRUST_PROXY 파싱과 로그인 rate limit 키 (정찰 §2.6·§2.11, 판정 S1).
//! 뒤의 "세지 않는 요청"·창 헤더 경우는 TS 에 없고 골든 G7 이 가린 값(첫 요청의 reset, retry-after)을 직접 본다
mod common;

use common::{Res, TestApp, test_app, test_app_with, test_config};
use serde_json::json;
use tdm_server::app::build_app;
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

// describe('로그인 rate limit 키')

/// proxy-ratelimit.test.ts `attempt`
async fn attempt(t: &TestApp, username: &str, forwarded_for: Option<&str>) -> Res {
    let mut request = t.inject("POST", "/api/auth/login").csrf();
    if let Some(ip) = forwarded_for {
        request = request.header("x-forwarded-for", ip);
    }
    request
        .json(json!({"username": username, "password": "wrong-password"}))
        .send()
        .await
}

fn with_trust_proxy(trust_proxy: TrustProxy) -> TestApp {
    test_app_with(
        Config {
            trust_proxy,
            ..test_config()
        },
        &[],
    )
}

/// trustProxy가 켜지면 X-Forwarded-For별로 따로 제한한다
#[tokio::test]
async fn trusted_proxy_limits_each_forwarded_for_separately() {
    let t = with_trust_proxy(TrustProxy::All);
    for _ in 0..5 {
        assert_eq!(attempt(&t, "kim", Some("1.1.1.1")).await.status, 401);
    }
    assert_eq!(attempt(&t, "kim", Some("1.1.1.1")).await.status, 429);
    assert_eq!(attempt(&t, "kim", Some("2.2.2.2")).await.status, 401);
}

/// trustProxy가 꺼져 있으면 X-Forwarded-For를 무시한다
#[tokio::test]
async fn untrusted_proxy_ignores_forwarded_for() {
    let t = test_app();
    for i in 0..5 {
        attempt(&t, "kim", Some(&format!("9.9.9.{i}"))).await;
    }
    assert_eq!(attempt(&t, "kim", Some("9.9.9.99")).await.status, 429);
}

/// 같은 IP라도 사용자명이 다르면 따로 제한한다 (대소문자 무시)
#[tokio::test]
async fn same_ip_different_usernames_are_limited_separately_ignoring_case() {
    let t = test_app();
    for i in 0..5 {
        let username = if i % 2 == 1 { "Kim" } else { "kim" };
        assert_eq!(attempt(&t, username, None).await.status, 401);
    }
    assert_eq!(attempt(&t, "KIM", None).await.status, 429);
    assert_eq!(attempt(&t, "lee", None).await.status, 401);
}

// rate limit 헤더와 세지 않는 요청 (정찰 §2.6 [실측], 골든 G7 rateLimit)

fn window(
    res: &Res,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    (
        res.header("x-ratelimit-limit"),
        res.header("x-ratelimit-remaining"),
        res.header("x-ratelimit-reset"),
        res.header("retry-after"),
    )
}

/// 키의 첫 요청은 reset 60 이고, 같은 키를 다시 부를 때마다 remaining 이 준다. 429 의 retry-after 는 같은 응답의 reset 이다
#[tokio::test]
async fn window_headers_count_down_and_retry_after_equals_reset() {
    let t = test_app();
    let first = attempt(&t, "ghost", None).await;
    let some = |s: &str| Some(s.to_owned());
    assert_eq!(window(&first), (some("5"), some("4"), some("60"), None));
    for remaining in ["3", "2", "1", "0"] {
        let res = attempt(&t, "ghost", None).await;
        assert_eq!(res.status, 401);
        assert_eq!(
            res.header("x-ratelimit-remaining").as_deref(),
            Some(remaining)
        );
        assert_eq!(res.header("retry-after"), None);
    }
    for username in ["ghost", "GHOST"] {
        let blocked = attempt(&t, username, None).await;
        assert_eq!(blocked.status, 429);
        let (limit, remaining, reset, retry_after) = window(&blocked);
        assert_eq!((limit, remaining), (some("5"), some("0")));
        let reset = reset.expect("reset");
        let seconds: u32 = reset.parse().expect("초");
        assert!((1..=60).contains(&seconds), "{reset}");
        assert_eq!(retry_after.as_deref(), Some(reset.as_str()));
        assert_eq!(
            blocked.json(),
            json!({"error": "요청이 너무 많습니다. 잠시 후 다시 시도하세요"})
        );
    }
    // 다른 키(ghost2)와 사용자명 없는 키(ip)의 첫 요청도 reset 60 이다
    let other = attempt(&t, "ghost2", None).await;
    assert_eq!(window(&other), (some("5"), some("4"), some("60"), None));
    let empty = t
        .inject("POST", "/api/auth/login")
        .csrf()
        .json(json!({"username": "", "password": "x"}))
        .send()
        .await;
    assert_eq!(empty.status, 400);
    assert_eq!(window(&empty), (some("5"), some("4"), some("60"), None));
}

/// CSRF 403·깨진 JSON 400·415·서로게이트 400 은 세지 않는다. zod 400 은 센다
#[tokio::test]
async fn rejected_before_the_handler_is_not_counted() {
    let t = test_app();
    let login = || t.inject("POST", "/api/auth/login");
    let body = json!({"username": "kim", "password": "x"}).to_string();
    let csrf = login()
        .json(serde_json::from_str(&body).unwrap())
        .send()
        .await;
    let broken = login()
        .csrf()
        .header("content-type", "application/json")
        .payload(r#"{"username":"kim""#)
        .send()
        .await;
    let xml = login()
        .csrf()
        .header("content-type", "application/xml")
        .payload("<x/>")
        .send()
        .await;
    let surrogate = login()
        .csrf()
        .header("content-type", "application/json")
        .payload(r#"{"username":"kim","password":"\udc00"}"#)
        .send()
        .await;
    for (res, status) in [(&csrf, 403), (&broken, 400), (&xml, 415), (&surrogate, 400)] {
        assert_eq!(res.status, status, "{}", res.text());
        assert_eq!(res.header("x-ratelimit-limit"), None, "{status}");
    }
    // 같은 키의 첫 셈이다
    let counted = login()
        .csrf()
        .json(json!({"username": "kim", "password": ""}))
        .send()
        .await;
    assert_eq!(counted.status, 400);
    assert_eq!(
        counted.header("x-ratelimit-remaining").as_deref(),
        Some("4")
    );
    assert_eq!(
        attempt(&t, "kim", None)
            .await
            .header("x-ratelimit-remaining")
            .as_deref(),
        Some("3")
    );
}

/// 숫자 TRUST_PROXY 는 아무도 믿지 않는다 (판정 S1). 목록은 그 주소에서 온 요청만 믿는다
#[tokio::test]
async fn hop_count_trusts_nobody_and_list_trusts_listed_sockets() {
    let hops = with_trust_proxy(TrustProxy::Hops(2.0));
    for _ in 0..5 {
        attempt(&hops, "kim", Some("1.1.1.1")).await;
    }
    assert_eq!(attempt(&hops, "kim", Some("2.2.2.2")).await.status, 429);
    let list = with_trust_proxy(parse_trust_proxy("loopback"));
    for _ in 0..5 {
        attempt(&list, "kim", Some("1.1.1.1")).await;
    }
    assert_eq!(attempt(&list, "kim", Some("1.1.1.1")).await.status, 429);
    assert_eq!(attempt(&list, "kim", Some("2.2.2.2")).await.status, 401);
}

/// 목록에 IP 가 아닌 값이 있으면 기동하지 않는다 (proxy-addr 문구)
#[test]
fn invalid_trust_proxy_list_fails_startup() {
    for (raw, message) in [
        ("10.0.0.1, nope", "invalid IP address: nope"),
        ("TRUE", "invalid IP address: TRUE"),
        ("10.0.0.0/0", "invalid range on address: 10.0.0.0/0"),
        ("10.0.0.0/33", "invalid range on address: 10.0.0.0/33"),
        (
            "10.0.0.0/255.0.255.0",
            "invalid range on address: 10.0.0.0/255.0.255.0",
        ),
    ] {
        let config = Config {
            trust_proxy: parse_trust_proxy(raw),
            ..test_config()
        };
        let db = tdm_server::db::connection::open_db(":memory:").unwrap();
        let logger = tdm_server::server::Logger::new(std::io::sink());
        let ctx = std::sync::Arc::new(tdm_server::app::AppContext::new(db, config, logger));
        assert_eq!(build_app(ctx).err().as_deref(), Some(message), "{raw}");
    }
}
