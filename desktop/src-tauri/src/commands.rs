use std::fs;
use std::future::Future;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use renpy_translator_core::api::{
    self, ApiKeyDraft, fetch_models as core_fetch_models, resolve_api_key_for_url, validate_api_base_url,
};
use renpy_translator_core::config::{
    AppPaths, AppThemeMode, CUSTOM_FONT_PRESET, DroppedItem, INSTALL_SUCCESS_HINT,
    MAGPIE_TRAY_HINT, THEME_SETTING_KEY, bundled_protected_names, default_config, font_preset,
    game_data_dir, hint_hidden, inspect_dropped_path as core_inspect_dropped_path,
    load_game_config_with_source, manager_version, pack_protected_names, read_bool, read_games_history,
    read_string, remove_game_from_history, set_hint_hidden, system_font, system_prefers_dark,
    validate_custom_font, validate_game_root, write_games_history, write_setting,
};
use renpy_translator_core::fs_guard::atomic_write;
use renpy_translator_core::install::{
    self, BackupEntry, CacheStats, InstallationState, clear_cache as core_clear_cache,
    export_cache as core_export_cache, inspect_cache_stats, inspect_installation,
    list_backups as core_list_backups, merge_translations, restore_backup as core_restore_backup,
    validate_translation_directory,
};
use renpy_translator_core::local_model::catalog::LocalModelCatalog;
use renpy_translator_core::local_model::gateway::LocalModelManager;
use renpy_translator_core::local_model::hardware::HardwareInfo;
use renpy_translator_core::local_model::{is_local_gateway_url, save_settings as save_local_settings};
use renpy_translator_core::magpie;
use renpy_translator_core::packs::{
    BundledPackInfo, CUSTOM_FOLDER_PACK_ID, GENERIC_PACK_ID, find_bundled_pack, load_bundled_packs,
};
use renpy_translator_core::regex_check::parse_string_array;
use renpy_translator_core::updates::{self, ReleaseInfo};
use renpy_translator_core::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, State, Window};

use crate::local_commands::{LocalModelPageSnapshot, build_local_snapshot};
use crate::magpie_embed::MagpieEmbed;
use crate::{tray, window_chrome};

pub const CANCELLED_ERR_MSG: &str = "已取消当前网络请求。";

static NEXT_CANCEL_ID: AtomicU64 = AtomicU64::new(1);

pub struct BackendState {
    pub theme_mode: AppThemeMode,
    pub loaded_root: String,
    pub config: Map<String, Value>,
    pub latest_release: Option<ReleaseInfo>,
    pub local_hardware: HardwareInfo,
    pub local_catalog: LocalModelCatalog,
}

