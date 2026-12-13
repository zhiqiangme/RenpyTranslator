#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod library_commands;
mod local_commands;
mod magpie_commands;
mod magpie_embed;
mod magpie_setup;
mod pretranslate_commands;
mod tray;
mod window_chrome;

use std::fs;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use chrono::Local;
use renpy_translator_core::config::{
    AppPaths, AppThemeMode, THEME_SETTING_KEY, bundled_protected_names, read_setting,
};
use renpy_translator_core::packs::load_bundled_packs;
use renpy_translator_core::local_model::catalog::{
    load_bundled_local_catalog_strict, load_local_catalog,
};
use renpy_translator_core::local_model::gateway::LocalModelManager;
use renpy_translator_core::local_model::hardware::detect_hardware;
use renpy_translator_core::local_model::load_settings as load_local_settings;
use renpy_translator_core::updates::prune_updates;
use tauri::{Emitter, Manager, RunEvent, WindowEvent};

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

    // --self-test 与 --check-webview2 为无头 CLI 探测入口，先于 GUI panic 弹窗钩子执行，避免 CI 挂起。
    if args.iter().any(|a| a == "--self-test") {
        let strict_paths = AppPaths::detect_strict_bundled();
        let ok = run_smoke_self_test(&strict_paths);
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

    let paths = AppPaths::detect();
    install_panic_hook(paths.clone());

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
    let default_cfg =
        renpy_translator_core::config::default_config(&paths).unwrap_or_default();
    let local_catalog = load_local_catalog(&paths.home, &paths.bundled_local_models_path());
    let local_settings = load_local_settings(&paths);
    let local_hardware = detect_hardware();
    let local_manager = LocalModelManager::new(
        local_settings.clone(), local_catalog.clone(), paths.default_local_models_dir(),
    );

    let state = AppState {
        paths: paths.clone(),
        theme_override,
        busy: std::sync::atomic::AtomicBool::new(false),
        window_shown_once: std::sync::atomic::AtomicBool::new(false),
        net_cancel: Mutex::new(None),
        local_download_cancel: Mutex::new(None),
        pretranslate_batch_cancel: Mutex::new(None),
        local_settings_lock: tokio::sync::Mutex::new(()),
        pretranslate_batch_lock: tokio::sync::Mutex::new(()),
        local_manager: Arc::clone(&local_manager),
        inner: Mutex::new(BackendState {
            theme_mode: initial_mode,
            loaded_root: String::new(),
            config: default_cfg,
            latest_release: None,
            local_hardware,
            local_catalog,
        }),
    };

    let startup_local_settings = local_settings;
    let startup_local_manager = Arc::clone(&local_manager);
    let magpie_embed = magpie_embed::MagpieEmbed::default();
    magpie_embed.init_on_startup(&state.paths.home);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(state)
        .manage(magpie_embed)
        .on_menu_event(|app_handle, event| {
            tray::handle_menu_event(app_handle, event.id().as_ref());
        })
        .setup(move |app| {
            let app_handle = app.handle().clone();
            startup_local_manager.set_status_callback(Arc::new(move |snap| {
                let _ = app_handle.emit("local-status", &snap);
                tray::sync_tray(&app_handle);
            }));

            if startup_local_settings.enabled {
                tray::sync_tray(app.handle());
                let mgr = Arc::clone(&startup_local_manager);
                let settings = startup_local_settings.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = mgr.apply_settings(settings).await;
                });
            }

            if let Some(window) = app.get_window("main") {
                window_chrome::apply_dwm_chrome(&window, initial_dark);
                // 兜底防隐藏：仅当首屏 2 秒内既未 window_ready 也未主动收进托盘时才强制显示，避免把刚关进托盘的窗口弹回。
                let fallback = window.clone();
                let fallback_app = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
                    let st = fallback_app.state::<AppState>();
                    if !st.window_shown_once.swap(true, Ordering::SeqCst) {
                        let _ = fallback.show();
                    }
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
        .invoke_handler({
            let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
            commands::bootstrap,
            commands::window_ready,
            commands::finish_window_close,
            commands::set_theme_mode,
            commands::refresh_system_theme,
            commands::set_install_success_notice,
            commands::set_busy,
            commands::cancel_network_task,
            library_commands::game_library,
            library_commands::upgrade_library_games,
            library_commands::set_game_defaults,
            library_commands::apply_game_defaults,
            library_commands::reconnect_game_workspace,
            commands::load_game,
            commands::reset_damaged_config,
            commands::remove_game_history,
            commands::validate_font_file,
            commands::inspect_dropped_path,
            commands::validate_translation_dir,
            commands::restore_default_params,
            commands::save_config,
            commands::install_mod,
            commands::uninstall_mod,
            commands::fetch_models,
            commands::test_api,
            magpie_commands::magpie_status,
            magpie_commands::magpie_install_cli,
            magpie_setup::magpie_setup_opencode_free,
            magpie_embed::magpie_prepare_embed,
            magpie_embed::magpie_start_gateway,
            magpie_embed::magpie_stop_gateway,
            magpie_embed::magpie_show_embed,
            magpie_embed::magpie_hide_embed,
            magpie_embed::magpie_exit_action,
            commands::validate_translations,
            commands::export_cache,
            commands::clear_cache,
            commands::get_cache_stats,
            commands::list_backups,
            commands::restore_backup,
            commands::export_log,
            commands::open_directory,
            commands::launch_game,
            commands::check_update,
            commands::apply_update,
            local_commands::local_get_snapshot,
            local_commands::local_detect_hardware,
            local_commands::local_refresh_catalog,
            local_commands::local_save_settings,
            local_commands::local_download_runtime,
            local_commands::local_download_model,
            local_commands::local_use_external_llama,
            local_commands::local_clear_external_llama,
            local_commands::local_use_external_engine,
            local_commands::local_clear_external_engine,
            local_commands::local_auto_detect_engine,
            local_commands::local_cancel_download,
            local_commands::local_import_gguf,
            local_commands::local_import_model,
            local_commands::local_scan_existing_models,
            local_commands::local_remove_model,
            local_commands::local_start_server,
            local_commands::local_stop_server,
            local_commands::local_test_translation,
            local_commands::local_clear_logs,
            local_commands::local_open_dir,
            local_commands::local_exit_app,
            pretranslate_commands::pretranslate_get_session,
            pretranslate_commands::pretranslate_extract,
            pretranslate_commands::pretranslate_import_queue_file,
            pretranslate_commands::pretranslate_import_game_cache_queue,
            pretranslate_commands::pretranslate_set_chunk_size,
            pretranslate_commands::pretranslate_reset_session,
            pretranslate_commands::pretranslate_get_chunk_detail,
            pretranslate_commands::pretranslate_build_prompt,
            pretranslate_commands::pretranslate_export_chunks,
            pretranslate_commands::pretranslate_preview_import,
            pretranslate_commands::pretranslate_preview_import_file,
            pretranslate_commands::pretranslate_commit_draft,
            pretranslate_commands::pretranslate_export_pack,
            pretranslate_commands::pretranslate_auto_batch,
            pretranslate_commands::pretranslate_cancel_auto_batch,
            pretranslate_commands::pretranslate_read_skill,
            pretranslate_commands::pretranslate_export_skill,
            pretranslate_commands::pretranslate_open_dir,
            ];
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
                invoke.message.webview().label() == "main" && handler(invoke)
            }
        })
        .build(tauri::generate_context!())
        .expect("启动 Ren'Py 汉化管理器失败");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            let state = app_handle.state::<AppState>();
            app_handle
                .state::<magpie_embed::MagpieEmbed>()
                .shutdown_on_exit(&state.paths.home, None);
            state.local_manager.shutdown_sync();
            tray::remove_tray(app_handle);
        }
    });
}

