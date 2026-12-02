#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod window_chrome;

use std::fs;
use std::sync::atomic::Ordering;
use std::sync::Mutex;

use chrono::Local;
use renpy_translator_core::config::{AppPaths, AppThemeMode, THEME_SETTING_KEY, read_setting};
use renpy_translator_core::providers;
use renpy_translator_core::updates::prune_updates;
use tauri::{Manager, WindowEvent};

use commands::{AppState, BackendState};

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find_map(|pair| {
        if pair[0] == flag && !pair[1].starts_with("--") {
            Some(pair[1].clone())
        } else {
            None
        }
    })
}

fn install_panic_hook(paths: AppPaths) {
    std::panic::set_hook(Box::new(move |info| {
        let log_path = paths.home.join("error.log");
        let _ = fs::create_dir_all(&paths.home);
        let stamp = Local::now().format("%Y-%m-%d %H:%M:%S");
        let body = format!("[{stamp}]\n{info}\n");
        let _ = fs::write(&log_path, body);
        window_chrome::show_fatal_dialog(
            "Ren'Py 汉化管理器",
            &format!("程序遇到错误并已停止。详细信息见：{}", log_path.display()),
        );
    }));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let paths = AppPaths::detect();
    install_panic_hook(paths.clone());

    if args.iter().any(|a| a == "--self-test") {
        let ok = run_smoke_self_test(&paths);
        std::process::exit(if ok { 0 } else { 1 });
    }

    #[cfg(windows)]
    {
        // 安装器在覆盖旧版前调用同一探测入口。探测不能获取单实例锁或启动 WebView。
        let check_only = args.iter().any(|arg| arg == "--check-webview2");
        if !tauri::webview_version().is_ok_and(|version| !version.is_empty() && version != "0.0.0.0") {
            if !check_only || args.iter().any(|arg| arg == "--interactive") {
                window_chrome::offer_webview2_download();
            }
            std::process::exit(2);
        }
        if check_only {
            return;
        }
    }

    // 与 Inno Setup installer.iss 中的 AppMutex=RenpyTranslator.Desktop 对齐
    let _single_instance = match window_chrome::acquire_single_instance_mutex() {
        Some(guard) => guard,
        None => {
            window_chrome::focus_existing_window();
            return;
        }
    };

    let _ = fs::create_dir_all(&paths.home);
    prune_updates(&paths.updates_dir());

    let theme_override = arg_value(&args, "--theme").map(|v| AppThemeMode::parse(Some(&v)));
    let initial_mode = theme_override.unwrap_or_else(|| {
        let saved = read_setting(&paths.settings_path(), THEME_SETTING_KEY, "system");
        AppThemeMode::parse(Some(&saved))
    });
    let initial_dark = initial_mode.resolve_dark(renpy_translator_core::config::system_prefers_dark());
    let catalog = providers::load_catalog(&paths.home, &paths.bundled_providers_path());
    let default_cfg =
        renpy_translator_core::config::default_config(&paths).unwrap_or_default();

    let state = AppState {
        paths: paths.clone(),
        theme_override,
        busy: std::sync::atomic::AtomicBool::new(false),
        net_cancel: Mutex::new(None),
        inner: Mutex::new(BackendState {
            theme_mode: initial_mode,
            loaded_root: String::new(),
            config: default_cfg,
            catalog,
            latest_release: None,
        }),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(state)
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                window_chrome::apply_dwm_chrome(&window, initial_dark);
                // 兜底防隐藏：即使前端初始化异常，最多 2 秒后仍显示窗口，避免进程无界面挂起。
                let fallback = window.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
                    let _ = fallback.show();
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                if state.busy.load(Ordering::SeqCst) {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::window_ready,
            commands::finish_window_close,
            commands::set_theme_mode,
            commands::refresh_system_theme,
            commands::set_install_success_notice,
            commands::set_busy,
            commands::cancel_network_task,
            commands::load_game,
            commands::remove_game_history,
            commands::validate_font_file,
            commands::inspect_dropped_path,
            commands::validate_translation_dir,
            commands::restore_default_params,
            commands::save_config,
            commands::install_mod,
            commands::uninstall_mod,
            commands::refresh_catalog,
            commands::fetch_models,
            commands::test_api,
            commands::validate_translations,
            commands::export_cache,
            commands::clear_cache,
            commands::get_cache_stats,
            commands::list_backups,
            commands::restore_backup,
            commands::export_log,
            commands::open_directory,
            commands::check_update,
            commands::apply_update,
        ])
        .run(tauri::generate_context!())
        .expect("启动 Ren'Py 汉化管理器失败");
}

/// 供 Publish.ps1 发布产物执行快速烟雾自检（验证内置资源、DPAPI、配置与模型清单）。
fn run_smoke_self_test(paths: &AppPaths) -> bool {
    let mut log = Vec::new();
    let res: Result<(), String> = (|| {
        let ver = renpy_translator_core::config::manager_version();
        // 烟雾自检必须读到实际资源版本，缺失时不能回退到二进制版本。
        let version_path = paths.resource_version_path();
        let version_text = fs::read_to_string(&version_path)
            .map_err(|err| format!("{}: {err}", version_path.display()))?;
        let res_ver = version_text.trim();
        if ver != res_ver {
            return Err(format!("Version mismatch: manager={ver}, resource={res_ver}"));
        }
        log.push(format!("PASS Manager and resource versions match ({ver})"));

        let catalog = providers::load_catalog(&paths.home, &paths.bundled_providers_path());
        if catalog.items.len() < 4 {
            return Err("Bundled providers catalog is unexpectedly small".into());
        }
        log.push(format!(
            "PASS Providers catalog loaded ({} entries)",
            catalog.items.len()
        ));

        let (_, count) =
            renpy_translator_core::install::merge_translations(&paths.bundled_translations_dir(), false)
                .map_err(|e| e.explain())?;
        if count == 0 {
            return Err("Bundled translations are empty".into());
        }
        log.push(format!("PASS Bundled translations valid ({count} lines)"));

        let enc = renpy_translator_core::secret::protect("self-test-secret")
            .map_err(|e| e.explain())?;
        let dec = renpy_translator_core::secret::unprotect(&enc).map_err(|e| e.explain())?;
        if dec != "self-test-secret" {
            return Err("DPAPI round-trip mismatch".into());
        }
        log.push("PASS Windows DPAPI round trip".into());

        if !paths.bundled_game_script("zz_live_translator.rpy").is_file() {
            return Err("Missing zz_live_translator.rpy in Resources".into());
        }
        log.push("PASS Bundled Ren'Py translator script present".into());
        Ok(())
    })();

    let _ = fs::create_dir_all(&paths.home);
    match res {
        Ok(()) => {
            let _ = fs::write(paths.home.join("self-test.log"), log.join("\n") + "\n");
            true
        }
        Err(err) => {
            log.push(format!("FAIL {err}"));
            let _ = fs::write(paths.home.join("self-test.log"), log.join("\n") + "\n");
            false
        }
    }
}
