use std::net::SocketAddr;

use tauri::State;

use crate::app::state::AppState;
use crate::device::DeviceView;
use crate::network::protocol::{ShareOfferPayload, TestMessagePayload, MSG_TEST};
use crate::network::{LocalInfoView, PendingPairingView};
use crate::sharing::ShareOfferView;
use crate::sync::{HistoryPageView, SyncSettings};

#[tauri::command]
pub async fn get_local_info(state: State<'_, AppState>) -> Result<LocalInfoView, String> {
    Ok(state.network.local_info())
}

#[tauri::command]
pub async fn list_devices(state: State<'_, AppState>) -> Result<Vec<DeviceView>, String> {
    Ok(state.network.device_views().await)
}

#[tauri::command]
pub async fn connect_device(
    state: State<'_, AppState>,
    ip: String,
    port: u16,
) -> Result<(), String> {
    let address = format!("{}:{}", ip.trim(), port);
    let addr: SocketAddr = address
        .parse()
        .map_err(|_| format!("地址不合法：{address}"))?;
    state.network.connect(addr).await
}

#[tauri::command]
pub async fn disconnect_device(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<(), String> {
    state.network.disconnect(&device_id).await;
    state.network.emit_devices().await;
    Ok(())
}

#[tauri::command]
pub async fn send_test_message(
    state: State<'_, AppState>,
    device_id: String,
    text: String,
) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("消息内容不能为空".to_string());
    }
    state
        .network
        .send_json(&device_id, MSG_TEST, &TestMessagePayload { text })
        .await
}

#[tauri::command]
pub async fn list_pending_pairings(
    state: State<'_, AppState>,
) -> Result<Vec<PendingPairingView>, String> {
    Ok(state.network.pending_views().await)
}