/// 供 Publish.ps1 发布产物执行快速烟雾自检（严格验证同级 Resources 内置资源、DPAPI、配置与模型清单）。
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

        let default_config = renpy_translator_core::config::default_config(paths)
            .map_err(|err| err.explain())?;
        if default_config.get("use_magpie").and_then(serde_json::Value::as_bool) != Some(true) {
            return Err("Bundled default config must select Magpie".into());
        }
        let address = renpy_translator_core::config::read_string(&default_config, "base_url")
            .map_err(|err| err.explain())?;
        renpy_translator_core::magpie::validate_base_url(&address).map_err(|err| err.explain())?;
        log.push("PASS Bundled default Magpie config".to_string());

        let bundled_packs = load_bundled_packs(paths).map_err(|e| e.explain())?;
        for pack in &bundled_packs {
            let (_, count) = renpy_translator_core::install::merge_translations(
                &paths.bundled_pack_dir(&pack.id),
                true,
            )
            .map_err(|e| format!("{} ({}): {}", pack.name, pack.id, e.explain()))?;
            if count == 0 {
                return Err(format!("Bundled translations for {} are empty", pack.id));
            }
            let names = bundled_protected_names(paths, &pack.id)
                .map_err(|e| format!("{} ({}): {}", pack.name, pack.id, e.explain()))?;
            for extra in &pack.extra_scripts {
                if !paths.bundled_game_script(extra).is_file() {
                    return Err(format!(
                        "Missing bundled extra script {extra} for {} in Resources",
                        pack.id
                    ));
                }
            }
            log.push(format!(
                "PASS Bundled pack {} valid ({count} lines, {} protected names)",
                pack.id,
                names.len()
            ));
        }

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

        let local_catalog =
            load_bundled_local_catalog_strict(&paths.bundled_local_models_path())
                .map_err(|e| e.explain())?;
        if local_catalog.models.is_empty() {
            return Err("Bundled local models catalog is empty".into());
        }
        log.push(format!(
            "PASS Local models catalog loaded ({} presets)",
            local_catalog.models.len()
        ));

        let skill_text = renpy_translator_core::pretranslate::read_bundled_skill(paths)
            .map_err(|e| e.explain())?;
        if skill_text.trim().is_empty() {
            return Err("Bundled pretranslate SKILL.md is empty".into());
        }
        log.push("PASS Bundled pretranslate SKILL.md present".into());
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
