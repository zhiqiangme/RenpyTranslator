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
use renpy_translator_core::local_model::external::{
    auto_detect_external_engine, clear_python_probe_cache, describe_external_basalt,
    describe_external_llama, describe_external_strata, is_python_override_usable,
    locate_basalt_installation, locate_strata_installation,
};
use renpy_translator_core::local_model::download::{
    LocalDownloadProgress, RuntimeStatus, download_model_file, download_runtime, inspect_runtime,
    resumable_preset_part, validate_preset_model,
};
use renpy_translator_core::local_model::gateway::{LocalLogEntry, LocalRuntimeSnapshot};
use renpy_translator_core::local_model::hardware::{
    HardwareInfo, HardwareRecommendation, detect_hardware, evaluate_model_fit,
    has_likely_blackwell_gpu, recommend_for_hardware,
};
use renpy_translator_core::local_model::scanner::{
    make_custom_id, scan_basalt_models, scan_existing_models, scan_strata_profiles,
};
use renpy_translator_core::local_model::{
    CustomLocalModel, LOCAL_MODEL_ID, LocalEngineKind, LocalModelFormat, LocalModelSettings,
    ModelFit, PresetModelPaths, RuntimeBackend, disk_free_bytes, save_settings,
    should_disable_thinking_by_name, validate_basalt_config, validate_basalt_file,
    validate_gguf_file, validate_strata_profile,
};
use renpy_translator_core::{CoreError, CoreResult};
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
    pub has_blackwell_gpu: bool,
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

#[derive(Debug, Clone, Serialize)]
pub struct DetectEngineResult {
    pub found: bool,
    pub path: String,
    pub message: String,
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

    let has_blackwell_gpu = has_likely_blackwell_gpu(&hardware);

