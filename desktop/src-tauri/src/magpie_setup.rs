use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use renpy_translator_core::api::fetch_models as core_fetch_models;
use renpy_translator_core::local_model::job_object::process_creation_time;
use renpy_translator_core::magpie;
use renpy_translator_core::process::terminate_process_tree;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};

use crate::commands::AppState;
use crate::magpie_commands::{
    MagpieInstallProgress, MagpieStatus, background_command, inspect_magpie_status,
    install_cli_blocking_with_callback, magpie_cli, read_stream_chunks, strip_ansi_sequences,
    winget_path,
};
use crate::magpie_embed::MagpieEmbed;

pub const OPENCODE_FREE_PLUGIN_SPEC: &str = "@magpie-community/opencode-zen-free-auth";
pub const OPENCODE_FREE_PROVIDER_ID: &str = "opencode-zen-free";
pub const OPENCODE_FREE_GROUP_NAME: &str = "RenPy OpenCode Free";
pub const OPENCODE_FREE_GROUP_ID: &str = "renpy-opencode-free";
pub const OPENCODE_FREE_MODEL_REF: &str = "group/renpy-opencode-free";
pub const OPENCODE_FREE_GROUP_PATTERN: &str = "opencode-zen-free/*";

const MAGPIE_SETUP_PROGRESS_EVENT: &str = "magpie-setup-progress";
const CHINA_NPM_REGISTRY: &str = "https://registry.npmmirror.com";
const MAX_CAPTURE_BYTES: usize = 256 * 1024;

static SETUP_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MagpieSetupProgress {
    pub stage: String,
    pub message: String,
    pub detail: String,
    pub percent: Option<u8>,
}

