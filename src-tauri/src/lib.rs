mod app;
mod commands;
mod device;
mod network;
mod security;
mod sharing;
mod storage;
mod sync;

use std::sync::Arc;

use tauri::{Manager, WindowEvent};

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // 已有实例收到第二次启动通知时，聚焦主窗口
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let log_dir = app::logging::init(app.handle())?;
            app::logging::install_panic_hook(&log_dir);
            app::proxy::use_direct_if_proxy_unreachable();
            tracing::info!(
                version = %app.package_info().version,
                log_dir = %log_dir.display(),
                "ClipFlow 启动"
            );

            let config_dir = app.path().app_config_dir()?;
            let config = storage::load_or_create(&config_dir)?;
            let security = Arc::new(security::init(&config_dir.join("tls"))?);
            let clip_sync = Arc::new(sync::ClipSync::new(
                app.handle().clone(),
                &config_dir,
                config.clone(),
            ));
            tracing::info!(
                device_id = %config.device_id,
                device_name = %config.device_name,
                tcp_port = config.tcp_port,
                udp_port = config.udp_port,
                fingerprint = %security.fingerprint,
                "本机配置已加载"
            );

            let sharing = Arc::new(sharing::Sharing::new(
                app.handle().clone(),
                clip_sync.clone(),
            ));
            let network = Arc::new(network::NetworkManager::new(
                app.handle().clone(),
                config.clone(),
                security,
                clip_sync.clone(),
                sharing.clone(),
                config_dir.join("trusted_devices.json"),
            ));
            app.manage(app::state::AppState {
                network: network.clone(),
                sharing,
            });

            app::tray::init(app.handle())?;
            network::spawn_background(network.clone());
            sync::spawn_monitor(clip_sync.clone());
            sync::spawn_broadcaster(network, clip_sync);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_local_info,
            commands::list_devices,
            commands::connect_device,
            commands::disconnect_device,
            commands::send_test_message,
            commands::list_pending_pairings,
            commands::accept_pairing,
            commands::reject_pairing,
            commands::remove_trusted_device,
            commands::get_sync_settings,
            commands::set_sync_settings,
            commands::history_page,
            commands::history_image,
            commands::copy_history_item,
            commands::set_history_limit,
            commands::set_device_alias,
            commands::reveal_file,
            commands::share_files,
            commands::list_share_offers,
            commands::accept_share,
            commands::reject_share,
            commands::cancel_share,
            commands::get_default_save_dir,
            commands::set_default_save_dir,
            commands::clear_transfer_cache,
            commands::get_cache_info,
            commands::set_cache_dir,
            commands::clear_cache,
            commands::get_notify_enabled,
            commands::set_notify_enabled,
            commands::read_diagnostic_logs,
            commands::clear_crash_log,
            commands::open_log_dir
        ])
        .on_window_event(|window, event| {
            // 关闭主窗口时隐藏到托盘，保持后台同步能力
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if let Err(err) = window.hide() {
                    tracing::warn!(error = %err, "隐藏主窗口失败");
                } else {
                    tracing::info!("主窗口已隐藏到托盘");
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("ClipFlow 启动失败");
}
