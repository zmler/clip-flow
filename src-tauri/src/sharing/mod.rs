use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use crate::network::protocol::{
    self, ErrorPayload, FileChunkMeta, ShareAcceptPayload, ShareFileMeta, ShareOfferPayload,
    ShareRejectPayload, TransferCompletePayload, MSG_ERROR, MSG_FILE_CHUNK, MSG_SHARE_ACCEPT,
    MSG_SHARE_OFFER, MSG_SHARE_REJECT, MSG_TRANSFER_COMPLETE,
};
use crate::network::NetworkManager;
use crate::storage;
use crate::sync::ClipSync;

pub const MAX_SHARE_FILES: usize = 200;
/// 接收临时文件目录（位于保存目录内，与目标同卷，完成后 rename 即完成）
const PARTIAL_DIR: &str = ".clipflow-part";
/// 旧版本使用的集中式接收缓存目录，仅用于清理残留
const LEGACY_RECV_DIR: &str = "clipflow-recv";
const CHUNK_SIZE: usize = 256 * 1024;
const PROGRESS_STEP: u64 = 1024 * 1024;

pub const EVENT_SHARE_OFFER: &str = "share-offer";
pub const EVENT_TRANSFER_PROGRESS: &str = "transfer-progress";
pub const EVENT_SHARE_STATUS: &str = "share-status";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareOfferView {
    pub share_id: String,
    pub device_id: String,
    pub device_name: String,
    pub files: Vec<ShareFileMeta>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgressEvent {
    pub share_id: String,
    pub file_id: String,
    pub name: String,
    pub received: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareStatusEvent {
    pub share_id: String,
    pub file_id: Option<String>,
    pub name: Option<String>,
    /// sent | downloading | completed | failed | rejected
    pub status: String,
    pub message: Option<String>,
}

struct IncomingShare {
    offer: ShareOfferPayload,
    device_id: String,
}

#[derive(Clone)]
struct OutgoingFile {
    meta: ShareFileMeta,
    path: PathBuf,
}

struct OutgoingShare {
    device_id: String,
    files: Vec<OutgoingFile>,
}

struct DownloadState {
    share_id: String,
    file_id: String,
    name: String,
    /// 文件夹分享时的相对保存路径（相对用户所选目录）
    relative_path: Option<PathBuf>,
    temp_path: PathBuf,
    target_dir: PathBuf,
    expected_hash: String,
    total: u64,
    received: u64,
    hasher: blake3::Hasher,
    last_emit: u64,
}

pub struct Sharing {
    app: AppHandle,
    clip_sync: Arc<ClipSync>,
    incoming: Mutex<HashMap<String, IncomingShare>>,
    outgoing: Mutex<HashMap<String, OutgoingShare>>,
    downloads: Mutex<HashMap<(String, String), DownloadState>>,
    /// 已取消的传输；file_id 为空表示整个共享已取消
    cancelled: Mutex<HashSet<(String, String)>>,
    /// 各共享的临时目录，用于清理取消或异常退出留下的残片
    partial_dirs: Mutex<HashMap<String, PathBuf>>,
}

impl Sharing {
    pub fn new(app: AppHandle, clip_sync: Arc<ClipSync>) -> Self {
        let sharing = Self {
            app,
            clip_sync,
            incoming: Mutex::new(HashMap::new()),
            outgoing: Mutex::new(HashMap::new()),
            downloads: Mutex::new(HashMap::new()),
            cancelled: Mutex::new(HashSet::new()),
            partial_dirs: Mutex::new(HashMap::new()),
        };
        // 上次运行异常退出时可能留下未完成的临时目录，启动时统一清理
        sharing.cleanup_stale_partials();
        sharing
    }

    pub fn offer_views(&self) -> Vec<ShareOfferView> {
        let incoming = self.incoming.lock().unwrap();
        let mut views: Vec<ShareOfferView> = incoming
            .values()
            .map(|share| ShareOfferView {
                share_id: share.offer.share_id.clone(),
                device_id: share.offer.device_id.clone(),
                device_name: share.offer.device_name.clone(),
                files: share.offer.files.clone(),
                created_at: share.offer.created_at,
            })
            .collect();
        views.sort_by_key(|view| std::cmp::Reverse(view.created_at));
        views
    }

    fn emit_offers(&self) {
        if let Err(err) = self.app.emit(EVENT_SHARE_OFFER, self.offer_views()) {
            tracing::warn!(error = %err, "共享清单事件发送失败");
        }
    }

    /// 当前传输缓存占用（进行中的临时目录 + 旧版本残留）
    pub fn cache_usage(&self) -> u64 {
        let dirs: Vec<PathBuf> = self
            .partial_dirs
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect();
        dirs.iter().map(|dir| storage::dir_size(dir)).sum::<u64>()
            + storage::dir_size(&self.clip_sync.cache_root().join(LEGACY_RECV_DIR))
            + storage::dir_size(&std::env::temp_dir().join(LEGACY_RECV_DIR))
    }

    /// 清理传输缓存：删除不属于进行中传输的临时目录与旧版本残留，返回释放的字节数
    pub fn clear_cache(&self) -> u64 {
        let active: HashSet<String> = self
            .downloads
            .lock()
            .unwrap()
            .keys()
            .map(|(share_id, _)| share_id.clone())
            .collect();

        let mut freed = 0u64;
        let stale: Vec<(String, PathBuf)> = self
            .partial_dirs
            .lock()
            .unwrap()
            .iter()
            .filter(|(share_id, _)| !active.contains(*share_id))
            .map(|(share_id, dir)| (share_id.clone(), dir.clone()))
            .collect();
        for (share_id, dir) in stale {
            freed += storage::dir_size(&dir);
            remove_partial_dir(&dir);
            self.partial_dirs.lock().unwrap().remove(&share_id);
        }

        freed += self.cleanup_legacy_recv(&active);
        self.write_partial_registry();
        tracing::info!(bytes = freed, "传输缓存已清理");
        freed
    }

    /// 清理旧版本集中式接收目录里不属于进行中传输的残片
    fn cleanup_legacy_recv(&self, active: &HashSet<String>) -> u64 {
        let mut freed = 0u64;
        for root in [
            self.clip_sync.cache_root().join(LEGACY_RECV_DIR),
            std::env::temp_dir().join(LEGACY_RECV_DIR),
        ] {
            let Ok(entries) = std::fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir()
                    || active.contains(&entry.file_name().to_string_lossy().to_string())
                {
                    continue;
                }
                freed += storage::dir_size(&path);
                let _ = std::fs::remove_dir_all(&path);
            }
            let _ = std::fs::remove_dir(&root);
        }
        freed
    }

    fn partial_registry_path(&self) -> PathBuf {
        self.clip_sync.cache_root().join("partials.txt")
    }

    /// 记录临时目录清单，供下次启动清理异常退出留下的残片
    fn register_partial(&self, share_id: &str, dir: &Path) {
        self.partial_dirs
            .lock()
            .unwrap()
            .insert(share_id.to_string(), dir.to_path_buf());
        self.write_partial_registry();
    }

    /// 共享结束（完成或取消）后删除临时目录
    fn cleanup_partial(&self, share_id: &str) {
        let dir = self.partial_dirs.lock().unwrap().remove(share_id);
        if let Some(dir) = dir {
            remove_partial_dir(&dir);
        }
        self.write_partial_registry();
    }

    fn write_partial_registry(&self) {
        let path = self.partial_registry_path();
        let dirs = self.partial_dirs.lock().unwrap();
        if dirs.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let content = dirs
            .iter()
            .map(|(share_id, dir)| format!("{share_id}\t{}", dir.display()))
            .collect::<Vec<_>>()
            .join("\n");
        if let Err(err) = std::fs::write(&path, content) {
            tracing::warn!(error = %err, "写入传输临时目录清单失败");
        }
    }

    /// 启动时清理上次运行遗留的临时目录
    fn cleanup_stale_partials(&self) {
        let path = self.partial_registry_path();
        let Ok(content) = std::fs::read_to_string(&path) else {
            return;
        };
        for line in content.lines() {
            let Some((_, raw)) = line.split_once('\t') else {
                continue;
            };
            let dir = PathBuf::from(raw);
            // 只清理约定的临时目录，避免误删用户文件
            if !is_partial_subdir(&dir) {
                continue;
            }
            remove_partial_dir(&dir);
        }
        let _ = std::fs::remove_file(&path);
        tracing::info!("已清理上次运行遗留的传输临时目录");
    }

    fn emit_progress(&self, share_id: &str, file_id: &str, name: &str, received: u64, total: u64) {
        let event = TransferProgressEvent {
            share_id: share_id.to_string(),
            file_id: file_id.to_string(),
            name: name.to_string(),
            received,
            total,
        };
        if let Err(err) = self.app.emit(EVENT_TRANSFER_PROGRESS, event) {
            tracing::warn!(error = %err, "传输进度事件发送失败");
        }
    }

    fn emit_status(
        &self,
        share_id: &str,
        file_id: Option<String>,
        name: Option<String>,
        status: &str,
        message: Option<String>,
    ) {
        let event = ShareStatusEvent {
            share_id: share_id.to_string(),
            file_id,
            name,
            status: status.to_string(),
            message,
        };
        if let Err(err) = self.app.emit(EVENT_SHARE_STATUS, event) {
            tracing::warn!(error = %err, "共享状态事件发送失败");
        }
    }

    /// 生成共享清单并发送 offer；发送前已完成大小与 Hash 计算
    pub async fn prepare_share(
        &self,
        network: Arc<NetworkManager>,
        device_id: String,
        device_name: String,
        paths: Vec<String>,
    ) -> Result<ShareOfferPayload, String> {
        if paths.is_empty() {
            return Err("请选择要分享的文件".to_string());
        }
        if paths.len() > MAX_SHARE_FILES {
            return Err(format!("单次最多分享 {MAX_SHARE_FILES} 个文件"));
        }

        let mut files = Vec::new();
        let mut outgoing_files = Vec::new();
        for raw in paths {
            let path = PathBuf::from(&raw);
            let metadata = tokio::fs::metadata(&path)
                .await
                .map_err(|err| format!("无法读取 {}：{err}", path.display()))?;
            if metadata.is_dir() {
                let entries = collect_dir_entries(path.clone()).await?;
                if entries.is_empty() {
                    return Err(format!("{} 是空文件夹", path.display()));
                }
                for (file_path, relative) in entries {
                    push_share_file(file_path, Some(relative), &mut files, &mut outgoing_files)
                        .await?;
                }
            } else if metadata.is_file() {
                push_share_file(path, None, &mut files, &mut outgoing_files).await?;
            } else {
                return Err(format!("{} 不是普通文件或文件夹", path.display()));
            }
        }

        let offer = ShareOfferPayload {
            share_id: Uuid::new_v4().to_string(),
            device_id: network.local().device_id.clone(),
            device_name: network.local().device_name.clone(),
            files,
            created_at: protocol::now_millis(),
        };

        self.outgoing.lock().unwrap().insert(
            offer.share_id.clone(),
            OutgoingShare {
                device_id: device_id.clone(),
                files: outgoing_files,
            },
        );

        if let Err(err) = network
            .send_json(&device_id, MSG_SHARE_OFFER, &offer)
            .await
        {
            self.outgoing.lock().unwrap().remove(&offer.share_id);
            return Err(err);
        }

        tracing::info!(
            device = device_name,
            files = offer.files.len(),
            "已发送共享清单"
        );
        Ok(offer)
    }

    /// 接收方确认：创建临时下载文件并请求传输
    pub async fn accept_share(
        &self,
        network: Arc<NetworkManager>,
        share_id: &str,
        file_ids: Vec<String>,
        target_dir: String,
    ) -> Result<(), String> {
        let target = PathBuf::from(&target_dir);
        let metadata = tokio::fs::metadata(&target)
            .await
            .map_err(|err| format!("保存目录不可用：{err}"))?;
        if !metadata.is_dir() {
            return Err("请选择文件夹作为保存位置".to_string());
        }

        let (device_id, selected) = {
            let incoming = self.incoming.lock().unwrap();
            let share = incoming
                .get(share_id)
                .ok_or_else(|| "共享清单不存在或已过期".to_string())?;
            let selected: Vec<ShareFileMeta> = share
                .offer
                .files
                .iter()
                .filter(|file| file_ids.is_empty() || file_ids.contains(&file.file_id))
                .cloned()
                .collect();
            (share.device_id.clone(), selected)
        };
        if selected.is_empty() {
            return Err("未选择要接收的文件".to_string());
        }

        // 临时文件放在保存目录内，完成后同卷 rename 即可，不额外占用一份空间
        let temp_dir = target.join(PARTIAL_DIR).join(share_id);
        tokio::fs::create_dir_all(&temp_dir)
            .await
            .map_err(|err| format!("创建临时目录失败：{err}"))?;
        if let Err(err) = ensure_space(&target, selected.iter().map(|file| file.size).sum()) {
            remove_partial_dir(&temp_dir);
            return Err(err);
        }
        self.register_partial(share_id, &temp_dir);

        {
            let mut downloads = self.downloads.lock().unwrap();
            for file in &selected {
                downloads.insert(
                    (share_id.to_string(), file.file_id.clone()),
                    DownloadState {
                        share_id: share_id.to_string(),
                        file_id: file.file_id.clone(),
                        name: file.name.clone(),
                        relative_path: file
                            .relative_path
                            .as_deref()
                            .and_then(safe_relative_path),
                        temp_path: temp_dir.join(format!("{}.part", file.file_id)),
                        target_dir: target.clone(),
                        expected_hash: file.hash.clone(),
                        total: file.size,
                        received: 0,
                        hasher: blake3::Hasher::new(),
                        last_emit: 0,
                    },
                );
            }
        }

        let payload = ShareAcceptPayload {
            share_id: share_id.to_string(),
            file_ids: selected.iter().map(|file| file.file_id.clone()).collect(),
        };
        network
            .send_json(&device_id, MSG_SHARE_ACCEPT, &payload)
            .await?;

        for file in &selected {
            self.emit_status(
                share_id,
                Some(file.file_id.clone()),
                Some(file.name.clone()),
                "downloading",
                None,
            );
        }
        Ok(())
    }

    pub async fn reject_share(&self, network: Arc<NetworkManager>, share_id: &str) -> Result<(), String> {
        let device_id = {
            let mut incoming = self.incoming.lock().unwrap();
            let share = incoming
                .remove(share_id)
                .ok_or_else(|| "共享清单不存在或已过期".to_string())?;
            share.device_id
        };
        let payload = ShareRejectPayload {
            share_id: share_id.to_string(),
            reason: None,
        };
        let _ = network
            .send_json(&device_id, MSG_SHARE_REJECT, &payload)
            .await;
        self.emit_offers();
        Ok(())
    }

    fn is_cancelled(&self, share_id: &str, file_id: &str) -> bool {
        let set = self.cancelled.lock().unwrap();
        set.contains(&(share_id.to_string(), file_id.to_string()))
            || set.contains(&(share_id.to_string(), String::new()))
    }

    fn mark_cancelled(&self, share_id: &str, file_id: Option<&str>) {
        self.cancelled
            .lock()
            .unwrap()
            .insert((share_id.to_string(), file_id.unwrap_or_default().to_string()));
    }

    /// 取消一个共享：清理本地临时文件并通知对端停止发送
    pub async fn cancel_share(
        &self,
        network: Arc<NetworkManager>,
        share_id: &str,
        file_id: Option<String>,
    ) -> Result<(), String> {
        let key_file = file_id.clone().unwrap_or_default();
        self.mark_cancelled(share_id, file_id.as_deref());

        let mut device_id: Option<String> = self
            .incoming
            .lock()
            .unwrap()
            .get(share_id)
            .map(|share| share.device_id.clone());

        // 接收方：停止接收并删除未完成的临时文件
        let mut cancelled_downloads = Vec::new();
        {
            let mut downloads = self.downloads.lock().unwrap();
            let keys: Vec<(String, String)> = downloads
                .keys()
                .filter(|(sid, fid)| sid == share_id && (key_file.is_empty() || *fid == key_file))
                .cloned()
                .collect();
            for key in keys {
                if let Some(state) = downloads.remove(&key) {
                    let _ = std::fs::remove_file(&state.temp_path);
                    cancelled_downloads.push(state);
                }
            }
        }
        for state in &cancelled_downloads {
            self.emit_status(
                share_id,
                Some(state.file_id.clone()),
                Some(state.name.clone()),
                "cancelled",
                Some("已取消传输".to_string()),
            );
        }
        if !cancelled_downloads.is_empty() {
            let share_done = {
                let downloads = self.downloads.lock().unwrap();
                !downloads.keys().any(|(sid, _)| sid == share_id)
            };
            if share_done {
                self.incoming.lock().unwrap().remove(share_id);
                self.cleanup_partial(share_id);
            }
            self.emit_offers();
        }

        // 发送方：移除共享状态，分块任务会在下一块前检测到取消标记并停止
        let outgoing_files = {
            let mut outgoing = self.outgoing.lock().unwrap();
            let files = outgoing.get(share_id).map(|share| {
                if device_id.is_none() {
                    device_id = Some(share.device_id.clone());
                }
                share.files.clone()
            });
            match files {
                Some(files) => {
                    if key_file.is_empty() {
                        outgoing.remove(share_id);
                    } else if let Some(share) = outgoing.get_mut(share_id) {
                        share.files.retain(|file| file.meta.file_id != key_file);
                    }
                    files
                        .into_iter()
                        .filter(|file| key_file.is_empty() || file.meta.file_id == key_file)
                        .collect::<Vec<_>>()
                }
                None => Vec::new(),
            }
        };
        for file in &outgoing_files {
            self.emit_status(
                share_id,
                Some(file.meta.file_id.clone()),
                Some(file.meta.name.clone()),
                "cancelled",
                Some("已取消传输".to_string()),
            );
        }

        let Some(device_id) = device_id else {
            // 对端已先取消时本地状态可能已清理，视为已完成，避免界面报错
            if cancelled_downloads.is_empty() && outgoing_files.is_empty() {
                tracing::debug!(share_id, "取消请求对应的共享已结束");
            }
            return Ok(());
        };

        // 通知对端停止发送或清理接收状态
        let error = ErrorPayload {
            share_id: Some(share_id.to_string()),
            file_id: file_id.clone(),
            message: "传输已取消".to_string(),
        };
        let _ = network.send_json(&device_id, MSG_ERROR, &error).await;
        tracing::info!(share_id, ?file_id, "已取消共享传输");
        Ok(())
    }

    // ---------- 连接任务入口 ----------

    pub async fn handle_offer(
        &self,
        network: Arc<NetworkManager>,
        from_device_id: &str,
        from_device_name: &str,
        payload: ShareOfferPayload,
    ) {
        if payload.device_id != from_device_id {
            tracing::warn!("共享清单来源不一致，已忽略");
            return;
        }
        if payload.files.is_empty() || payload.files.len() > MAX_SHARE_FILES {
            tracing::warn!(files = payload.files.len(), "共享清单文件数量非法，已忽略");
            return;
        }

        self.incoming.lock().unwrap().insert(
            payload.share_id.clone(),
            IncomingShare {
                offer: payload.clone(),
                device_id: from_device_id.to_string(),
            },
        );
        tracing::info!(
            device = from_device_name,
            files = payload.files.len(),
            "收到共享清单（需用户确认后才传输）"
        );
        self.emit_offers();

        // 已设置默认保存位置时自动接收，无需用户再确认目录
        if let Some(dir) = self.clip_sync.default_save_dir() {
            let file_ids: Vec<String> = payload.files.iter().map(|file| file.file_id.clone()).collect();
            match self
                .accept_share(network, &payload.share_id, file_ids, dir)
                .await
            {
                Ok(()) => tracing::info!(share_id = %payload.share_id, "已按默认保存位置自动接收"),
                Err(err) => {
                    tracing::warn!(share_id = %payload.share_id, error = %err, "自动接收失败，保留待确认清单");
                    self.emit_status(
                        &payload.share_id,
                        None,
                        None,
                        "failed",
                        Some(format!("自动保存失败：{err}")),
                    );
                }
            }
        }
    }

    pub async fn handle_accept(
        self: &Arc<Self>,
        network: Arc<NetworkManager>,
        from_device_id: &str,
        payload: ShareAcceptPayload,
    ) {
        // 下载请求合并进 share.accept：接收方确认后开始分块发送
        let outgoing = {
            let map = self.outgoing.lock().unwrap();
            map.get(&payload.share_id).and_then(|share| {
                if share.device_id != from_device_id {
                    return None;
                }
                Some(share.files.clone())
            })
        };
        let Some(files) = outgoing else {
            tracing::warn!(share_id = %payload.share_id, "收到未知共享的接受请求");
            return;
        };

        let requested: Vec<OutgoingFile> = files
            .into_iter()
            .filter(|file| {
                payload.file_ids.is_empty() || payload.file_ids.contains(&file.meta.file_id)
            })
            .collect();
        if requested.is_empty() {
            tracing::warn!(share_id = %payload.share_id, "接受请求未包含有效文件");
            return;
        }

        tracing::info!(
            share_id = %payload.share_id,
            files = requested.len(),
            "对端已确认接收，开始分块传输"
        );
        let device_id = from_device_id.to_string();
        for file in requested {
            let manager = network.clone();
            let sharing = self.clone();
            let share_id = payload.share_id.clone();
            let device_id = device_id.clone();
            tauri::async_runtime::spawn(async move {
                stream_file(sharing, manager, device_id, share_id, file).await;
            });
        }
    }

    pub async fn handle_reject(&self, share_id: &str) {
        self.outgoing.lock().unwrap().remove(share_id);
        self.emit_status(share_id, None, None, "rejected", None);
        tracing::info!(share_id, "对端拒绝接收共享文件");
    }

    pub async fn handle_chunk(&self, payload: &[u8]) {
        let Some((meta, data)) = protocol::unpack_chunk(payload) else {
            tracing::warn!("文件块载荷格式非法，已忽略");
            return;
        };

        let (temp_path, name, share_id, file_id, total, received, done) = {
            let mut downloads = self.downloads.lock().unwrap();
            let Some(state) = downloads.get_mut(&(meta.share_id.clone(), meta.file_id.clone())) else {
                tracing::debug!(share_id = %meta.share_id, "未在接收中的文件块，已忽略");
                return;
            };
            if meta.offset != state.received || state.received + data.len() as u64 > state.total {
                tracing::warn!(share_id = %meta.share_id, "文件块偏移非法，终止接收");
                let (share_id, file_id) = (state.share_id.clone(), state.file_id.clone());
                let name = state.name.clone();
                downloads.remove(&(meta.share_id.clone(), meta.file_id.clone()));
                drop(downloads);
                self.emit_status(
                    &share_id,
                    Some(file_id),
                    Some(name),
                    "failed",
                    Some("文件块偏移非法".to_string()),
                );
                return;
            }
            state.hasher.update(&data);
            state.received += data.len() as u64;
            let crossed = state.received - state.last_emit >= PROGRESS_STEP
                || state.received == state.total;
            if crossed {
                state.last_emit = state.received;
            }
            (
                state.temp_path.clone(),
                state.name.clone(),
                state.share_id.clone(),
                state.file_id.clone(),
                state.total,
                state.received,
                crossed,
            )
        };

        let write_data = data.clone();
        let written = tauri::async_runtime::spawn_blocking(move || {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&temp_path)?;
            file.write_all(&write_data)?;
            Ok::<(), std::io::Error>(())
        })
        .await;
        if let Ok(Err(err)) = written {
            tracing::warn!(error = %err, "写入临时文件失败");
            self.emit_status(
                &share_id,
                Some(file_id),
                Some(name),
                "failed",
                Some(format!("写入失败：{err}")),
            );
            return;
        }
        if done {
            self.emit_progress(&share_id, &file_id, &name, received, total);
        }
    }

    pub async fn handle_complete(
        &self,
        network: Arc<NetworkManager>,
        from_device_id: &str,
        payload: TransferCompletePayload,
    ) {
        let state = self
            .downloads
            .lock()
            .unwrap()
            .remove(&(payload.share_id.clone(), payload.file_id.clone()));
        let Some(state) = state else {
            tracing::debug!(share_id = %payload.share_id, "未知完成通知，已忽略");
            return;
        };
        if state.received != state.total || payload.size != state.total {
            self.emit_status(
                &payload.share_id,
                Some(payload.file_id),
                Some(state.name),
                "failed",
                Some("传输大小不一致".to_string()),
            );
            let _ = std::fs::remove_file(&state.temp_path);
            self.finish_share_if_done(&payload.share_id);
            return;
        }

        let actual_hash = state.hasher.finalize().to_hex().to_string();
        if actual_hash != state.expected_hash || payload.hash != state.expected_hash {
            tracing::warn!(file = %state.name, "文件 Hash 校验失败");
            self.emit_status(
                &payload.share_id,
                Some(payload.file_id.clone()),
                Some(state.name),
                "failed",
                Some("Hash 校验失败".to_string()),
            );
            let _ = std::fs::remove_file(&state.temp_path);
            let error = ErrorPayload {
                share_id: Some(payload.share_id.clone()),
                file_id: Some(payload.file_id.clone()),
                message: "Hash 校验失败".to_string(),
            };
            let _ = network
                .send_json(from_device_id, MSG_ERROR, &error)
                .await;
            self.finish_share_if_done(&payload.share_id);
            return;
        }

        let temp_path = state.temp_path.clone();
        // 文件夹分享时按相对路径还原目录结构
        let target_path = match &state.relative_path {
            Some(relative) => state.target_dir.join(relative),
            None => state.target_dir.join(&state.name),
        };
        let target_parent = target_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| state.target_dir.clone());
        if let Err(err) = std::fs::create_dir_all(&target_parent) {
            tracing::warn!(error = %err, "创建目标子目录失败");
            let _ = std::fs::remove_file(&temp_path);
            self.emit_status(
                &payload.share_id,
                Some(payload.file_id.clone()),
                Some(state.name.clone()),
                "failed",
                Some(format!("创建目录失败：{err}")),
            );
            self.finish_share_if_done(&payload.share_id);
            return;
        }
        let final_path = unique_target_path(&target_parent, &state.name);
        let moved = tauri::async_runtime::spawn_blocking({
            let temp_path = temp_path.clone();
            let final_path = final_path.clone();
            move || move_file(&temp_path, &final_path)
        })
        .await
        .unwrap_or_else(|err| Err(std::io::Error::new(std::io::ErrorKind::Other, err)));

        match moved {
            Ok(()) => {
                tracing::info!(file = %state.name, path = %final_path.display(), "文件已保存");
                self.emit_status(
                    &payload.share_id,
                    Some(payload.file_id.clone()),
                    Some(state.name.clone()),
                    "completed",
                    Some(final_path.display().to_string()),
                );
            }
            Err(err) => {
                tracing::warn!(error = %err, "保存文件失败");
                let _ = std::fs::remove_file(&temp_path);
                self.emit_status(
                    &payload.share_id,
                    Some(payload.file_id.clone()),
                    Some(state.name.clone()),
                    "failed",
                    Some(format!("保存失败：{err}")),
                );
                self.finish_share_if_done(&payload.share_id);
                return;
            }
        }

        // 当前共享的所有文件都完成后清理清单，并只发一次完成通知（文件夹分享避免逐文件刷屏）
        if self.finish_share_if_done(&payload.share_id) {
            self.clip_sync
                .notify("文件已保存", &format!("{} 已保存到所选目录", state.name));
        }
    }

    /// 该共享的所有文件都已结束时清理清单与取消标记，返回是否已全部结束
    fn finish_share_if_done(&self, share_id: &str) -> bool {
        let share_done = {
            let downloads = self.downloads.lock().unwrap();
            !downloads.keys().any(|(sid, _)| sid == share_id)
        };
        if share_done {
            self.incoming.lock().unwrap().remove(share_id);
            self.cancelled
                .lock()
                .unwrap()
                .retain(|(sid, _)| sid != share_id);
            self.cleanup_partial(share_id);
            self.emit_offers();
        }
        share_done
    }

    pub async fn handle_error(&self, payload: ErrorPayload) {
        tracing::warn!(
            share_id = ?payload.share_id,
            file_id = ?payload.file_id,
            message = %payload.message,
            "对端报告传输错误"
        );
        let Some(share_id) = payload.share_id else {
            return;
        };
        let cancelled = payload.message.contains("取消");
        self.mark_cancelled(&share_id, payload.file_id.as_deref());
        // 取出受影响的文件（含文件名），按文件逐条发状态，对端才能清理对应进度并显示具体文件
        let affected: Vec<(String, String)> = {
            let mut outgoing = self.outgoing.lock().unwrap();
            match payload.file_id.clone() {
                Some(file_id) => {
                    let mut found = Vec::new();
                    if let Some(share) = outgoing.get_mut(&share_id) {
                        if let Some(index) = share
                            .files
                            .iter()
                            .position(|file| file.meta.file_id == file_id)
                        {
                            let file = share.files.remove(index);
                            found.push((file.meta.file_id.clone(), file.meta.name.clone()));
                        }
                    }
                    found
                }
                None => match outgoing.remove(&share_id) {
                    Some(share) => share
                        .files
                        .iter()
                        .map(|file| (file.meta.file_id.clone(), file.meta.name.clone()))
                        .collect(),
                    None => Vec::new(),
                },
            }
        };
        let status = if cancelled { "cancelled" } else { "failed" };
        if affected.is_empty() {
            self.emit_status(
                &share_id,
                payload.file_id,
                None,
                status,
                Some(payload.message),
            );
            return;
        }
        for (file_id, name) in affected {
            self.emit_status(
                &share_id,
                Some(file_id),
                Some(name),
                status,
                Some(payload.message.clone()),
            );
        }
    }
}