impl MagpieSetupProgress {
    fn new(stage: &str, message: &str, detail: impl Into<String>, percent: Option<u8>) -> Self {
        Self {
            stage: stage.to_owned(),
            message: message.to_owned(),
            detail: detail.into(),
            percent,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MagpieSetupFreeResult {
    pub status: MagpieStatus,
    pub model: String,
    pub models: Vec<String>,
    pub installed_cli: bool,
    pub installed_plugin: bool,
    pub signed_in: bool,
    pub group_created: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PluginInspection {
    installed: bool,
    disabled: bool,
    signed_in: bool,
}

#[derive(Clone, Debug)]
struct CliOutput {
    success: bool,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl CliOutput {
    fn combined(&self) -> String {
        if self.stderr.trim().is_empty() {
            self.stdout.clone()
        } else if self.stdout.trim().is_empty() {
            self.stderr.clone()
        } else {
            format!("{}\n{}", self.stdout, self.stderr)
        }
    }
}

fn emit_progress(app: &AppHandle, progress: MagpieSetupProgress) {
    let _ = app.emit(MAGPIE_SETUP_PROGRESS_EVENT, progress);
}

fn map_winget_progress(progress: MagpieInstallProgress) -> MagpieSetupProgress {
    let mapped_pct = progress
        .percent
        .map(|pct| (8u16 + (u16::from(pct) * 28) / 100).min(36) as u8);
    MagpieSetupProgress::new("installing_cli", &progress.message, progress.detail, mapped_pct)
}

/// 剥离 npm 包规格末尾的 `@version`（如 `@scope/pkg@latest` → `@scope/pkg`），保留作用域前缀。
fn normalize_plugin_name(spec: &str) -> &str {
    let trimmed = spec.trim();
    if let Some(rest) = trimmed.strip_prefix('@') {
        if let Some(slash_idx) = rest.find('/') {
            let after_slash = &rest[slash_idx + 1..];
            if let Some(at_idx) = after_slash.find('@') {
                return &trimmed[..1 + slash_idx + 1 + at_idx];
            }
        }
        return trimmed;
    }
    trimmed
        .find('@')
        .map(|idx| &trimmed[..idx])
        .unwrap_or(trimmed)
}

/// 解析 `magpie plugin dump --json`，找出当前被用户关闭的目标内置插件 ID。
fn parse_disabled_builtins(raw_json: &str, required: &[&str]) -> Vec<String> {
    let Ok(root) = serde_json::from_str::<Value>(raw_json) else {
        return Vec::new();
    };
    let Some(items) = root.get("plugins").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut disabled = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        if required.iter().any(|req| req.eq_ignore_ascii_case(id))
            && item.get("enabled").and_then(Value::as_bool) == Some(false)
        {
            disabled.push(id.to_owned());
        }
    }
    disabled
}

/// 解析 `magpie plugin list --json`（空列表时返回 `[]`，非空时返回对象），检查 OpenCode 免费插件状态。
fn inspect_opencode_free_plugin(raw_json: &str) -> PluginInspection {
    let Ok(root) = serde_json::from_str::<Value>(raw_json) else {
        return PluginInspection::default();
    };
    let Some(obj) = root.as_object() else {
        return PluginInspection::default();
    };
    let mut inspection = PluginInspection::default();
    if let Some(plugins) = obj.get("plugins").and_then(Value::as_array) {
        for entry in plugins {
            let Some(spec) = entry.get("spec").and_then(Value::as_str) else {
                continue;
            };
            if normalize_plugin_name(spec).eq_ignore_ascii_case(OPENCODE_FREE_PLUGIN_SPEC) {
                inspection.installed = true;
                inspection.disabled = entry.get("off").and_then(Value::as_bool).unwrap_or(false);
                break;
            }
        }
    }
    if let Some(providers) = obj.get("providers").and_then(Value::as_array) {
        for provider in providers {
            if provider
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(OPENCODE_FREE_PROVIDER_ID))
            {
                inspection.signed_in = provider
                    .get("signedIn")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                break;
            }
        }
    }
    inspection
}

/// 判断插件安装失败是否属于网络/源站问题，从而值得自动切换国内镜像重试一次。
fn should_retry_with_china_mirror(raw_output: &str) -> bool {
    let lower = strip_ansi_sequences(raw_output).to_ascii_lowercase();
    const NON_NETWORK_MARKERS: [&str; 8] = [
        "bun can't start",
        "0xc0000139",
        "0xc000001d",
        "sse4.2",
        "windows 10 version 1809",
        "permission denied",
        "access is denied",
        "isn't an npm package",
    ];
    if NON_NETWORK_MARKERS.iter().any(|m| lower.contains(m)) {
        return false;
    }
    const NETWORK_MARKERS: [&str; 18] = [
        "timeout",
        "timed out",
        "eof",
        "connection reset",
        "connection refused",
        "no such host",
        "lookup ",
        "tls",
        "handshake",
        "certificate",
        "network",
        "unable to connect",
        "failed to resolve",
        "failed to download",
        "failed to install",
        "registry.npmjs.org",
        "github.com",
        "econn",
    ];
    NETWORK_MARKERS.iter().any(|m| lower.contains(m))
}

fn parse_plugin_add_detail(raw_line: &str) -> Option<String> {
    let cleaned = strip_ansi_sequences(raw_line).trim().to_owned();
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("downloading bun") {
        return Some("正在下载 Bun 运行时（首次安装需要，请稍候）…".to_owned());
    }
    if lower.contains("resolving") || lower.contains("fetching") {
        return Some("正在解析并拉取 OpenCode Zen 免费插件依赖…".to_owned());
    }
    if lower.contains("installed") || lower.contains("saved lockfile") {
        return Some("插件包已下载，正在初始化插件宿主…".to_owned());
    }
    if lower.contains("added ") && lower.contains("opencode-zen-free-auth") {
        return Some("插件安装完成".to_owned());
    }
    None
}

fn summarize_cli_error(output: &CliOutput) -> String {
    let raw = strip_ansi_sequences(&output.combined());
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return match output.exit_code {
            Some(code) => format!("退出码 {code}"),
            None => "命令执行失败".to_owned(),
        };
    }
    let tail = lines
        .iter()
        .rev()
        .take(3)
        .copied()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ");
    if tail.chars().count() > 260 {
        let truncated: String = tail.chars().take(260).collect();
        format!("{}…", truncated.trim_end())
    } else {
        tail
    }
}

fn has_model_ref(models: &[String], target: &str) -> bool {
    models.iter().any(|m| m.eq_ignore_ascii_case(target))
}

fn append_bounded(buf: &mut String, line: &str) {
    if buf.len() >= MAX_CAPTURE_BYTES {
        return;
    }
    if !buf.is_empty() {
        buf.push('\n');
    }
    let remaining = MAX_CAPTURE_BYTES.saturating_sub(buf.len());
    if line.len() <= remaining {
        buf.push_str(line);
    } else {
        let mut end = remaining;
        while end > 0 && !line.is_char_boundary(end) {
            end -= 1;
        }
        buf.push_str(&line[..end]);
    }
}

fn run_magpie_cli(
    cli: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    stdin_text: Option<&str>,
    timeout: Duration,
    on_line: Option<Arc<dyn Fn(&str) + Send + Sync>>,
) -> Result<CliOutput, String> {
    let mut cmd = background_command(cli.to_path_buf());
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_text.is_some() {
        cmd.stdin(Stdio::piped());
    }
    for (key, value) in envs {
        cmd.env(key, value);
    }

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("无法启动 Magpie CLI（{}）：{err}", cli.display()))?;
    let pid = child.id();
    let creation_time = process_creation_time(pid);

    if let Some(input) = stdin_text
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(input.as_bytes());
        let _ = stdin.flush();
    }

