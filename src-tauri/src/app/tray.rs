use tauri::{
    menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Wry,
};

use crate::app::state::AppState;
use crate::device::DeviceView;

const TRAY_ID: &str = "main-tray";

/// 创建系统托盘：左键单击或“打开窗口”显示主窗口；菜单可切换同步/通知并查看已连接设备。
pub fn init(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_menu(app, &[])?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("ClipFlow")
        .on_menu_event(|app, event| handle_menu_event(app, event.id.as_ref()))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;

    tracing::info!("系统托盘已就绪");
    refresh(app);
    Ok(())
}

/// 设备连接状态或同步设置变化后刷新托盘菜单
pub fn refresh(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = rebuild(&app).await {
            tracing::warn!(error = %err, "刷新托盘菜单失败");
        }
    });
}

async fn rebuild(app: &AppHandle) -> tauri::Result<()> {
    let devices = app
        .state::<AppState>()
        .network
        .device_views()
        .await
        .into_iter()
        .filter(|device| device.connected)
        .collect::<Vec<_>>();
    let menu = build_menu(app, &devices)?;
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        tray.set_menu(Some(menu))?;
    }
    Ok(())
}

fn build_menu(app: &AppHandle, devices: &[DeviceView]) -> tauri::Result<Menu<Wry>> {
    let state = app.state::<AppState>();
    let clip_sync = state.network.clip_sync();
    let sync = clip_sync.settings();
    let notify = clip_sync.notify_enabled();

    let open = MenuItem::with_id(app, "open", "打开窗口", true, None::<&str>)?;
    let sep_top = PredefinedMenuItem::separator(app)?;
    let sync_item = CheckMenuItem::with_id(
        app,
        "toggle-sync",
        if sync.enabled { "同步已开启" } else { "同步已暂停" },
        true,
        sync.enabled,
        None::<&str>,
    )?;
    let notify_item = CheckMenuItem::with_id(
        app,
        "toggle-notify",
        if notify { "通知已开启" } else { "通知已关闭" },
        true,
        notify,
        None::<&str>,
    )?;
    let sep_middle = PredefinedMenuItem::separator(app)?;
    let header = MenuItem::with_id(
        app,
        "devices-header",
        if devices.is_empty() {
            "已连接设备"
        } else {
            "已连接设备（在线）"
        },
        false,
        None::<&str>,
    )?;

    let mut device_items = Vec::new();
    if devices.is_empty() {
        device_items.push(MenuItem::with_id(
            app,
            "no-devices",
            "暂无已连接设备",
            false,
            None::<&str>,
        )?);
    } else {
        for device in devices {
            let name = device.alias.as_deref().unwrap_or(&device.device_name);
            let label = match &device.ip {
                Some(ip) => format!("{name} ({ip})"),
                None => name.to_string(),
            };
            device_items.push(MenuItem::with_id(
                app,
                format!("device:{}", device.device_id),
                label,
                false,
                None::<&str>,
            )?);
        }
    }

    let sep_bottom = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;

    let mut items: Vec<&dyn IsMenuItem<Wry>> = Vec::new();
    items.push(&open);
    items.push(&sep_top);
    items.push(&sync_item);
    items.push(&notify_item);
    items.push(&sep_middle);
    items.push(&header);
    for item in &device_items {
        items.push(item);
    }
    items.push(&sep_bottom);
    items.push(&quit);

    Menu::with_items(app, &items)
}

fn handle_menu_event(app: &AppHandle, id: &str) {
    match id {
        "open" => show_main_window(app),
        "toggle-sync" => {
            let state = app.state::<AppState>();
            let clip_sync = state.network.clip_sync();
            let settings = clip_sync.settings();
            clip_sync.set_settings(!settings.enabled, settings.text_enabled, settings.image_enabled);
            refresh(app);
        }
        "toggle-notify" => {
            let state = app.state::<AppState>();
            let clip_sync = state.network.clip_sync();
            clip_sync.set_notify_enabled(!clip_sync.notify_enabled());
            refresh(app);
        }
        "quit" => {
            tracing::info!("从托盘退出应用");
            app.exit(0);
        }
        _ => {}
    }
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}