async fn stream_file(
    sharing: Arc<Sharing>,
    manager: Arc<NetworkManager>,
    device_id: String,
    share_id: String,
    file: OutgoingFile,
) {
    if sharing.is_cancelled(&share_id, &file.meta.file_id) {
        tracing::info!(file = %file.meta.name, "共享已取消，跳过发送");
        return;
    }

    let mut reader = match tokio::fs::File::open(&file.path).await {
        Ok(reader) => reader,
        Err(err) => {
            tracing::warn!(path = %file.path.display(), error = %err, "打开待发送文件失败");
            return;
        }
    };

    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut offset = 0u64;
    let mut last_emit = 0u64;
    loop {
        if sharing.is_cancelled(&share_id, &file.meta.file_id) {
            tracing::info!(file = %file.meta.name, "共享已取消，停止发送");
            return;
        }
        let read = match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(read) => read,
            Err(err) => {
                tracing::warn!(path = %file.path.display(), error = %err, "读取待发送文件失败");
                return;
            }
        };
        let meta = FileChunkMeta {
            share_id: share_id.clone(),
            file_id: file.meta.file_id.clone(),
            offset,
        };
        let payload = protocol::pack_chunk(&meta, &buf[..read]);
        if let Err(err) = manager
            .send_binary(&device_id, MSG_FILE_CHUNK, payload)
            .await
        {
            tracing::warn!(error = %err, "发送文件块失败，终止传输");
            return;
        }
        offset += read as u64;
        if offset - last_emit >= PROGRESS_STEP || offset == file.meta.size {
            sharing.emit_progress(
                &share_id,
                &file.meta.file_id,
                &file.meta.name,
                offset,
                file.meta.size,
            );
            last_emit = offset;
        }
    }

    if sharing.is_cancelled(&share_id, &file.meta.file_id) {
        tracing::info!(file = %file.meta.name, "共享已取消，结束发送");
        return;
    }

    let complete = TransferCompletePayload {
        share_id: share_id.clone(),
        file_id: file.meta.file_id.clone(),
        size: file.meta.size,
        hash: file.meta.hash.clone(),
    };
    match manager
        .send_json_ordered(&device_id, MSG_TRANSFER_COMPLETE, &complete)
        .await
    {
        Ok(()) => {
            // 发送端收尾：告知界面该文件已发送完毕，避免进度条目一直停留在传输中
            sharing.emit_status(
                &share_id,
                Some(file.meta.file_id.clone()),
                Some(file.meta.name.clone()),
                "sent",
                None,
            );
            tracing::info!(file = %file.meta.name, bytes = offset, "共享文件发送完成");
        }
        Err(err) => {
            tracing::warn!(error = %err, "发送传输完成通知失败");
        }
    }
}