    let stdout_buf = Arc::new(Mutex::new(String::new()));
    let stderr_buf = Arc::new(Mutex::new(String::new()));

    let stdout_handle = child.stdout.take().map(|stdout| {
        let buf = Arc::clone(&stdout_buf);
        let cb = on_line.clone();
        thread::spawn(move || {
            read_stream_chunks(stdout, |line| {
                if let Ok(mut guard) = buf.lock() {
                    append_bounded(&mut guard, line);
                }
                if let Some(ref callback) = cb {
                    callback(line);
                }
            });
        })
    });
    let stderr_handle = child.stderr.take().map(|stderr| {
        let buf = Arc::clone(&stderr_buf);
        let cb = on_line;
        thread::spawn(move || {
            read_stream_chunks(stderr, |line| {
                if let Ok(mut guard) = buf.lock() {
                    append_bounded(&mut guard, line);
                }
                if let Some(ref callback) = cb {
                    callback(line);
                }
            });
        })
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    terminate_process_tree(pid, creation_time);
                    let _ = child.wait();
                    if let Some(handle) = stdout_handle {
                        let _ = handle.join();
                    }
                    if let Some(handle) = stderr_handle {
                        let _ = handle.join();
                    }
                    return Err(format!(
                        "执行 magpie {} 超时（超过 {} 秒），请检查网络或重试。",
                        args.join(" "),
                        timeout.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                terminate_process_tree(pid, creation_time);
                let _ = child.wait();
                if let Some(handle) = stdout_handle {
                    let _ = handle.join();
                }
                if let Some(handle) = stderr_handle {
                    let _ = handle.join();
                }
                return Err(format!("等待 Magpie CLI 结束失败：{err}"));
            }
        }
    };

    if let Some(handle) = stdout_handle {
        let _ = handle.join();
    }
    if let Some(handle) = stderr_handle {
        let _ = handle.join();
    }

    let stdout = stdout_buf
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    let stderr = stderr_buf
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();

    Ok(CliOutput {
        success: status.success(),
        exit_code: status.code(),
        stdout,
        stderr,
    })
}

struct CliSetupOutcome {
    installed_cli: bool,
    installed_plugin: bool,
    signed_in: bool,
    group_created: bool,
}

fn configure_opencode_free_via_cli(app: &AppHandle) -> Result<CliSetupOutcome, String> {
    emit_progress(
        app,
        MagpieSetupProgress::new("checking", "正在检查本机 Magpie 环境…", "", Some(5)),
    );

    let mut installed_cli = false;
    let cli: PathBuf = if let Some(found) = magpie_cli() {
        found
    } else {
        let winget = winget_path().ok_or_else(|| {
            "未检测到本机 Magpie CLI，且系统缺少 WinGet。请先从 Magpie 官网安装后再使用一键配置。"
                .to_owned()
        })?;
        let app_for_winget = app.clone();
        let on_winget: Arc<dyn Fn(MagpieInstallProgress) + Send + Sync> =
            Arc::new(move |progress| {
                emit_progress(&app_for_winget, map_winget_progress(progress));
            });
        let installed = install_cli_blocking_with_callback(winget, on_winget)?;
        installed_cli = true;
        installed
    };

    // 1. 确认路由组与轮询策略所需的内置插件未关闭（仅在检测到关闭时才写入，避免改写默认配置）。
    emit_progress(
        app,
        MagpieSetupProgress::new(
            "preparing_builtins",
            "正在检查 Magpie 路由组内置功能…",
            "",
            Some(40),
        ),
    );
    if let Ok(dump) = run_magpie_cli(
        &cli,
        &["plugin", "dump", "--json"],
        &[],
        None,
        Duration::from_secs(30),
        None,
    ) && dump.success
    {
        for builtin_id in parse_disabled_builtins(&dump.stdout, &["groups", "rotation"]) {
            let enable = run_magpie_cli(
                &cli,
                &["plugin", "builtin", "on", &builtin_id],
                &[],
                None,
                Duration::from_secs(30),
                None,
            )?;
            if !enable.success {
                return Err(format!(
                    "启用 Magpie 内置插件 {builtin_id} 失败：{}",
                    summarize_cli_error(&enable)
                ));
            }
        }
    }

    // 2. 检查当前是否已安装/启用/登录 OpenCode Zen 免费插件。
    emit_progress(
        app,
        MagpieSetupProgress::new(
            "checking_plugins",
            "正在检查 OpenCode Zen 免费插件状态…",
            OPENCODE_FREE_PLUGIN_SPEC,
            Some(46),
        ),
    );
    let plugin_list_out = run_magpie_cli(
        &cli,
        &["plugin", "list", "--json"],
        &[],
        None,
        Duration::from_secs(60),
        None,
    )
    .ok()
    .filter(|out| out.success);
    let list_ok = plugin_list_out.is_some();
    let mut inspection = plugin_list_out
        .map(|out| inspect_opencode_free_plugin(&out.stdout))
        .unwrap_or_default();

    // 3. 未安装则自动安装；使用 MAGPIE_MIRRORS=on 允许官方源失败时自动回退镜像，且不改动用户全局设置。
    let mut installed_plugin = false;
    if !inspection.installed {
        emit_progress(
            app,
            MagpieSetupProgress::new(
                "installing_plugin",
                "正在为 Magpie 安装 OpenCode Zen 免费插件…",
                "首次安装会自动下载 Bun 运行时，可能需要数十秒",
                Some(52),
            ),
        );
        let app_for_add = app.clone();
        let last_detail = Arc::new(Mutex::new(String::new()));
        let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |line| {
            let Some(detail) = parse_plugin_add_detail(line) else {
                return;
            };
            if let Ok(mut guard) = last_detail.lock() {
                if *guard == detail {
                    return;
                }
                *guard = detail.clone();
            }
            emit_progress(
                &app_for_add,
                MagpieSetupProgress::new(
                    "installing_plugin",
                    "正在为 Magpie 安装 OpenCode Zen 免费插件…",
                    detail,
                    Some(58),
                ),
            );
        });

        let mut add_out = run_magpie_cli(
            &cli,
            &["plugin", "add", OPENCODE_FREE_PLUGIN_SPEC],
            &[("MAGPIE_MIRRORS", "on")],
            None,
            Duration::from_secs(300),
            Some(on_line),
        )?;
        if !add_out.success && should_retry_with_china_mirror(&add_out.combined()) {
            emit_progress(
                app,
                MagpieSetupProgress::new(
                    "installing_plugin",
                    "正在切换国内镜像重试安装插件…",
                    CHINA_NPM_REGISTRY,
                    Some(62),
                ),
            );
            add_out = run_magpie_cli(
                &cli,
                &["plugin", "add", OPENCODE_FREE_PLUGIN_SPEC],
                &[
                    ("MAGPIE_MIRRORS", "on"),
                    ("NPM_CONFIG_REGISTRY", CHINA_NPM_REGISTRY),
                ],
                None,
                Duration::from_secs(300),
                None,
            )?;
        }
        if !add_out.success {
            return Err(format!(
                "安装 OpenCode Zen 免费插件失败：{}",
                summarize_cli_error(&add_out)
            ));
        }
        installed_plugin = true;
        // 若初次列举失败，重新检查一次以防该插件此前曾被用户手动停用（add 会保留 off 状态）。
        if !list_ok
            && let Ok(relist) = run_magpie_cli(
                &cli,
                &["plugin", "list", "--json"],
                &[],
                None,
                Duration::from_secs(30),
                None,
            )
            && relist.success
        {
            inspection = inspect_opencode_free_plugin(&relist.stdout);
        }
    }

