use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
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
/// 历史记录单页最大条数，避免一次读取过多缩略图
const HISTORY_PAGE_MAX: usize = 100;
/// 本机写入剪贴板后抑制回环的时间窗口
/// Windows 写入会投递多次 WM_CLIPBOARDUPDATE（含中间态），窗口内统一忽略
const SUPPRESS_WINDOW: Duration = Duration::from_millis(1000);
/// 已处理远端事件保留时长，用于去重
const EVENT_TTL: Duration = Duration::from_secs(600);
/// 同内容短时间重复发送的保护窗口（用户稍后再次复制仍会同步）
const REPEAT_GUARD: Duration = Duration::from_millis(500);
/// 剪贴板连续变化的合并窗口：窗口内只读取最后一次变化。
/// 微信双击聊天记录等操作会在极短时间内「清空-写入-恢复旧内容」连发多次事件，
/// 合并后内容与之前一致即可识别为假事件，避免误广播
const SETTLE_WINDOW: Duration = Duration::from_millis(250);
/// 延迟渲染型应用重试读取前的等待时间
const DELAYED_RENDER_RETRY: Duration = Duration::from_millis(150);

pub const EVENT_CLIPBOARD_SYNC: &str = "clipboard-sync";
pub const EVENT_HISTORY: &str = "history-updated";
pub const EVENT_SYNC_SETTINGS: &str = "sync-settings-updated";
pub const EVENT_NOTIFY_SETTINGS: &str = "notify-settings-updated";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItemView {
    pub id: String,
    pub direction: String,
    /// text | image
    pub content_type: String,
    pub preview: String,
    pub size: usize,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub timestamp: i64,
    /// 图片历史的小尺寸预览（data URL），按页读取时填充
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPageView {
    pub items: Vec<HistoryItemView>,
    /// 历史记录总条数，用于前端翻页
    pub total: usize,
}

/// 待落盘的历史内容
enum HistoryContent {
    Text(String),
    Image(Vec<u8>),
}

#[derive(Clone)]
struct HistoryEntry {
    view: HistoryItemView,
    /// 内容文件路径：文字为 text/<id>.txt，图片为 images/<id>.png
    path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSettings {
    pub enabled: bool,
    pub text_enabled: bool,
    pub image_enabled: bool,
    pub history_limit: u32,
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
    history: Mutex<VecDeque<HistoryEntry>>,
    /// 剪贴板事件序号，用于合并窗口内只让最后一次事件执行读取
    event_generation: AtomicU64,
    /// 距上次读取累计的剪贴板变化次数，大于 1 表示事件连发
    events_since_read: AtomicUsize,
    /// 最近一次在本机剪贴板上观察到的内容 Hash，用于识别「内容未变化」的连发事件
    last_observed: Mutex<Option<String>>,
}

impl ClipSync {
    pub fn new(app: AppHandle, config_dir: &PathBuf, config: AppConfig) -> Self {
        let (outbox, outbox_rx) = mpsc::unbounded_channel();
        let settings = SyncSettings {
            enabled: config.sync_enabled,
            text_enabled: config.sync_text_enabled,
            image_enabled: config.sync_image_enabled,
            history_limit: config.history_limit,
        };
        tracing::info!(
            enabled = settings.enabled,
            text_enabled = settings.text_enabled,
            image_enabled = settings.image_enabled,
            "剪贴板同步状态初始化"
        );
        let sync = Self {
            app,
            config_dir: config_dir.clone(),
            config: Mutex::new(config),
            sequence: AtomicU64::new(0),
            outbox,
            outbox_rx: Mutex::new(Some(outbox_rx)),
            suppress: Mutex::new(None),
            last_sent: Mutex::new(None),
            seen_events: Mutex::new(HashMap::new()),
            history: Mutex::new(VecDeque::new()),
            event_generation: AtomicU64::new(0),
            events_since_read: AtomicUsize::new(0),
            last_observed: Mutex::new(None),
        };
        // 启动时加载上次持久化的历史记录（仅元数据，内容按需读取）
        sync.load_persisted_history();
        sync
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
            history_limit: config.history_limit,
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
            history_limit: snapshot.history_limit,
        };
        tracing::info!(enabled, text_enabled, image_enabled, "同步开关已更新");
        if let Err(err) = self.app.emit(EVENT_SYNC_SETTINGS, settings) {
            tracing::warn!(error = %err, "同步设置事件发送失败");
        }
        settings
    }

    /// 调整历史记录条数上限并立即裁剪
    pub fn set_history_limit(&self, limit: u32) -> SyncSettings {
        let limit = limit.clamp(10, 500);
        let snapshot = {
            let mut config = self.config.lock().unwrap();
            config.history_limit = limit;
            config.clone()
        };
        if let Err(err) = storage::save(&self.config_dir, &snapshot) {
            tracing::warn!(error = %err, "历史记录上限写入失败");
        }
        let removed: Vec<HistoryEntry> = {
            let mut history = self.history.lock().unwrap();
            let start = (limit as usize).min(history.len());
            history.drain(start..).collect()
        };
        for entry in &removed {
            self.remove_entry_files(entry);
        }
        self.write_index();
        self.emit_history();
        self.settings()
    }

    /// 缓存根目录：默认系统临时目录下的 clipflow，可在设置中指定
    pub fn cache_root(&self) -> PathBuf {
        self.config
            .lock()
            .unwrap()
            .cache_dir
            .as_ref()
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| std::env::temp_dir().join("clipflow"))
    }

    /// 当前生效的缓存目录（用于界面展示）
    pub fn cache_dir_display(&self) -> String {
        self.cache_root().display().to_string()
    }

    /// 是否设置了自定义缓存目录
    pub fn cache_dir_custom(&self) -> bool {
        self.config
            .lock()
            .unwrap()
            .cache_dir
            .as_ref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
    }

    /// 设置缓存目录并持久化；仅影响传输临时文件，历史记录保存在配置目录不受影响
    pub fn set_cache_dir(&self, dir: Option<String>) -> Result<String, String> {
        let normalized = dir
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if let Some(path) = &normalized {
            let metadata = std::fs::metadata(path).map_err(|err| format!("目录不可用：{err}"))?;
            if !metadata.is_dir() {
                return Err("请选择文件夹作为缓存目录".to_string());
            }
            let probe = PathBuf::from(path).join(".clipflow-write-test");
            std::fs::write(&probe, b"ok").map_err(|err| format!("目录不可写：{err}"))?;
            let _ = std::fs::remove_file(&probe);
        }

        let snapshot = {
            let mut config = self.config.lock().unwrap();
            config.cache_dir = normalized.clone();
            config.clone()
        };
        storage::save(&self.config_dir, &snapshot).map_err(|err| err.to_string())?;

        tracing::info!(dir = ?normalized, "缓存目录已更新");
        Ok(self.cache_dir_display())
    }

    /// 历史记录目录：位于应用配置目录，重启后仍可恢复
    fn history_dir(&self) -> PathBuf {
        self.config_dir.join("history")
    }

    fn history_text_dir(&self) -> PathBuf {
        self.history_dir().join("text")
    }

    fn history_image_dir(&self) -> PathBuf {
        self.history_dir().join("images")
    }

    fn history_thumb_dir(&self) -> PathBuf {
        self.history_dir().join("thumbs")
    }

    fn history_index_path(&self) -> PathBuf {
        self.history_dir().join("index.json")
    }

    /// 文字内容落盘
    fn write_history_text(&self, id: &str, text: &str) -> Option<PathBuf> {
        let dir = self.history_text_dir();
        if let Err(err) = std::fs::create_dir_all(&dir) {
            tracing::warn!(error = %err, "创建历史文字目录失败");
            return None;
        }
        let path = dir.join(format!("{id}.txt"));
        match std::fs::write(&path, text.as_bytes()) {
            Ok(()) => Some(path),
            Err(err) => {
                tracing::warn!(error = %err, "历史文字写入失败");
                None
            }
        }
    }

    /// 图片原图落盘
    fn write_history_image(&self, id: &str, png: &[u8]) -> Option<PathBuf> {
        let dir = self.history_image_dir();
        if let Err(err) = std::fs::create_dir_all(&dir) {
            tracing::warn!(error = %err, "创建历史图片目录失败");
            return None;
        }
        let path = dir.join(format!("{id}.png"));
        match std::fs::write(&path, png) {
            Ok(()) => Some(path),
            Err(err) => {
                tracing::warn!(error = %err, "历史图片写入失败");
                None
            }
        }
    }

    /// 缩略图单独落盘，索引文件只保存元数据，避免体积膨胀
    fn write_history_thumb(&self, id: &str, png: &[u8]) -> Option<String> {
        let thumb = thumbnail_png(png)?;
        let dir = self.history_thumb_dir();
        if let Err(err) = std::fs::create_dir_all(&dir) {
            tracing::warn!(error = %err, "创建历史缩略图目录失败");
            return Some(png_data_url(&thumb));
        }
        if let Err(err) = std::fs::write(dir.join(format!("{id}.png")), &thumb) {
            tracing::warn!(error = %err, "历史缩略图写入失败");
        }
        Some(png_data_url(&thumb))
    }

    /// 读取条目缩略图；文件缺失时从原图重建
    fn thumbnail_for(&self, entry: &HistoryEntry) -> Option<String> {
        let path = self.history_thumb_dir().join(format!("{}.png", entry.view.id));
        if let Ok(bytes) = std::fs::read(&path) {
            return Some(png_data_url(&bytes));
        }
        let source = entry.path.as_ref()?;
        let png = std::fs::read(source).ok()?;
        self.write_history_thumb(&entry.view.id, &png)
    }

    /// 删除条目对应的内容与缩略图文件
    fn remove_entry_files(&self, entry: &HistoryEntry) {
        if let Some(path) = &entry.path {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_file(self.history_thumb_dir().join(format!("{}.png", entry.view.id)));
    }

    /// 重建索引文件（仅元数据），先写临时文件再重命名，避免中断损坏
    fn write_index(&self) {
        let views: Vec<HistoryItemView> = {
            let history = self.history.lock().unwrap();
            history.iter().map(|entry| entry.view.clone()).collect()
        };
        let dir = self.history_dir();
        if let Err(err) = std::fs::create_dir_all(&dir) {
            tracing::warn!(error = %err, "创建历史目录失败");
            return;
        }
        let bytes = match serde_json::to_vec(&views) {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(error = %err, "历史索引序列化失败");
                return;
            }
        };
        let tmp = dir.join("index.json.tmp");
        if let Err(err) = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, self.history_index_path())) {
            tracing::warn!(error = %err, "历史索引写入失败");
        }
    }

    /// 启动时加载历史索引，丢弃内容文件缺失的条目
    fn load_persisted_history(&self) {
        let index = self.history_index_path();
        if !index.exists() {
            return;
        }
        let views: Vec<HistoryItemView> = match std::fs::read(&index)
            .map_err(|err| err.to_string())
            .and_then(|raw| serde_json::from_slice(&raw).map_err(|err| err.to_string()))
        {
            Ok(views) => views,
            Err(err) => {
                tracing::warn!(error = %err, "历史索引解析失败，已忽略");
                return;
            }
        };
        let limit = self.config.lock().unwrap().history_limit as usize;
        let mut entries: VecDeque<HistoryEntry> = VecDeque::new();
        let mut stale = false;
        for view in views {
            let path = match view.content_type.as_str() {
                "text" => Some(self.history_text_dir().join(format!("{}.txt", view.id))),
                "image" => Some(self.history_image_dir().join(format!("{}.png", view.id))),
                _ => None,
            };
            let exists = path.as_ref().map(|path| path.exists()).unwrap_or(false);
            if !exists || entries.len() >= limit {
                stale = true;
                continue;
            }
            entries.push_back(HistoryEntry { view, path });
        }
        let count = entries.len();
        *self.history.lock().unwrap() = entries;
        if stale {
            self.write_index();
        }
        tracing::info!(count, "已加载持久化的剪贴板历史");
    }

    /// 历史记录占用的磁盘字节数
    pub fn history_cache_usage(&self) -> u64 {
        storage::dir_size(&self.history_dir())
    }

    /// 清空历史记录与磁盘文件，返回释放的字节数
    pub fn clear_history(&self) -> u64 {
        let freed = self.history_cache_usage();
        self.history.lock().unwrap().clear();
        let _ = std::fs::remove_dir_all(self.history_dir());
        self.emit_history();
        tracing::info!(bytes = freed, "已清空剪贴板历史");
        freed
    }

    pub fn notify_enabled(&self) -> bool {
        self.config.lock().unwrap().notify_enabled
    }

    pub fn default_save_dir(&self) -> Option<String> {
        self.config.lock().unwrap().default_save_dir.clone()
    }

    /// 设置默认保存位置并持久化；传入空值时关闭自动保存
    pub fn set_default_save_dir(&self, dir: Option<String>) -> Result<Option<String>, String> {
        let normalized = dir
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if let Some(path) = &normalized {
            let metadata = std::fs::metadata(path).map_err(|err| format!("目录不可用：{err}"))?;
            if !metadata.is_dir() {
                return Err("请选择文件夹作为默认保存位置".to_string());
            }
        }
        let snapshot = {
            let mut config = self.config.lock().unwrap();
            config.default_save_dir = normalized.clone();
            config.clone()
        };
        if let Err(err) = storage::save(&self.config_dir, &snapshot) {
            tracing::warn!(error = %err, "默认保存位置写入失败");
        }
        tracing::info!(dir = ?normalized, "默认保存位置已更新");
        Ok(normalized)
    }

    /// 更新系统通知开关并持久化
    pub fn set_notify_enabled(&self, enabled: bool) -> bool {
        let snapshot = {
            let mut config = self.config.lock().unwrap();
            config.notify_enabled = enabled;
            config.clone()
        };
        if let Err(err) = storage::save(&self.config_dir, &snapshot) {
            tracing::warn!(error = %err, "通知开关写入失败");
        }
        tracing::info!(enabled, "系统通知开关已更新");
        if let Err(err) = self.app.emit(EVENT_NOTIFY_SETTINGS, enabled) {
            tracing::warn!(error = %err, "通知设置事件发送失败");
        }
        snapshot.notify_enabled
    }

    /// 发送系统通知；关闭通知或发送失败时静默跳过
    pub fn notify(&self, title: &str, body: &str) {
        if !self.notify_enabled() {
            return;
        }
        if let Err(err) = self
            .app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show()
        {
            tracing::debug!(error = %err, "系统通知发送失败");
        }
    }

    /// 系统剪贴板变化回调（运行在监听线程）。
    /// 变化在合并窗口内去抖，只读取最后一次，过滤应用连发的中间态事件
    pub fn on_local_clipboard(self: &Arc<Self>) {
        let generation = self.event_generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.events_since_read.fetch_add(1, Ordering::SeqCst);
        let sync = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE_WINDOW);
            // 合并窗口内出现了更新的变化时，交由最后一次事件负责读取
            if sync.event_generation.load(Ordering::SeqCst) != generation {
                return;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                sync.handle_clipboard_settled();
            }));
            if result.is_err() {
                tracing::error!("剪贴板处理发生 panic，本次变化已跳过");
            }
        });
    }

    /// 合并窗口结束后读取一次剪贴板内容并分发
    fn handle_clipboard_settled(self: &Arc<Self>) {
        let burst = self.events_since_read.swap(0, Ordering::SeqCst);
        if self.dispatch_clipboard(burst) {
            return;
        }
        // 延迟渲染型应用（部分截图工具）事件到达时数据可能尚未就绪，稍后重试一次
        let sync = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(DELAYED_RENDER_RETRY);
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync.dispatch_clipboard(burst)));
            if result.is_err() {
                tracing::error!("剪贴板重试读取发生 panic，本次变化已跳过");
            }
        });
    }

    /// 读取并分发一次剪贴板内容；返回是否读取到文字或图片
    fn dispatch_clipboard(&self, burst: usize) -> bool {
        let settings = self.settings();
        if !settings.enabled || (!settings.text_enabled && !settings.image_enabled) {
            return true;
        }

        match read_clipboard_content(settings.text_enabled, settings.image_enabled) {
            LocalContent::Text(text) => {
                self.send_local_text(&text, burst);
                true
            }
            LocalContent::Image(image) => {
                self.send_local_image(image, burst);
                true
            }
            LocalContent::Empty => {
                tracing::debug!("剪贴板未读取到文字或图片内容");
                false
            }
        }
    }

    fn send_local_text(&self, text: &str, burst: usize) {
        let settings = self.settings();
        if !settings.enabled || !settings.text_enabled || text.is_empty() {
            return;
        }
        if text.len() > MAX_TEXT_BYTES {
            tracing::warn!(size = text.len(), "剪贴板文字超出限制，已跳过");
            return;
        }

        let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
        self.mark_observed(&hash);
        if self.should_ignore() {
            tracing::debug!("处于自写入抑制窗口，忽略剪贴板变化");
            return;
        }
        if self.is_spurious_repeat(&hash, burst) {
            tracing::debug!("连发事件合并后内容未变化，跳过重复广播");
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
                self.push_history(
                    HistoryItemView {
                        id: Uuid::new_v4().to_string(),
                        direction: "sent".to_string(),
                        content_type: "text".to_string(),
                        preview: text.chars().take(120).collect(),
                        size: text.len(),
                        device_id: None,
                        device_name: None,
                        timestamp: protocol::now_millis(),
                        thumbnail: None,
                    },
                    HistoryContent::Text(text.to_string()),
                );
            }
            Err(_) => tracing::warn!("剪贴板广播通道已关闭"),
        }
    }

    fn send_local_image(&self, image: arboard::ImageData<'static>, burst: usize) {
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
        self.mark_observed(&hash);
        if self.should_ignore() {
            tracing::debug!("处于自写入抑制窗口，忽略剪贴板变化");
            return;
        }
        if self.is_spurious_repeat(&hash, burst) {
            tracing::debug!("连发事件合并后内容未变化，跳过重复广播");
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
                self.push_history(
                    HistoryItemView {
                        id: Uuid::new_v4().to_string(),
                        direction: "sent".to_string(),
                        content_type: "image".to_string(),
                        preview: format!("图片 {width}×{height}"),
                        size: png.len(),
                        device_id: None,
                        device_name: None,
                        timestamp: protocol::now_millis(),
                        thumbnail: None,
                    },
                    HistoryContent::Image(png),
                );
            }
            Err(_) => tracing::warn!("剪贴板广播通道已关闭"),
        }
    }

    /// 处理来自已配对设备的文字事件
    pub async fn handle_remote_text(
        &self,
        from_device_id: &str,
        from_device_name: &str,
        payload: ClipboardTextPayload,
    ) {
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
        let received_text = payload.text;
        self.emit_activity(
            "received",
            received_text.clone(),
            payload.size,
            Some(from_device_name.to_string()),
        );
        self.push_history(
            HistoryItemView {
                id: Uuid::new_v4().to_string(),
                direction: "received".to_string(),
                content_type: "text".to_string(),
                preview: received_text.chars().take(120).collect(),
                size: payload.size,
                device_id: Some(from_device_id.to_string()),
                device_name: Some(from_device_name.to_string()),
                timestamp: protocol::now_millis(),
                thumbnail: None,
            },
            HistoryContent::Text(received_text),
        );
        self.notify(
            "收到剪贴板文字",
            &format!("来自 {from_device_name} 的文字已写入剪贴板"),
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
        self.push_history(
            HistoryItemView {
                id: Uuid::new_v4().to_string(),
                direction: "received".to_string(),
                content_type: "image".to_string(),
                preview: format!("图片 {width}×{height}"),
                size: meta.size,
                device_id: Some(from_device_id.to_string()),
                device_name: Some(from_device_name.to_string()),
                timestamp: protocol::now_millis(),
                thumbnail: None,
            },
            HistoryContent::Image(png),
        );
        self.notify(
            "收到剪贴板图片",
            &format!("来自 {from_device_name} 的图片 {width}×{height} 已写入剪贴板"),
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

    /// 记录本机剪贴板最近观察到的内容 Hash（无论是否广播，内容确实存在即记录）
    fn mark_observed(&self, hash: &str) {
        *self.last_observed.lock().unwrap() = Some(hash.to_string());
    }

    /// 连发事件合并后内容与之前一致：多为应用「清空剪贴板又恢复旧内容」造成
    /// （如微信双击聊天记录后恢复上次复制的内容），跳过广播；
    /// 单次事件的相同内容仍视为用户主动重新复制，照常同步
    fn is_spurious_repeat(&self, hash: &str, burst: usize) -> bool {
        if burst <= 1 {
            return false;
        }
        let guard = self.last_observed.lock().unwrap();
        matches!(guard.as_ref(), Some(observed) if observed == hash)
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

    /// 分页读取历史记录；缩略图按页生成，避免一次返回大量图片
    pub fn history_page(&self, offset: usize, limit: usize) -> HistoryPageView {
        let limit = limit.clamp(1, HISTORY_PAGE_MAX);
        let (entries, total) = {
            let history = self.history.lock().unwrap();
            let entries: Vec<HistoryEntry> = history
                .iter()
                .skip(offset)
                .take(limit)
                .cloned()
                .collect();
            (entries, history.len())
        };
        let items = entries
            .iter()
            .map(|entry| {
                let mut view = entry.view.clone();
                if view.content_type == "image" {
                    view.thumbnail = self.thumbnail_for(entry);
                }
                view
            })
            .collect();
        HistoryPageView { items, total }
    }

    /// 读取历史图片原图，返回可放大的 data URL
    pub fn history_image(&self, id: &str) -> Result<String, String> {
        let path = {
            let history = self.history.lock().unwrap();
            let entry = history
                .iter()
                .find(|entry| entry.view.id == id)
                .ok_or_else(|| "历史记录不存在".to_string())?;
            if entry.view.content_type != "image" {
                return Err("该记录不是图片".to_string());
            }
            entry
                .path
                .clone()
                .ok_or_else(|| "图片文件已丢失".to_string())?
        };
        let png = std::fs::read(&path).map_err(|err| format!("读取图片失败：{err}"))?;
        Ok(png_data_url(&png))
    }

    fn emit_history(&self) {
        let total = self.history.lock().unwrap().len();
        if let Err(err) = self.app.emit(EVENT_HISTORY, total) {
            tracing::warn!(error = %err, "历史记录事件发送失败");
        }
    }

    fn push_history(&self, view: HistoryItemView, content: HistoryContent) {
        let path = match &content {
            HistoryContent::Text(text) => self.write_history_text(&view.id, text),
            HistoryContent::Image(png) => {
                let path = self.write_history_image(&view.id, png);
                self.write_history_thumb(&view.id, png);
                path
            }
        };
        tracing::debug!(
            direction = %view.direction,
            content_type = %view.content_type,
            "写入同步历史"
        );
        let removed: Vec<HistoryEntry> = {
            let limit = self.config.lock().unwrap().history_limit as usize;
            let mut history = self.history.lock().unwrap();
            history.push_front(HistoryEntry { view, path });
            let start = limit.min(history.len());
            history.drain(start..).collect()
        };
        for entry in &removed {
            self.remove_entry_files(entry);
        }
        self.write_index();
        self.emit_history();
    }

    /// 重新复制历史条目到系统剪贴板（抑制广播，避免回环）
    pub async fn copy_history_item(&self, id: &str) -> Result<(), String> {
        let found = {
            let history = self.history.lock().unwrap();
            history
                .iter()
                .find(|entry| entry.view.id == id)
                .map(|entry| (entry.view.content_type.clone(), entry.path.clone()))
        };
        let Some((content_type, path)) = found else {
            return Err("历史记录不存在".to_string());
        };
        let Some(path) = path else {
            return Err("历史记录内容已丢失".to_string());
        };

        self.mark_suppressed();
        let written = tauri::async_runtime::spawn_blocking(move || {
            if content_type == "text" {
                return match std::fs::read_to_string(&path) {
                    Ok(text) => write_clipboard_text(&text),
                    Err(err) => {
                        tracing::warn!(error = %err, "读取历史文字失败");
                        false
                    }
                };
            }
            match std::fs::read(&path)
                .ok()
                .and_then(|png| decode_png(&png).ok())
            {
                Some((width, height, rgba)) => write_clipboard_image(width, height, rgba),
                None => false,
            }
        })
        .await
        .unwrap_or(false);

        if written {
            Ok(())
        } else {
            Err("写入系统剪贴板失败".to_string())
        }
    }

    fn emit_activity(&self, direction: &str, preview: String, size: usize, device_name: Option<String>) {        let trimmed: String = preview.chars().take(120).collect();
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
    if text_enabled {
        // 文字读取放在独立作用域，读完立即关闭剪贴板再尝试图片
        if let Ok(mut clipboard) = arboard::Clipboard::new() {
            if let Ok(text) = clipboard.get_text() {
                if !text.is_empty() {
                    return LocalContent::Text(text);
                }
            }
        }
    }

    if image_enabled {
        // 1) 标准路径：arboard 内置 get_image，覆盖 CF_BITMAP / CF_DIB / CF_DIBV5 / CF_ENHMETAFILE
        if let Ok(mut clipboard) = arboard::Clipboard::new() {
            if let Ok(image) = clipboard.get_image() {
                return LocalContent::Image(image);
            }
        }

        // 2) 兜底：直接读 CF_DIBV5 / CF_DIB 原始字节，自行解析（扩展 BI_BITFIELDS 支持）
        if let Some(image) = read_clipboard_dib_fallback() {
            return LocalContent::Image(image);
        }

        // 3) 兜底：CF_BITMAP → GetDIBits → BMP（clipboard-win Bitmap 格式）
        if let Some(image) = read_bitmap_fallback() {
            return LocalContent::Image(image);
        }
    }
    LocalContent::Empty
}

/// 直接读取剪贴板中的 CF_DIBV5 / CF_DIB 原始字节并自行解析为 RGBA。
/// 不再经由第三方位图解码器，避免其对异常位图数据越界访问导致闪退（如微信「复制图片」）
fn read_clipboard_dib_fallback() -> Option<arboard::ImageData<'static>> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    const CF_DIB: u32 = 8;
    const CF_DIBV5: u32 = 17;

    if unsafe { OpenClipboard(0 as _) } == 0 {
        return None;
    }
    let result = (|| -> Option<arboard::ImageData<'static>> {
        for format in [CF_DIBV5, CF_DIB] {
            if !clipboard_win::raw::is_format_avail(format) {
                continue;
            }
            let handle = unsafe { GetClipboardData(format) };
            if handle.is_null() {
                continue;
            }
            let size = unsafe { GlobalSize(handle) };
            let data = unsafe { GlobalLock(handle) };
            if data.is_null() {
                continue;
            }
            let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) }.to_vec();
            unsafe { GlobalUnlock(handle) };
            match decode_dib(&bytes) {
                Ok((width, height, rgba)) => {
                    return Some(arboard::ImageData {
                        width,
                        height,
                        bytes: std::borrow::Cow::Owned(rgba),
                    });
                }
                Err(err) => {
                    tracing::debug!(format, error = %err, "剪贴板 DIB 解析失败");
                }
            }
        }
        None
    })();
    unsafe { CloseClipboard() };
    result
}

