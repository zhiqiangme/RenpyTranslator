use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use renpy_translator_core::local_model::gateway::LocalRuntimeSnapshot;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::AppState;
use crate::magpie_embed::{MagpieEmbed, MagpieExitAction};

pub const TRAY_ID: &str = "renpy-local-model-tray";

#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayMenuState {
    local_enabled: bool,
    local_summary: String,
    local_loaded: bool,
    magpie_hosted: bool,
}

thread_local! {
    static TRAY_CACHE: RefCell<Option<TrayMenuState>> = const { RefCell::new(None) };
}

fn local_status_summary(snap: &LocalRuntimeSnapshot) -> String {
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

fn build_tray_tooltip(state: &TrayMenuState) -> String {
    match (state.local_enabled, state.magpie_hosted) {
        (true, true) => format!(
            "Ren'Py 汉化管理器\n{}\nMagpie：网关托管运行中",
            state.local_summary
        ),
        (true, false) => format!("Ren'Py 汉化管理器\n{}", state.local_summary),
        (false, true) => "Ren'Py 汉化管理器\n状态：Magpie 网关托管运行中".to_string(),
        (false, false) => "Ren'Py 汉化管理器".to_string(),
    }
}

fn build_tray_menu(app: &AppHandle, state: &TrayMenuState) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "tray-open", "打开主窗口", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "tray-quit", "完全退出管理器", true, None::<&str>)?;

    match (state.local_enabled, state.magpie_hosted) {
        (true, false) => {
            let status_item = MenuItem::with_id(
                app,
                "tray-status",
                &state.local_summary,
                false,
                None::<&str>,
            )?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let start_item = MenuItem::with_id(
                app,
                "tray-start",
                "立即加载本地模型",
                !state.local_loaded,
                None::<&str>,
            )?;
            let stop_item = MenuItem::with_id(
                app,
                "tray-stop",
                "释放显存与内存（停止引擎）",
                state.local_loaded,
                None::<&str>,
            )?;
            let sep2 = PredefinedMenuItem::separator(app)?;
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
        (false, true) => {
            let status_item = MenuItem::with_id(
                app,
                "tray-status",
                "状态：Magpie 网关托管运行中",
                false,
                None::<&str>,
            )?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let magpie_item = MenuItem::with_id(
                app,
                "tray-open-magpie",
                "打开 Magpie 配置",
                true,
                None::<&str>,
            )?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            Menu::with_items(
                app,
                &[
                    &open_item,
                    &status_item,
                    &sep1,
                    &magpie_item,
                    &sep2,
                    &quit_item,
                ],
            )
        }
        (true, true) => {
            let local_item = MenuItem::with_id(
                app,
                "tray-status",
                &state.local_summary,
                false,
                None::<&str>,
            )?;
            let magpie_status = MenuItem::with_id(
                app,
                "tray-magpie-status",
                "Magpie：网关托管运行中",
                false,
                None::<&str>,
            )?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let magpie_item = MenuItem::with_id(
                app,
                "tray-open-magpie",
                "打开 Magpie 配置",
                true,
                None::<&str>,
            )?;
            let start_item = MenuItem::with_id(
                app,
                "tray-start",
                "立即加载本地模型",
                !state.local_loaded,
                None::<&str>,
            )?;
            let stop_item = MenuItem::with_id(
                app,
                "tray-stop",
                "释放显存与内存（停止引擎）",
                state.local_loaded,
                None::<&str>,
            )?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            Menu::with_items(
                app,
                &[
                    &open_item,
                    &local_item,
                    &magpie_status,
                    &sep1,
                    &magpie_item,
                    &start_item,
                    &stop_item,
                    &sep2,
                    &quit_item,
                ],
            )
        }
        (false, false) => {
            let sep = PredefinedMenuItem::separator(app)?;
            Menu::with_items(app, &[&open_item, &sep, &quit_item])
        }
    }
}

