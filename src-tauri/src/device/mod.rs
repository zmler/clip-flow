use std::fs;
use std::io;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// 对端设备握手信息
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub device_id: String,
    pub device_name: String,
    pub tcp_port: u16,
}

/// 上报给前端的设备视图
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub device_id: String,
    pub device_name: String,
    /// 用户自定义别名，优先用于展示
    pub alias: Option<String>,
    pub ip: Option<String>,
    pub tcp_port: Option<u16>,
    pub online: bool,
    pub connected: bool,
    pub trusted: bool,
    pub source: String,
    pub remote_addr: Option<String>,
}

/// 已配对设备（持久化到 trusted_devices.json）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDevice {
    pub device_id: String,
    pub device_name: String,
    /// 用户自定义别名
    #[serde(default)]
    pub alias: Option<String>,
    /// 对端 TLS 证书 SHA-256 指纹
    pub fingerprint: String,
    pub last_ip: Option<String>,
    pub last_port: Option<u16>,
    pub paired_at: i64,
}

/// 设备登记记录：合并「发现」「手动添加」「已配对」三种来源
#[derive(Debug)]
pub struct DeviceRecord {
    pub device_name: String,
    pub alias: Option<String>,
    pub ip: Option<String>,
    pub tcp_port: Option<u16>,
    pub online: bool,
    pub connected: bool,
    pub trusted: bool,
    /// discovery | manual | connected | paired
    pub source: String,
    pub last_seen: Instant,
    pub remote_addr: Option<String>,
}

impl DeviceRecord {
    pub fn new(device_name: String) -> Self {
        Self {
            device_name,
            alias: None,
            ip: None,
            tcp_port: None,
            online: false,
            connected: false,
            trusted: false,
            source: String::new(),
            last_seen: Instant::now(),
            remote_addr: None,
        }
    }

    pub fn view(&self, device_id: &str) -> DeviceView {
        DeviceView {
            device_id: device_id.to_string(),
            device_name: self.device_name.clone(),
            alias: self.alias.clone(),
            ip: self.ip.clone(),
            tcp_port: self.tcp_port,
            online: self.online,
            connected: self.connected,
            trusted: self.trusted,
            source: self.source.clone(),
            remote_addr: self.remote_addr.clone(),
        }
    }
}

pub fn load_trusted(path: &Path) -> Vec<TrustedDevice> {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|err| {
            tracing::warn!(error = %err, "可信设备文件解析失败，按空列表处理");
            Vec::new()
        }),
        Err(_) => Vec::new(),
    }
}

pub fn save_trusted(path: &Path, devices: &[TrustedDevice]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let raw = serde_json::to_vec_pretty(devices)
        .map_err(|err| io::Error::new(io::ErrorKind::Other, err))?;
    fs::write(path, raw)
}
