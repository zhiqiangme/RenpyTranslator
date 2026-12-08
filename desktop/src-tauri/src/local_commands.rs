use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use renpy_translator_core::api;
use renpy_translator_core::config::default_config;
use renpy_translator_core::fs_guard::{is_inside, no_links};
use renpy_translator_core::local_model::catalog::{
    LOCAL_MODEL_REMOTE_URLS, LocalCatalogRefreshResult, LocalModelCatalog, LocalModelPreset,
    refresh_local_catalog,
};
use renpy_translator_core::local_model::external::describe_external_llama;
use renpy_translator_core::local_model::download::{
    LocalDownloadProgress, RuntimeStatus, download_model_file, download_runtime, inspect_runtime,
    resumable_preset_part, validate_preset_model,
};
use renpy_translator_core::local_model::gateway::{LocalLogEntry, LocalRuntimeSnapshot};
use renpy_translator_core::local_model::hardware::{
    HardwareInfo, HardwareRecommendation, detect_hardware, evaluate_model_fit,
    recommend_for_hardware,
};
use renpy_translator_core::local_model::scanner::{make_custom_id, scan_existing_models};
use renpy_translator_core::local_model::{
    CustomLocalModel, LOCAL_MODEL_ID, LocalModelSettings, ModelFit, PresetModelPaths, RuntimeBackend,
    disk_free_bytes, save_settings, should_disable_thinking_by_name,
    validate_gguf_file,
};
use renpy_translator_core::CoreError;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};

use crate::commands::{ApiTestResult, AppState};
use crate::tray;

