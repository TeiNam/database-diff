//! 보안 헤더 (@fastify/helmet, app.ts helmetOptions, 정찰 §2.3). 라우팅된 응답(404·오류 포함)에 모두 붙는다
use axum::http::{HeaderMap, HeaderName, HeaderValue};

const CSP: &str = "default-src 'self';base-uri 'self';font-src 'self' https: data:;form-action 'self';frame-ancestors 'self';img-src 'self' data:;object-src 'none';script-src 'self' 'wasm-unsafe-eval';script-src-attr 'none';style-src 'self' https: 'unsafe-inline'";

/// cookieSecure 가 아니면(HTTP 모드) HSTS 와 upgrade-insecure-requests 를 뺀다
pub(crate) fn headers(cookie_secure: bool) -> HeaderMap {
    let csp = if cookie_secure {
        format!("{CSP};upgrade-insecure-requests")
    } else {
        CSP.to_owned()
    };
    let mut pairs = vec![
        ("content-security-policy", csp),
        ("cross-origin-opener-policy", "same-origin".into()),
        ("cross-origin-resource-policy", "same-origin".into()),
        ("origin-agent-cluster", "?1".into()),
        ("referrer-policy", "no-referrer".into()),
        ("x-content-type-options", "nosniff".into()),
        ("x-dns-prefetch-control", "off".into()),
        ("x-download-options", "noopen".into()),
        ("x-frame-options", "SAMEORIGIN".into()),
        ("x-permitted-cross-domain-policies", "none".into()),
        ("x-xss-protection", "0".into()),
    ];
    if cookie_secure {
        pairs.push((
            "strict-transport-security",
            "max-age=31536000; includeSubDomains".into(),
        ));
    }
    pairs
        .into_iter()
        .filter_map(|(name, value)| {
            Some((
                HeaderName::from_static(name),
                HeaderValue::from_str(&value).ok()?,
            ))
        })
        .collect()
}
