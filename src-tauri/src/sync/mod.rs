use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::network::protocol::{
    self, ClipboardImageMeta, ClipboardTextPayload, MSG_CLIPBOARD_IMAGE, MSG_CLIPBOARD_TEXT,
};
use crate::network::NetworkManager;
use crate::storage::{self, AppConfig};

/// 文字剪贴板单次同步上限（PRD 建议 5 MiB）
pub const MAX_TEXT_BYTES: usize = 5 * 1024 * 1024;
/// 图片 PNG 编码后的单次同步上限（PRD 建议 20 MiB）
pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
/// 图片解码后的 RGBA 内存上限，防止异常大图导致内存暴涨
const MAX_IMAGE_RGBA_BYTES: usize = 100 * 1024 * 1024;
/// 本机写入剪贴板后抑制回环的时间窗口
/// Windows 写入会投递多次 WM_CLIPBOARDUPDATE（含中间态），窗口内统一忽略
const SUPPRESS_WINDOW: Duration = Duration::from_millis(1000);
/// 已处理远端事件保留时长，用于去重
const EVENT_TTL: Duration = Duration::from_secs(600);
/// 同内容短时间重复发送的保护窗口（用户稍后再次复制仍会同步）
const REPEAT_GUARD: Duration = Duration::from_millis(500);

