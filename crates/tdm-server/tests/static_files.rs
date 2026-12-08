//! static.test.ts: 웹 정적 서빙·SPA 폴백 (정찰 §2.10, 판정 S8). 뒤의 조건부·Range 경우는 @fastify/send 동작을 직접 본다
mod common;

use std::fs;
use std::path::PathBuf;

use common::{TestApp, test_app_with, test_config};
use serde_json::json;
use tdm_server::config::Config;

/// static.test.ts `webDist()`
fn web_dist() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("임시 폴더");
    let root = dir.path().to_path_buf();
    fs::write(
        root.join("index.html"),
        r#"<!doctype html><div id="root"></div>"#,
    )
    .unwrap();
    fs::create_dir(root.join("assets")).unwrap();
    fs::write(root.join("assets").join("app.js"), "console.log(1)").unwrap();
    (dir, root)
}

fn app_with_web(root: Option<PathBuf>) -> TestApp {
    test_app_with(
        Config {
            web_dist: root,
            ..test_config()
        },
        &[],
    )
}

const NOT_FOUND: &str = "요청한 경로를 찾을 수 없습니다";

// describe('웹 정적 서빙')

/// 정적 파일·SPA 폴백·API 404 구분
#[tokio::test]
async fn static_files_spa_fallback_and_api_404_are_distinct() {
    let (_dir, root) = web_dist();
    let t = app_with_web(Some(root));
    assert!(
        t.inject("GET", "/")
            .send()
            .await
            .text()
            .contains(r#"id="root""#)
    );
    assert_eq!(
        t.inject("GET", "/assets/app.js").send().await.text(),
        "console.log(1)"
    );
    let deep = t
        .inject("GET", "/db/1/schema/2?base=1&target=2")
        .send()
        .await;
    assert_eq!(deep.status, 200);
    assert!(
        deep.header("content-type")
            .unwrap_or_default()
            .contains("text/html")
    );
    let api = t.inject("GET", "/api/nope").send().await;
    assert_eq!(api.status, 404);
    assert_eq!(api.json(), json!({"error": NOT_FOUND}));
}

/// /api 와 /api?x=1 은 SPA 폴백이 아니라 JSON 404
#[tokio::test]
async fn api_root_with_or_without_query_is_json_404() {
    let (_dir, root) = web_dist();
    let t = app_with_web(Some(root));
    for url in ["/api", "/api?x=1", "/api/", "/api/auth/me/"] {
        let res = t.inject("GET", url).send().await;
        assert_eq!(res.status, 404, "{url}");
        assert_eq!(res.json(), json!({"error": NOT_FOUND}), "{url}");
    }
}

/// CSP 가 WASM 컴파일을 허용한다
#[tokio::test]
async fn csp_allows_wasm_compilation() {
    let (_dir, root) = web_dist();
    let t = app_with_web(Some(root));
    let res = t.inject("GET", "/").send().await;
    let csp = res.header("content-security-policy").unwrap_or_default();
    assert!(
        csp.contains("script-src 'self' 'wasm-unsafe-eval'"),
        "{csp}"
    );
}

/// webDist가 없으면 API만 동작하고 다른 경로도 JSON 404
#[tokio::test]
async fn without_web_dist_other_paths_are_json_404() {
    let missing = std::env::temp_dir().join("no-such-dir-tdm");
    for root in [Some(missing), None] {
        let t = app_with_web(root);
        let res = t.inject("GET", "/").send().await;
        assert_eq!(res.status, 404);
        assert!(res.json()["error"].is_string());
    }
}

// @fastify/static·@fastify/send 경계 (정찰 §2.10 [실측])

/// /%61pi·대소문자·겹친 슬래시·/apix 는 API 가 아니라 SPA 다(isApiUrl 은 원문 URL). HEAD 는 폴백이 없다
#[tokio::test]
async fn spa_fallback_follows_raw_url_and_get_only() {
    let (_dir, root) = web_dist();
    let t = app_with_web(Some(root));
    for url in [
        "/%61pi/nope",
        "/API/tree",
        "//api/tree",
        "/apix",
        "/assets",
        "/?x=1",
    ] {
        let res = t.inject("GET", url).send().await;
        assert_eq!(res.status, 200, "{url}");
        assert!(res.text().contains(r#"id="root""#), "{url}");
    }
    let head = t.inject("HEAD", "/db/1").send().await;
    assert_eq!(head.status, 404);
    assert!(head.body.is_empty());
    let post = t.inject("POST", "/db/1").csrf().send().await;
    assert_eq!(post.status, 404);
    assert_eq!(post.json(), json!({"error": NOT_FOUND}));
    // 디코딩한 경로로 파일을 찾는다
    let encoded = t.inject("GET", "/assets/%61pp.js").send().await;
    assert_eq!(encoded.text(), "console.log(1)");
}

/// 응답 헤더: ETag 는 W/"크기-mtime"(16진), content-type 은 mime 값에 텍스트면 charset 을 붙인다
#[tokio::test]
async fn static_headers_follow_send() {
    let (_dir, root) = web_dist();
    let t = app_with_web(Some(root));
    let res = t.inject("GET", "/assets/app.js").send().await;
    assert_eq!(res.status, 200);
    assert_eq!(res.header("accept-ranges").as_deref(), Some("bytes"));
    assert_eq!(
        res.header("cache-control").as_deref(),
        Some("public, max-age=0")
    );
    assert_eq!(
        res.header("content-type").as_deref(),
        Some("application/javascript; charset=utf-8")
    );
    let etag = res.header("etag").expect("etag");
    assert!(etag.starts_with("W/\"e-"), "{etag}");
    let last_modified = res.header("last-modified").expect("last-modified");
    assert!(last_modified.ends_with(" GMT"), "{last_modified}");
    // 조건부 요청
    let cached = t
        .inject("GET", "/assets/app.js")
        .header("if-none-match", &etag)
        .send()
        .await;
    assert_eq!(cached.status, 304);
    assert!(cached.body.is_empty());
    assert_eq!(cached.header("content-type"), None);
    let no_cache = t
        .inject("GET", "/assets/app.js")
        .header("if-none-match", &etag)
        .header("cache-control", "no-cache")
        .send()
        .await;
    assert_eq!(no_cache.status, 200);
    let since = t
        .inject("GET", "/assets/app.js")
        .header("if-modified-since", "Fri, 01 Jan 2100 00:00:00 GMT")
        .send()
        .await;
    assert_eq!(since.status, 304);
    let failed = t
        .inject("GET", "/assets/app.js")
        .header("if-match", "\"nope\"")
        .send()
        .await;
    assert_eq!(failed.status, 412);
    assert_eq!(failed.json(), json!({"error": "요청을 처리할 수 없습니다"}));
}

/// Range: 하나면 206, 여러 개면 전체 200, 만족할 수 없으면 416 JSON
#[tokio::test]
async fn ranges_follow_send() {
    let (_dir, root) = web_dist();
    let t = app_with_web(Some(root));
    let range = |value: &'static str| {
        t.inject("GET", "/assets/app.js")
            .header("range", value)
            .send()
    };
    let one = range("bytes=0-3").await;
    assert_eq!(one.status, 206);
    assert_eq!(one.text(), "cons");
    assert_eq!(one.header("content-range").as_deref(), Some("bytes 0-3/14"));
    let suffix = range("bytes=-3").await;
    assert_eq!(suffix.status, 206);
    assert_eq!(
        suffix.header("content-range").as_deref(),
        Some("bytes 11-13/14")
    );
    assert_eq!(suffix.text(), "(1)");
    let many = range("bytes=0-1,5-6").await;
    assert_eq!(many.status, 200);
    assert_eq!(many.text(), "console.log(1)");
    let unsatisfiable = range("bytes=100-200").await;
    assert_eq!(unsatisfiable.status, 416);
    assert_eq!(
        unsatisfiable.json(),
        json!({"error": "요청을 처리할 수 없습니다"})
    );
    let other_unit = range("items=0-3").await;
    assert_eq!(other_unit.status, 200);
}

/// HEAD 는 GET 과 같은 상태·헤더이고 본문이 없다
#[tokio::test]
async fn head_has_get_headers_without_body() {
    let (_dir, root) = web_dist();
    let t = app_with_web(Some(root));
    let head = t.inject("HEAD", "/").send().await;
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());
    assert_eq!(head.header("content-length").as_deref(), Some("36"));
    assert_eq!(
        head.header("content-type").as_deref(),
        Some("text/html; charset=utf-8")
    );
}

/// 기동 뒤 지운 파일은 없는 경로처럼 SPA 로 간다. 점 파일은 목록에 없다
#[tokio::test]
async fn deleted_files_fall_back_and_dot_files_are_not_served() {
    let (_dir, root) = web_dist();
    fs::write(root.join(".env"), "SECRET=1").unwrap();
    fs::write(root.join("assets").join("gone.js"), "x").unwrap();
    let t = app_with_web(Some(root.clone()));
    fs::remove_file(root.join("assets").join("gone.js")).unwrap();
    let gone = t.inject("GET", "/assets/gone.js").send().await;
    assert_eq!(gone.status, 200);
    assert!(gone.text().contains(r#"id="root""#));
    let dot = t.inject("GET", "/.env").send().await;
    assert!(!dot.text().contains("SECRET"));
}