    if inspection.disabled {
        emit_progress(
            app,
            MagpieSetupProgress::new(
                "enabling_plugin",
                "正在重新启用 OpenCode Zen 免费插件…",
                OPENCODE_FREE_PLUGIN_SPEC,
                Some(70),
            ),
        );
        let on_out = run_magpie_cli(
            &cli,
            &["plugin", "on", OPENCODE_FREE_PLUGIN_SPEC],
            &[],
            None,
            Duration::from_secs(30),
            None,
        )?;
        if !on_out.success {
            return Err(format!(
                "启用 OpenCode Zen 免费插件失败：{}",
                summarize_cli_error(&on_out)
            ));
        }
    }

    // 4. 启用免费公共凭证（插件声明 keyless=true，新版无需 stdin；同时传入 public\n 兼容旧版 Magpie CLI）。
    let mut signed_in = false;
    let mut provider_needs_enable = false;
    if !inspection.signed_in || installed_plugin || inspection.disabled {
        emit_progress(
            app,
            MagpieSetupProgress::new(
                "signing_in",
                "正在启用 OpenCode Zen 免费公共凭证…",
                OPENCODE_FREE_PROVIDER_ID,
                Some(76),
            ),
        );
        let login_out = run_magpie_cli(
            &cli,
            &["plugin", "login", OPENCODE_FREE_PROVIDER_ID],
            &[],
            Some("public\n"),
            Duration::from_secs(60),
            None,
        )?;
        if !login_out.success {
            return Err(format!(
                "启用 OpenCode Zen 免费凭证失败：{}",
                summarize_cli_error(&login_out)
            ));
        }
        signed_in = true;
        if strip_ansi_sequences(&login_out.combined())
            .to_ascii_lowercase()
            .contains("switched off")
        {
            provider_needs_enable = true;
        }
    }