pub const EVENT_CLIPBOARD_SYNC: &str = "clipboard-sync";

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSettings {
    pub enabled: bool,
    pub text_enabled: bool,
    pub image_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardActivity {
    /// sent | received
    pub direction: String,
    pub preview: String,
    pub size: usize,
    pub device_name: Option<String>,
    pub timestamp: i64,
}

pub enum Outgoing {
    Text(ClipboardTextPayload),
    /// 已按协议打包的图片消息载荷（meta 长度 + meta JSON + PNG）
    Image(Vec<u8>),
}

enum LocalContent {
    Text(String),
    Image(arboard::ImageData<'static>),
    Empty,
}

struct SuppressEntry {
    expires: Instant,
}

/// 剪贴板同步：监听本机文字/图片变化并广播，接收远端事件后写回系统剪贴板
pub struct ClipSync {
    app: AppHandle,
    config_dir: PathBuf,
    config: Mutex<AppConfig>,
    sequence: AtomicU64,
    outbox: mpsc::UnboundedSender<Outgoing>,
    outbox_rx: Mutex<Option<mpsc::UnboundedReceiver<Outgoing>>>,
    suppress: Mutex<Option<SuppressEntry>>,
    last_sent: Mutex<Option<(String, Instant)>>,
    seen_events: Mutex<HashMap<String, Instant>>,
}

impl ClipSync {
    pub fn new(app: AppHandle, config_dir: &PathBuf, config: AppConfig) -> Self {
        let (outbox, outbox_rx) = mpsc::unbounded_channel();
        let settings = SyncSettings {
            enabled: config.sync_enabled,
            text_enabled: config.sync_text_enabled,
            image_enabled: config.sync_image_enabled,
        };
        tracing::info!(
            enabled = settings.enabled,
            text_enabled = settings.text_enabled,
            image_enabled = settings.image_enabled,
            "剪贴板同步状态初始化"
        );
        Self {
            app,
            config_dir: config_dir.clone(),
            config: Mutex::new(config),
            sequence: AtomicU64::new(0),
            outbox,
            outbox_rx: Mutex::new(Some(outbox_rx)),
            suppress: Mutex::new(None),
            last_sent: Mutex::new(None),
            seen_events: Mutex::new(HashMap::new()),
        }
    }

    pub fn take_outbox(&self) -> Option<mpsc::UnboundedReceiver<Outgoing>> {
        self.outbox_rx.lock().unwrap().take()
    }

    pub fn settings(&self) -> SyncSettings {
        let config = self.config.lock().unwrap();
        SyncSettings {
            enabled: config.sync_enabled,
            text_enabled: config.sync_text_enabled,
            image_enabled: config.sync_image_enabled,
        }
    }

    /// 更新同步开关并持久化
    pub fn set_settings(
        &self,
        enabled: bool,
        text_enabled: bool,
        image_enabled: bool,
    ) -> SyncSettings {
        let snapshot = {
            let mut config = self.config.lock().unwrap();
            config.sync_enabled = enabled;
            config.sync_text_enabled = text_enabled;
            config.sync_image_enabled = image_enabled;
            config.clone()
        };
        if let Err(err) = storage::save(&self.config_dir, &snapshot) {
            tracing::warn!(error = %err, "同步开关写入失败");
        }
        let settings = SyncSettings {
            enabled,
            text_enabled,
            image_enabled,
        };
        tracing::info!(enabled, text_enabled, image_enabled, "同步开关已更新");
        settings
    }

    /// 系统剪贴板变化回调（运行在监听线程）
    pub fn on_local_clipboard(&self) {
        let settings = self.settings();
        if !settings.enabled || (!settings.text_enabled && !settings.image_enabled) {
            return;
        }

        match read_clipboard_content(settings.text_enabled, settings.image_enabled) {
            LocalContent::Text(text) => self.send_local_text(&text),
            LocalContent::Image(image) => self.send_local_image(image),
            LocalContent::Empty => {}
        }
    }

    fn send_local_text(&self, text: &str) {
        let settings = self.settings();
        if !settings.enabled || !settings.text_enabled || text.is_empty() {
            return;
        }
        if text.len() > MAX_TEXT_BYTES {
            tracing::warn!(size = text.len(), "剪贴板文字超出限制，已跳过");
            return;
        }

        let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
        if self.should_ignore() {
            tracing::debug!("处于自写入抑制窗口，忽略剪贴板变化");
            return;
        }
        if self.is_recent_repeat(&hash) {
            tracing::debug!("短时间内的相同剪贴板内容，跳过重复广播");
            return;
        }

        let payload = ClipboardTextPayload {
            event_id: Uuid::new_v4().to_string(),
            origin_device_id: self.device_id(),
            sequence: self.next_sequence(),
            content_type: "text".to_string(),
            content_hash: hash.clone(),
            size: text.len(),
            format: "text/plain".to_string(),
            text: text.to_string(),
        };

        match self.outbox.send(Outgoing::Text(payload)) {
            Ok(()) => {
                self.mark_last_sent(hash);
                self.emit_activity("sent", text.to_string(), text.len(), None);
            }
            Err(_) => tracing::warn!("剪贴板广播通道已关闭"),
        }
    }

    fn send_local_image(&self, image: arboard::ImageData<'static>) {
        let settings = self.settings();
        if !settings.enabled || !settings.image_enabled {
            return;
        }
        let width = image.width as u32;
        let height = image.height as u32;
        if width == 0 || height == 0 {
            return;
        }
        if (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
            > MAX_IMAGE_RGBA_BYTES
        {
            tracing::warn!(width, height, "剪贴板图片尺寸过大，已跳过");
            return;
        }

        let png = match encode_png(width, height, &image.bytes) {
            Ok(png) => png,
            Err(err) => {
                tracing::warn!(error = %err, "图片编码失败，已跳过");
                return;
            }
        };
        if png.len() > MAX_IMAGE_BYTES {
            tracing::warn!(size = png.len(), "剪贴板图片超出限制，已跳过");
            return;
        }

        let hash = blake3::hash(&png).to_hex().to_string();
        if self.should_ignore() {
            tracing::debug!("处于自写入抑制窗口，忽略剪贴板变化");
            return;
        }
        if self.is_recent_repeat(&hash) {
            tracing::debug!("短时间内的相同图片内容，跳过重复广播");
            return;
        }

        let meta = ClipboardImageMeta {
            event_id: Uuid::new_v4().to_string(),
            origin_device_id: self.device_id(),
            sequence: self.next_sequence(),
            content_type: "image".to_string(),
            content_hash: hash.clone(),
            size: png.len(),
            format: "image/png".to_string(),
            width,
            height,
        };
        let payload = protocol::pack_image(&meta, &png);

        match self.outbox.send(Outgoing::Image(payload)) {
            Ok(()) => {
                self.mark_last_sent(hash);
                self.emit_activity(
                    "sent",
                    format!("图片 {width}×{height}"),
                    png.len(),
                    None,
                );
            }
            Err(_) => tracing::warn!("剪贴板广播通道已关闭"),
        }
    }

    /// 处理来自已配对设备的文字事件
    pub async fn handle_remote_text(&self, from_device_name: &str, payload: ClipboardTextPayload) {
        let settings = self.settings();
        if !settings.enabled || !settings.text_enabled {
            tracing::debug!("文字同步已关闭，丢弃收到的文字");
            return;
        }
        if payload.content_type != "text" || payload.format != "text/plain" {
            tracing::warn!(content_type = %payload.content_type, "暂不支持的内容类型");
            return;
        }
        if payload.text.len() > MAX_TEXT_BYTES || payload.text.len() != payload.size {
            tracing::warn!(size = payload.size, "文字事件大小非法，已跳过");
            return;
        }

        let hash = blake3::hash(payload.text.as_bytes()).to_hex().to_string();
        if hash != payload.content_hash {
            tracing::warn!("文字事件 Hash 校验失败，已跳过");
            return;
        }
        if payload.origin_device_id == self.device_id() {
            return;
        }
        if self.is_duplicate(&payload.event_id) {
            tracing::debug!(event_id = %payload.event_id, "重复的同步事件，已忽略");
            return;
        }

        self.mark_suppressed();
        let text = payload.text.clone();
        let written = tauri::async_runtime::spawn_blocking(move || write_clipboard_text(&text))
            .await
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, "剪贴板写入任务失败");
                false
            });
        if !written {
            tracing::warn!("写入系统剪贴板失败");
            return;
        }

        tracing::info!(
            device = from_device_name,
            bytes = payload.size,
            "已写入远端文字到剪贴板"
        );
        self.emit_activity(
            "received",
            payload.text,
            payload.size,
            Some(from_device_name.to_string()),
        );
    }

    /// 处理来自已配对设备的图片事件
    pub async fn handle_remote_image(
        &self,
        from_device_id: &str,
        from_device_name: &str,
        payload: &[u8],
    ) {
        let settings = self.settings();
        if !settings.enabled || !settings.image_enabled {
            tracing::debug!("图片同步已关闭，丢弃收到的图片");
            return;
        }

        let Some((meta, png)) = protocol::unpack_image(payload) else {
            tracing::warn!("图片事件载荷格式非法，已跳过");
            return;
        };
        if meta.content_type != "image" || meta.format != "image/png" {
            tracing::warn!(format = %meta.format, "暂不支持的图片格式");
            return;
        }
        if png.len() != meta.size || png.len() > MAX_IMAGE_BYTES {
            tracing::warn!(size = meta.size, "图片事件大小非法，已跳过");
            return;
        }
        if meta.origin_device_id != from_device_id || meta.origin_device_id == self.device_id() {
            tracing::warn!("图片事件来源不一致，已跳过");
            return;
        }
        let hash = blake3::hash(&png).to_hex().to_string();
        if hash != meta.content_hash {
            tracing::warn!("图片事件 Hash 校验失败，已跳过");
            return;
        }
        if self.is_duplicate(&meta.event_id) {
            tracing::debug!(event_id = %meta.event_id, "重复的图片事件，已忽略");
            return;
        }

        let decoded = match decode_png(&png) {
            Ok(decoded) => decoded,
            Err(err) => {
                tracing::warn!(error = %err, "图片解码失败，已跳过");
                return;
            }
        };

        self.mark_suppressed();
        let (width, height, rgba) = decoded;
        let written = tauri::async_runtime::spawn_blocking(move || {
            write_clipboard_image(width, height, rgba)
        })
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(error = %err, "图片写入任务失败");
            false
        });
        if !written {
            tracing::warn!("写入系统剪贴板图片失败");
            return;
        }

        tracing::info!(
            device = from_device_name,
            width,
            height,
            bytes = meta.size,
            "已写入远端图片到剪贴板"
        );
        self.emit_activity(
            "received",
            format!("图片 {width}×{height}"),
            meta.size,
            Some(from_device_name.to_string()),
        );
    }

    fn device_id(&self) -> String {
        self.config.lock().unwrap().device_id.clone()
    }

    fn next_sequence(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// 自写入抑制窗口内忽略事件，避免把刚写入的内容再广播回对端
    fn should_ignore(&self) -> bool {
        let mut guard = self.suppress.lock().unwrap();
        let Some(entry) = guard.as_ref() else {
            return false;
        };
        if Instant::now() >= entry.expires {
            *guard = None;
            return false;
        }
        true
    }

    fn mark_suppressed(&self) {
        *self.suppress.lock().unwrap() = Some(SuppressEntry {
            expires: Instant::now() + SUPPRESS_WINDOW,
        });
    }

    fn is_recent_repeat(&self, hash: &str) -> bool {
        let guard = self.last_sent.lock().unwrap();
        matches!(guard.as_ref(), Some((sent, at)) if sent == hash && at.elapsed() < REPEAT_GUARD)
    }

    fn mark_last_sent(&self, hash: String) {
        *self.last_sent.lock().unwrap() = Some((hash, Instant::now()));
    }

    fn is_duplicate(&self, event_id: &str) -> bool {
        let mut seen = self.seen_events.lock().unwrap();
        seen.retain(|_, at| at.elapsed() < EVENT_TTL);
        seen.insert(event_id.to_string(), Instant::now()).is_some()
    }

    fn emit_activity(&self, direction: &str, preview: String, size: usize, device_name: Option<String>) {
        let trimmed: String = preview.chars().take(120).collect();
        let activity = ClipboardActivity {
            direction: direction.to_string(),
            preview: trimmed,
            size,
            device_name,
            timestamp: protocol::now_millis(),
        };
        if let Err(err) = self.app.emit(EVENT_CLIPBOARD_SYNC, activity) {
            tracing::warn!(error = %err, "剪贴板同步事件发送失败");
        }
    }
}

