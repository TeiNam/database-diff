//! 서버 설정 (config.ts). 환경 변수의 기본값·검증·문구는 Node 서버와 같다 (정찰 §2.13)
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::Duration;

use tdm_core::js::{js_trim, to_number};

/// 세션 수명은 12시간 고정이다 (config.ts:15-16)
const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);

/// Fastify `trustProxy` 에 넘기던 값 (`parseTrustProxy` 의 결과). 누구를 믿는지는 HTTP 셸이 정한다 (정찰 §2.11)
#[derive(Debug, Clone, PartialEq)]
pub enum TrustProxy {
    /// `false`: 믿지 않는다
    Off,
    /// `true`: 모두 믿는다 (X-Forwarded-For 의 가장 왼쪽)
    All,
    /// 정수(홉 수). Fastify 5.12.5 는 아무도 믿지 않는다 (판정 S1, fastify/lib/request.js:51-54)
    Hops(f64),
    /// 쉼표로 이은 IP·CIDR 목록 (proxy-addr). 빈 문자열은 Fastify 에서 거짓 값이라 믿지 않는 것과 같다 (request.js:65)
    List(String),
}

/// 서버 설정 (config.ts `Config`)
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub cookie_secure: bool,
    pub session_ttl: Duration,
    /// 리버스 프록시 뒤에서 X-Forwarded-For 를 믿을 범위 (기본: 믿지 않음)
    pub trust_proxy: TrustProxy,
    /// 빌드된 웹(apps/web/dist). index.html 이 있으면 함께 서빙한다. `None` 이면 API 만 (테스트)
    pub web_dist: Option<PathBuf>,
}

impl Config {
    /// `loadConfig(env)`. 실제 실행은 `Config::from_env(std::env::vars_os())` 다.
    /// 값은 UTF-8 로 읽고(깨진 바이트는 U+FFFD), 상대 경로의 기준은 현재 폴더다
    pub fn from_env<K, V>(vars: impl IntoIterator<Item = (K, V)>) -> Result<Config, String>
    where
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        let env: HashMap<String, String> = vars
            .into_iter()
            .map(|(k, v)| (lossy(k.as_ref()), lossy(v.as_ref())))
            .collect();
        let var = |name: &'static str| env.get(name).map(String::as_str);
        let port = match var("PORT") {
            None => 3000,
            Some(raw) => {
                parse_port(raw).ok_or_else(|| format!("PORT 값이 올바르지 않습니다: {raw}"))?
            }
        };
        let cwd =
            std::env::current_dir().map_err(|e| format!("현재 폴더를 읽지 못했습니다: {e}"))?;
        Ok(Config {
            host: var("HOST").unwrap_or("127.0.0.1").to_owned(),
            port,
            data_dir: var("DATA_DIR").map_or_else(|| cwd.join("data"), PathBuf::from),
            cookie_secure: var("COOKIE_SECURE") != Some("false"),
            session_ttl: SESSION_TTL,
            trust_proxy: var("TRUST_PROXY").map_or(TrustProxy::Off, parse_trust_proxy),
            // shortcut: path.resolve 와 달리 '..' 를 글자로 접지 않는다(심볼릭 링크 아래 '..' 만 다르다). 경로를 문구에 찍게 되면 맞춘다
            web_dist: Some(cwd.join(var("WEB_DIST").unwrap_or("../web/dist"))),
        })
    }
}

fn lossy(s: &OsStr) -> String {
    s.to_string_lossy().into_owned()
}

/// `Number(PORT)` 가 정수 1..65535 일 때만 받는다. `" 80 "`·`0x50`·`8e1` 은 80 이고, `""` 는 0 이라 거부한다
fn parse_port(raw: &str) -> Option<u16> {
    let n = to_number(raw);
    (n.fract() == 0.0 && (1.0..=65535.0).contains(&n)).then_some(n as u16)
}