#[tauri::command]
pub async fn accept_pairing(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<(), String> {
    state.network.decide_pairing(&device_id, true).await
}

#[tauri::command]
pub async fn reject_pairing(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<(), String> {
    state.network.decide_pairing(&device_id, false).await
}

#[tauri::command]
pub async fn remove_trusted_device(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<(), String> {
    state.network.remove_trusted(&device_id).await
}

#[tauri::command]
pub async fn get_sync_settings(state: State<'_, AppState>) -> Result<SyncSettings, String> {
    Ok(state.network.clip_sync().settings())
}

#[tauri::command]
pub async fn set_sync_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    text_enabled: bool,
    image_enabled: bool,
) -> Result<SyncSettings, String> {
    let settings = state
        .network
        .clip_sync()
        .set_settings(enabled, text_enabled, image_enabled);
    crate::app::tray::refresh(&app);
    Ok(settings)
}

#[tauri::command]
pub async fn history_page(
    state: State<'_, AppState>,
    offset: usize,
    limit: usize,
) -> Result<HistoryPageView, String> {
    Ok(state.network.clip_sync().history_page(offset, limit))
}

/// 读取历史图片原图（data URL），用于点击放大查看
#[tauri::command]
pub async fn history_image(state: State<'_, AppState>, id: String) -> Result<String, String> {
    let sync = state.network.clip_sync().clone();
    tauri::async_runtime::spawn_blocking(move || sync.history_image(&id))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
pub async fn copy_history_item(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.network.clip_sync().copy_history_item(&id).await
}

#[tauri::command]
pub async fn set_history_limit(
    state: State<'_, AppState>,
    limit: u32,
) -> Result<SyncSettings, String> {
    Ok(state.network.clip_sync().set_history_limit(limit))
}

#[tauri::command]
pub async fn set_device_alias(
    state: State<'_, AppState>,
    device_id: String,
    alias: Option<String>,
) -> Result<(), String> {
    state.network.set_alias(&device_id, alias).await
}

/// 在资源管理器中定位并选中文件；文件已被移动时退回到其所在目录
#[tauri::command]
pub async fn reveal_file(path: String) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    let file = std::path::PathBuf::from(&path);
    let mut command = std::process::Command::new("explorer");
    if file.is_file() {
        // 用原始参数并显式加引号，避免路径含空格/中文时被自动加引号导致 /select 解析失败
        command.raw_arg(format!("/select,\"{}\"", file.display()));
    } else if let Some(parent) = file.parent().filter(|parent| parent.is_dir()) {
        command.arg(parent);
    } else {
        return Err(format!("文件不存在或已被移动：{path}"));
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("打开资源管理器失败：{err}"))
}

#[tauri::command]
pub async fn share_files(
    state: State<'_, AppState>,
    device_id: String,
    device_name: String,
    paths: Vec<String>,
) -> Result<ShareOfferPayload, String> {
    state
        .sharing
        .prepare_share(state.network.clone(), device_id, device_name, paths)
        .await
}

#[tauri::command]
pub async fn list_share_offers(
    state: State<'_, AppState>,
) -> Result<Vec<ShareOfferView>, String> {
    Ok(state.sharing.offer_views())
}

#[tauri::command]
pub async fn accept_share(
    state: State<'_, AppState>,
    share_id: String,
    file_ids: Vec<String>,
    target_dir: String,
) -> Result<(), String> {
    state
        .sharing
        .accept_share(state.network.clone(), &share_id, file_ids, target_dir)
        .await
}

#[tauri::command]
pub async fn reject_share(state: State<'_, AppState>, share_id: String) -> Result<(), String> {
    state
        .sharing
        .reject_share(state.network.clone(), &share_id)
        .await
}

#[tauri::command]
pub async fn cancel_share(
    state: State<'_, AppState>,
    share_id: String,
    file_id: Option<String>,
) -> Result<(), String> {
    state
        .sharing
        .cancel_share(state.network.clone(), &share_id, file_id)
        .await
}

#[tauri::command]
pub async fn get_default_save_dir(state: State<'_, AppState>) -> Result<Option<String>, String> {
    Ok(state.network.clip_sync().default_save_dir())
}

#[tauri::command]
pub async fn set_default_save_dir(
    state: State<'_, AppState>,
    dir: Option<String>,
) -> Result<Option<String>, String> {
    state.network.clip_sync().set_default_save_dir(dir)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheInfoView {
    pub dir: String,
    pub custom: bool,
    pub usage: u64,
}

fn cache_info(state: &State<'_, AppState>) -> CacheInfoView {
    let sync = state.network.clip_sync();
    CacheInfoView {
        dir: sync.cache_dir_display(),
        custom: sync.cache_dir_custom(),
        usage: sync.history_cache_usage() + state.sharing.cache_usage(),
    }
}

/// 读取缓存目录、是否自定义与当前占用
#[tauri::command]
pub async fn get_cache_info(state: State<'_, AppState>) -> Result<CacheInfoView, String> {
    Ok(cache_info(&state))
}

/// 设置缓存目录；传空值恢复默认（系统临时目录）
#[tauri::command]
pub async fn set_cache_dir(
    state: State<'_, AppState>,
    dir: Option<String>,
) -> Result<CacheInfoView, String> {
    state.network.clip_sync().set_cache_dir(dir)?;
    Ok(cache_info(&state))
}

/// 清理历史缓存与传输残留，返回释放的字节数
#[tauri::command]
pub async fn clear_cache(state: State<'_, AppState>) -> Result<u64, String> {
    let sync = state.network.clip_sync().clone();
    let sharing = state.sharing.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let history = sync.clear_history();
        let transfer = sharing.clear_cache();
        history + transfer
    })
    .await
    .map_err(|err| err.to_string())
}

/// 清理接收传输留下的临时缓存文件，返回释放的字节数
#[tauri::command]
pub async fn clear_transfer_cache(state: State<'_, AppState>) -> Result<u64, String> {
    let sharing = state.sharing.clone();
    tauri::async_runtime::spawn_blocking(move || sharing.clear_cache())
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_notify_enabled(state: State<'_, AppState>) -> Result<bool, String> {
    Ok(state.network.clip_sync().notify_enabled())
}

#[tauri::command]
pub async fn set_notify_enabled(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    let enabled = state.network.clip_sync().set_notify_enabled(enabled);
    crate::app::tray::refresh(&app);
    Ok(enabled)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticLogsView {
    /// 崩溃日志内容（crash.log 末尾），无记录时为空
    pub crash_log: String,
    /// 运行日志中的 WARN/ERROR 行，按时间正序
    pub error_lines: Vec<String>,
    /// 日志目录，用于界面提示文件位置
    pub log_dir: String,
}

/// 读取文件末尾最多 max 字节；文件不存在时返回 None
fn tail_bytes(path: &std::path::Path, max: u64) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};

    let metadata = std::fs::metadata(path).ok()?;
    let mut file = std::fs::File::open(path).ok()?;
    let start = metadata.len().saturating_sub(max);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buffer = Vec::new();
    file.read_to_end(&mut buffer).ok()?;
    Some(buffer)
}

/// 读取崩溃日志与运行日志中的错误行，供「日志」页展示
#[tauri::command]
pub async fn read_diagnostic_logs(app: tauri::AppHandle) -> Result<DiagnosticLogsView, String> {
    use tauri::Manager;

    let log_dir = app
        .path()
        .app_log_dir()
        .map_err(|err| format!("定位日志目录失败：{err}"))?;
    let crash_log = tail_bytes(&log_dir.join("crash.log"), 256 * 1024)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let error_lines = tail_bytes(&log_dir.join("clipflow.log"), 512 * 1024)
        .map(|bytes| {
            String::from_utf8_lossy(&bytes)
                .lines()
                .filter(|line| line.contains("ERROR") || line.contains("WARN"))
                .rev()
                .take(200)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(DiagnosticLogsView {
        crash_log,
        error_lines,
        log_dir: log_dir.display().to_string(),
    })
}

/// 截断指定日志文件；文件不存在或被独占打开时回退为删除
fn truncate_or_remove(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        // 截断失败（常见于文件被独占打开）时回退为删除 + 重建空文件
        Err(_) => match std::fs::remove_file(path) {
            Ok(()) => std::fs::File::create(path).map(|_| ()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        },
    }
}

/// 清空崩溃日志与运行日志
#[tauri::command]
pub async fn clear_logs(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;

    let log_dir = app
        .path()
        .app_log_dir()
        .map_err(|err| format!("定位日志目录失败：{err}"))?;
    truncate_or_remove(&log_dir.join("crash.log"))
        .map_err(|err| format!("清空崩溃日志失败：{err}"))?;
    truncate_or_remove(&log_dir.join("clipflow.log"))
        .map_err(|err| format!("清空运行日志失败：{err}"))?;
    Ok(())
}

/// 在资源管理器中打开日志目录
#[tauri::command]
pub async fn open_log_dir(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;

    let log_dir = app
        .path()
        .app_log_dir()
        .map_err(|err| format!("定位日志目录失败：{err}"))?;
    std::process::Command::new("explorer")
        .arg(&log_dir)
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("打开日志目录失败：{err}"))
}