fn read_clipboard_content(text_enabled: bool, image_enabled: bool) -> LocalContent {
    let mut clipboard = match arboard::Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(err) => {
            tracing::debug!(error = %err, "打开剪贴板失败");
            return LocalContent::Empty;
        }
    };

    if text_enabled {
        if let Ok(text) = clipboard.get_text() {
            if !text.is_empty() {
                return LocalContent::Text(text);
            }
        }
    }
    if image_enabled {
        if let Ok(image) = clipboard.get_image() {
            return LocalContent::Image(image);
        }
    }
    LocalContent::Empty
}

fn write_clipboard_text(text: &str) -> bool {
    match arboard::Clipboard::new() {
        Ok(mut clipboard) => clipboard.set_text(text.to_string()).is_ok(),
        Err(err) => {
            tracing::warn!(error = %err, "打开剪贴板失败");
            false
        }
    }
}

fn write_clipboard_image(width: u32, height: u32, rgba: Vec<u8>) -> bool {
    let image = arboard::ImageData {
        width: width as usize,
        height: height as usize,
        bytes: std::borrow::Cow::Owned(rgba),
    };
    match arboard::Clipboard::new() {
        Ok(mut clipboard) => clipboard.set_image(image).is_ok(),
        Err(err) => {
            tracing::warn!(error = %err, "打开剪贴板失败");
            false
        }
    }
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() < expected {
        return Err("RGBA 数据长度不足".into());
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgba[..expected])?;
    }
    Ok(out)
}

fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), Box<dyn std::error::Error>> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf)?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("仅支持 RGBA8 PNG".into());
    }
    buf.truncate(info.buffer_size());
    Ok((info.width, info.height, buf))
}

/// 启动 Windows 剪贴板监听（WM_CLIPBOARDUPDATE，非轮询）
pub fn spawn_monitor(sync: Arc<ClipSync>) {
    std::thread::spawn(move || {
        let mut monitor = match clipboard_win::Monitor::new() {
            Ok(monitor) => monitor,
            Err(err) => {
                tracing::error!(error = %err, "剪贴板监听启动失败");
                return;
            }
        };
        tracing::info!("剪贴板监听已启动");
        loop {
            match monitor.recv() {
                Ok(true) => sync.on_local_clipboard(),
                Ok(false) => break,
                Err(err) => {
                    tracing::warn!(error = %err, "剪贴板监听中断");
                    break;
                }
            }
        }
    });
}

/// 把本机剪贴板变化广播给所有已配对在线设备
pub fn spawn_broadcaster(network: Arc<NetworkManager>, sync: Arc<ClipSync>) {
    tauri::async_runtime::spawn(async move {
        let Some(mut rx) = sync.take_outbox() else {
            return;
        };
        while let Some(item) = rx.recv().await {
            match item {
                Outgoing::Text(payload) => {
                    network.broadcast_json(MSG_CLIPBOARD_TEXT, &payload).await;
                }
                Outgoing::Image(payload) => {
                    network.broadcast_raw(MSG_CLIPBOARD_IMAGE, payload).await;
                }
            }
        }
    });
}