pub fn show_main_window(app: &AppHandle) {
    // 主窗口可能已挂载 Magpie 子 WebView，get_webview_window 会返回 None，需通过 get_window 获取。
    if let Some(window) = app.get_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 全局托盘菜单事件处理器：仅在 `tauri::Builder::on_menu_event` 注册一次，
/// 彻底避免每次开关后台服务重建托盘时向 Tauri 全局监听器表重复追加闭包导致泄漏与重复触发。
pub fn handle_menu_event(app_handle: &AppHandle, event_id: &str) {
    let state = app_handle.state::<AppState>();
    let mgr = Arc::clone(&state.local_manager);
    match event_id {
        "tray-open" => show_main_window(app_handle),
        "tray-open-magpie" => {
            show_main_window(app_handle);
            let _ = app_handle.emit("navigate-page", "magpie");
        }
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
            let embed = app_handle.state::<MagpieEmbed>();
            if embed.exit_action() == MagpieExitAction::PromptOrphan {
                show_main_window(app_handle);
                let _ = app_handle.emit("request-app-exit", ());
                return;
            }
            embed.shutdown_on_exit(&state.paths.home, None);
            mgr.shutdown_sync();
            remove_tray(app_handle);
            app_handle.exit(0);
        }
        _ => {}
    }
}

/// 当本地模型托管开启或管理器正在托管 Magpie CLI 时在系统托盘常驻图标；均停止时自动移除。
pub fn sync_tray(app: &AppHandle) {
    let handle = app.clone();
    // 原生菜单 API 会等候主线程。统一在主线程执行，并在实际执行时读取最新状态。
    let _ = app.run_on_main_thread(move || sync_tray_on_main(&handle));
}

fn sync_tray_on_main(app: &AppHandle) {
    let app_state = app.state::<AppState>();
    let embed = app.state::<MagpieEmbed>();
    let manager = &app_state.local_manager;
    let shutting_down = manager.is_shutting_down();
    let local_enabled = manager.current_settings().enabled;
    let magpie_hosted = embed.is_hosting_cli();

    if shutting_down || (!local_enabled && !magpie_hosted) {
        remove_tray_on_main(app);
        // 若主窗口此前已显示并收进托盘，而后台托管服务意外全部停止，主动恢复主窗口避免进程失联。
        if !shutting_down
            && app_state.window_shown_once.load(Ordering::SeqCst)
            && let Some(window) = app.get_window("main")
            && window.is_visible().is_ok_and(|visible| !visible)
        {
            show_main_window(app);
        }
        return;
    }

    let snap = manager.snapshot();
    let state = TrayMenuState {
        local_enabled,
        local_summary: if local_enabled {
            local_status_summary(&snap)
        } else {
            String::new()
        },
        local_loaded: local_enabled && (snap.phase == "running" || snap.phase == "starting"),
        magpie_hosted,
    };
    let tooltip = build_tray_tooltip(&state);

    if let Some(existing) = app.tray_by_id(TRAY_ID) {
        if TRAY_CACHE.with_borrow(|cache| cache.as_ref() == Some(&state)) {
            return;
        }
        if let Ok(menu) = build_tray_menu(app, &state)
            && existing.set_menu(Some(menu)).is_ok()
            && existing.set_tooltip(Some(tooltip)).is_ok()
        {
            TRAY_CACHE.replace(Some(state));
        }
        return;
    }

    let Ok(menu) = build_tray_menu(app, &state) else {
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
        TRAY_CACHE.replace(Some(state));
    }
}

pub fn remove_tray(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || remove_tray_on_main(&handle));
}

fn remove_tray_on_main(app: &AppHandle) {
    let _ = app.remove_tray_by_id(TRAY_ID);
    TRAY_CACHE.replace(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_reflects_local_and_magpie_hosting_combinations() {
        let local_only = TrayMenuState {
            local_enabled: true,
            local_summary: "状态：待机中".to_string(),
            local_loaded: false,
            magpie_hosted: false,
        };
        assert_eq!(
            build_tray_tooltip(&local_only),
            "Ren'Py 汉化管理器\n状态：待机中"
        );

        let magpie_only = TrayMenuState {
            local_enabled: false,
            local_summary: String::new(),
            local_loaded: false,
            magpie_hosted: true,
        };
        assert_eq!(
            build_tray_tooltip(&magpie_only),
            "Ren'Py 汉化管理器\n状态：Magpie 网关托管运行中"
        );

        let both = TrayMenuState {
            local_enabled: true,
            local_summary: "状态：运行中 · Qwen".to_string(),
            local_loaded: true,
            magpie_hosted: true,
        };
        assert_eq!(
            build_tray_tooltip(&both),
            "Ren'Py 汉化管理器\n状态：运行中 · Qwen\nMagpie：网关托管运行中"
        );
    }
}