pub struct AppState {
    pub paths: AppPaths,
    pub theme_override: Option<AppThemeMode>,
    pub busy: AtomicBool,
    pub window_shown_once: AtomicBool,
    pub net_cancel: Mutex<Option<(u64, tokio::sync::watch::Sender<bool>)>>,
    pub local_download_cancel: Mutex<Option<(u64, tokio::sync::watch::Sender<bool>)>>,
    pub pretranslate_batch_cancel: Mutex<Option<(u64, tokio::sync::watch::Sender<bool>)>>,
    /// 串行化本地模型配置的读写与生效，避免跨 `.await` 写回过期设置或并发修改互相覆盖。
    pub local_settings_lock: tokio::sync::Mutex<()>,
    /// 保证同一时间只运行一个离线自动批翻任务，防止并发覆写 `draft.jsonl` 或孤立取消通道。
    pub pretranslate_batch_lock: tokio::sync::Mutex<()>,
    pub local_manager: Arc<LocalModelManager>,
    pub inner: Mutex<BackendState>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThemeState {
    pub mode: String,
    pub display_name: String,
    pub is_dark: bool,
    pub system_prefers_dark: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParamsView {
    pub batch_size: String,
    pub batch_wait_ms: String,
    pub request_timeout_seconds: String,
    pub retry_cooldown_seconds: String,
    pub temperature: String,
    pub max_output_tokens: String,
    pub enabled: bool,
    pub thinking_enabled: bool,
    pub json_response_format: bool,
    pub pending_text: String,
    pub toggle_key: String,
    pub hud_key: String,
    pub system_prompt: String,
    pub protected_names: String,
    pub skip_patterns: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigView {
    pub base_url: String,
    pub use_magpie: bool,
    pub model: String,
    pub has_encrypted_key: bool,
    pub font: String,
    pub font_preset: usize,
    pub params: ParamsView,
}

#[derive(Debug, Clone, Serialize)]
pub struct BootstrapPayload {
    pub manager_version: String,
    pub resource_version: String,
    pub theme: ThemeState,
    pub notice_install_success: bool,
    pub games_history: Vec<String>,
    pub bundled_packs: Vec<BundledPackInfo>,
    pub pack_warning: Option<String>,
    pub config: ConfigView,
    pub local_snapshot: LocalModelPageSnapshot,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloseWindowResult {
    pub closed: bool,
    pub minimized_to_tray: bool,
    pub show_tray_hint: bool,
    pub tray_reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadedGamePayload {
    pub has_saved_config: bool,
    pub root: String,
    pub config: ConfigView,
    pub installation: InstallationState,
    pub games_history: Vec<String>,
    pub cache_stats: CacheStats,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConfigFormInput {
    pub root: String,
    pub base_url: String,
    #[serde(default)]
    pub use_magpie: bool,
    pub model: String,
    pub new_api_key: ApiKeyDraft,
    pub clear_key: bool,
    pub batch_size: String,
    pub batch_wait_ms: String,
    pub request_timeout_seconds: String,
    pub retry_cooldown_seconds: String,
    pub temperature: String,
    pub max_output_tokens: String,
    pub enabled: bool,
    pub thinking_enabled: bool,
    pub json_response_format: bool,
    #[serde(default)]
    pub pending_text: String,
    pub toggle_key: String,
    pub hud_key: String,
    pub system_prompt: String,
    pub protected_names: String,
    pub skip_patterns: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstallInput {
    pub form: ConfigFormInput,
    pub pack: String,
    pub custom_pack_directory: String,
    pub font_preset: usize,
    #[serde(default)]
    pub custom_font_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidateTranslationsResult {
    pub label: String,
    pub count: usize,
    pub pack_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallResult {
    pub imported_count: usize,
    pub loaded: LoadedGamePayload,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreBackupResult {
    pub restored_files: usize,
    pub loaded: LoadedGamePayload,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FetchModelsInput {
    pub base_url: String,
    #[serde(default)]
    pub use_magpie: bool,
    pub new_api_key: ApiKeyDraft,
    pub clear_key: bool,
    pub timeout_seconds: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiTestResult {
    pub translation: String,
    pub elapsed_ms: u64,
}

fn to_err(err: CoreError) -> String {
    err.explain()
}

/// 为只读网络任务包裹可取消令牌，取消时立即释放等待并返回统一提示文本。
async fn run_cancellable<F, T>(state: &AppState, fut: F) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    let token = NEXT_CANCEL_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = tokio::sync::watch::channel(false);
    if let Ok(mut guard) = state.net_cancel.lock() {
        *guard = Some((token, tx));
    }

    let res = tokio::select! {
        out = fut => out,
        _ = async {
            while !*rx.borrow_and_update() {
                if rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        } => Err(CANCELLED_ERR_MSG.to_string()),
    };

    if let Ok(mut guard) = state.net_cancel.lock()
        && guard.as_ref().is_some_and(|(id, _)| *id == token)
    {
        *guard = None;
    }
    res
}

fn make_theme_state(mode: AppThemeMode) -> ThemeState {
    let sys_dark = system_prefers_dark();
    ThemeState {
        mode: mode.as_str().to_string(),
        display_name: mode.display_name().to_string(),
        is_dark: mode.resolve_dark(sys_dark),
        system_prefers_dark: sys_dark,
    }
}

fn value_to_field_string(obj: &Map<String, Value>, key: &str) -> String {
    match obj.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(_)) => serde_json::to_string(obj.get(key).unwrap()).unwrap_or_default(),
        Some(v) => v.to_string(),
    }
}

fn params_view_from_map(obj: &Map<String, Value>) -> ParamsView {
    ParamsView {
        batch_size: value_to_field_string(obj, "batch_size"),
        batch_wait_ms: value_to_field_string(obj, "batch_wait_ms"),
        request_timeout_seconds: value_to_field_string(obj, "request_timeout_seconds"),
        retry_cooldown_seconds: value_to_field_string(obj, "retry_cooldown_seconds"),
        temperature: value_to_field_string(obj, "temperature"),
        max_output_tokens: value_to_field_string(obj, "max_output_tokens"),
        enabled: read_bool(obj, "enabled").unwrap_or(true),
        thinking_enabled: read_bool(obj, "thinking_enabled").unwrap_or(false),
        json_response_format: read_bool(obj, "json_response_format").unwrap_or(true),
        toggle_key: obj.get("toggle_key").and_then(Value::as_str).unwrap_or("K_F9").into(),
        hud_key: obj.get("hud_key").and_then(Value::as_str).unwrap_or("K_F10").into(),
        pending_text: value_to_field_string(obj, "pending_text"),
        system_prompt: value_to_field_string(obj, "system_prompt"),
        protected_names: value_to_field_string(obj, "protected_names"),
        skip_patterns: value_to_field_string(obj, "skip_patterns"),
    }
}

fn config_view_from_map(obj: &Map<String, Value>) -> ConfigView {
    let encrypted = read_string(obj, "api_key_encrypted").unwrap_or_default();
    let has_encrypted_key = !encrypted.is_empty() && !encrypted.contains("请勿");
    let font = read_string(obj, "font").unwrap_or_default();
    ConfigView {
        base_url: read_string(obj, "base_url").unwrap_or_default(),
        use_magpie: obj.get("use_magpie").and_then(Value::as_bool) == Some(true),
        model: read_string(obj, "model").unwrap_or_default(),
        has_encrypted_key,
        font_preset: font_preset(&font),
        font,
        params: params_view_from_map(obj),
    }
}

pub(crate) fn build_validated_config(
    loaded_root: &str,
    base_config: &Map<String, Value>,
    input: &ConfigFormInput,
    local_port: u16,
) -> CoreResult<(String, Map<String, Value>)> {
    let root = validate_game_root(&input.root)?;
    let root_str = root.to_string_lossy().to_string();
    if !loaded_root.eq_ignore_ascii_case(&root_str) {
        return Err(CoreError::user(
            "请先点击读取 / 检查状态，以免将其他游戏的配置写入此目录。",
        ));
    }

    let mut next = base_config.clone();
    // 新游戏可以先安装预译文，稍后在 Magpie 中选择实时翻译模型。
    if input.model.trim().is_empty() && !input.use_magpie {
        return Err(CoreError::user("请填写模型名称。"));
    }
    if input.use_magpie {
        magpie::validate_base_url(&input.base_url)?;
        next.insert("use_magpie".into(), Value::Bool(true));
    } else {
        next.remove("use_magpie");
    }
    next.insert("model".into(), Value::String(input.model.trim().to_string()));

    let int_fields = [
        ("batch_size", "每批条数", &input.batch_size),
        ("batch_wait_ms", "批量等待", &input.batch_wait_ms),
        (
            "request_timeout_seconds",
            "请求超时",
            &input.request_timeout_seconds,
        ),
        (
            "retry_cooldown_seconds",
            "重试冷却",
            &input.retry_cooldown_seconds,
        ),
        ("max_output_tokens", "最大输出 token", &input.max_output_tokens),
    ];
    for (key, label, raw) in int_fields {
        let parsed: i64 = raw.trim().parse().map_err(|_| {
            CoreError::user(format!("「{label}」应为 1 到 100000 的整数。"))
        })?;
        if !(1..=100_000).contains(&parsed) {
            return Err(CoreError::user(format!(
                "「{label}」应为 1 到 100000 的整数。"
            )));
        }
        next.insert(key.into(), Value::Number(parsed.into()));
    }

    let temp: f64 = input
        .temperature
        .trim()
        .parse()
        .map_err(|_| CoreError::user("温度应在 0 到 2 之间。"))?;
    if !temp.is_finite() || !(0.0..=2.0).contains(&temp) {
        return Err(CoreError::user("温度应在 0 到 2 之间。"));
    }
    let temp_num = serde_json::Number::from_f64(temp)
        .ok_or_else(|| CoreError::user("温度应在 0 到 2 之间。"))?;
    next.insert("temperature".into(), Value::Number(temp_num));

    if input.toggle_key == input.hud_key {
        return Err(CoreError::user("两个游戏快捷键不能相同。"));
    }
    for (key, value) in [("toggle_key", &input.toggle_key), ("hud_key", &input.hud_key)] {
        if !(1..=12).any(|n| *value == format!("K_F{n}")) {
            return Err(CoreError::user("游戏快捷键可选 F1 到 F12。"));
        }
        next.insert(key.into(), Value::String(value.clone()));
    }
    if input.system_prompt.trim().is_empty() {
        return Err(CoreError::user("提示词不能为空。"));
    }
    next.insert(
        "pending_text".into(),
        Value::String(input.pending_text.clone()),
    );
    next.insert(
        "system_prompt".into(),
        Value::String(input.system_prompt.clone()),
    );

    let protected = parse_string_array(&input.protected_names, "protected_names")?;
    next.insert(
        "protected_names".into(),
        Value::Array(protected.into_iter().map(Value::String).collect()),
    );

    let skip = parse_string_array(&input.skip_patterns, "skip_patterns")?;
    next.insert(
        "skip_patterns".into(),
        Value::Array(skip.into_iter().map(Value::String).collect()),
    );

    next.insert("enabled".into(), Value::Bool(input.enabled));
    next.insert("thinking_enabled".into(), Value::Bool(input.thinking_enabled));
    next.insert(
        "json_response_format".into(),
        Value::Bool(input.json_response_format),
    );

    renpy_translator_core::config::enforce_pack_names(&mut next);
    let entered_key = input.new_api_key.for_address(&input.base_url)?;
    // 切换至本机托管网关且未填新密钥时，自动清除旧云端密钥，既避免跨端点报错又防止旧密钥残留。
    let switched_to_magpie = input.use_magpie
        && read_string(base_config, "base_url")?.trim_end_matches('/')
            != input.base_url.trim().trim_end_matches('/');
    let effective_clear_key = input.clear_key
        || ((switched_to_magpie || is_local_gateway_url(&input.base_url, local_port))
            && entered_key.trim().is_empty());
    api::set_api_credentials(&mut next, &input.base_url, entered_key, effective_clear_key)?;
    Ok((root_str, next))
}

#[tauri::command]
pub fn bootstrap(state: State<'_, AppState>) -> Result<BootstrapPayload, String> {
    let (theme, config) = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        (
            make_theme_state(inner.theme_mode),
            config_view_from_map(&inner.config),
        )
    };
    let games_history = read_games_history(&state.paths.games_path()).unwrap_or_default();
    let (bundled_packs, pack_warning) = match load_bundled_packs(&state.paths) {
        Ok(list) => (list.into_iter().map(|p| p.info()).collect(), None),
        Err(e) => (Vec::new(), Some(format!("内置译文暂不可用：{}。仍可使用通用模式或自定义包。", e.explain()))),
    };
    let notice_install_success = !hint_hidden(&state.paths.settings_path(), INSTALL_SUCCESS_HINT);
    let local_snapshot = build_local_snapshot(&state)?;

    Ok(BootstrapPayload {
        manager_version: manager_version().to_string(),
        resource_version: state.paths.resource_version(),
        theme,
        notice_install_success,
        games_history,
        bundled_packs,
        pack_warning,
        config,
        local_snapshot,
    })
}

// 主窗口在打开 Magpie 页后会通过 add_child 挂载子 WebView，不再满足单 WebView 的 WebviewWindow 判定；
// 窗口级命令必须注入 Window，否则会触发 `current webview is not a WebviewWindow`。
#[tauri::command]
pub fn window_ready(window: Window, state: State<'_, AppState>) -> Result<(), String> {
    state.window_shown_once.store(true, Ordering::SeqCst);
    window.show().map_err(|e| e.to_string())?;
    let _ = window.set_focus();
    Ok(())
}

#[tauri::command]
pub async fn finish_window_close(
    app: AppHandle,
    window: Window,
    state: State<'_, AppState>,
    embed: State<'_, MagpieEmbed>,
    stop_magpie_cli: Option<bool>,
) -> Result<CloseWindowResult, String> {
    if state.busy.load(Ordering::SeqCst) {
        return Ok(CloseWindowResult {
            closed: false,
            minimized_to_tray: false,
            show_tray_hint: false,
            tray_reason: String::new(),
        });
    }
    state.window_shown_once.store(true, Ordering::SeqCst);

    let local_settings = state.local_manager.current_settings();
    let local_enabled = local_settings.enabled;
    let magpie_hosted = embed.is_hosting_cli();
    if local_enabled || magpie_hosted {
        // 本地模型开启或管理器托管 Magpie CLI 时，点击关闭按钮自动缩入系统托盘保持后台网关运行。
        tray::sync_tray(&app);
        let tray_reason = match (local_enabled, magpie_hosted) {
            (true, true) => "both",
            (true, false) => "local",
            (false, true) => "magpie",
            (false, false) => "",
        }
        .to_string();

        let mut show_tray_hint = false;
        if local_enabled && !local_settings.tray_hint_shown {
            show_tray_hint = true;
            let _lock = state.local_settings_lock.lock().await;
            let mut latest = state.local_manager.current_settings();
            latest.tray_hint_shown = true;
            let _ = state.local_manager.apply_settings(latest.clone()).await;
            let _ = save_local_settings(&state.paths, &latest);
        }
        if magpie_hosted && !hint_hidden(&state.paths.settings_path(), MAGPIE_TRAY_HINT) {
            show_tray_hint = true;
            let _ = set_hint_hidden(&state.paths.settings_path(), MAGPIE_TRAY_HINT, true);
        }

        window.hide().map_err(|e| e.to_string())?;
        return Ok(CloseWindowResult {
            closed: false,
            minimized_to_tray: true,
            show_tray_hint,
            tray_reason,
        });
    }

    // 未开启本地模型且未托管 Magpie CLI 时点击关闭直接彻底退出，按归属策略清理遗留进程。
    embed.shutdown_on_exit(&state.paths.home, stop_magpie_cli);
    state.local_manager.shutdown_sync();
    tray::remove_tray(&app);
    window.destroy().map_err(|e| e.to_string())?;
    Ok(CloseWindowResult {
        closed: true,
        minimized_to_tray: false,
        show_tray_hint: false,
        tray_reason: String::new(),
    })
}

#[tauri::command]
pub fn set_theme_mode(
    window: Window,
    state: State<'_, AppState>,
    mode: String,
) -> Result<ThemeState, String> {
    let parsed = AppThemeMode::parse(Some(&mode));
    {
        let mut inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner.theme_mode = parsed;
    }
    if state.theme_override.is_none() {
        write_setting(&state.paths.settings_path(), THEME_SETTING_KEY, parsed.as_str())
            .map_err(to_err)?;
    }
    let theme = make_theme_state(parsed);
    window_chrome::apply_dwm_chrome(&window, theme.is_dark);
    Ok(theme)
}

#[tauri::command]
pub fn refresh_system_theme(
    window: Window,
    state: State<'_, AppState>,
) -> Result<ThemeState, String> {
    let mode = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner.theme_mode
    };
    let theme = make_theme_state(mode);
    window_chrome::apply_dwm_chrome(&window, theme.is_dark);
    Ok(theme)
}

#[tauri::command]
pub fn set_install_success_notice(state: State<'_, AppState>, enabled: bool) -> Result<(), String> {
    set_hint_hidden(&state.paths.settings_path(), INSTALL_SUCCESS_HINT, !enabled).map_err(to_err)
}

#[tauri::command]
pub fn set_busy(state: State<'_, AppState>, busy: bool) {
    state.busy.store(busy, Ordering::SeqCst);
}

#[tauri::command]
pub fn cancel_network_task(state: State<'_, AppState>) -> bool {
    if let Ok(guard) = state.net_cancel.lock()
        && let Some((_, ref tx)) = *guard
    {
        let _ = tx.send(true);
        return true;
    }
    false
}

#[tauri::command]
pub async fn load_game(
    state: State<'_, AppState>,
    root: String,
) -> Result<LoadedGamePayload, String> {
    let paths = state.paths.clone();
    let (canonical_root, (cfg, has_saved_config), installation, cache_stats) =
        tauri::async_runtime::spawn_blocking(move || {
            let valid_root = validate_game_root(&root)?;
            let inst = inspect_installation(&paths, &valid_root)?;
            let cfg = if inst.config_corrupt {
                (Map::new(), false)
            } else {
                load_game_config_with_source(&paths, &valid_root)?
            };
            let stats = inspect_cache_stats(&paths.backups, &valid_root)?;
            Ok::<_, CoreError>((valid_root.to_string_lossy().to_string(), cfg, inst, stats))
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_err)?;

    let view = config_view_from_map(&cfg);
    let history = {
        let mut inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        let games_path = state.paths.games_path();
        let mut history = read_games_history(&games_path).unwrap_or_default();
        // 沿用旧版历史数组格式，将最近成功加载的游戏放在末尾，供下次启动恢复。
        if history.last() != Some(&canonical_root) {
            history.retain(|existing| !existing.eq_ignore_ascii_case(&canonical_root));
            history.push(canonical_root.clone());
            let _ = write_games_history(&games_path, &history);
        }
        // 恢复界面只拿到经验证的目录。清除旧游戏的写入权限和密钥，不套用新游戏模板。
        inner.loaded_root = if installation.config_corrupt { String::new() } else { canonical_root.clone() };
        inner.config = cfg;
        history
    };

    Ok(LoadedGamePayload {
        has_saved_config,
        root: canonical_root,
        config: view,
        installation,
        games_history: history,
        cache_stats,
    })
}

#[tauri::command]
pub fn remove_game_history(
    state: State<'_, AppState>,
    root: String,
) -> Result<Vec<String>, String> {
    let _inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
    remove_game_from_history(&state.paths.games_path(), &root).map_err(to_err)
}

#[tauri::command]
pub fn validate_font_file(
    state: State<'_, AppState>,
    path: String,
    root: Option<String>,
) -> Result<String, String> {
    let active_root = root
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .or_else(|| {
            state
                .inner
                .lock()
                .ok()
                .map(|g| g.loaded_root.clone())
                .filter(|r| !r.is_empty())
        });
    validate_custom_font(&path, active_root.as_deref().map(Path::new)).map_err(to_err)
}

#[tauri::command]
pub async fn inspect_dropped_path(
    state: State<'_, AppState>,
    path: String,
) -> Result<DroppedItem, String> {
    let active_root = state
        .inner
        .lock()
        .ok()
        .map(|g| g.loaded_root.clone())
        .filter(|r| !r.is_empty());
    tauri::async_runtime::spawn_blocking(move || {
        core_inspect_dropped_path(&path, active_root.as_deref().map(Path::new))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub fn validate_translation_dir(directory: String) -> Result<String, String> {
    validate_translation_directory(&directory)
        .map(|p| p.to_string_lossy().to_string())
        .map_err(to_err)
}

#[tauri::command]
pub fn restore_default_params(
    state: State<'_, AppState>,
    pack: String,
    custom_directory: Option<String>,
) -> Result<ParamsView, String> {
    let mut basic = default_config(&state.paths).map_err(to_err)?;
    let trimmed_pack = pack.trim();
    let names = if trimmed_pack.is_empty() || trimmed_pack == GENERIC_PACK_ID {
        None
    } else if trimmed_pack == CUSTOM_FOLDER_PACK_ID {
        if let Some(raw) = custom_directory.filter(|s| !s.trim().is_empty()) {
            let directory = validate_translation_directory(&raw).map_err(to_err)?;
            pack_protected_names(&directory).map_err(to_err)?
        } else {
            None
        }
    } else {
        Some(bundled_protected_names(&state.paths, trimmed_pack).map_err(to_err)?)
    };
    if let Some(names) = names {
        basic.insert("protected_names".into(), serde_json::json!(names));
    }
    Ok(params_view_from_map(&basic))
}

#[tauri::command]
pub async fn save_config(
    state: State<'_, AppState>,
    input: ConfigFormInput,
) -> Result<ConfigView, String> {
    let (loaded_root, base_cfg) = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        (inner.loaded_root.clone(), inner.config.clone())
    };
    let local_port = state.local_manager.current_settings().port;
    let (root_str, next) =
        build_validated_config(&loaded_root, &base_cfg, &input, local_port).map_err(to_err)?;
    let backups = state.paths.backups.clone();
    let next_to_write = next.clone();

    tauri::async_runtime::spawn_blocking(move || {
        install::save_config(&backups, Path::new(&root_str), &next_to_write)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)?;

    let view = config_view_from_map(&next);
    {
        let mut inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner.config = next;
    }
    Ok(view)
}

#[tauri::command]
pub async fn install_mod(
    state: State<'_, AppState>,
    input: InstallInput,
) -> Result<InstallResult, String> {
    let (loaded_root, base_cfg) = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        (inner.loaded_root.clone(), inner.config.clone())
    };
    let local_port = state.local_manager.current_settings().port;
    let (root_str, next) =
        build_validated_config(&loaded_root, &base_cfg, &input.form, local_port).map_err(to_err)?;

    let trimmed_pack = input.pack.trim();
    let (bundled_pack, custom_dir) = if trimmed_pack.is_empty() || trimmed_pack == GENERIC_PACK_ID {
        (None, None)
    } else if trimmed_pack == CUSTOM_FOLDER_PACK_ID {
        let valid_dir = validate_translation_directory(&input.custom_pack_directory)
            .map_err(to_err)?
            .to_string_lossy()
            .to_string();
        (None, Some(valid_dir))
    } else {
        let found = find_bundled_pack(&state.paths, trimmed_pack).map_err(to_err)?;
        (Some(found.id), None)
    };

    let font = if input.font_preset == CUSTOM_FONT_PRESET {
        let candidate = if !input.custom_font_path.trim().is_empty() {
            input.custom_font_path.clone()
        } else {
            read_string(&next, "font").map_err(to_err)?
        };
        validate_custom_font(&candidate, Some(Path::new(&root_str))).map_err(to_err)?
    } else {
        system_font(input.font_preset)
    };

    let paths = state.paths.clone();
    let backups = state.paths.backups.clone();
    let root_for_task = root_str.clone();
    let count = tauri::async_runtime::spawn_blocking(move || {
        install::install(
            &paths,
            &backups,
            Path::new(&root_for_task),
            next,
            bundled_pack.as_deref(),
            &font,
            custom_dir.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)?;

    let loaded = load_game(state, root_str).await?;
    Ok(InstallResult {
        imported_count: count,
        loaded,
    })
}

#[tauri::command]
pub async fn reset_damaged_config(
    state: State<'_, AppState>,
    root: String,
) -> Result<LoadedGamePayload, String> {
    let paths = state.paths.clone();
    let game = validate_game_root(&root).map_err(to_err)?;
    tauri::async_runtime::spawn_blocking(move || install::reset_damaged_config(&paths, &game))
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_err)?;
    load_game(state, root).await
}

#[tauri::command]
pub async fn uninstall_mod(
    state: State<'_, AppState>,
    root: String,
    remove_data: bool,
) -> Result<LoadedGamePayload, String> {
    let valid_root = validate_game_root(&root)
        .map_err(to_err)?
        .to_string_lossy()
        .to_string();
    let backups = state.paths.backups.clone();
    let root_for_task = valid_root.clone();

    tauri::async_runtime::spawn_blocking(move || {
        install::uninstall(&backups, Path::new(&root_for_task), remove_data)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)?;

    load_game(state, valid_root).await
}

#[tauri::command]
pub async fn fetch_models(
    state: State<'_, AppState>,
    input: FetchModelsInput,
) -> Result<Vec<String>, String> {
    let normalized_url = validate_api_base_url(&input.base_url).map_err(to_err)?;
    let saved_config = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner.config.clone()
    };
    let mut api_key = resolve_api_key_for_url(
        &saved_config,
        &normalized_url,
        input.new_api_key.for_address(&normalized_url).map_err(to_err)?,
        input.clear_key,
    )
    .map_err(to_err)?;
    if input.use_magpie && api_key.is_empty() {
        api_key = magpie::CLIENT_KEY.to_owned();
    }
    let timeout: u64 = input.timeout_seconds.trim().parse().unwrap_or(20);
    let url_for_req = normalized_url.clone();

    run_cancellable(&state, async move {
        if input.use_magpie {
            magpie::probe(&url_for_req).await.map_err(to_err)?;
        }
        core_fetch_models(&url_for_req, &api_key, timeout)
            .await
            .map_err(to_err)
    })
    .await
}

#[tauri::command]
pub async fn test_api(
    state: State<'_, AppState>,
    input: ConfigFormInput,
) -> Result<ApiTestResult, String> {
    let (loaded_root, base_cfg) = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        (inner.loaded_root.clone(), inner.config.clone())
    };
    let local_port = state.local_manager.current_settings().port;
    let (_, next) =
        build_validated_config(&loaded_root, &base_cfg, &input, local_port).map_err(to_err)?;
    let started = std::time::Instant::now();
    let translation = run_cancellable(&state, async move {
        if input.use_magpie && !input.model.trim().is_empty() {
            magpie::probe(&input.base_url).await.map_err(to_err)?;
        }
        api::test_connection(&next).await.map_err(to_err)
    })
    .await?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(ApiTestResult {
        translation,
        elapsed_ms,
    })
}

#[tauri::command]
pub async fn validate_translations(
    state: State<'_, AppState>,
    pack: String,
    custom_directory: String,
    protected_names: String,
) -> Result<ValidateTranslationsResult, String> {
    let (root, mut config) = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        (inner.loaded_root.clone(), inner.config.clone())
    };
    let paths = state.paths.clone();
    let trimmed_pack = pack.trim().to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let game = (!root.is_empty()).then(|| Path::new(&root));
        if !trimmed_pack.is_empty() && trimmed_pack != GENERIC_PACK_ID {
            let names = parse_string_array(&protected_names, "protected_names")?;
            config.insert("protected_names".into(), serde_json::json!(names));
        }
        if trimmed_pack == CUSTOM_FOLDER_PACK_ID {
            let dir = validate_translation_directory(&custom_directory)?;
            let count = install::validate_pack_for_game(&paths, game, config, None, Some(&dir))?;
            return Ok::<_, CoreError>(ValidateTranslationsResult {
                label: "自定义汉化包".to_string(),
                count,
                pack_count: 1,
            });
        }
        if trimmed_pack.is_empty() || trimmed_pack == GENERIC_PACK_ID {
            let packs = load_bundled_packs(&paths)?;
            let mut total = 0usize;
            for bp in &packs {
                bundled_protected_names(&paths, &bp.id)?;
                for extra in &bp.extra_scripts {
                    if !paths.bundled_game_script(extra).is_file() {
                        return Err(CoreError::user(format!(
                            "缺少 {} 专属脚本：{extra}",
                            bp.name
                        )));
                    }
                }
                let (_, count) = merge_translations(&paths.bundled_pack_dir(&bp.id), true)?;
                total += count;
            }
            return Ok(ValidateTranslationsResult {
                label: format!("全部内置译文（{} 个游戏）", packs.len()),
                count: total,
                pack_count: packs.len(),
            });
        }

        let bp = find_bundled_pack(&paths, &trimmed_pack)?;
        bundled_protected_names(&paths, &bp.id)?;
        for extra in &bp.extra_scripts {
            if !paths.bundled_game_script(extra).is_file() {
                return Err(CoreError::user(format!(
                    "缺少 {} 专属脚本：{extra}",
                    bp.name
                )));
            }
        }
        let count = install::validate_pack_for_game(&paths, game, config, Some(&bp), None)?;
        Ok(ValidateTranslationsResult {
            label: format!("{} 专属译文", bp.name),
            count,
            pack_count: 1,
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn export_cache(root: String, destination: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        core_export_cache(Path::new(&root), Path::new(&destination))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn clear_cache(state: State<'_, AppState>, root: String) -> Result<CacheStats, String> {
    let backups = state.paths.backups.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let root_path = Path::new(&root);
        core_clear_cache(&backups, root_path)?;
        inspect_cache_stats(&backups, root_path)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn get_cache_stats(
    state: State<'_, AppState>,
    root: String,
) -> Result<CacheStats, String> {
    let backups = state.paths.backups.clone();
    tauri::async_runtime::spawn_blocking(move || inspect_cache_stats(&backups, Path::new(&root)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_err)
}

#[tauri::command]
pub async fn list_backups(
    state: State<'_, AppState>,
    root: String,
) -> Result<Vec<BackupEntry>, String> {
    let backups = state.paths.backups.clone();
    tauri::async_runtime::spawn_blocking(move || core_list_backups(&backups, Path::new(&root)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_err)
}

#[tauri::command]
pub async fn restore_backup(
    state: State<'_, AppState>,
    root: String,
    backup_id: String,
) -> Result<RestoreBackupResult, String> {
    let valid_root = validate_game_root(&root)
        .map_err(to_err)?
        .to_string_lossy()
        .to_string();
    let backups = state.paths.backups.clone();
    let root_for_task = valid_root.clone();

    let restored_files = tauri::async_runtime::spawn_blocking(move || {
        core_restore_backup(&backups, Path::new(&root_for_task), &backup_id)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)?;

    let loaded = load_game(state, valid_root).await?;
    Ok(RestoreBackupResult {
        restored_files,
        loaded,
    })
}

#[tauri::command]
pub async fn export_log(destination: String, content: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || atomic_write(Path::new(&destination), &content))
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_err)
}

#[tauri::command]
pub async fn launch_game(state: State<'_, AppState>, root: String) -> Result<(), String> {
    let loaded = state
        .inner
        .lock()
        .map_err(|_| "内部状态锁定失败。")?
        .loaded_root
        .clone();
    if loaded.is_empty() || loaded != root {
        return Err("请先选择并读取游戏目录。".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let mut command =
            renpy_translator_core::process::game_launch_command(&loaded).map_err(to_err)?;
        command.spawn().map_err(|e| format!("启动游戏失败：{e}"))?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn open_directory(
    state: State<'_, AppState>,
    kind: String,
    root: Option<String>,
) -> Result<(), String> {
    let target = match kind.as_str() {
        "game" => validate_game_root(root.as_deref().unwrap_or("")).map_err(to_err)?,
        "data" => game_data_dir(Path::new(root.as_deref().unwrap_or(""))).map_err(to_err)?,
        "backups" => state.paths.backups.clone(),
        _ => return Err("未知的目录类型。".to_string()),
    };
    fs::create_dir_all(&target).map_err(|e| CoreError::Io(e).explain())?;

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
pub async fn check_update(state: State<'_, AppState>) -> Result<ReleaseInfo, String> {
    {
        let mut inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner.latest_release = None;
    }
    let release = run_cancellable(&state, async {
        updates::check_update(manager_version())
            .await
            .map_err(to_err)
    })
    .await?;
    {
        let mut inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner.latest_release = Some(release.clone());
    }
    Ok(release)
}

#[tauri::command]
pub async fn apply_update(
    app: AppHandle,
    state: State<'_, AppState>,
    embed: State<'_, MagpieEmbed>,
) -> Result<(), String> {
    let release = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        inner.latest_release.clone()
    }
    .ok_or_else(|| "没有可安装的更新。".to_string())?;

    let app_for_progress = app.clone();
    updates::stage_update(&state.paths, &release, move |progress| {
        let _ = app_for_progress.emit("update-progress", progress);
    })
    .await
    .map_err(to_err)?;

    state.busy.store(false, Ordering::SeqCst);
    // 更新前彻底关闭托管的 Magpie CLI、本地模型子进程与托盘，避免更新器等待退出或文件占用。
    embed.shutdown_on_exit(&state.paths.home, None);
    state.local_manager.shutdown_sync();
    tray::remove_tray(&app);
    app.exit(0);
    Ok(())
}