    // 5. 创建或更新翻译器专属免费模型自动路由组（使用通配规则 opencode-zen-free/* 跟随免费列表动态变化）。
    emit_progress(
        app,
        MagpieSetupProgress::new(
            "configuring_group",
            "正在配置免费模型自动路由组…",
            OPENCODE_FREE_MODEL_REF,
            Some(84),
        ),
    );
    let existing_group = run_magpie_cli(
        &cli,
        &["group", OPENCODE_FREE_GROUP_ID],
        &[],
        None,
        Duration::from_secs(60),
        None,
    )?;
    let name_arg = format!("name={OPENCODE_FREE_GROUP_NAME}");
    let id_arg = format!("id={OPENCODE_FREE_GROUP_ID}");
    let models_arg = format!("models={OPENCODE_FREE_GROUP_PATTERN}");

    let (group_out, group_created) = if existing_group.success {
        let out = run_magpie_cli(
            &cli,
            &[
                "group",
                "set",
                OPENCODE_FREE_GROUP_ID,
                &name_arg,
                &models_arg,
                "routing=rotate",
                "stays=off",
            ],
            &[],
            None,
            Duration::from_secs(60),
            None,
        )?;
        (out, false)
    } else {
        let out = run_magpie_cli(
            &cli,
            &[
                "group",
                "add",
                OPENCODE_FREE_GROUP_NAME,
                &id_arg,
                &models_arg,
                "routing=rotate",
                "stays=off",
            ],
            &[],
            None,
            Duration::from_secs(60),
            None,
        )?;
        (out, true)
    };
    if !group_out.success {
        return Err(format!(
            "配置自动路由组失败：{}",
            summarize_cli_error(&group_out)
        ));
    }