async fn hash_file(path: PathBuf) -> Result<(u64, String), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut file = std::fs::File::open(&path).map_err(|err| err.to_string())?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; CHUNK_SIZE];
        let mut size = 0u64;
        loop {
            let read = file.read(&mut buf).map_err(|err| err.to_string())?;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
            size += read as u64;
        }
        Ok((size, hasher.finalize().to_hex().to_string()))
    })
    .await
    .map_err(|err| err.to_string())?
}

/// 校验单个待分享文件并加入清单
async fn push_share_file(
    path: PathBuf,
    relative_path: Option<String>,
    files: &mut Vec<ShareFileMeta>,
    outgoing_files: &mut Vec<OutgoingFile>,
) -> Result<(), String> {
    if files.len() >= MAX_SHARE_FILES {
        return Err(format!("单次最多分享 {MAX_SHARE_FILES} 个文件"));
    }
    let metadata = tokio::fs::metadata(&path)
        .await
        .map_err(|err| format!("无法读取 {}：{err}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} 不是普通文件", path.display()));
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .ok_or_else(|| format!("{} 文件名非法", path.display()))?;
    let (size, hash) = hash_file(path.clone()).await?;
    let meta = ShareFileMeta {
        file_id: Uuid::new_v4().to_string(),
        name,
        size,
        hash,
        relative_path,
    };
    files.push(meta.clone());
    outgoing_files.push(OutgoingFile { meta, path });
    Ok(())
}

