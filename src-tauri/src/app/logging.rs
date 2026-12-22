use std::path::PathBuf;

use tauri::{AppHandle, Manager};
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

/// 初始化 tracing 日志：输出到 stdout 与 `<应用日志目录>/clipflow.log`。
/// 返回日志目录，供后续“打开日志目录”等入口复用。
pub fn init(app: &AppHandle) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let log_dir = app.path().app_log_dir()?;
    std::fs::create_dir_all(&log_dir)?;

    let file_appender = tracing_appender::rolling::never(&log_dir, "clipflow.log");
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_target(false)
        .with_writer(file_appender);
    let stdout_layer = fmt::layer().with_target(false);

    tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stdout_layer)
        .try_init()?;

    Ok(log_dir)
}

/// 安装 panic 钩子：崩溃信息写入 `<日志目录>/crash.log` 并同步记录到错误日志，
/// 供界面「日志」页查看。行格式：`[毫秒时间戳] thread=线程 location=位置 message=单行信息`
pub fn install_panic_hook(log_dir: &PathBuf) {
    let crash_log = log_dir.join("crash.log");
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>").to_string();
        let location = info
            .location()
            .map(|location| format!("{}:{}", location.file(), location.line()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let message = if let Some(text) = info.payload().downcast_ref::<&str>() {
            (*text).to_string()
        } else if let Some(text) = info.payload().downcast_ref::<String>() {
            text.clone()
        } else {
            "未知 panic".to_string()
        }
        .replace(['\r', '\n'], " ");
        let entry = format!(
            "[{}] thread={thread_name} location={location} message={message}\n",
            crate::network::protocol::now_millis()
        );
        if let Err(err) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&crash_log)
            .and_then(|mut file| std::io::Write::write_all(&mut file, entry.as_bytes()))
        {
            eprintln!("崩溃日志写入失败：{err}");
        }
        tracing::error!(
            thread = %thread_name,
            location = %location,
            message = %message,
            "发生 panic"
        );
    }));
}