    let group_text_lower = strip_ansi_sequences(&group_out.combined()).to_ascii_lowercase();
    if provider_needs_enable
        || group_text_lower.contains(" is off")
        || group_text_lower.contains("matches nothing")
    {
        // 若供应商曾被手动关闭，pattern 会匹配 0 个模型或提示 is off；尝试显式开启。
        let _ = run_magpie_cli(
            &cli,
            &["provider", "on", OPENCODE_FREE_PROVIDER_ID],
            &[],
            None,
            Duration::from_secs(30),
            None,
        );
    }

    Ok(CliSetupOutcome {
        installed_cli,
        installed_plugin,
        signed_in,
        group_created,
    })
}

fn diagnose_missing_group(cli: &Path) -> Option<String> {
    let out = run_magpie_cli(
        cli,
        &["group", OPENCODE_FREE_GROUP_ID],
        &[],
        None,
        Duration::from_secs(15),
        None,
    )
    .ok()?;
    let lower = strip_ansi_sequences(&out.combined()).to_ascii_lowercase();
    if lower.contains("matches nothing") {
        return Some(
            "插件与自动路由组已创建，但暂时未能从 OpenCode Zen 获取到免费模型列表，请检查网络环境后点击「获取可用模型」重试。"
                .to_owned(),
        );
    }
    if lower.contains(" is off") {
        return Some(
            "opencode-zen-free 供应商当前处于关闭状态，请在 Magpie 配置中开启该供应商后重试。"
                .to_owned(),
        );
    }
    None
}

