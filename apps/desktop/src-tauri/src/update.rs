//! 업데이트 확인: 시작할 때 한 번 GitHub 의 데스크톱 릴리즈(`desktop-vX.Y.Z`)를 앱 버전과 비교하고, 새 버전이면 웹 푸터에 알린다.
//! 바깥 요청은 GitHub API 하나다. 개인 정보는 보내지 않는다 (User-Agent 는 앱 이름)
use std::time::Duration;

use serde_json::Value;
use tauri::{AppHandle, Manager};
use tdm_server::server::Level;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::{Shell, in_background, log_failure, window};

/// 서버판 릴리즈(`vX.Y.Z`)가 latest 이므로 목록에서 데스크톱 태그를 고른다. 릴리즈마다 둘씩이라 30개면 최근 15판이다
const RELEASES_API: &str = "https://api.github.com/repos/TeiNam/database-diff/releases?per_page=30";
const TAG_PREFIX: &str = "desktop-v";
const USER_AGENT: &str = "database-diff";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CHECK_FAILED: &str = "업데이트를 확인하지 못했습니다";

type Version = (u64, u64, u64);

/// 앱 버전보다 새 데스크톱 릴리즈가 있으면 웹에 알린다. 로컬 빌드(0.0.0)는 확인하지 않는다
pub(crate) fn check_in_background(app: &AppHandle) {
    let Some(current) = parse_version(&app.package_info().version.to_string()) else {
        return;
    };
    if current == (0, 0, 0) {
        return;
    }
    in_background(app, CHECK_FAILED, move |app| {
        // 오프라인·rate limit 은 흔하므로 경고로만 남긴다
        let latest = match fetch_releases() {
            Ok(body) => newest_desktop_release(&body).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let latest = match latest {
            Ok(latest) => latest,
            Err(e) => {
                log_failure(app, Level::Warn, CHECK_FAILED, &e);
                return Ok(());
            }
        };
        if let Some(latest) = latest.filter(|v| *v > current) {
            announce(app, &format_version(latest));
        }
        Ok(())
    });
}

/// 새 버전을 셸에 남기고(다음에 불러오는 화면도 받게) 지금 창에 알린다
fn announce(app: &AppHandle, version: &str) {
    let Some(shell) = app.try_state::<Shell>() else {
        return;
    };
    shell.set_update(version.to_string());
    if let Some(main) = app.get_webview_window(window::MAIN) {
        window::run_script(&main, &update_script(version), CHECK_FAILED);
    }
}

/// 웹(Footer)에 새 버전을 알리는 JS. 버전은 [`format_version`] 이 만든 숫자와 점뿐이다.
/// 이름은 웹 `api/client.ts` 의 `UPDATE_EVENT`·`UPDATE_FLAG` 다
pub(crate) fn update_script(version: &str) -> String {
    format!("window.__tdmUpdate='{version}';window.dispatchEvent(new CustomEvent('tdm:update'))")
}

fn fetch_releases() -> Result<String, ureq::Error> {
    // 루트 인증서도 OS 것을 쓴다: 사내 CA 로 TLS 를 검사하는 망에서도 브라우저처럼 접속된다
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();
    agent
        .get(RELEASES_API)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .call()?
        .body_mut()
        .read_to_string()
}

/// 릴리즈 목록 JSON 에서 초안·사전 릴리즈가 아니고 설치 파일이 올라간 가장 높은 `desktop-vX.Y.Z`.
/// 릴리즈는 만든 뒤에 설치 파일을 올리므로(desktop.yml) 파일이 없는 릴리즈는 아직 내려받을 수 없다. 목록이 아니면 Err
fn newest_desktop_release(body: &str) -> Result<Option<Version>, serde_json::Error> {
    let releases: Vec<Value> = serde_json::from_str(body)?;
    Ok(releases
        .iter()
        .filter(|r| r["draft"] == false && r["prerelease"] == false)
        .filter(|r| r["assets"].as_array().is_some_and(|a| !a.is_empty()))
        .filter_map(|r| r["tag_name"].as_str()?.strip_prefix(TAG_PREFIX))
        .filter_map(parse_version)
        .max())
}

/// "0.2.3" → (0, 2, 3). 사전 릴리즈(-rc 등)·형식이 다른 것은 None
fn parse_version(text: &str) -> Option<Version> {
    let mut parts = text.split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

fn format_version((major, minor, patch): Version) -> String {
    format!("{major}.{minor}.{patch}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_three_plain_numbers() {
        assert_eq!(parse_version("0.2.3"), Some((0, 2, 3)));
        assert_eq!(parse_version("10.0.100"), Some((10, 0, 100)));
        for text in [
            "",
            "0.2",
            "0.2.3.4",
            "v0.2.3",
            "0.2.3-rc1",
            "0.2.x",
            "0.2.3'",
        ] {
            assert_eq!(parse_version(text), None, "{text}");
        }
    }

    #[test]
    fn the_newest_published_desktop_release_wins() {
        let body = r#"[
            {"tag_name":"v0.9.0","draft":false,"prerelease":false,"assets":[{}]},
            {"tag_name":"desktop-v0.2.10","draft":false,"prerelease":false,"assets":[{}]},
            {"tag_name":"desktop-v0.3.0","draft":true,"prerelease":false,"assets":[{}]},
            {"tag_name":"desktop-v0.4.0","draft":false,"prerelease":true,"assets":[{}]},
            {"tag_name":"desktop-v0.5.0","draft":false,"prerelease":false,"assets":[]},
            {"tag_name":"desktop-v0.6.0","draft":false,"prerelease":false},
            {"tag_name":"desktop-v0.2.9","draft":false,"prerelease":false,"assets":[{}]},
            {"tag_name":"desktop-v1.0.0-rc1","draft":false,"prerelease":false,"assets":[{}]},
            {"tag_name":42,"assets":[{}]}
        ]"#;
        assert_eq!(newest_desktop_release(body).unwrap(), Some((0, 2, 10)));
    }

    #[test]
    fn unexpected_responses_have_no_release() {
        assert!(newest_desktop_release(r#"{"message":"API rate limit exceeded"}"#).is_err());
        assert!(newest_desktop_release("not json").is_err());
        assert_eq!(newest_desktop_release("[]").unwrap(), None);
    }

    /// 웹에 넣는 JS 는 숫자와 점만 끼운다
    #[test]
    fn the_update_script_carries_only_the_version() {
        assert_eq!(
            update_script(&format_version((0, 2, 10))),
            "window.__tdmUpdate='0.2.10';window.dispatchEvent(new CustomEvent('tdm:update'))"
        );
    }

    /// 실제 GitHub API 호출이라 기본 실행에서 뺀다 (`cargo test -- --ignored live`)
    #[test]
    #[ignore]
    fn live_desktop_release() {
        let body = fetch_releases().unwrap();
        assert!(newest_desktop_release(&body).unwrap().is_some());
    }
}
