use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use renpy_translator_core::local_model::gateway::{LocalModelManager, LocalRuntimeSnapshot};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::commands::AppState;

pub const TRAY_ID: &str = "renpy-local-model-tray";

#[derive(Default)]
struct TraySyncCache {
    summary: String,
    is_loaded: bool,
}

/// 串行化所有托盘创建/更新/移除操作，防止并发 TOCTOU 生成重影图标，并避免无关事件频繁重建原生 Win32 菜单。
static TRAY_SYNC_LOCK: Mutex<TraySyncCache> = Mutex::new(TraySyncCache {
    summary: String::new(),
    is_loaded: false,
});

fn status_summary(snap: &LocalRuntimeSnapshot) -> String {
    match snap.phase.as_str() {
        "running" => {
            if let Some(secs) = snap.exit_unload_countdown_secs {
                format!("状态：运行中（游戏已退出，{} 秒后释放显存）", secs)
            } else if !snap.loaded_model_name.is_empty() {
                format!("状态：运行中 · {}", snap.loaded_model_name)
            } else {
                "状态：本地模型运行中".to_string()
            }
        }
        "starting" => "状态：正在加载模型到显存…".to_string(),
        "standby" => format!(
            "状态：待机中（0 显存 · 端口 {}，开游戏自动唤醒）",
            snap.gateway_port
        ),
        "error" => "状态：本地模型异常（打开窗口查看日志）".to_string(),
        _ => "状态：未启用".to_string(),
    }
}

fn build_tray_menu(
    app: &AppHandle,
    summary: &str,
    is_loaded: bool,
) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "tray-open", "打开主窗口", true, None::<&str>)?;
    let status_item = MenuItem::with_id(app, "tray-status", summary, false, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let start_item = MenuItem::with_id(
        app,
        "tray-start",
        "立即加载本地模型",
        !is_loaded,
        None::<&str>,
    )?;
    let stop_item = MenuItem::with_id(
        app,
        "tray-stop",
        "释放显存与内存（停止引擎）",
        is_loaded,
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray-quit", "完全退出管理器", true, None::<&str>)?;

    Menu::with_items(
        app,
        &[
            &open_item,
            &status_item,
            &sep1,
            &start_item,
            &stop_item,
            &sep2,
            &quit_item,
        ],
    )
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 全局托盘菜单事件处理器：仅在 `tauri::Builder::on_menu_event` 注册一次，
/// 彻底避免每次开关本地模型重建托盘时向 Tauri 全局监听器表重复追加闭包导致泄漏与重复触发。
pub fn handle_menu_event(app_handle: &AppHandle, event_id: &str) {
    let state = app_handle.state::<AppState>();
    let mgr = Arc::clone(&state.local_manager);
    match event_id {
        "tray-open" => show_main_window(app_handle),
        "tray-start" => {
            tauri::async_runtime::spawn(async move {
                let _ = mgr.start_model().await;
            });
        }
        "tray-stop" => {
            tauri::async_runtime::spawn(async move {
                let _ = mgr
                    .unload_model("已从系统托盘手动释放显存与内存（下次开游戏将自动唤醒）。")
                    .await;
            });
        }
        "tray-quit" => {
            // 遵守与窗口关闭一致的事务保护：安装/卸载/备份恢复/更新进行中禁止强退。
            if state.busy.load(Ordering::SeqCst) {
                show_main_window(app_handle);
                return;
            }
            mgr.shutdown_sync();
            remove_tray(app_handle);
            app_handle.exit(0);
        }
        _ => {}
    }
}

/// 仅当本地模型功能开启时才在系统托盘常驻图标；关闭时自动移除。
/// 每次同步均以 manager 当前最新的 `enabled` 为准，防止过期异步快照复活已禁用的托盘图标。
pub fn sync_tray(
    app: &AppHandle,
    snap: &LocalRuntimeSnapshot,
    manager: Arc<LocalModelManager>,
) {
    let mut cache = TRAY_SYNC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let enabled = manager.current_settings().enabled;
    if !enabled {
        let _ = app.remove_tray_by_id(TRAY_ID);
        cache.summary.clear();
        cache.is_loaded = false;
        return;
    }

    let summary = status_summary(snap);
    let is_loaded = snap.phase == "running" || snap.phase == "starting";
    let tooltip = format!("Ren'Py 汉化管理器\n{summary}");

    if let Some(existing) = app.tray_by_id(TRAY_ID) {
        if cache.summary == summary && cache.is_loaded == is_loaded {
            return;
        }
        if let Ok(menu) = build_tray_menu(app, &summary, is_loaded) {
            let _ = existing.set_menu(Some(menu));
        }
        let _ = existing.set_tooltip(Some(tooltip));
        cache.summary = summary;
        cache.is_loaded = is_loaded;
        return;
    }

    let Ok(menu) = build_tray_menu(app, &summary, is_loaded) else {
        return;
    };
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(tooltip)
        .show_menu_on_left_click(false)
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

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    if builder.build(app).is_ok() {
        cache.summary = summary;
        cache.is_loaded = is_loaded;
    }
}

pub fn remove_tray(app: &AppHandle) {
    let mut cache = TRAY_SYNC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = app.remove_tray_by_id(TRAY_ID);
    cache.summary.clear();
    cache.is_loaded = false;
}