#[tauri::command]
pub async fn magpie_setup_opencode_free(
    app: AppHandle,
    state: State<'_, AppState>,
    embed: State<'_, MagpieEmbed>,
    address: String,
) -> Result<MagpieSetupFreeResult, String> {
    let lock = SETUP_LOCK.get_or_init(|| tokio::sync::Mutex::new(()));
    let _guard = lock
        .try_lock()
        .map_err(|_| "正在自动配置 Magpie 免费模型，请等待当前任务完成。".to_owned())?;

    let target_address = {
        let trimmed = address.trim();
        if trimmed.is_empty() {
            magpie::base_url(magpie::DEFAULT_PORT)
        } else {
            magpie::validate_base_url(trimmed).map_err(|err| err.to_string())?;
            trimmed.to_owned()
        }
    };

    let app_for_cli = app.clone();
    let outcome = tokio::task::spawn_blocking(move || configure_opencode_free_via_cli(&app_for_cli))
        .await
        .map_err(|err| format!("执行 Magpie 自动配置任务失败：{err}"))??;

    // 6. 确保本机 Magpie 网关已在线（已有运行实例则直接复用，由 Magpie 的文件监听热加载）。
    let mut status = inspect_magpie_status(target_address.clone(), embed.is_hosting_cli()).await?;
    if status.version.is_none() {
        emit_progress(
            &app,
            MagpieSetupProgress::new("starting_gateway", "正在启动本机 Magpie 网关…", "", Some(90)),
        );
        embed.prepare_page(&app, &state.paths.home).await?;
        status = inspect_magpie_status(target_address.clone(), embed.is_hosting_cli()).await?;
        for _ in 0..20 {
            if status.version.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            status = inspect_magpie_status(target_address.clone(), embed.is_hosting_cli()).await?;
        }
        if status.version.is_none() {
            return Err(
                "插件与免费路由组已配置完成，但 Magpie 网关尚未在目标地址响应，请点击「启动 Magpie 网关」或检查端口。"
                    .to_owned(),
            );
        }
    }

    // 7. 轮询等待运行中的网关热加载新插件宿主和路由组，直至 /v1/models 暴露 group/renpy-opencode-free。
    emit_progress(
        &app,
        MagpieSetupProgress::new(
            "syncing_models",
            "正在等待 Magpie 网关加载免费模型路由组…",
            OPENCODE_FREE_MODEL_REF,
            Some(94),
        ),
    );
    let mut models = Vec::new();
    let mut last_fetch_error = String::new();
    for attempt in 0..25 {
        match core_fetch_models(&status.base_url, magpie::CLIENT_KEY, 10).await {
            Ok(list) => {
                let found = has_model_ref(&list, OPENCODE_FREE_MODEL_REF);
                models = list;
                if found {
                    break;
                }
            }
            Err(err) => {
                last_fetch_error = err.explain();
            }
        }
        if attempt < 24 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    if !has_model_ref(&models, OPENCODE_FREE_MODEL_REF) {
        if let Some(cli) = magpie_cli()
            && let Some(diag) =
                tokio::task::spawn_blocking(move || diagnose_missing_group(&cli))
                    .await
                    .ok()
                    .flatten()
        {
            return Err(diag);
        }
        let suffix = if last_fetch_error.is_empty() {
            String::new()
        } else {
            format!("（{last_fetch_error}）")
        };
        return Err(format!(
            "插件与自动路由组已创建，但 Magpie 网关暂未返回 {OPENCODE_FREE_MODEL_REF}{suffix}。请检查网络后点击「获取可用模型」或在「Magpie 配置」中确认。"
        ));
    }

    emit_progress(
        &app,
        MagpieSetupProgress::new(
            "done",
            "OpenCode Zen 免费自动路由组已就绪",
            OPENCODE_FREE_MODEL_REF,
            Some(100),
        ),
    );

    Ok(MagpieSetupFreeResult {
        status,
        model: OPENCODE_FREE_MODEL_REF.to_owned(),
        models,
        installed_cli: outcome.installed_cli,
        installed_plugin: outcome.installed_plugin,
        signed_in: outcome.signed_in,
        group_created: outcome.group_created,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_scoped_and_unscoped_plugin_specs() {
        assert_eq!(
            normalize_plugin_name("@magpie-community/opencode-zen-free-auth@latest"),
            "@magpie-community/opencode-zen-free-auth"
        );
        assert_eq!(
            normalize_plugin_name("@magpie-community/opencode-zen-free-auth@0.1.35"),
            "@magpie-community/opencode-zen-free-auth"
        );
        assert_eq!(
            normalize_plugin_name("@magpie-community/opencode-zen-free-auth"),
            "@magpie-community/opencode-zen-free-auth"
        );
        assert_eq!(normalize_plugin_name("opencode-gemini-auth@1.0.0"), "opencode-gemini-auth");
    }

    #[test]
    fn parses_disabled_builtins_only_when_explicitly_false() {
        let json = r#"{
            "plugins": [
                {"id": "groups", "enabled": false},
                {"id": "rotation", "enabled": true},
                {"id": "usage", "enabled": false}
            ]
        }"#;
        assert_eq!(
            parse_disabled_builtins(json, &["groups", "rotation"]),
            vec!["groups".to_owned()]
        );
        assert!(parse_disabled_builtins("not json", &["groups"]).is_empty());
    }

    #[test]
    fn inspects_empty_and_populated_plugin_list_json() {
        // 未安装任何插件时，magpie plugin list --json 输出空数组 []。
        assert_eq!(
            inspect_opencode_free_plugin("[]"),
            PluginInspection::default()
        );

        let populated = r#"{
            "plugins": [
                {"spec": "@magpie-community/opencode-zen-free-auth@latest", "off": true}
            ],
            "providers": [
                {"id": "opencode-zen-free", "signedIn": true}
            ]
        }"#;
        assert_eq!(
            inspect_opencode_free_plugin(populated),
            PluginInspection {
                installed: true,
                disabled: true,
                signed_in: true,
            }
        );

        let installed_unsigned = r#"{
            "plugins": [
                {"spec": "@magpie-community/opencode-zen-free-auth"}
            ],
            "providers": [
                {"id": "opencode-zen-free", "signedIn": false}
            ]
        }"#;
        assert_eq!(
            inspect_opencode_free_plugin(installed_unsigned),
            PluginInspection {
                installed: true,
                disabled: false,
                signed_in: false,
            }
        );
    }

    #[test]
    fn classifies_network_retry_and_local_incompatibility_errors() {
        assert!(should_retry_with_china_mirror(
            "downloading Bun 1.4.2: Get https://github.com/oven-sh/bun: dial tcp: i/o timeout"
        ));
        assert!(should_retry_with_china_mirror(
            "bun add failed: connection reset by peer (registry.npmjs.org)"
        ));
        assert!(!should_retry_with_china_mirror(
            "Bun can't start on this version of Windows: it needs Windows 10 version 1809 or later (0xc0000139)"
        ));
        assert!(!should_retry_with_china_mirror(
            "Bun can't start on this computer's processor: SSE4.2 required (0xc000001d)"
        ));
    }

    #[test]
    fn parses_plugin_add_progress_hints_and_summarizes_errors() {
        assert!(
            parse_plugin_add_detail("\x1b[90mDownloading Bun 1.4.2, which plugins run on…\x1b[0m")
                .unwrap()
                .contains("Bun")
        );
        assert!(
            parse_plugin_add_detail("✓ added @magpie-community/opencode-zen-free-auth@latest")
                .unwrap()
                .contains("完成")
        );
        let out = CliOutput {
            success: false,
            exit_code: Some(1),
            stdout: "".to_owned(),
            stderr: "\x1b[31merror: network timeout\x1b[0m\n".to_owned(),
        };
        assert_eq!(summarize_cli_error(&out), "error: network timeout");
    }

    #[test]
    fn maps_winget_progress_into_setup_percent_range() {
        let half = map_winget_progress(MagpieInstallProgress {
            stage: "downloading".to_owned(),
            message: "正在下载 Magpie CLI…".to_owned(),
            detail: "6.0 MB / 12.0 MB".to_owned(),
            percent: Some(50),
        });
        assert_eq!(half.stage, "installing_cli");
        assert_eq!(half.percent, Some(22));
        assert_eq!(half.detail, "6.0 MB / 12.0 MB");
    }

    #[cfg(windows)]
    #[test]
    fn run_magpie_cli_captures_streams_pipes_stdin_and_enforces_timeout() {
        let cmd = Path::new("cmd.exe");
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_clone = Arc::clone(&seen);
        let out = run_magpie_cli(
            cmd,
            &["/V:ON", "/C", "set /p k= && echo GOT:!k! && echo ERR_LINE 1>&2"],
            &[],
            Some("public\n"),
            Duration::from_secs(5),
            Some(Arc::new(move |line| {
                if let Ok(mut guard) = seen_clone.lock() {
                    guard.push(line.to_owned());
                }
            })),
        )
        .expect("cmd echo should succeed");
        assert!(out.success);
        assert!(out.stdout.contains("GOT:public"), "stdout={}", out.stdout);
        assert!(out.stderr.contains("ERR_LINE"), "stderr={}", out.stderr);
        assert!(!seen.lock().unwrap().is_empty());

        let timed_out = run_magpie_cli(
            cmd,
            &["/C", "ping -n 6 127.0.0.1 >nul"],
            &[],
            None,
            Duration::from_millis(250),
            None,
        );
        assert!(timed_out.is_err());
        assert!(timed_out.unwrap_err().contains("超时"));
    }
}