/// 递归收集文件夹内的文件，返回绝对路径与相对路径（含根目录名，使用 / 分隔）
async fn collect_dir_entries(root: PathBuf) -> Result<Vec<(PathBuf, String)>, String> {
    let base = root
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let mut entries = Vec::new();
        walk_dir(&root, &base, &mut entries)?;
        Ok(entries)
    })
    .await
    .map_err(|err| err.to_string())?
}

fn walk_dir(dir: &Path, base: &Path, out: &mut Vec<(PathBuf, String)>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|err| format!("读取 {} 失败：{err}", dir.display()))?;
    for entry in entries {
        // 超出上限后不再继续遍历，由 push_share_file 统一报错
        if out.len() > MAX_SHARE_FILES {
            return Ok(());
        }
        let entry = entry.map_err(|err| err.to_string())?;
        let file_type = entry.file_type().map_err(|err| err.to_string())?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            walk_dir(&path, base, out)?;
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((path, relative));
        }
    }
    Ok(())
}

/// 将清单中的相对路径规范化为安全路径，过滤空段与 `..`，避免路径穿越
fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in raw.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            continue;
        }
        path.push(part);
    }
    if path.as_os_str().is_empty() {
        None
    } else {
        Some(path)
    }
}

/// 删除临时子目录；父目录 .clipflow-part 为空时一并移除
fn remove_partial_dir(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    if let Some(parent) = dir.parent() {
        let _ = std::fs::remove_dir(parent);
    }
}

