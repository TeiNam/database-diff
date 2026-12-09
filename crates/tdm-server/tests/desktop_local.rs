//! 데스크톱 로컬 리스너 (3단계 계획 Task 2, 설계 §6.2·판정 D3·D4): Host 검사 → 실행 토큰 쿠키 → CSRF → 라우트.
//! 신원은 늘 로컬 사용자(admin)이고 로그인·로그아웃이 없다. `/api/desktop/server` 로 LAN 을 켜고 끈다(시험은 127.0.0.1 에만 연다).
//! desktop.json 은 깨져 있으면 기본값이고, 실패한 PUT 은 LAN·desktop.json·세션을 바꾸지 않는다
mod common;

use std::fs;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use common::desktop::{
    Desktop, LOCAL_PORT, LOOPBACK, accepts, desktop, desktop_with, free_port, within_deadline,
};
use common::{Buf, inject, test_config};
use serde_json::{Value, json};
use tdm_server::auth::session::create_session;
use tdm_server::config::Config;
use tdm_server::desktop::LanStatus;
use tdm_server::desktop::config_file::{DesktopConfig, load, save};
use tdm_server::server::Logger;
use tdm_server::time::now_ms;

const HOST_DENIED: &str = "허용되지 않은 호스트입니다";
const APP_ONLY: &str = "데스크톱 앱 창에서만 열 수 있습니다";

fn error(message: &str) -> Value {
    json!({"error": message})
}