    Ok(LocalModelPageSnapshot {
        hardware,
        has_blackwell_gpu,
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

/// 若当前选中的 active_model_id 与目标引擎不兼容，自动切换到该引擎下第一个可用模型（没有则清空）。
fn align_active_model_for_engine(
    settings: &mut LocalModelSettings,
    catalog: &LocalModelCatalog,
    default_models_dir: &Path,
) {
    let active = settings.active_model_id.trim();
    if !active.is_empty() {
        let compatible = match settings.engine {
            LocalEngineKind::LlamaCpp => {
                catalog.models.iter().any(|p| p.id == active)
                    || settings
                        .custom_models
                        .iter()
                        .any(|m| m.id == active && m.format == LocalModelFormat::Gguf)
            }
            LocalEngineKind::Basalt => settings
                .custom_models
                .iter()
                .any(|m| m.id == active && m.format.engine() == LocalEngineKind::Basalt),
            LocalEngineKind::Strata => settings
                .custom_models
                .iter()
                .any(|m| m.id == active && m.format.engine() == LocalEngineKind::Strata),
        };
        if compatible {
            return;
        }
    }

    if let Some(first_custom) = settings
        .custom_models
        .iter()
        .find(|m| m.format.engine() == settings.engine && Path::new(&m.path).is_file())
    {
        settings.active_model_id = first_custom.id.clone();
        return;
    }

    // 切回 llama.cpp 时，若用户仅下载了内置预设 GGUF，自动回选第一个已下载且校验通过的预设模型。
    if settings.engine == LocalEngineKind::LlamaCpp {
        let models_root = settings.models_root();
        if let Some(first_preset) = catalog.models.iter().find(|preset| {
            let files = PresetModelPaths::new(&models_root, default_models_dir, &preset.filename);
            validate_preset_model(files.model_path(), preset).is_ok()
        }) {
            settings.active_model_id = first_preset.id.clone();
            return;
        }
    }

    settings.active_model_id.clear();
}

fn collect_engine_hint_dirs(settings: &LocalModelSettings) -> Vec<PathBuf> {
    let mut dirs = Vec::<PathBuf>::new();
    let mut push_ancestors = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let p = Path::new(trimmed);
        for anc in p.ancestors().skip(1).take(3) {
            if anc.is_dir() && !dirs.iter().any(|d| d == anc) {
                dirs.push(anc.to_path_buf());
            }
        }
    };
    push_ancestors(&settings.custom_server_path);
    push_ancestors(&settings.basalt_server_path);
    push_ancestors(&settings.strata_server_path);
    push_ancestors(&settings.models_dir);
    dirs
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
    if prev.engine != settings.engine {
        let catalog = state
            .inner
            .lock()
            .map_err(|_| "内部状态锁定失败。")?
            .local_catalog
            .clone();
        align_active_model_for_engine(
            &mut settings,
            &catalog,
            &state.paths.default_local_models_dir(),
        );
    }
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
        settings.engine = LocalEngineKind::LlamaCpp;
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

    let catalog = state
        .inner
        .lock()
        .map_err(|_| "内部状态锁定失败。")?
        .local_catalog
        .clone();
    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        settings.engine = LocalEngineKind::LlamaCpp;
        settings.custom_server_path = info.server_path.clone();
        settings.custom_server_version = info.version.clone();
        settings.backend = info.backend;
        align_active_model_for_engine(
            &mut settings,
            &catalog,
            &state.paths.default_local_models_dir(),
        );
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
    local_clear_external_engine(app, state, LocalEngineKind::LlamaCpp).await
}

/// 统一接入本机已有引擎（llama.cpp / Basalt / Strata）：仅探测与验证，绝不主动下载或修改用户目录。
#[tauri::command]
pub async fn local_use_external_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: LocalEngineKind,
    path: String,
    python_path: Option<String>,
) -> Result<LocalModelPageSnapshot, String> {
    let clean_path = path.trim().trim_matches('"').to_string();
    let existing = state.local_manager.current_settings();
    let py_override = match python_path {
        Some(ref explicit) => explicit.trim().trim_matches('"').to_string(),
        None => match engine {
            LocalEngineKind::Basalt => existing.basalt_python_path.clone(),
            LocalEngineKind::Strata => existing.strata_python_path.clone(),
            LocalEngineKind::LlamaCpp => String::new(),
        },
    };

    match engine {
        LocalEngineKind::LlamaCpp => local_use_external_llama(app, state, clean_path).await,
        LocalEngineKind::Basalt => {
            let probe_path = clean_path.clone();
            let probe_py = py_override.clone();
            let maybe_cfg = PathBuf::from(&clean_path);
            let is_cfg_input = maybe_cfg
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));

            let (info, cfg_info) = tauri::async_runtime::spawn_blocking(move || {
                let basalt_info = describe_external_basalt(Path::new(&probe_path), &probe_py, true)?;
                let cfg = if is_cfg_input {
                    validate_basalt_config(Path::new(&probe_path)).ok()
                } else {
                    None
                };
                Ok::<_, CoreError>((basalt_info, cfg))
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(to_err)?;

            let catalog = state
                .inner
                .lock()
                .map_err(|_| "内部状态锁定失败。")?
                .local_catalog
                .clone();

            {
                let _lock = state.local_settings_lock.lock().await;
                let mut settings = state.local_manager.current_settings();
                settings.engine = LocalEngineKind::Basalt;
                settings.basalt_server_path = info.server_path.clone();
                settings.basalt_server_version = info.version.clone();
                if !py_override.is_empty() || python_path.is_some() {
                    settings.basalt_python_path = py_override.clone();
                }

                // 若用户直接选择了 basalt_config.json，顺带导入该配置并设为当前模型；已存在则刷新元数据。
                if let Some(ref cfg) = cfg_info {
                    let target_id = if let Some(existing) = settings.custom_models.iter_mut().find(
                        |m| {
                            m.format == LocalModelFormat::BasaltConfig
                                && m.path.eq_ignore_ascii_case(&cfg.path)
                        },
                    ) {
                        existing.name = cfg.display_name.clone();
                        existing.size_bytes = cfg.total_size_bytes;
                        existing.disable_thinking = cfg.should_disable_thinking();
                        existing.api_model_name = cfg.primary_model_name.clone();
                        existing.id.clone()
                    } else {
                        let id = make_custom_id("basalt-cfg", &cfg.path);
                        settings.custom_models.push(CustomLocalModel {
                            id: id.clone(),
                            name: cfg.display_name.clone(),
                            path: cfg.path.clone(),
                            size_bytes: cfg.total_size_bytes,
                            source: "basalt".to_string(),
                            disable_thinking: cfg.should_disable_thinking(),
                            format: LocalModelFormat::BasaltConfig,
                            api_model_name: cfg.primary_model_name.clone(),
                        });
                        id
                    };
                    settings.active_model_id = target_id;
                } else {
                    align_active_model_for_engine(
                        &mut settings,
                        &catalog,
                        &state.paths.default_local_models_dir(),
                    );
                }

                settings.normalize(&state.paths).map_err(to_err)?;
                settings.basalt_server_version = info.version.clone();
                state
                    .local_manager
                    .apply_settings(settings.clone())
                    .await
                    .map_err(to_err)?;
                save_settings(&state.paths, &settings).map_err(to_err)?;
                tray::sync_tray(&app, Arc::clone(&state.local_manager));
            }

            let level = if info.python_ready { "success" } else { "warning" };
            let ver_part = if info.version.is_empty() {
                String::new()
            } else {
                format!("，{}", info.version)
            };
            let cuda_note = if info.has_local_cuda13_dlls {
                "，已检测到同目录 CUDA 13 DLL"
            } else {
                "，同目录未见 CUDA 13 DLL（将依赖系统 PATH 中的 CUDA 13）"
            };
            state.local_manager.push_log(
                level,
                format!(
                    "已接入本机 Basalt：{}{}；{}{}",
                    info.server_path, ver_part, info.python_note, cuda_note
                ),
            );
            build_local_snapshot(&state)
        }
        LocalEngineKind::Strata => {
            let probe_path = clean_path.clone();
            let probe_py = py_override.clone();
            let info = tauri::async_runtime::spawn_blocking(move || {
                describe_external_strata(Path::new(&probe_path), &probe_py, true)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(to_err)?;

            let catalog = state
                .inner
                .lock()
                .map_err(|_| "内部状态锁定失败。")?
                .local_catalog
                .clone();

            {
                let _lock = state.local_settings_lock.lock().await;
                let mut settings = state.local_manager.current_settings();
                settings.engine = LocalEngineKind::Strata;
                settings.strata_server_path = info.root_dir.clone();
                settings.strata_server_version = info.version.clone();
                if !py_override.is_empty() || python_path.is_some() {
                    settings.strata_python_path = py_override.clone();
                }
                align_active_model_for_engine(
                    &mut settings,
                    &catalog,
                    &state.paths.default_local_models_dir(),
                );
                settings.normalize(&state.paths).map_err(to_err)?;
                settings.strata_server_version = info.version.clone();
                state
                    .local_manager
                    .apply_settings(settings.clone())
                    .await
                    .map_err(to_err)?;
                save_settings(&state.paths, &settings).map_err(to_err)?;
                tray::sync_tray(&app, Arc::clone(&state.local_manager));
            }

            let level = if info.python_ready { "success" } else { "warning" };
            let ver_part = if info.version.is_empty() {
                String::new()
            } else {
                format!("，{}", info.version)
            };
            state.local_manager.push_log(
                level,
                format!(
                    "已接入本机 Strata：{}{}；{}",
                    info.root_dir, ver_part, info.python_note
                ),
            );
            build_local_snapshot(&state)
        }
    }
}

/// 清除已绑定的外部引擎路径（llama.cpp 切回软件托管引擎，Basalt/Strata 清空本地路径）。
#[tauri::command]
pub async fn local_clear_external_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: LocalEngineKind,
) -> Result<LocalModelPageSnapshot, String> {
    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        match engine {
            LocalEngineKind::LlamaCpp => {
                settings.custom_server_path.clear();
                settings.custom_server_version.clear();
            }
            LocalEngineKind::Basalt => {
                settings.basalt_server_path.clear();
                settings.basalt_server_version.clear();
                settings.basalt_python_path.clear();
                clear_python_probe_cache();
            }
            LocalEngineKind::Strata => {
                settings.strata_server_path.clear();
                settings.strata_server_version.clear();
                settings.strata_python_path.clear();
                clear_python_probe_cache();
            }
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
    let msg = match engine {
        LocalEngineKind::LlamaCpp => "已改用软件托管的 llama.cpp 推理引擎。",
        LocalEngineKind::Basalt => "已清除 Basalt 本地路径配置。",
        LocalEngineKind::Strata => "已清除 Strata 本地路径配置。",
    };
    state.local_manager.push_log("info", msg.to_string());
    build_local_snapshot(&state)
}

/// 仅探测常见目录、PATH 与已知引擎同级目录；找到即接入，未找到直接返回（不主动下载或安装）。
#[tauri::command]
pub async fn local_auto_detect_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: LocalEngineKind,
) -> Result<DetectEngineResult, String> {
    let hints = {
        let s = state.local_manager.current_settings();
        collect_engine_hint_dirs(&s)
    };
    let found = tauri::async_runtime::spawn_blocking(move || {
        auto_detect_external_engine(engine, &hints)
    })
    .await
    .map_err(|e| e.to_string())?;

    let Some(found_path) = found else {
        let msg = format!(
            "未在常见位置检测到本机 {}（仅探测不主动安装；如装在其他目录，请手动选择文件夹或拖入窗口）。",
            engine.short_name()
        );
        state.local_manager.push_log("info", msg.clone());
        let snapshot = build_local_snapshot(&state)?;
        return Ok(DetectEngineResult {
            found: false,
            path: String::new(),
            message: msg,
            snapshot,
        });
    };

    let existing_py_override = {
        let s = state.local_manager.current_settings();
        match engine {
            LocalEngineKind::Basalt => s.basalt_python_path,
            LocalEngineKind::Strata => s.strata_python_path,
            LocalEngineKind::LlamaCpp => String::new(),
        }
    };
    // 若历史配置的自定义 Python 路径已失效，自动检测时显式清空覆盖，让新引擎优先使用自带 .venv。
    let py_arg = if !existing_py_override.trim().is_empty()
        && !is_python_override_usable(&existing_py_override)
    {
        Some(String::new())
    } else {
        None
    };

    let path_str = found_path.to_string_lossy().to_string();
    let snapshot =
        local_use_external_engine(app, state, engine, path_str.clone(), py_arg).await?;
    let msg = format!("已自动检测到本机 {}：{path_str}", engine.short_name());
    Ok(DetectEngineResult {
        found: true,
        path: path_str,
        message: msg,
        snapshot,
    })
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
    local_import_model(app, state, path, Some("gguf".to_string()), set_active).await
}

/// 统一导入本地模型 / 配置文件（.gguf / .basalt / basalt_config.json / strata-*.json），纯路径引用不复制大文件。
#[tauri::command]
pub async fn local_import_model(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    kind_hint: Option<String>,
    set_active: bool,
) -> Result<LocalModelPageSnapshot, String> {
    let raw = path.trim().trim_matches('"').to_string();
    let hint = kind_hint
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();

    struct ImportedEntry {
        id: String,
        name: String,
        path: String,
        size_bytes: u64,
        source: String,
        disable_thinking: bool,
        format: LocalModelFormat,
        api_model_name: String,
        sibling_basalt: Option<(String, String)>,
        sibling_strata: Option<(String, String)>,
    }

    let (need_sibling_basalt, need_sibling_strata) = {
        let s = state.local_manager.current_settings();
        (
            s.basalt_server_path.trim().is_empty(),
            s.strata_server_path.trim().is_empty(),
        )
    };

    let entry = tauri::async_runtime::spawn_blocking(move || -> CoreResult<ImportedEntry> {
        let p = Path::new(&raw);
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let lower_name = p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();

        if hint == "basalt_pack" || ext == "basalt" {
            let info = validate_basalt_file(p)?;
            let stem = Path::new(&info.path)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Basalt 模型")
                .to_string();
            let file_name = Path::new(&info.path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&stem)
                .to_string();
            return Ok(ImportedEntry {
                id: make_custom_id("basalt", &info.path),
                name: stem.clone(),
                path: info.path,
                size_bytes: info.size_bytes,
                source: "basalt".to_string(),
                disable_thinking: should_disable_thinking_by_name(&stem),
                format: LocalModelFormat::BasaltPack,
                api_model_name: file_name,
                sibling_basalt: None,
                sibling_strata: None,
            });
        }

        let probe_sibling_basalt = |cfg_path: &str| -> Option<(String, String)> {
            if !need_sibling_basalt {
                return None;
            }
            let layout = locate_basalt_installation(Path::new(cfg_path)).ok()?;
            let probed = describe_external_basalt(&layout.exe_path, "", true).ok()?;
            Some((probed.server_path, probed.version))
        };
        let probe_sibling_strata = |profile_path: &str| -> Option<(String, String)> {
            if !need_sibling_strata {
                return None;
            }
            let layout = locate_strata_installation(Path::new(profile_path)).ok()?;
            let probed = describe_external_strata(&layout.root_dir, "", true).ok()?;
            Some((probed.root_dir, probed.version))
        };

        if hint == "basalt_config"
            || (ext == "json" && (hint == "basalt" || lower_name.contains("basalt")))
        {
            let info = validate_basalt_config(p)?;
            let disable_thinking = info.should_disable_thinking();
            let sibling_basalt = probe_sibling_basalt(&info.path);
            return Ok(ImportedEntry {
                id: make_custom_id("basalt-cfg", &info.path),
                name: info.display_name,
                path: info.path,
                size_bytes: info.total_size_bytes,
                source: "basalt".to_string(),
                disable_thinking,
                format: LocalModelFormat::BasaltConfig,
                api_model_name: info.primary_model_name,
                sibling_basalt,
                sibling_strata: None,
            });
        }

        if hint == "strata_profile"
            || hint == "strata"
            || (ext == "json" && lower_name.starts_with("strata-"))
        {
            let info = validate_strata_profile(p)?;
            let disable_thinking = info.should_disable_thinking();
            let sibling_strata = probe_sibling_strata(&info.path);
            return Ok(ImportedEntry {
                id: make_custom_id("strata", &info.path),
                name: info.display_name,
                path: info.path,
                size_bytes: info.estimated_size_bytes,
                source: "strata".to_string(),
                disable_thinking,
                format: LocalModelFormat::StrataProfile,
                api_model_name: info.model_name,
                sibling_basalt: None,
                sibling_strata,
            });
        }

        // 若是普通 .json（文件名不含 basalt/strata 前缀），按内容自动分辨 Basalt v2 配置还是 Strata Profile。
        if ext == "json" {
            if let Ok(info) = validate_basalt_config(p) {
                let disable_thinking = info.should_disable_thinking();
                let sibling_basalt = probe_sibling_basalt(&info.path);
                return Ok(ImportedEntry {
                    id: make_custom_id("basalt-cfg", &info.path),
                    name: info.display_name,
                    path: info.path,
                    size_bytes: info.total_size_bytes,
                    source: "basalt".to_string(),
                    disable_thinking,
                    format: LocalModelFormat::BasaltConfig,
                    api_model_name: info.primary_model_name,
                    sibling_basalt,
                    sibling_strata: None,
                });
            }
            if let Ok(info) = validate_strata_profile(p) {
                let disable_thinking = info.should_disable_thinking();
                let sibling_strata = probe_sibling_strata(&info.path);
                return Ok(ImportedEntry {
                    id: make_custom_id("strata", &info.path),
                    name: info.display_name,
                    path: info.path,
                    size_bytes: info.estimated_size_bytes,
                    source: "strata".to_string(),
                    disable_thinking,
                    format: LocalModelFormat::StrataProfile,
                    api_model_name: info.model_name,
                    sibling_basalt: None,
                    sibling_strata,
                });
            }
            return Err(CoreError::user(
                "所选 JSON 既不是有效的 Basalt v2 配置（basalt_config.json），也不是 Strata Profile（strata-*.json）。",
            ));
        }

        let info = validate_gguf_file(p)?;
        let stem = Path::new(&info.path)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("自定义 GGUF 模型")
            .to_string();
        Ok(ImportedEntry {
            id: make_custom_id("manual", &info.path),
            name: stem.clone(),
            path: info.path,
            size_bytes: info.size_bytes,
            source: "manual".to_string(),
            disable_thinking: should_disable_thinking_by_name(&stem),
            format: LocalModelFormat::Gguf,
            api_model_name: String::new(),
            sibling_basalt: None,
            sibling_strata: None,
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)?;

    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        let target_id = if let Some(existing) = settings
            .custom_models
            .iter_mut()
            .find(|m| m.format == entry.format && m.path.eq_ignore_ascii_case(&entry.path))
        {
            // 重新导入已编辑过的 JSON 或模型文件时同步刷新元数据。
            existing.name = entry.name.clone();
            existing.size_bytes = entry.size_bytes;
            existing.disable_thinking = entry.disable_thinking;
            existing.api_model_name = entry.api_model_name.clone();
            existing.id.clone()
        } else {
            settings.custom_models.push(CustomLocalModel {
                id: entry.id.clone(),
                name: entry.name.clone(),
                path: entry.path.clone(),
                size_bytes: entry.size_bytes,
                source: entry.source.clone(),
                disable_thinking: entry.disable_thinking,
                format: entry.format,
                api_model_name: entry.api_model_name.clone(),
            });
            entry.id.clone()
        };

        // 如果尚未绑定对应引擎且配置文件旁恰好就是该引擎目录，自动顺带关联路径与版本/Python 探测结果。
        if let Some((ref b_exe, ref b_ver)) = entry.sibling_basalt
            && settings.basalt_server_path.trim().is_empty()
        {
            settings.basalt_server_path = b_exe.clone();
            settings.basalt_server_version = b_ver.clone();
        }
        if let Some((ref s_root, ref s_ver)) = entry.sibling_strata
            && settings.strata_server_path.trim().is_empty()
        {
            settings.strata_server_path = s_root.clone();
            settings.strata_server_version = s_ver.clone();
        }

        if set_active || settings.active_model_id.trim().is_empty() {
            settings.engine = entry.format.engine();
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
    state.local_manager.push_log(
        "success",
        format!("已导入 {} 路径：{}", entry.format.label(), entry.path),
    );
    build_local_snapshot(&state)
}

#[tauri::command]
pub async fn local_scan_existing_models(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ScanModelsResult, String> {
    let settings_snapshot = state.local_manager.current_settings();
    let engine = settings_snapshot.engine;
    let models_root = settings_snapshot.models_root();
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

    let discovered = match engine {
        LocalEngineKind::LlamaCpp => {
            let mut dirs = vec![models_root];
            if !settings_snapshot.custom_server_path.trim().is_empty()
                && let Some(llama_dir) = Path::new(settings_snapshot.custom_server_path.trim()).parent()
            {
                dirs.push(llama_dir.to_path_buf());
                if let Some(m) = llama_dir.parent().map(|p| p.join("models"))
                    && m.is_dir()
                {
                    dirs.push(m);
                }
            }
            tauri::async_runtime::spawn_blocking(move || scan_existing_models(&dirs))
                .await
                .map_err(|e| e.to_string())?
        }
        LocalEngineKind::Basalt => {
            let mut dirs = vec![models_root];
            if !settings_snapshot.basalt_server_path.trim().is_empty()
                && let Ok(layout) =
                    locate_basalt_installation(Path::new(settings_snapshot.basalt_server_path.trim()))
            {
                dirs.push(layout.root_dir.clone());
                let own_models = layout.root_dir.join("models");
                if own_models.is_dir() {
                    dirs.push(own_models);
                }
                // 兼容常见便携布局（如 D:\Portable\LLM\basalt 与同级 D:\Portable\LLM\models）。
                if let Some(parent) = layout.root_dir.parent() {
                    let sibling_models = parent.join("models");
                    if sibling_models.is_dir() {
                        dirs.push(sibling_models);
                    }
                }
            }
            tauri::async_runtime::spawn_blocking(move || scan_basalt_models(&dirs))
                .await
                .map_err(|e| e.to_string())?
        }
        LocalEngineKind::Strata => {
            let mut dirs = vec![models_root];
            if !settings_snapshot.strata_server_path.trim().is_empty()
                && let Ok(layout) =
                    locate_strata_installation(Path::new(settings_snapshot.strata_server_path.trim()))
            {
                dirs.push(layout.root_dir.clone());
                if let Some(parent) = layout.root_dir.parent()
                    && parent.is_dir()
                {
                    let sibling_models = parent.join("models");
                    if sibling_models.is_dir() {
                        dirs.push(sibling_models);
                    }
                }
            }
            tauri::async_runtime::spawn_blocking(move || scan_strata_profiles(&dirs))
                .await
                .map_err(|e| e.to_string())?
        }
    };

    let total_found = discovered.len();
    let mut added_count = 0usize;
    let mut metadata_updated = false;
    {
        let _lock = state.local_settings_lock.lock().await;
        let mut settings = state.local_manager.current_settings();
        for item in discovered {
            let lower_path = item.path.to_ascii_lowercase();
            if item.format == LocalModelFormat::Gguf && preset_paths.contains(&lower_path) {
                continue;
            }
            if let Some(existing) = settings
                .custom_models
                .iter_mut()
                .find(|m| m.format == item.format && m.path.eq_ignore_ascii_case(&item.path))
            {
                if matches!(
                    item.format,
                    LocalModelFormat::BasaltConfig | LocalModelFormat::StrataProfile
                ) && (existing.name != item.name
                    || existing.size_bytes != item.size_bytes
                    || existing.disable_thinking != item.disable_thinking
                    || existing.api_model_name != item.api_model_name)
                {
                    existing.name = item.name;
                    existing.size_bytes = item.size_bytes;
                    existing.disable_thinking = item.disable_thinking;
                    existing.api_model_name = item.api_model_name;
                    metadata_updated = true;
                }
                continue;
            }
            settings.custom_models.push(item.into());
            added_count += 1;
        }

        if added_count > 0 || metadata_updated {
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
    let kind_label = match engine {
        LocalEngineKind::LlamaCpp => "GGUF 模型",
        LocalEngineKind::Basalt => "Basalt 模型/配置",
        LocalEngineKind::Strata => "Strata Profile",
    };
    state.local_manager.push_log(
        "info",
        format!("扫描本机已有{kind_label}完成：共发现 {total_found} 项，新导入 {added_count} 项。"),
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

    let is_moe_engine = matches!(
        settings.engine,
        LocalEngineKind::Basalt | LocalEngineKind::Strata
    );
    if is_moe_engine && state.local_manager.snapshot().phase != "running" {
        // MoE 大模型冷启动耗时可达数分钟，测试前先独立完成模型预热，避免与单次 HTTP 翻译超时叠加。
        state
            .local_manager
            .start_model()
            .await
            .map_err(to_err)?;
    }

    let mut cfg = default_config(&state.paths).map_err(to_err)?;
    cfg.insert(
        "base_url".into(),
        Value::String(settings.gateway_base_url()),
    );
    cfg.insert("model".into(), Value::String(LOCAL_MODEL_ID.to_string()));
    cfg.insert("api_key".into(), Value::String(String::new()));
    cfg.insert("api_key_encrypted".into(), Value::String(String::new()));
    // Basalt（含 lazy:true 配置）与 Strata 的测试超时对齐 300 秒（与 api.rs 允许上限及 MoE 加载预算一致）。
    let test_timeout_secs: u64 = if is_moe_engine { 300 } else { 120 };
    cfg.insert(
        "request_timeout_seconds".into(),
        Value::Number(test_timeout_secs.into()),
    );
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
        "runtime" => match settings.engine {
            LocalEngineKind::Basalt => {
                if !settings.basalt_server_path.trim().is_empty()
                    && let Ok(layout) =
                        locate_basalt_installation(Path::new(settings.basalt_server_path.trim()))
                {
                    layout.root_dir
                } else {
                    return Err("尚未配置本机 Basalt 目录。".to_string());
                }
            }
            LocalEngineKind::Strata => {
                if !settings.strata_server_path.trim().is_empty()
                    && let Ok(layout) =
                        locate_strata_installation(Path::new(settings.strata_server_path.trim()))
                {
                    layout.root_dir
                } else {
                    return Err("尚未配置本机 Strata 目录。".to_string());
                }
            }
            LocalEngineKind::LlamaCpp => {
                if !settings.custom_server_path.trim().is_empty()
                    && let Some(dir) = Path::new(settings.custom_server_path.trim()).parent()
                    && dir.is_dir()
                {
                    dir.to_path_buf()
                } else {
                    settings.runtime_root()
                }
            }
        },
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