/// CF_BITMAP 兜底路径：clipboard_win 读取后返回 BMP（BI_RGB / BI_BITFIELDS）
fn read_bitmap_fallback() -> Option<arboard::ImageData<'static>> {
    use clipboard_win::{formats, get_clipboard};

    let bmp: Vec<u8> = match get_clipboard(formats::Bitmap) {
        Ok(bytes) => bytes,
        Err(err) => {
            tracing::debug!(error = %err, "剪贴板位图兜底读取失败");
            return None;
        }
    };
    match decode_bmp(&bmp) {
        Ok((width, height, rgba)) => Some(arboard::ImageData {
            width,
            height,
            bytes: std::borrow::Cow::Owned(rgba),
        }),
        Err(err) => {
            tracing::warn!(error = %err, "剪贴板位图兜底解码失败");
            None
        }
    }
}

/// 解析剪贴板原始 DIB（BITMAPINFOHEADER + 像素数据）为 RGBA。
/// 支持 BI_RGB(0)、BI_BITFIELDS(3)；BI_BITFIELDS 掩码位于
/// - 40 字节头后 12 字节（RGB 掩码）
/// - V4(108)/V5(124) 头内置
/// 全程安全代码 + checked 运算 + 边界校验
fn decode_dib(dib: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    if dib.len() < 40 {
        return Err("DIB 数据长度不足".to_string());
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().unwrap()) as usize;
    let width = i32::from_le_bytes(dib[4..8].try_into().unwrap());
    let height = i32::from_le_bytes(dib[8..12].try_into().unwrap());
    let bpp = u16::from_le_bytes(dib[14..16].try_into().unwrap());
    let compression = u32::from_le_bytes(dib[16..20].try_into().unwrap());

    if width <= 0 || height == 0 || !matches!(bpp, 16 | 24 | 32) {
        return Err(format!(
            "不支持的 DIB 格式 width={width} height={height} bpp={bpp}"
        ));
    }
    if compression != 0 && compression != 3 {
        return Err(format!("不支持的压缩类型 compression={compression}"));
    }

    let (r_mask, g_mask, b_mask, a_mask) = match compression {
        0 => match bpp {
            24 => (0xFF0000, 0x00FF00, 0x0000FF, 0x00000000),
            32 => (0x00FF0000, 0x0000FF00, 0x000000FF, 0xFF000000),
            16 => (0x7C00, 0x03E0, 0x001F, 0x0000), // 5-6-5
            _ => return Err("BI_RGB 仅支持 16/24/32 位".to_string()),
        },
        3 => {
            // BI_BITFIELDS：掩码来源取决于头长
            let mask_start = if header_size <= 40 {
                40usize
            } else if header_size >= 108 {
                // V4/V5 头内位于 offset 56
                56usize
            } else {
                return Err(format!("未知 BI_BITFIELDS 头长 {header_size}").to_string());
            };
            if mask_start.saturating_add(12) > dib.len() {
                return Err("BI_BITFIELDS 掩码数据不足".to_string());
            }
            let r = u32::from_le_bytes(dib[mask_start..mask_start + 4].try_into().unwrap());
            let g = u32::from_le_bytes(
                dib[mask_start + 4..mask_start + 8].try_into().unwrap(),
            );
            let b = u32::from_le_bytes(
                dib[mask_start + 8..mask_start + 12].try_into().unwrap(),
            );
            let a = if header_size >= 108 {
                // V4/V5 头 +4 字节 alpha mask
                if dib.len() >= mask_start + 16 {
                    u32::from_le_bytes(
                        dib[mask_start + 12..mask_start + 16].try_into().unwrap(),
                    )
                } else {
                    0
                }
            } else {
                0
            };
            (r, g, b, a)
        }
        _ => unreachable!(),
    };

    let w = width as usize;
    let h = height.unsigned_abs() as usize;
    let row_size = ((w.saturating_mul(bpp as usize).saturating_add(31)) / 32).saturating_mul(4);
    let pixel_offset = header_size;
    let total_pixels = w
        .checked_mul(h)
        .ok_or_else(|| "图片尺寸超出处理上限".to_string())?;
    let rgba_len = total_pixels
        .checked_mul(4)
        .ok_or_else(|| "图片尺寸超出处理上限".to_string())?;
    if rgba_len > MAX_IMAGE_RGBA_BYTES {
        return Err("图片尺寸超出处理上限".to_string());
    }
    if pixel_offset.saturating_add(row_size.saturating_mul(h)) > dib.len() {
        return Err("DIB 像素数据长度不足".to_string());
    }

    let mut rgba = vec![0u8; rgba_len];
    for y in 0..h {
        let src_y = if height > 0 { h - 1 - y } else { y };
        let src_row = pixel_offset + src_y * row_size;
        for x in 0..w {
            let bit_offset = x * bpp as usize;
            let byte_start = src_row + (bit_offset / 8);
            let dst = (y * w + x) * 4;
            let raw = match bpp {
                16 => {
                    let bytes = [dib[byte_start], dib[byte_start + 1]];
                    u16::from_le_bytes(bytes) as u32
                }
                24 => {
                    let bytes = [dib[byte_start], dib[byte_start + 1], dib[byte_start + 2]];
                    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
                }
                32 => {
                    let bytes = [
                        dib[byte_start],
                        dib[byte_start + 1],
                        dib[byte_start + 2],
                        dib[byte_start + 3],
                    ];
                    u32::from_le_bytes(bytes)
                }
                _ => continue,
            };
            rgba[dst] = channel(raw, r_mask);
            rgba[dst + 1] = channel(raw, g_mask);
            rgba[dst + 2] = channel(raw, b_mask);
            rgba[dst + 3] = if a_mask != 0 {
                channel(raw, a_mask)
            } else {
                255
            };
        }
    }
    Ok((w, h, rgba))
}