/// `parseTrustProxy`: JS 공백을 떼고 빈 값·`false` 는 Off, `true` 는 All, 숫자만이면 Hops,
/// 그 밖은 쉼표로 나눠 다듬고 빈 항목을 버린 목록이다
pub fn parse_trust_proxy(raw: &str) -> TrustProxy {
    let value = js_trim(raw);
    if value.is_empty() || value == "false" {
        return TrustProxy::Off;
    }
    if value == "true" {
        return TrustProxy::All;
    }
    if value.bytes().all(|b| b.is_ascii_digit()) {
        return TrustProxy::Hops(to_number(value));
    }
    let list: Vec<&str> = value
        .split(',')
        .map(js_trim)
        .filter(|v| !v.is_empty())
        .collect();
    TrustProxy::List(list.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `loadConfig({})`
    const NO_ENV: [(&str, &str); 0] = [];

    fn port(raw: &str) -> Result<u16, String> {
        Config::from_env([("PORT", raw)]).map(|config| config.port)
    }

    #[test]
    fn defaults_match_load_config() {
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(
            Config::from_env(NO_ENV),
            Ok(Config {
                host: "127.0.0.1".into(),
                port: 3000,
                data_dir: cwd.join("data"),
                cookie_secure: true,
                session_ttl: Duration::from_secs(12 * 60 * 60),
                trust_proxy: TrustProxy::Off,
                web_dist: Some(cwd.join("../web/dist")),
            })
        );
    }

    #[test]
    fn port_is_js_number_integer_between_1_and_65535() {
        for raw in [
            " 80 ",
            "0x50",
            "8e1",
            "80.0",
            "+80",
            "0b1010000",
            "\u{FEFF}80",
        ] {
            assert_eq!(port(raw), Ok(80), "{raw:?}");
        }
        assert_eq!(port("1"), Ok(1));
        assert_eq!(port("65535"), Ok(65535));
        for raw in [
            "", "0", "65536", "80.5", "-80", "abc", "Infinity", "1_0", "NaN",
        ] {
            assert_eq!(
                port(raw),
                Err(format!("PORT 값이 올바르지 않습니다: {raw}")),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn host_data_dir_web_dist_and_cookie_secure_follow_env() {
        let cwd = std::env::current_dir().unwrap();
        let config = Config::from_env([
            ("HOST", ""),
            ("DATA_DIR", "/srv/tdm"),
            ("WEB_DIST", "dist"),
            ("COOKIE_SECURE", "false"),
        ])
        .unwrap();
        // `??` 라서 빈 값도 그대로 쓴다
        assert_eq!(config.host, "");
        assert_eq!(config.data_dir, PathBuf::from("/srv/tdm"));
        assert_eq!(config.web_dist, Some(cwd.join("dist")));
        assert!(!config.cookie_secure);
        assert_eq!(
            Config::from_env([("WEB_DIST", "/app/web")])
                .unwrap()
                .web_dist,
            Some(PathBuf::from("/app/web"))
        );
        // 정확히 `false` 일 때만 끈다
        for raw in ["FALSE", "0", "", " false"] {
            assert!(
                Config::from_env([("COOKIE_SECURE", raw)])
                    .unwrap()
                    .cookie_secure,
                "{raw:?}"
            );
        }
    }

    #[test]
    fn trust_proxy_trims_and_keeps_other_strings_as_list() {
        assert_eq!(parse_trust_proxy(" true "), TrustProxy::All);
        // JS trim 은 U+FEFF 를 뗀다
        assert_eq!(parse_trust_proxy("\u{FEFF}false"), TrustProxy::Off);
        assert_eq!(parse_trust_proxy("007"), TrustProxy::Hops(7.0));
        // 대소문자가 다르면 목록이다 (Fastify 는 기동 때 proxy-addr 오류)
        assert_eq!(parse_trust_proxy("TRUE"), TrustProxy::List("TRUE".into()));
        assert_eq!(
            parse_trust_proxy(" ,10.0.0.0/8,, 127.0.0.1 ,"),
            TrustProxy::List("10.0.0.0/8,127.0.0.1".into())
        );
        assert_eq!(parse_trust_proxy(", ,"), TrustProxy::List(String::new()));
    }
}