/// 빈 포트를 하나 잡아 두고 그 번호를 준다 (LAN 이 열 수 없는 포트)
fn busy_port() -> (TcpListener, u16) {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// viewer 의 유효한 세션 쿠키 (`tdm_session=<값>`)
fn viewer_session(d: &Desktop) -> String {
    let id = d.lan.seed_user("viewer", "viewer");
    let ttl = d.lan.ctx.session_ttl_ms();
    let token = create_session(&d.lan.ctx.db.lock(), id, ttl, now_ms()).unwrap();
    format!("tdm_session={token}")
}

// Host 검사·실행 토큰·순서

/// 로컬 포트의 127.0.0.1·localhost 만 받는다. 다른 Host 는 쿠키가 맞아도 403 이다
#[tokio::test]
async fn only_loopback_hosts_on_the_local_port_are_served() {
    let d = desktop();
    let me = |host: &str| {
        inject(&d.local, "GET", "/api/auth/me")
            .header("host", host)
            .cookie(&d.cookie())
            .send()
    };
    for host in [
        format!("127.0.0.1:{LOCAL_PORT}"),
        format!("localhost:{LOCAL_PORT}"),
    ] {
        assert_eq!(me(&host).await.status, 200, "{host}");
    }
    for host in [
        "evil.example".to_owned(),
        format!("evil.example:{LOCAL_PORT}"),
        "127.0.0.1".to_owned(),
        "localhost:80".to_owned(),
        format!("127.0.0.1:{}", LOCAL_PORT + 1),
        format!("[::1]:{LOCAL_PORT}"),
        format!("127.0.0.1:{LOCAL_PORT}.evil.example"),
        format!("192.168.0.10:{LOCAL_PORT}"),
        String::new(),
    ] {
        let res = me(&host).await;
        assert_eq!(
            (res.status, res.json()),
            (403, error(HOST_DENIED)),
            "{host}"
        );
    }
    // Host 가 두 줄이면 받지 않는다
    let res = inject(&d.local, "GET", "/api/auth/me")
        .header("host", d.host())
        .header("host", d.host())
        .cookie(&d.cookie())
        .send()
        .await;
    assert_eq!((res.status, res.json()), (403, error(HOST_DENIED)));
}

/// 맞는 토큰이면 쿠키를 심고 `/` 로 보낸다. 쿠키에는 Secure 가 없다(COOKIE_SECURE 와 상관없다)
#[tokio::test]
async fn launch_with_the_token_sets_the_cookie_and_redirects_home() {
    let d = desktop_with(Config {
        cookie_secure: true,
        ..test_config()
    });
    assert_eq!(d.token.len(), 64);
    assert!(
        d.token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    let res = inject(&d.local, "GET", &d.launch_path())
        .header("host", d.host())
        .send()
        .await;
    assert_eq!(res.status, 302);
    assert_eq!(res.header("location").as_deref(), Some("/"));
    assert_eq!(
        res.set_cookies(),
        [format!(
            "tdm_desktop={}; Path=/; HttpOnly; SameSite=Strict",
            d.token
        )]
    );
    // 실행 토큰은 요청 기록에 남지 않는다 (창을 여는 주소는 경로만 적는다)
    let log = d.log.text();
    assert!(!log.contains(&d.token), "실행 토큰이 기록에 남았다");
    assert!(log.contains(r#""url":"/api/desktop/launch""#));
    // 심은 쿠키로 창의 요청이 통과한다
    let cookie = format!("tdm_desktop={}", res.cookie("tdm_desktop").unwrap());
    let me = inject(&d.local, "GET", "/api/auth/me")
        .header("host", d.host())
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(me.status, 200);
}

/// 틀리거나 없는 토큰은 403 이고 쿠키를 심지 않는다
#[tokio::test]
async fn launch_with_a_wrong_token_is_403() {
    let d = desktop();
    let token = &d.token;
    for uri in [
        format!("/api/desktop/launch?token={}", "0".repeat(64)),
        format!("/api/desktop/launch?token={}", &token[..63]),
        format!("/api/desktop/launch?token={token}0"),
        format!("/api/desktop/launch?token={token}&token={token}"),
        format!("/api/desktop/launch?tok={token}"),
        "/api/desktop/launch?token=".to_owned(),
        "/api/desktop/launch".to_owned(),
    ] {
        let res = inject(&d.local, "GET", &uri)
            .header("host", d.host())
            .send()
            .await;
        assert_eq!((res.status, res.json()), (403, error(APP_ONLY)), "{uri}");
        assert!(res.set_cookies().is_empty(), "{uri}");
    }
    // Host 가 다르면 맞는 토큰도 Host 문구다
    let res = inject(&d.local, "GET", &d.launch_path())
        .header("host", "evil.example")
        .send()
        .await;
    assert_eq!((res.status, res.json()), (403, error(HOST_DENIED)));
    assert!(res.set_cookies().is_empty());
}

/// 쿠키가 없거나 틀리면 API·화면·없는 경로 모두 403 이다. 세션 쿠키로는 열 수 없다
#[tokio::test]
async fn every_other_request_needs_the_token_cookie() {
    let d = desktop();
    let session = viewer_session(&d);
    let cookies = [
        None,
        Some(format!("tdm_desktop={}", "0".repeat(64))),
        Some("tdm_desktop=".to_owned()),
        Some(session),
    ];
    let requests = [
        ("GET", "/api/auth/me"),
        ("GET", "/api/desktop/server"),
        ("PUT", "/api/desktop/server"),
        ("GET", "/api/users"),
        ("POST", "/api/users"),
        ("GET", "/"),
        ("GET", "/nope"),
        ("HEAD", "/api/auth/me"),
    ];
    for cookie in &cookies {
        for (method, uri) in requests {
            let mut req = inject(&d.local, method, uri)
                .header("host", d.host())
                .csrf();
            if let Some(cookie) = cookie {
                req = req.cookie(cookie);
            }
            let res = req.send().await;
            assert_eq!(res.status, 403, "{method} {uri} {cookie:?}");
            if method != "HEAD" {
                assert_eq!(res.json(), error(APP_ONLY), "{method} {uri} {cookie:?}");
            }
        }
    }
}

/// 순서는 Host → 실행 토큰 → CSRF 다
#[tokio::test]
async fn host_comes_before_the_token_and_the_token_before_csrf() {
    let d = desktop();
    let res = inject(&d.local, "POST", "/api/users")
        .header("host", "evil.example")
        .send()
        .await;
    assert_eq!((res.status, res.json()), (403, error(HOST_DENIED)));
    let res = inject(&d.local, "POST", "/api/users")
        .header("host", d.host())
        .send()
        .await;
    assert_eq!((res.status, res.json()), (403, error(APP_ONLY)));
    let res = inject(&d.local, "POST", "/api/users")
        .header("host", d.host())
        .cookie(&d.cookie())
        .send()
        .await;
    assert_eq!(
        (res.status, res.json()),
        (403, error("허용되지 않은 요청입니다"))
    );
}

// 신원

/// 신원은 늘 로컬 사용자(admin)이고 me 에 desktop.lanOn 이 붙는다. 다른 사용자의 세션 쿠키는 보지 않는다
#[tokio::test]
async fn identity_is_always_the_local_admin() {
    let d = desktop();
    let expected = json!({
        "id": d.local_id,
        "username": "desktop",
        "role": "admin",
        "desktop": {"lanOn": false},
    });
    let me = d.local("GET", "/api/auth/me").send().await;
    assert_eq!((me.status, me.json()), (200, expected.clone()));
    let session = viewer_session(&d);
    let me = d.local("GET", "/api/auth/me").cookie(&session).send().await;
    assert_eq!((me.status, me.json()), (200, expected));
}

/// 로컬에는 로그인·로그아웃이 없다
#[tokio::test]
async fn login_and_logout_are_404_locally() {
    let d = desktop();
    for uri in ["/api/auth/login", "/api/auth/logout"] {
        let res = d
            .local("POST", uri)
            .json(json!({"username": "desktop", "password": "password-1234"}))
            .send()
            .await;
        assert_eq!(
            (res.status, res.json()),
            (404, error("요청한 경로를 찾을 수 없습니다")),
            "{uri}"
        );
        assert!(res.set_cookies().is_empty(), "{uri}");
    }
}

// GET·PUT /api/desktop/server

/// 처음에는 꺼져 있고 저장된 포트(기본 3000)와 빈 주소 목록이다
#[tokio::test]
async fn server_starts_off_on_the_saved_port() {
    let d = desktop();
    assert_eq!(
        d.server().await,
        json!({"on": false, "port": 3000, "addresses": []})
    );
}

/// 꺼진 채 그대로인지: GET 모양, desktop.json 없음, 알림 없음
async fn assert_still_off(d: &Desktop) {
    assert_eq!(
        d.server().await,
        json!({"on": false, "port": 3000, "addresses": []})
    );
    assert_eq!(d.saved(), None);
    assert_eq!(d.changes(), []);
}

/// 본문은 zod 문구로 400 이고, 아무것도 바꾸지 않는다
#[tokio::test]
async fn put_server_rejects_bad_bodies_with_zod_messages() {
    let d = desktop();
    let cases = [
        (
            json!({}),
            "on",
            "Invalid input: expected boolean, received undefined",
        ),
        (
            json!({"on": "yes"}),
            "on",
            "Invalid input: expected boolean, received string",
        ),
        (
            json!({"on": true, "port": 0}),
            "port",
            "Too small: expected number to be >=1",
        ),
        (
            json!({"on": true, "port": 65536}),
            "port",
            "Too big: expected number to be <=65535",
        ),
        (
            json!({"on": true, "port": 80.5}),
            "port",
            "Invalid input: expected int, received number",
        ),
        (
            json!({"on": true, "port": "3000"}),
            "port",
            "Invalid input: expected number, received string",
        ),
        (
            json!({"on": true, "port": null}),
            "port",
            "Invalid input: expected number, received null",
        ),
    ];
    for (body, path, message) in cases {
        let res = d.put_server(body.clone()).await;
        let expected = json!({
            "error": "입력값이 올바르지 않습니다",
            "details": [{"path": path, "message": message}],
        });
        assert_eq!((res.status, res.json()), (400, expected), "{body}");
    }
    assert_still_off(&d).await;
}

/// 켜면 LAN 리스너가 열리고 포트를 저장하고 알린다. 응답은 GET 과 같은 모양이고 me 의 lanOn 도 따른다
#[tokio::test]
async fn put_on_opens_the_lan_saves_the_port_and_notifies() {
    let d = desktop();
    let port = free_port();
    let res = d.put_server(json!({"on": true, "port": port})).await;
    assert_eq!(res.status, 200, "{}", res.text());
    let body = res.json();
    assert_eq!((&body["on"], &body["port"]), (&json!(true), &json!(port)));
    for address in body["addresses"].as_array().expect("주소 목록") {
        assert!(address["name"].as_str().is_some_and(|n| !n.is_empty()));
        let url = address["url"].as_str().expect("url");
        assert!(url.starts_with("http://") && url.ends_with(&format!(":{port}")));
    }
    assert_eq!(d.server().await, body);
    assert_eq!(d.saved(), Some(json!({"lanPort": port, "localPort": null})));
    assert_eq!(d.changes(), [LanStatus { on: true, port }]);
    assert!(accepts(port).await);
    let me = d.local("GET", "/api/auth/me").send().await;
    assert_eq!(me.json()["desktop"], json!({"lanOn": true}));
    d.state.stop_lan(&d.lan.ctx.db).unwrap();
}

/// 켜진 채 포트가 없거나 같은 PUT 은 아무것도 바꾸지 않는다 (세션·알림·desktop.json 그대로)
#[tokio::test]
async fn put_on_while_on_with_no_or_the_same_port_changes_nothing() {
    let d = desktop();
    let port = free_port();
    assert_eq!(
        d.put_server(json!({"on": true, "port": port})).await.status,
        200
    );
    let marker = format!("{{\"lanPort\": {port}, \"localPort\": null, \"marker\": 1}}");
    fs::write(d.config_path(), &marker).unwrap();
    d.lan.seed_user("dba", "dba");
    d.lan.login("dba").await;
    for body in [json!({"on": true}), json!({"on": true, "port": port})] {
        let res = d.put_server(body.clone()).await;
        assert_eq!(res.status, 200, "{body}");
        assert_eq!(
            (&res.json()["on"], &res.json()["port"]),
            (&json!(true), &json!(port))
        );
    }
    assert_eq!(fs::read_to_string(d.config_path()).unwrap(), marker);
    assert_eq!(d.changes(), [LanStatus { on: true, port }]);
    assert_eq!(d.sessions(), 1);
    assert!(accepts(port).await);
    d.state.stop_lan(&d.lan.ctx.db).unwrap();
}

/// 열 수 없는 포트는 409 이고 아무것도 바꾸지 않는다
#[tokio::test]
async fn put_on_a_busy_port_is_409_and_changes_nothing() {
    let d = desktop();
    let (_busy, port) = busy_port();
    let res = d.put_server(json!({"on": true, "port": port})).await;
    assert_eq!(
        (res.status, res.json()),
        (409, error(&format!("포트 {port} 을(를) 열 수 없습니다")))
    );
    assert_still_off(&d).await;
}

/// 켜진 채 다른 포트: 새 포트를 먼저 연다. 열지 못하면 409(본문이 틀리면 400)이고 옛 리스너·저장·세션이 그대로다.
/// 열면 옛 리스너를 멈추고 포트를 저장하고 알린다 (세션은 그대로다)
#[tokio::test]
async fn changing_the_port_while_on_opens_the_new_port_first() {
    let d = desktop();
    let first = free_port();
    assert_eq!(
        d.put_server(json!({"on": true, "port": first}))
            .await
            .status,
        200
    );
    d.lan.seed_user("dba", "dba");
    d.lan.login("dba").await;
    let (_busy, busy) = busy_port();
    let res = d.put_server(json!({"on": true, "port": busy})).await;
    assert_eq!(
        (res.status, res.json()),
        (409, error(&format!("포트 {busy} 을(를) 열 수 없습니다")))
    );
    // 본문이 틀린 PUT(400)도 아무것도 바꾸지 않는다: 포트가 틀린 끄기는 끄지 않는다
    for body in [json!({"on": "no"}), json!({"on": false, "port": 0})] {
        assert_eq!(d.put_server(body.clone()).await.status, 400, "{body}");
    }
    assert!(accepts(first).await);
    let server = d.server().await;
    assert_eq!(
        (&server["on"], &server["port"]),
        (&json!(true), &json!(first))
    );
    assert_eq!(
        d.saved(),
        Some(json!({"lanPort": first, "localPort": null}))
    );
    assert_eq!(
        d.changes(),
        [LanStatus {
            on: true,
            port: first
        }]
    );
    assert_eq!(d.sessions(), 1);

    let second = free_port();
    let res = d.put_server(json!({"on": true, "port": second})).await;
    assert_eq!((res.status, &res.json()["port"]), (200, &json!(second)));
    assert!(accepts(second).await);
    common::desktop::wait_closed(first).await;
    assert_eq!(
        d.saved(),
        Some(json!({"lanPort": second, "localPort": null}))
    );
    assert_eq!(
        d.changes(),
        [
            LanStatus {
                on: true,
                port: first
            },
            LanStatus {
                on: true,
                port: second
            },
        ]
    );
    assert_eq!(d.sessions(), 1);
    d.state.stop_lan(&d.lan.ctx.db).unwrap();
}

/// 끄면 LAN 을 멈추고 세션을 모두 지우고 알린다. 꺼진 채 끄면 알리지 않는다
#[tokio::test]
async fn put_off_stops_the_lan_and_deletes_every_session() {
    let d = desktop();
    let port = free_port();
    assert_eq!(
        d.put_server(json!({"on": true, "port": port})).await.status,
        200
    );
    d.lan.seed_user("dba", "dba");
    d.lan.login("dba").await;
    let res = d.put_server(json!({"on": false})).await;
    assert_eq!(
        (res.status, res.json()),
        (200, json!({"on": false, "port": port, "addresses": []}))
    );
    assert_eq!(d.sessions(), 0);
    common::desktop::wait_closed(port).await;
    let me = d.local("GET", "/api/auth/me").send().await;
    assert_eq!(me.json()["desktop"], json!({"lanOn": false}));
    assert_eq!(d.put_server(json!({"on": false})).await.status, 200);
    assert_eq!(
        d.changes(),
        [LanStatus { on: true, port }, LanStatus { on: false, port },]
    );
}

/// 알림은 LAN 잠금 밖에서 온다: 콜백이 상태를 읽고(다른 스레드가 읽기를 기다려도) LAN 을 꺼도 막히지 않는다.
/// 그때 다시 읽은 상태는 받은 값과 같다
#[test]
fn the_callback_may_read_the_state_and_turn_the_lan_off() {
    within_deadline(|| async {
        let d = desktop();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (state, ctx) = (Arc::downgrade(&d.state), Arc::downgrade(&d.lan.ctx));
        let record = Arc::clone(&seen);
        *d.hook.lock().unwrap() = Some(Arc::new(move |status: LanStatus| {
            let (Some(state), Some(ctx)) = (state.upgrade(), ctx.upgrade()) else {
                return;
            };
            // Tauri 트레이 setter 처럼 다른 스레드(main thread)의 일이 끝나기를 기다린다
            let other = Arc::clone(&state);
            let there = thread::spawn(move || other.lan_status()).join().unwrap();
            record
                .lock()
                .unwrap()
                .push((status, state.lan_status(), there));
            if status.on {
                state.stop_lan(&ctx.db).unwrap();
            }
        }));
        let port = free_port();
        let res = d.put_server(json!({"on": true, "port": port})).await;
        assert_eq!(
            (res.status, res.json()),
            (200, json!({"on": false, "port": port, "addresses": []}))
        );
        let (on, off) = (LanStatus { on: true, port }, LanStatus { on: false, port });
        assert_eq!(d.changes(), [on, off]);
        assert_eq!(*seen.lock().unwrap(), [(on, on, on), (off, off, off)]);
        common::desktop::wait_closed(port).await;
    });
}

/// 끄는 알림 안에서 LAN 을 (다른 포트로) 다시 켜도 막히지 않는다
#[test]
fn the_callback_may_turn_the_lan_back_on() {
    within_deadline(|| async {
        let d = desktop();
        let first = free_port();
        assert_eq!(
            d.put_server(json!({"on": true, "port": first}))
                .await
                .status,
            200
        );
        let second = free_port();
        let (state, ctx) = (Arc::downgrade(&d.state), Arc::downgrade(&d.lan.ctx));
        *d.hook.lock().unwrap() = Some(Arc::new(move |status: LanStatus| {
            let (Some(state), Some(ctx)) = (state.upgrade(), ctx.upgrade()) else {
                return;
            };
            if !status.on {
                state.start_lan(&ctx, Some(second)).unwrap();
            }
        }));
        let res = d.put_server(json!({"on": false})).await;
        assert_eq!(res.status, 200, "{}", res.text());
        assert_eq!(
            (&res.json()["on"], &res.json()["port"]),
            (&json!(true), &json!(second))
        );
        let on = |port| LanStatus { on: true, port };
        let off = LanStatus {
            on: false,
            port: first,
        };
        assert_eq!(d.changes(), [on(first), off, on(second)]);
        assert!(accepts(second).await);
        *d.hook.lock().unwrap() = None;
        d.state.stop_lan(&d.lan.ctx.db).unwrap();
    });
}

// desktop.json

/// 없으면(첫 실행) 경고 없이 기본값이다. 깨져 있거나 값이 틀리면(`lanPort: null` 도) 기본값을 쓰고 경고를 남긴다.
/// 키가 없으면 그 값만 경고 없이 기본값이다
#[test]
fn broken_desktop_json_falls_back_to_defaults_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    let read = |path: &std::path::Path| {
        let log = Buf::default();
        let config = load(path, &Logger::new(log.clone()));
        let warned = log
            .text()
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["level"] == 40);
        (config, warned)
    };
    let defaults = DesktopConfig {
        lan_port: 3000,
        local_port: None,
    };
    assert_eq!(DesktopConfig::default(), defaults);
    assert_eq!(read(&path), (defaults, false));
    for text in [
        "",
        "{",
        "[]",
        "3000",
        "null",
        r#"{"lanPort":0}"#,
        r#"{"lanPort":65536}"#,
        r#"{"lanPort":"3000"}"#,
        r#"{"lanPort":3000.5}"#,
        r#"{"lanPort":null}"#,
        r#"{"lanPort":null,"localPort":51234}"#,
        r#"{"lanPort":3000,"localPort":-1}"#,
        r#"{"lanPort":3000,"localPort":"x"}"#,
    ] {
        fs::write(&path, text).unwrap();
        assert_eq!(read(&path), (defaults, true), "{text}");
    }
    fs::write(&path, r#"{"lanPort":4000,"localPort":51234}"#).unwrap();
    let saved = DesktopConfig {
        lan_port: 4000,
        local_port: Some(51234),
    };
    assert_eq!(read(&path), (saved, false));
    fs::write(&path, r#"{"lanPort":4000,"localPort":null}"#).unwrap();
    assert_eq!(
        read(&path),
        (
            DesktopConfig {
                lan_port: 4000,
                local_port: None,
            },
            false
        )
    );
    fs::write(&path, r#"{"localPort":51234}"#).unwrap();
    assert_eq!(
        read(&path),
        (
            DesktopConfig {
                lan_port: 3000,
                local_port: Some(51234),
            },
            false
        )
    );
}

/// 저장은 임시 파일에 쓴 뒤 rename 한다: 폴더에는 desktop.json 만 남고 다시 읽으면 같다
#[test]
fn saving_replaces_the_whole_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    fs::write(&path, "{ broken").unwrap();
    let config = DesktopConfig {
        lan_port: 4000,
        local_port: Some(51234),
    };
    save(&path, &config).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({"lanPort": 4000, "localPort": 51234})
    );
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["desktop.json"]);
    assert_eq!(load(&path, &Logger::new(std::io::sink())), config);
}