/// 从位掩码中提取 8 位通道值
fn channel(raw: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let count = mask.count_ones();
    let shift = mask.trailing_zeros();
    let value = (raw & mask) >> shift;
    if count >= 8 {
        value as u8
    } else {
        // 位深 < 8，扩展到 8 位：value * 255 / (2^count - 1)
        let max = (1u32 << count) - 1;
        ((value * 255 + max / 2) / max) as u8
    }
}

/// 解析 clipboard-win 输出的 BMP（BI_RGB / BI_BITFIELDS，24/32 位）为 RGBA
fn decode_bmp(bmp: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    if bmp.len() < 54 || &bmp[0..2] != b"BM" {
        return Err("不是有效的 BMP 数据".to_string());
    }
    let off_bits = u32::from_le_bytes(bmp[10..14].try_into().unwrap()) as usize;
    let width = i32::from_le_bytes(bmp[18..22].try_into().unwrap());
    let height = i32::from_le_bytes(bmp[22..26].try_into().unwrap());
    let bpp = u16::from_le_bytes(bmp[28..30].try_into().unwrap());
    let compression = u32::from_le_bytes(bmp[30..34].try_into().unwrap());
    let header_size = u32::from_le_bytes(bmp[34..38].try_into().unwrap()) as usize;

    if width <= 0 || height == 0 || !matches!(bpp, 24 | 32) {
        return Err(format!(
            "不支持的位图格式 width={width} height={height} bpp={bpp}"
        ));
    }
    if compression != 0 && !(compression == 3 && bpp == 32) {
        return Err(format!("不支持的压缩类型 compression={compression}"));
    }

    let w = width as usize;
    let h = height.unsigned_abs() as usize;
    let byte_per_pixel = bpp as usize / 8;
    let row_size = ((w.saturating_mul(bpp as usize).saturating_add(31)) / 32).saturating_mul(4);
    if off_bits.saturating_add(row_size.saturating_mul(h)) > bmp.len() {
        return Err("BMP 像素数据长度不足".to_string());
    }

    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_y = if height > 0 { h - 1 - y } else { y };
        let src = off_bits + src_y * row_size;
        for x in 0..w {
            let px = src + x * byte_per_pixel;
            let dst = (y * w + x) * 4;
            rgba[dst] = bmp[px + 2];
            rgba[dst + 1] = bmp[px + 1];
            rgba[dst + 2] = bmp[px];
            rgba[dst + 3] = if bpp == 32 { bmp[px + 3] } else { 255 };
        }
    }
    // 32 位 BMP 常见 alpha 全 0，统一按不透明处理
    if bpp == 32 {
        let mut has_alpha = false;
        for y in 0..h {
            for x in 0..w {
                let alpha = rgba[(y * w + x) * 4 + 3];
                if alpha != 0 {
                    has_alpha = true;
                    break;
                }
            }
            if has_alpha {
                break;
            }
        }
        if !has_alpha {
            for alpha in rgba.iter_mut().skip(3).step_by(4) {
                *alpha = 255;
            }
        }
    }
    let _ = header_size;
    Ok((w, h, rgba))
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
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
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

