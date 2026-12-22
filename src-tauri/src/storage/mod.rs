use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_TCP_PORT: u16 = 38671;
pub const DEFAULT_UDP_PORT: u16 = 38672;

/// 本地持久化配置：设备身份、端口与同步开关，不保存剪贴板内容。
/// 剪贴板历史的文字与图片单独保存在配置目录下的 history 子目录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub device_id: String,
    pub device_name: String,
    pub tcp_port: u16,
    pub udp_port: u16,
    #[serde(default = "default_true")]
    pub sync_enabled: bool,
    #[serde(default = "default_true")]
    pub sync_text_enabled: bool,
    #[serde(default = "default_true")]
    pub sync_image_enabled: bool,
    /// 会话内历史记录条数上限
    #[serde(default = "default_history_limit")]
    pub history_limit: u32,
    /// 收到同步内容时是否发送系统通知
    #[serde(default = "default_true")]
    pub notify_enabled: bool,
    /// 默认保存位置：设置后接收文件自动保存到该目录，无需手动确认
    #[serde(default)]
    pub default_save_dir: Option<String>,
    /// 缓存根目录；为空时使用系统临时目录下的 clipflow
    #[serde(default)]
    pub cache_dir: Option<String>,
}

impl AppConfig {
    fn generate() -> Self {
        Self {
            device_id: uuid::Uuid::new_v4().to_string(),
            device_name: default_device_name(),
            tcp_port: DEFAULT_TCP_PORT,
            udp_port: DEFAULT_UDP_PORT,
            sync_enabled: true,
            sync_text_enabled: true,
            sync_image_enabled: true,
            history_limit: 100,
            notify_enabled: true,
            default_save_dir: None,
            cache_dir: None,
        }
    }
}

pub fn config_path(dir: &Path) -> PathBuf {
    dir.join("config.json")
}

/// 读取配置；文件不存在或损坏时生成新的设备身份并落盘。
pub fn load_or_create(dir: &Path) -> Result<AppConfig, Box<dyn std::error::Error>> {
    fs::create_dir_all(dir)?;
    let path = config_path(dir);

    if path.exists() {
        let raw = fs::read_to_string(&path)?;
        match serde_json::from_str::<AppConfig>(&raw) {
            Ok(config) => return Ok(config),
            Err(err) => tracing::warn!(error = %err, "配置文件解析失败，将重新生成"),
        }
    }

    let config = AppConfig::generate();
    save(dir, &config)?;
    Ok(config)
}

pub fn save(dir: &Path, config: &AppConfig) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(dir)?;
    fs::write(config_path(dir), serde_json::to_vec_pretty(config)?)?;
    Ok(())
}

fn default_true() -> bool {
    true
}

fn default_history_limit() -> u32 {
    100
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "ClipFlow 设备".to_string())
}

/// 统计目录（含子项）占用字节数
pub fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.is_dir() {
            total += dir_size(&entry.path());
        } else {
            total += meta.len();
        }
    }
    total
}
