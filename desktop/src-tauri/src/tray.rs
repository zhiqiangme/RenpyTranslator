use std::sync::Arc;

use renpy_translator_core::local_model::gateway::{LocalModelManager, LocalRuntimeSnapshot};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

pub const TRAY_ID: &str = "renpy-local-model-tray";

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
    snap: &LocalRuntimeSnapshot,
) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "tray-open", "打开主窗口", true, None::<&str>)?;
    let status_item = MenuItem::with_id(
        app,
        "tray-status",
        status_summary(snap),
        false,
        None::<&str>,
    )?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let is_loaded = snap.phase == "running" || snap.phase == "starting";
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

/// 仅当本地模型功能开启时才在系统托盘常驻图标；关闭时自动移除。
pub fn sync_tray(
    app: &AppHandle,
    enabled: bool,
    snap: &LocalRuntimeSnapshot,
    manager: Arc<LocalModelManager>,
) {
    if !enabled {
        remove_tray(app);
        return;
    }

    let tooltip = format!("Ren'Py 汉化管理器\n{}", status_summary(snap));
    if let Some(existing) = app.tray_by_id(TRAY_ID) {
        if let Ok(menu) = build_tray_menu(app, snap) {
            let _ = existing.set_menu(Some(menu));
        }
        let _ = existing.set_tooltip(Some(tooltip));
        return;
    }

    let Ok(menu) = build_tray_menu(app, snap) else {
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
        })
        .on_menu_event(move |app_handle, event| {
            let mgr = Arc::clone(&manager);
            match event.id().as_ref() {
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
                    mgr.shutdown_sync();
                    remove_tray(app_handle);
                    app_handle.exit(0);
                }
                _ => {}
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    let _ = builder.build(app);
}

pub fn remove_tray(app: &AppHandle) {
    let _ = app.remove_tray_by_id(TRAY_ID);
}