/// 判断是否为约定的传输临时子目录（.../.clipflow-part/<share_id>）
fn is_partial_subdir(dir: &Path) -> bool {    dir.parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        == Some(PARTIAL_DIR)
}

/// 空间预检：目标卷剩余空间需覆盖「需求 × 1.1 + 1 GiB」余量
fn ensure_space(target: &Path, required: u64) -> Result<(), String> {
    let Some(free) = available_space(target) else {
        return Ok(());
    };
    let need = required
        .saturating_add(required / 10)
        .saturating_add(1024 * 1024 * 1024);
    if free < need {
        return Err(format!(
            "磁盘空间不足：需要约 {}，当前可用 {}",
            format_bytes(need),
            format_bytes(free)
        ));
    }
    Ok(())
}

/// 目标目录所在卷的可用字节数；无法获取时返回 None（跳过校验）
#[cfg(windows)]
fn available_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        None
    } else {
        Some(free)
    }
}

#[cfg(not(windows))]
fn available_space(_path: &Path) -> Option<u64> {
    None
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 将临时文件移动到目标路径；临时目录与保存目录不在同一磁盘卷时，
/// rename 会失败（Windows 错误 17），改为复制后删除临时文件。
fn move_file(temp_path: &Path, target: &Path) -> std::io::Result<()> {
    if std::fs::rename(temp_path, target).is_ok() {
        return Ok(());
    }
    std::fs::copy(temp_path, target)?;
    std::fs::remove_file(temp_path)?;
    Ok(())
}

fn unique_target_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let ext = path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    for index in 1..1000 {
        let next = dir.join(format!("{stem} ({index}){ext}"));
        if !next.exists() {
            return next;
        }
    }
    candidate
}