static NEXT_LOCAL_DL_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize)]
pub struct PresetModelView {
    #[serde(flatten)]
    pub preset: LocalModelPreset,
    pub downloaded: bool,
    pub can_delete_file: bool,
    pub part_bytes: u64,
    pub local_path: String,
    pub fit: ModelFit,
    pub fit_label: String,
    pub is_recommended: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomModelView {
    #[serde(flatten)]
    pub model: CustomLocalModel,
    pub exists: bool,
    pub fit: ModelFit,
    pub fit_label: String,
    pub can_delete_file: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalModelPageSnapshot {
    pub hardware: HardwareInfo,
    pub recommendation: HardwareRecommendation,
    pub catalog: LocalModelCatalog,
    pub settings: LocalModelSettings,
    pub runtime: RuntimeStatus,
    pub engine: LocalRuntimeSnapshot,
    pub models_dir_free_bytes: Option<u64>,
    pub presets: Vec<PresetModelView>,
    pub custom_models: Vec<CustomModelView>,
    pub logs: Vec<LocalLogEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanModelsResult {
    pub added_count: usize,
    pub total_found: usize,
    pub snapshot: LocalModelPageSnapshot,
}

fn to_err(err: CoreError) -> String {
    err.explain()
}

pub fn build_local_snapshot(state: &AppState) -> Result<LocalModelPageSnapshot, String> {
    let (hardware, catalog) = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        (inner.local_hardware.clone(), inner.local_catalog.clone())
    };
    let settings = state.local_manager.current_settings();
    let runtime = inspect_runtime(&settings);
    let engine = state.local_manager.snapshot();
    let logs = state.local_manager.recent_logs();
    let recommendation = recommend_for_hardware(&hardware, &catalog.models);
    let models_root = settings.models_root();
    let default_dir = state.paths.default_local_models_dir();
    let models_dir_free_bytes = disk_free_bytes(&models_root);

    let presets: Vec<PresetModelView> = catalog
        .models
        .iter()
        .map(|preset| {
            let files = PresetModelPaths::new(&models_root, &default_dir, &preset.filename);
            let local = files.model_path();
            let downloaded = validate_preset_model(local, preset).is_ok();
            let part_path = resumable_preset_part(&files, preset);
            let part_bytes = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
            let is_recommended = preset.id == recommendation.recommended_model_id;
            let fit = evaluate_model_fit(&hardware, preset.size_bytes, is_recommended);
            PresetModelView {
                preset: preset.clone(),
                downloaded,
                can_delete_file: downloaded && files.ensure_can_delete().is_ok(),
                part_bytes,
                local_path: local.to_string_lossy().to_string(),
                fit,
                fit_label: fit.label().to_string(),
                is_recommended,
            }
        })
        .collect();

    let custom_models: Vec<CustomModelView> = settings
        .custom_models
        .iter()
        .map(|m| {
            let p = PathBuf::from(&m.path);
            let exists = p.is_file() && no_links(&p).is_ok();
            let fit = evaluate_model_fit(&hardware, m.size_bytes, false);
            CustomModelView {
                model: m.clone(),
                exists,
                fit,
                fit_label: fit.label().to_string(),
                // 导入和扫描只建立路径引用，文件仍由原工具或用户管理。
                can_delete_file: false,
            }
        })
        .collect();

    Ok(LocalModelPageSnapshot {
        hardware,
        recommendation,
        catalog,
        settings,
        runtime,
        engine,
        models_dir_free_bytes,
        presets,
        custom_models,
        logs,
    })
}

fn begin_download_cancel(
    state: &AppState,
) -> Result<(u64, tokio::sync::watch::Receiver<bool>), String> {
    let mut guard = state
        .local_download_cancel
        .lock()
        .map_err(|_| "内部状态锁定失败。")?;
    if guard.is_some() {
        return Err("已有本地模型或引擎下载正在进行。".to_string());
    }
    let token = NEXT_LOCAL_DL_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = tokio::sync::watch::channel(false);
    *guard = Some((token, tx));
    Ok((token, rx))
}

fn end_download_cancel(state: &AppState, token: u64) {
    if let Ok(mut guard) = state.local_download_cancel.lock()
        && guard.as_ref().is_some_and(|(id, _)| *id == token)
    {
        *guard = None;
    }
}

#[tauri::command]
pub fn local_get_snapshot(state: State<'_, AppState>) -> Result<LocalModelPageSnapshot, String> {
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_detect_hardware(
    state: State<'_, AppState>,
) -> Result<LocalModelPageSnapshot, String> {
    let hw = tauri::async_runtime::spawn_blocking(detect_hardware)
        .await
        .map_err(|e| e.to_string())?;
    {
        let mut inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner.local_hardware = hw;
    }
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_refresh_catalog(
    state: State<'_, AppState>,
    force: bool,
) -> Result<LocalCatalogRefreshResult, String> {
    let home = state.paths.home.clone();
    let result = refresh_local_catalog(&home, &LOCAL_MODEL_REMOTE_URLS, force, false)
        .await
        .map_err(to_err)?;
    if let Some(ref cat) = result.catalog {
        {
            let mut inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
            inner.local_catalog = cat.clone();
        }
        state.local_manager.update_catalog(cat.clone());
    }
    Ok(result)
}

#[tauri::command]
pub async fn local_save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    mut settings: LocalModelSettings,
) -> Result<LocalModelPageSnapshot, String> {
    let _lock = state.local_settings_lock.lock().await;
    // tray_hint_shown 采用单调锁存，避免前端旧快照在关窗后把已提示标志覆盖回 false。
    let prev = state.local_manager.current_settings();
    settings.tray_hint_shown = prev.tray_hint_shown || settings.tray_hint_shown;
    settings.normalize(&state.paths).map_err(to_err)?;

    // 先应用并校验端口绑定，成功后再落盘，彻底避免“端口冲突但磁盘已写入 enabled=true”的脑裂状态。
    state
        .local_manager
        .apply_settings(settings.clone())
        .await
        .map_err(to_err)?;
    save_settings(&state.paths, &settings).map_err(to_err)?;
    tray::sync_tray(&app, Arc::clone(&state.local_manager));
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_download_runtime(
    app: AppHandle,
    state: State<'_, AppState>,
    backend: RuntimeBackend,
) -> Result<LocalModelPageSnapshot, String> {
    let runtime_root = state.local_manager.current_settings().runtime_root();
    let (token, cancel_rx) = begin_download_cancel(&state)?;

    // 覆盖安装引擎前必须先停止运行中或启动中的 llama-server.exe，避免文件被占用导致新旧 DLL 混杂。
    let cur_phase = state.local_manager.snapshot().phase;
    if cur_phase == "running" || cur_phase == "starting" {
        let _ = state
            .local_manager
            .unload_model("正在更新推理引擎，已先停止当前运行的引擎。")
            .await;
    }

    let app_for_emit = app.clone();
    let result = download_runtime(
        &runtime_root,
        backend,
        cancel_rx,
        move |p: LocalDownloadProgress| {
            let _ = app_for_emit.emit("local-download-progress", p);
        },
    )
    .await;
    end_download_cancel(&state, token);

    let status = result.map_err(to_err)?;

    {
        let _lock = state.local_settings_lock.lock().await;
        // 在耗时下载完成后重新读取最新配置，防止覆盖下载期间用户的其他修改。
        let mut settings = state.local_manager.current_settings();
        settings.backend = backend;
        settings.custom_server_path.clear();
        settings.custom_server_version.clear();
        settings.normalize(&state.paths).map_err(to_err)?;
        state
            .local_manager
            .apply_settings(settings.clone())
            .await
            .map_err(to_err)?;
        save_settings(&state.paths, &settings).map_err(to_err)?;
        tray::sync_tray(&app, Arc::clone(&state.local_manager));
    }

    state.local_manager.push_log(
        "success",
        format!(
            "推理引擎已就绪：{}（{}）",
            backend.display_name(),
            status.version
        ),
    );
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_download_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: String,
) -> Result<LocalModelPageSnapshot, String> {
    let preset = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner
            .local_catalog
            .models
            .iter()
            .find(|m| m.id == model_id)
            .cloned()
    }
    .ok_or_else(|| "未在本地模型清单中找到指定模型。".to_string())?;

    let (models_root, source) = {
        let s = state.local_manager.current_settings();
        (s.models_root(), s.download_source)
    };

    let (token, cancel_rx) = begin_download_cancel(&state)?;
    let app_for_emit = app.clone();
    let files = PresetModelPaths::new(&models_root, &state.paths.default_local_models_dir(), &preset.filename);
    let result = download_model_file(
        &files,
        &preset,
        source,
        cancel_rx,
        move |p: LocalDownloadProgress| {
            let _ = app_for_emit.emit("local-download-progress", p);
        },
    )
    .await;
    end_download_cancel(&state, token);

    let saved_path = result.map_err(to_err)?;
    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        if settings.active_model_id.trim().is_empty() {
            settings.active_model_id = preset.id.clone();
            settings.normalize(&state.paths).map_err(to_err)?;
            state
                .local_manager
                .apply_settings(settings.clone())
                .await
                .map_err(to_err)?;
            save_settings(&state.paths, &settings).map_err(to_err)?;
            tray::sync_tray(&app, Arc::clone(&state.local_manager));
        }
    }
    state.local_manager.push_log(
        "success",
        format!("模型已下载并校验通过：{}", saved_path.display()),
    );
    build_local_snapshot(&state)
}

/// 接入用户已有的 llama.cpp（文件夹或 llama-server.exe），自动推断加速后端并读取版本。
#[tauri::command]
pub async fn local_use_external_llama(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<LocalModelPageSnapshot, String> {
    let info = tauri::async_runtime::spawn_blocking(move || {
        describe_external_llama(Path::new(path.trim().trim_matches('"')), true)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)?;

    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        settings.custom_server_path = info.server_path.clone();
        settings.custom_server_version = info.version.clone();
        settings.backend = info.backend;
        settings.normalize(&state.paths).map_err(to_err)?;
        // normalize 会清空无路径时的版本；有路径时需重新写回探测到的版本。
        settings.custom_server_version = info.version.clone();

        state
            .local_manager
            .apply_settings(settings.clone())
            .await
            .map_err(to_err)?;
        save_settings(&state.paths, &settings).map_err(to_err)?;
        tray::sync_tray(&app, Arc::clone(&state.local_manager));
    }
    state.local_manager.push_log(
        "success",
        format!(
            "已接入本机 llama.cpp：{}（{}{}）",
            info.server_path,
            info.backend.display_name(),
            if info.version.is_empty() {
                String::new()
            } else {
                format!("，版本 {}", info.version)
            }
        ),
    );
    build_local_snapshot(&state)
}

/// 放弃已有 llama.cpp，回到软件托管下载的引擎。
#[tauri::command]
pub async fn local_clear_external_llama(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<LocalModelPageSnapshot, String> {
    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        settings.custom_server_path.clear();
        settings.custom_server_version.clear();
        settings.normalize(&state.paths).map_err(to_err)?;
        state
            .local_manager
            .apply_settings(settings.clone())
            .await
            .map_err(to_err)?;
        save_settings(&state.paths, &settings).map_err(to_err)?;
        tray::sync_tray(&app, Arc::clone(&state.local_manager));
    }
    state
        .local_manager
        .push_log("info", "已改用软件托管的推理引擎。".to_string());
    build_local_snapshot(&state)
}

#[tauri::command]
pub fn local_cancel_download(state: State<'_, AppState>) -> bool {
    if let Ok(guard) = state.local_download_cancel.lock()
        && let Some((_, ref tx)) = *guard
    {
        let _ = tx.send(true);
        return true;
    }
    false
}

#[tauri::command]
pub async fn local_import_gguf(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    set_active: bool,
) -> Result<LocalModelPageSnapshot, String> {
    let info = tauri::async_runtime::spawn_blocking(move || validate_gguf_file(Path::new(&path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_err)?;

    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        let existing_id = settings
            .custom_models
            .iter()
            .find(|m| m.path.eq_ignore_ascii_case(&info.path))
            .map(|m| m.id.clone());

        let target_id = if let Some(id) = existing_id {
            id
        } else {
            let stem = Path::new(&info.path)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("自定义 GGUF 模型")
                .to_string();
            let id = make_custom_id("manual", &info.path);
            settings.custom_models.push(CustomLocalModel {
                id: id.clone(),
                name: stem.clone(),
                path: info.path.clone(),
                size_bytes: info.size_bytes,
                source: "manual".to_string(),
                disable_thinking: should_disable_thinking_by_name(&stem),
            });
            id
        };

        if set_active || settings.active_model_id.trim().is_empty() {
            settings.active_model_id = target_id;
        }
        settings.normalize(&state.paths).map_err(to_err)?;
        state
            .local_manager
            .apply_settings(settings.clone())
            .await
            .map_err(to_err)?;
        save_settings(&state.paths, &settings).map_err(to_err)?;
        tray::sync_tray(&app, Arc::clone(&state.local_manager));
    }
    state
        .local_manager
        .push_log("success", format!("已导入本地 GGUF 模型路径：{}", info.path));
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_scan_existing_models(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ScanModelsResult, String> {
    let (models_root, custom_server_path) = {
        let s = state.local_manager.current_settings();
        (s.models_root(), s.custom_server_path)
    };
    let default_dir = state.paths.default_local_models_dir();
    let preset_paths: HashSet<String> = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner
            .local_catalog
            .models
            .iter()
            .map(|m| {
                PresetModelPaths::new(&models_root, &default_dir, &m.filename)
                    .model_path()
                    .to_string_lossy()
                    .to_ascii_lowercase()
            })
            .collect()
    };

    let mut dirs = vec![models_root];
    if !custom_server_path.trim().is_empty()
        && let Some(llama_dir) = Path::new(custom_server_path.trim()).parent()
    {
        dirs.push(llama_dir.to_path_buf());
        let sibling_models = llama_dir.parent().map(|p| p.join("models"));
        if let Some(m) = sibling_models
            && m.is_dir()
        {
            dirs.push(m);
        }
    }
    let discovered = tauri::async_runtime::spawn_blocking(move || scan_existing_models(&dirs))
        .await
        .map_err(|e| e.to_string())?;

    let total_found = discovered.len();
    let mut added_count = 0usize;
    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        for item in discovered {
            let lower_path = item.path.to_ascii_lowercase();
            if preset_paths.contains(&lower_path) {
                continue;
            }
            if settings
                .custom_models
                .iter()
                .any(|m| m.path.eq_ignore_ascii_case(&item.path))
            {
                continue;
            }
            settings.custom_models.push(item.into());
            added_count += 1;
        }

        if added_count > 0 {
            settings.normalize(&state.paths).map_err(to_err)?;
            state
                .local_manager
                .apply_settings(settings.clone())
                .await
                .map_err(to_err)?;
            save_settings(&state.paths, &settings).map_err(to_err)?;
            tray::sync_tray(&app, Arc::clone(&state.local_manager));
        }
    }
    state.local_manager.push_log(
        "info",
        format!("扫描本机已有模型完成：共发现 {total_found} 个 GGUF，新导入 {added_count} 个。"),
    );

    let snapshot = build_local_snapshot(&state)?;
    Ok(ScanModelsResult {
        added_count,
        total_found,
        snapshot,
    })
}

#[tauri::command]
pub async fn local_remove_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: String,
    delete_file: bool,
) -> Result<LocalModelPageSnapshot, String> {
    let _lock = state.local_settings_lock.lock().await;
    let mut settings = state.local_manager.current_settings();
    let models_root = settings.models_root();

    let preset_match = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner
            .local_catalog
            .models
            .iter()
            .find(|m| m.id == model_id)
            .cloned()
    };

    let preset_files = preset_match.as_ref().map(|p| {
        PresetModelPaths::new(&models_root, &state.paths.default_local_models_dir(), &p.filename)
    });
    if delete_file && let Some(files) = &preset_files {
        files.ensure_can_delete().map_err(to_err)?;
    }

    let engine_snap = state.local_manager.snapshot();
    if engine_snap.loaded_model_id == model_id
        || (engine_snap.phase == "starting" && settings.active_model_id == model_id)
    {
        let _ = state
            .local_manager
            .unload_model("正在移除当前加载或启动中的模型，已先释放显存。")
            .await;
    }

    if let Some(preset) = preset_match {
        if delete_file && let Some(files) = preset_files {
            let local = files.managed;
            let part = files.managed_dir.join(format!("{}.part", preset.filename));
            let part_meta = files.managed_dir.join(format!("{}.part.meta", preset.filename));
            if local.is_file() {
                if !is_inside(&models_root, &local) {
                    return Err("模型文件路径越界，已拒绝删除。".to_string());
                }
                no_links(&local).map_err(to_err)?;
                fs::remove_file(&local).map_err(|e| CoreError::Io(e).explain())?;
            }
            if part.is_file() && is_inside(&models_root, &part) && no_links(&part).is_ok() {
                let _ = fs::remove_file(&part);
            }
            if part_meta.is_file()
                && is_inside(&models_root, &part_meta)
                && no_links(&part_meta).is_ok()
            {
                let _ = fs::remove_file(&part_meta);
            }
            state
                .local_manager
                .push_log("info", format!("已删除已下载模型文件：{}", preset.name));
        }
        if settings.active_model_id == model_id {
            settings.active_model_id.clear();
        }
    } else if let Some(idx) = settings.custom_models.iter().position(|m| m.id == model_id) {
        let removed = settings.custom_models.remove(idx);
        if settings.active_model_id == model_id {
            settings.active_model_id.clear();
        }
        state
            .local_manager
            .push_log("info", format!("已移除模型记录：{}", removed.name));
    }

    settings.normalize(&state.paths).map_err(to_err)?;
    state
        .local_manager
        .apply_settings(settings.clone())
        .await
        .map_err(to_err)?;
    save_settings(&state.paths, &settings).map_err(to_err)?;
    tray::sync_tray(&app, Arc::clone(&state.local_manager));
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_start_server(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<LocalModelPageSnapshot, String> {
    state.local_manager.start_model().await.map_err(to_err)?;
    tray::sync_tray(&app, Arc::clone(&state.local_manager));
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_stop_server(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<LocalModelPageSnapshot, String> {
    state
        .local_manager
        .unload_model("已手动停止本地模型并释放显存与内存（磁盘模型保留，下次开游戏自动唤醒）。")
        .await
        .map_err(to_err)?;
    tray::sync_tray(&app, Arc::clone(&state.local_manager));
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_test_translation(state: State<'_, AppState>) -> Result<ApiTestResult, String> {
    let settings = state.local_manager.current_settings();
    if !settings.enabled {
        return Err("请先开启「启用本机模型托管」开关。".to_string());
    }
    // 确保网关在监听并让首次请求自动唤醒模型
    state
        .local_manager
        .apply_settings(settings.clone())
        .await
        .map_err(to_err)?;

    let mut cfg = default_config(&state.paths).map_err(to_err)?;
    cfg.insert(
        "base_url".into(),
        Value::String(settings.gateway_base_url()),
    );
    cfg.insert("model".into(), Value::String(LOCAL_MODEL_ID.to_string()));
    cfg.insert("api_key".into(), Value::String(String::new()));
    cfg.insert("api_key_encrypted".into(), Value::String(String::new()));
    cfg.insert("request_timeout_seconds".into(), Value::Number(120.into()));
    cfg.insert("thinking_enabled".into(), Value::Bool(false));
    cfg.insert("json_response_format".into(), Value::Bool(true));

    let started = std::time::Instant::now();
    let translation = api::test_connection(&cfg).await.map_err(to_err)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    state.local_manager.push_log(
        "success",
        format!("本地模型翻译测试通过（{elapsed_ms} ms）：“Hello” → “{translation}”"),
    );
    Ok(ApiTestResult {
        translation,
        elapsed_ms,
    })
}

#[tauri::command]
pub fn local_clear_logs(state: State<'_, AppState>) -> Result<LocalModelPageSnapshot, String> {
    state.local_manager.clear_logs();
    build_local_snapshot(&state)
}

#[tauri::command]
pub fn local_open_dir(state: State<'_, AppState>, kind: String) -> Result<(), String> {
    let settings = state.local_manager.current_settings();
    let target = match kind.as_str() {
        "models" => settings.models_root(),
        "runtime" => {
            if !settings.custom_server_path.trim().is_empty()
                && let Some(dir) = Path::new(settings.custom_server_path.trim()).parent()
                && dir.is_dir()
            {
                dir.to_path_buf()
            } else {
                settings.runtime_root()
            }
        }
        _ => return Err("未知的本地模型目录类型。".to_string()),
    };
    no_links(&target).map_err(to_err)?;
    fs::create_dir_all(&target).map_err(|e| CoreError::Io(e).explain())?;
    no_links(&target).map_err(to_err)?;
    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(&target)
            .spawn()
            .map_err(|e| CoreError::Io(e).explain())?;
    }
    Ok(())
}

#[tauri::command]
pub fn local_exit_app(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if state.busy.load(Ordering::SeqCst) {
        return Err("当前有安装、备份或更新任务正在执行，请等待完成后再退出。".to_string());
    }
    state.local_manager.shutdown_sync();
    tray::remove_tray(&app);
    app.exit(0);
    Ok(())
}