const THUMBNAIL_MAX: u32 = 160;

/// 生成历史列表用的小图（PNG 字节），避免把原图传给前端
fn thumbnail_png(png: &[u8]) -> Option<Vec<u8>> {
    let (width, height, rgba) = decode_png(png).ok()?;
    let (thumb_w, thumb_h) = fit_thumbnail(width, height, THUMBNAIL_MAX);
    let mut out = vec![0u8; thumb_w as usize * thumb_h as usize * 4];
    for y in 0..thumb_h as usize {
        let src_y = (y * height as usize / thumb_h as usize).min(height as usize - 1);
        for x in 0..thumb_w as usize {
            let src_x = (x * width as usize / thumb_w as usize).min(width as usize - 1);
            let src = (src_y * width as usize + src_x) * 4;
            let dst = (y * thumb_w as usize + x) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    encode_png(thumb_w, thumb_h, &out).ok()
}

fn png_data_url(png: &[u8]) -> String {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
    format!("data:image/png;base64,{encoded}")
}

fn fit_thumbnail(width: u32, height: u32, max: u32) -> (u32, u32) {
    if width <= max && height <= max {
        return (width.max(1), height.max(1));
    }
    let scale = max as f32 / width.max(height) as f32;
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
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
            // 监听内部解析异常数据时可能 panic，捕获后继续监听而不是中断
            let received = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| monitor.recv()));
            match received {
                Ok(Ok(true)) => sync.on_local_clipboard(),
                Ok(Ok(false)) => break,
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "剪贴板监听中断");
                    break;
                }
                Err(_) => {
                    tracing::error!("剪贴板监听发生 panic，已继续运行");
                    continue;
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
