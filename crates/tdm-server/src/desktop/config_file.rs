//! desktop.json (3단계 계획 Task 2, 판정 D4·D5): 데이터 폴더의 `{ "lanPort": 3000, "localPort": null }`.
//! 읽을 수 없거나 값이 틀리면 기본값을 쓰고 경고를 남긴다. 쓸 때는 임시 파일에 쓴 뒤 rename 한다
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use serde_json::{Value, json};

use crate::server::{Level, Logger};

/// LAN 기본 포트 (설계 §6.3)
pub const DEFAULT_LAN_PORT: u16 = 3000;

/// desktop.json 의 값
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopConfig {
    /// LAN 리스너 포트 (`lanPort`)
    pub lan_port: u16,
    /// 지난번 로컬 리스너 포트 (`localPort`). origin 이 바뀌면 localStorage 가 지워지므로 다시 쓴다 (판정 D4)
    pub local_port: Option<u16>,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            lan_port: DEFAULT_LAN_PORT,
            local_port: None,
        }
    }
}

/// desktop.json 을 읽는다. 파일이 없으면(첫 실행) 경고 없이 기본값이다
pub fn load(path: &Path, logger: &Logger) -> DesktopConfig {
    let parsed = match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return DesktopConfig::default(),
        Err(e) => Err(e.to_string()),
        Ok(text) => parse(&text).ok_or_else(|| "값이 올바르지 않습니다".to_owned()),
    };
    parsed.unwrap_or_else(|reason| {
        let fields = json!({"path": path.display().to_string(), "reason": reason});
        logger.log(
            Level::Warn,
            "desktop.json 을 읽지 못해 기본값을 씁니다",
            fields,
        );
        DesktopConfig::default()
    })
}

/// JSON 객체이고 포트가 정수 1..65535(`localPort` 는 null 도)일 때만 읽는다. 없는 키는 기본값이다
fn parse(text: &str) -> Option<DesktopConfig> {
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let port = |value: &Value| {
        value
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|&n| n != 0)
    };
    let lan_port = match object.get("lanPort") {
        None => DEFAULT_LAN_PORT,
        Some(value) => port(value)?,
    };
    let local_port = match object.get("localPort") {
        None | Some(Value::Null) => None,
        Some(value) => Some(port(value)?),
    };
    Some(DesktopConfig {
        lan_port,
        local_port,
    })
}

/// 같은 폴더의 임시 파일에 다 쓴 뒤 rename 한다 (쓰다 끊겨도 반쯤 쓴 desktop.json 이 남지 않는다)
pub fn save(path: &Path, config: &DesktopConfig) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let value = json!({"lanPort": config.lan_port, "localPort": config.local_port});
    file.write_all(format!("{value:#}\n").as_bytes())?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
