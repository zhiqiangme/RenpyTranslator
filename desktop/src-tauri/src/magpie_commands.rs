use std::env;
use std::fs;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use renpy_translator_core::magpie;
use renpy_translator_core::process::{RunningProcess, snapshot_running_processes};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::magpie_embed::MagpieEmbed;

const WINGET_PACKAGE: &str = "yetone.Magpie.CLI";
const MAGPIE_INSTALL_PROGRESS_EVENT: &str = "magpie-install-progress";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MagpieInstallProgress {
    pub stage: String,
    pub message: String,
    pub detail: String,
    pub percent: Option<u8>,
}

impl MagpieInstallProgress {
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
pub struct MagpieStatus {
    pub base_url: String,
    pub version: Option<String>,
    pub cli_available: bool,
    pub web_available: bool,
    pub winget_available: bool,
    pub managed_by_app: bool,
}

pub(crate) fn magpie_config_dir() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".config")))
        .map(|dir| dir.join("magpie"))
}

pub(crate) fn configured_port() -> u16 {
    magpie_config_dir()
        .and_then(|dir| fs::read(dir.join("settings.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|settings| settings.get("port").and_then(serde_json::Value::as_u64))
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .unwrap_or(magpie::DEFAULT_PORT)
}

fn local_app_data() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

pub(crate) fn winget_path() -> Option<PathBuf> {
    local_app_data()
        .map(|dir| dir.join("Microsoft").join("WindowsApps").join("winget.exe"))
        .filter(|path| path.is_file())
        .or_else(|| path_command(&["winget.exe"]))
}

fn path_command(names: &[&str]) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| {
            names
                .iter()
                .map(|name| dir.join(name))
                .find(|path| path.is_file())
        })
}

fn resolve_cli_from_process_exe(exe_path: &Path) -> Option<PathBuf> {
    let file_name = exe_path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())?;
    // 排除插件运行时 Bun 进程与非 Magpie 进程（防止 gateway.json 遗留 PID 被复用后误调其他程序）。
    if file_name == "magpie-bun.exe" || !file_name.starts_with("magpie") {
        return None;
    }
    if let Some(parent) = exe_path.parent() {
        let sibling_com = parent.join("magpie.com");
        if sibling_com.is_file() {
            return Some(sibling_com);
        }
    }
    if matches!(
        file_name.as_str(),
        "magpie.com"
            | "magpie.exe"
            | "magpie-cli-windows-amd64.exe"
            | "magpie-cli-windows-arm64.exe"
    ) && exe_path.is_file()
    {
        return Some(exe_path.to_path_buf());
    }
    None
}

fn cli_from_gateway_file(config_dir: &Path, running: &[RunningProcess]) -> Option<PathBuf> {
    let bytes = fs::read(config_dir.join("gateway.json")).ok()?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let pid = u32::try_from(json.get("pid")?.as_u64()?).ok()?;
    let proc_info = running.iter().find(|proc_info| proc_info.pid == pid)?;
    resolve_cli_from_process_exe(&proc_info.exe_path)
}

pub(crate) fn magpie_cli() -> Option<PathBuf> {
    const CLI_FILES: &[&str] = &[
        "magpie-cli-windows-amd64.exe",
        "magpie-cli-windows-arm64.exe",
    ];

    // WinGet 的便携包可能刚安装，已经运行的管理器还没有收到新 PATH。
    // 从精确包目录查找，避免把同名的窗口缩放软件当作 AI 网关启动。
    if let Some(dir) = local_app_data() {
        let packages = dir.join("Microsoft").join("WinGet").join("Packages");
        if let Ok(entries) = fs::read_dir(packages) {
            let prefix = format!("{WINGET_PACKAGE}_");
            for entry in entries.flatten() {
                if !entry.file_name().to_string_lossy().starts_with(&prefix) {
                    continue;
                }
                if let Some(exe) = CLI_FILES
                    .iter()
                    .copied()
                    .chain(["magpie.exe"])
                    .map(|name| entry.path().join(name))
                    .find(|p| p.is_file())
                {
                    return Some(exe);
                }
            }
        }
        let installed = dir.join("Programs").join("magpie").join("magpie.com");
        if installed.is_file() {
            return Some(installed);
        }
    }
    if let Some(found) = path_command(CLI_FILES) {
        return Some(found);
    }
    // 兜底：若用户自行运行便携版或自定义目录的 Magpie，从 gateway.json 的 PID 反查可执行文件。
    if let Some(config_dir) = magpie_config_dir() {
        let running = snapshot_running_processes();
        if let Some(found) = cli_from_gateway_file(&config_dir, &running) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn listener_table() -> Result<String, String> {
    let system_dir = env::var_os("SystemRoot").ok_or("无法定位 Windows 系统目录。")?;
    let table = background_command(PathBuf::from(system_dir).join("System32/netstat.exe"))
        .arg("-ano")
        // background_command 默认丢弃标准输出，必须显式开启管道才能读取监听表。
        .stdout(Stdio::piped())
        .output()
        .map_err(|e| format!("无法检查网关监听进程：{e}"))?;
    if !table.status.success() {
        return Err("无法检查网关监听进程。".into());
    }
    Ok(String::from_utf8_lossy(&table.stdout).into_owned())
}

// netstat -ano 使用数字地址；监听行的对端为通配地址、端口为 0，无需解析各语言的状态名。
pub(crate) fn owns_listener(table: &str, peer: SocketAddr, owner: u32) -> bool {
    if owner == 0 {
        return false;
    }
    let mut owners = Vec::new();
    for line in table.lines() {
        let mut cols = line.split_whitespace();
        if cols.next() != Some("TCP") {
            continue;
        }
        let Some(local) = cols.next().and_then(|s| s.parse::<SocketAddr>().ok()) else {
            continue;
        };
        let Some(remote) = cols.next().and_then(|s| s.parse::<SocketAddr>().ok()) else {
            continue;
        };
        if local.port() != peer.port() || remote.port() != 0 || !remote.ip().is_unspecified() {
            continue;
        }
        let matches_peer = local.ip() == peer.ip()
            || (local.ip().is_unspecified() && (local.is_ipv6() || peer.is_ipv4()));
        if matches_peer && let Some(pid) = cols.last().and_then(|s| s.parse::<u32>().ok()) {
            owners.push((local.is_ipv4() == peer.is_ipv4(), pid));
        }
    }
    // Windows 的双栈监听可能只显示为 [::]。优先采用实际连接所用协议族的监听项。
    let same_family = owners.iter().any(|(same, _)| *same);
    !owners.is_empty()
        && owners
            .iter()
            .filter(|(same, _)| *same == same_family)
            .all(|(_, pid)| *pid == owner)
}

pub(crate) fn background_command(executable: PathBuf) -> Command {
    let mut command = Command::new(executable);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub(crate) async fn inspect_magpie_status(
    address: String,
    managed_by_app: bool,
) -> Result<MagpieStatus, String> {
    let selected = magpie::validate_base_url(&address).map_err(|err| err.to_string())?;
    let (probe, web_available) = tokio::join!(magpie::probe(&address), magpie::web_is_running());
    let mut version = probe.ok();
    let mut base_url = address;
    if version.is_none() && selected.port() == Some(magpie::DEFAULT_PORT) {
        let port = configured_port();
        if port != magpie::DEFAULT_PORT {
            let candidate = magpie::base_url(port);
            if let Ok(detected) = magpie::probe(&candidate).await {
                version = Some(detected);
                base_url = candidate;
            }
        }
    }
    Ok(MagpieStatus {
        base_url,
        version,
        cli_available: magpie_cli().is_some(),
        web_available,
        winget_available: winget_path().is_some(),
        managed_by_app,
    })
}

#[tauri::command]
pub async fn magpie_status(
    address: String,
    embed: State<'_, MagpieEmbed>,
) -> Result<MagpieStatus, String> {
    inspect_magpie_status(address, embed.is_hosting_cli()).await
}

pub(crate) fn strip_ansi_sequences(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    // 跳过 CSI 控制序列，直到终止字节（0x40..=0x7E）。
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    // 跳过 OSC 序列，直到 BEL 或 ST。
                    while let Some(next) = chars.next() {
                        if next == '\x07' || (next == '\x1b' && chars.peek() == Some(&'\\')) {
                            if next == '\x1b' {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if !ch.is_control() || ch == '\t' {
            out.push(ch);
        }
    }
    out
}

fn size_unit_multiplier(unit: &str) -> Option<(f64, &'static str)> {
    match unit.to_ascii_lowercase().as_str() {
        "b" => Some((1.0, "B")),
        "kb" | "kib" => Some((1024.0, "KB")),
        "mb" | "mib" => Some((1024.0 * 1024.0, "MB")),
        "gb" | "gib" => Some((1024.0 * 1024.0 * 1024.0, "GB")),
        _ => None,
    }
}

fn parse_compact_size(token: &str) -> Option<(f64, String)> {
    let trimmed = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.');
    let split_idx = trimmed.find(|c: char| c.is_ascii_alphabetic())?;
    let (num_str, unit_str) = trimmed.split_at(split_idx);
    let value: f64 = num_str.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let (mult, canonical_unit) = size_unit_multiplier(unit_str)?;
    Some((value * mult, format!("{num_str} {canonical_unit}")))
}

fn parse_trailing_size(segment: &str) -> Option<(f64, String)> {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    let last = *tokens.last()?;
    if let Some(parsed) = parse_compact_size(last) {
        return Some(parsed);
    }
    if tokens.len() < 2 {
        return None;
    }
    let num_str = tokens[tokens.len() - 2].trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
    let unit_str = last.trim_matches(|c: char| !c.is_ascii_alphabetic());
    let value: f64 = num_str.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let (mult, canonical_unit) = size_unit_multiplier(unit_str)?;
    Some((value * mult, format!("{num_str} {canonical_unit}")))
}

fn parse_leading_size(segment: &str) -> Option<(f64, String)> {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    let first = *tokens.first()?;
    if let Some(parsed) = parse_compact_size(first) {
        return Some(parsed);
    }
    if tokens.len() < 2 {
        return None;
    }
    let num_str = first.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
    let unit_str = tokens[1].trim_matches(|c: char| !c.is_ascii_alphabetic());
    let value: f64 = num_str.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let (mult, canonical_unit) = size_unit_multiplier(unit_str)?;
    Some((value * mult, format!("{num_str} {canonical_unit}")))
}

fn parse_size_ratio(line: &str) -> Option<(u8, String)> {
    for (idx, _) in line.match_indices('/') {
        let left = &line[..idx];
        let right = &line[idx + 1..];
        if let (Some((cur_bytes, cur_label)), Some((tot_bytes, tot_label))) =
            (parse_trailing_size(left), parse_leading_size(right))
            && tot_bytes > 0.0
            && cur_bytes <= tot_bytes * 1.05
        {
            let pct = ((cur_bytes / tot_bytes) * 100.0).round().clamp(0.0, 100.0) as u8;
            return Some((pct, format!("{cur_label} / {tot_label}")));
        }
    }
    None
}

fn parse_standalone_percent(line: &str) -> Option<u8> {
    for token in line.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != '%');
        if let Some(raw_num) = trimmed.strip_suffix('%')
            && let Ok(value) = raw_num.parse::<f64>()
            && (0.0..=100.0).contains(&value)
        {
            return Some(value.round() as u8);
        }
    }
    None
}

fn parse_winget_progress(
    raw: &str,
    current: &MagpieInstallProgress,
) -> Option<MagpieInstallProgress> {
    let stripped = strip_ansi_sequences(raw);
    let cleaned = stripped
        .trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '█' | '▓' | '▒' | '░' | '▀' | '▄' | '─' | '│' | '-' | '\\' | '|' | '/'
            )
        })
        .trim();
    if cleaned.is_empty() {
        return None;
    }

    if let Some((pct, detail)) = parse_size_ratio(cleaned) {
        return Some(MagpieInstallProgress::new(
            "downloading",
            "正在下载 Magpie CLI…",
            detail,
            Some(pct),
        ));
    }

    if let Some(pct) = parse_standalone_percent(cleaned) {
        let (stage, message) = match current.stage.as_str() {
            "extracting" => ("extracting", "正在解压 Magpie CLI…"),
            "installing" => ("installing", "正在安装 Magpie CLI…"),
            _ => ("downloading", "正在下载 Magpie CLI…"),
        };
        return Some(MagpieInstallProgress::new(stage, message, "", Some(pct)));
    }

    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("successfully installed") || cleaned.contains("已成功安装") {
        return Some(MagpieInstallProgress::new(
            "done",
            "Magpie CLI 安装完成",
            "",
            Some(100),
        ));
    }
    if lower.contains("already installed")
        || lower.contains("no available upgrade")
        || cleaned.contains("已找到已安装的现有程序包")
        || cleaned.contains("没有可用的升级")
    {
        return Some(MagpieInstallProgress::new(
            "verifying",
            "检测到已安装版本，正在确认状态…",
            "",
            Some(95),
        ));
    }
    if lower.contains("starting package install") || cleaned.contains("正在启动程序包安装") {
        return Some(MagpieInstallProgress::new(
            "installing",
            "正在安装 Magpie CLI…",
            "",
            None,
        ));
    }
    if lower.contains("extracting archive")
        || lower.contains("successfully extracted")
        || cleaned.contains("正在提取存档")
        || cleaned.contains("已成功提取")
    {
        return Some(MagpieInstallProgress::new(
            "extracting",
            "正在解压 Magpie CLI…",
            "",
            None,
        ));
    }
    if lower.contains("verified installer hash")
        || lower.contains("verifying")
        || cleaned.contains("验证安装程序哈希")
    {
        return Some(MagpieInstallProgress::new(
            "verifying",
            "正在校验安装包哈希…",
            "",
            None,
        ));
    }
    if lower.contains("downloading ") || cleaned.contains("正在下载") {
        return Some(MagpieInstallProgress::new(
            "downloading",
            "正在下载 Magpie CLI…",
            "",
            None,
        ));
    }
    if lower.starts_with("found ") || cleaned.contains("已找到") {
        return Some(MagpieInstallProgress::new(
            "found",
            "已找到 yetone.Magpie.CLI，准备下载…",
            "",
            None,
        ));
    }

    None
}

pub(crate) fn read_stream_chunks<R: Read>(mut reader: R, mut on_chunk: impl FnMut(&str)) {
    let mut buf = [0u8; 1024];
    let mut line = Vec::with_capacity(256);
    while let Ok(count) = reader.read(&mut buf) {
        if count == 0 {
            break;
        }
        for &byte in &buf[..count] {
            if byte == b'\r' || byte == b'\n' {
                if !line.is_empty() {
                    let text = String::from_utf8_lossy(&line);
                    on_chunk(&text);
                    line.clear();
                }
            } else if line.len() < 4096 {
                line.push(byte);
            }
        }
    }
    if !line.is_empty() {
        let text = String::from_utf8_lossy(&line);
        on_chunk(&text);
    }
}

fn handle_winget_chunk(
    on_progress: &(dyn Fn(MagpieInstallProgress) + Send + Sync),
    shared: &Mutex<(MagpieInstallProgress, Instant)>,
    chunk: &str,
) {
    let Ok(mut guard) = shared.lock() else {
        return;
    };
    let Some(next) = parse_winget_progress(chunk, &guard.0) else {
        return;
    };
    if next == guard.0 {
        return;
    }
    let stage_or_pct_changed =
        next.stage != guard.0.stage || next.message != guard.0.message || next.percent != guard.0.percent;
    let now = Instant::now();
    // 高频字节刷新做轻量节流，但阶段或百分比变化时立即通知前端。
    if !stage_or_pct_changed && now.duration_since(guard.1) < Duration::from_millis(80) {
        return;
    }
    guard.0 = next.clone();
    guard.1 = now;
    drop(guard);
    on_progress(next);
}

pub(crate) fn install_cli_blocking_with_callback(
    winget: PathBuf,
    on_progress: Arc<dyn Fn(MagpieInstallProgress) + Send + Sync>,
) -> Result<PathBuf, String> {
    let initial = MagpieInstallProgress::new(
        "preparing",
        "正在通过 WinGet 查找 Magpie CLI…",
        "",
        None,
    );
    on_progress(initial.clone());
    let shared = Arc::new(Mutex::new((initial, Instant::now())));

    let mut child = background_command(winget)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args([
            "install",
            "--id",
            WINGET_PACKAGE,
            "--exact",
            "--source",
            "winget",
            "--scope",
            "user",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ])
        .spawn()
        .map_err(|err| format!("启动 WinGet 失败：{err}"))?;

    let stdout_handle = child.stdout.take().map(|stdout| {
        let cb = Arc::clone(&on_progress);
        let shared_clone = Arc::clone(&shared);
        thread::spawn(move || {
            read_stream_chunks(stdout, |chunk| {
                handle_winget_chunk(cb.as_ref(), &shared_clone, chunk);
            });
        })
    });
    let stderr_handle = child.stderr.take().map(|stderr| {
        let cb = Arc::clone(&on_progress);
        let shared_clone = Arc::clone(&shared);
        thread::spawn(move || {
            read_stream_chunks(stderr, |chunk| {
                handle_winget_chunk(cb.as_ref(), &shared_clone, chunk);
            });
        })
    });

    let status = child
        .wait()
        .map_err(|err| format!("等待 WinGet 结束失败：{err}"))?;
    if let Some(handle) = stdout_handle {
        let _ = handle.join();
    }
    if let Some(handle) = stderr_handle {
        let _ = handle.join();
    }

    let installed = magpie_cli();
    if !status.success() && installed.is_none() {
        return Err(format!(
            "WinGet 安装 Magpie 失败（{status}），可重试或从官网下载。"
        ));
    }
    let Some(cli_path) = installed else {
        return Err("WinGet 已结束，但未找到 Magpie CLI。可重新启动管理器后检测。".into());
    };
    on_progress(MagpieInstallProgress::new(
        "done",
        "Magpie CLI 安装完成",
        "",
        Some(100),
    ));
    Ok(cli_path)
}

#[tauri::command]
pub async fn magpie_install_cli(app: AppHandle) -> Result<(), String> {
    let winget = winget_path().ok_or("未找到 WinGet，可从 Magpie 官网下载。")?;
    tokio::task::spawn_blocking(move || {
        let on_progress: Arc<dyn Fn(MagpieInstallProgress) + Send + Sync> = Arc::new(move |p| {
            let _ = app.emit(MAGPIE_INSTALL_PROGRESS_EVENT, p);
        });
        install_cli_blocking_with_callback(winget, on_progress).map(|_| ())
    })
    .await
    .map_err(|err| format!("无法完成 WinGet 安装：{err}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn background_listener_table_includes_our_loopback_socket() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = socket.local_addr().unwrap();
        let table = listener_table().unwrap();
        assert!(owns_listener(&table, peer, std::process::id()));
        assert!(!owns_listener(&table, peer, 1));
    }

    #[test]
    fn parses_winget_download_size_and_ansi_bar() {
        let cur = MagpieInstallProgress::new("preparing", "init", "", None);
        let parsed = parse_winget_progress(
            "\x1b[2K  ██████████░░░░░░░░░░  6.20 MB / 12.4 MB\x1b[0m",
            &cur,
        )
        .expect("should parse size progress");
        assert_eq!(parsed.stage, "downloading");
        assert_eq!(parsed.percent, Some(50));
        assert_eq!(parsed.detail, "6.20 MB / 12.4 MB");

        let mixed = parse_winget_progress("  512 KB / 1.0 MB", &cur)
            .expect("should parse mixed units");
        assert_eq!(mixed.percent, Some(50));
        assert_eq!(mixed.detail, "512 KB / 1.0 MB");
    }

    #[test]
    fn ignores_urls_and_spinner_frames() {
        let cur = MagpieInstallProgress::new("preparing", "init", "", None);
        assert_eq!(parse_winget_progress("   -   ", &cur), None);
        assert_eq!(parse_winget_progress("   \\   ", &cur), None);
        assert_eq!(
            parse_winget_progress(
                "https://github.com/yetone/magpie/releases/download/v0.1.0/magpie.exe",
                &cur
            ),
            None
        );
    }

    #[test]
    fn parses_english_and_chinese_winget_stages() {
        let cur = MagpieInstallProgress::new("preparing", "init", "", None);

        let found = parse_winget_progress("已找到 Magpie CLI [yetone.Magpie.CLI]", &cur).unwrap();
        assert_eq!(found.stage, "found");

        let dl = parse_winget_progress("正在下载 https://example.com/magpie.zip", &found).unwrap();
        assert_eq!(dl.stage, "downloading");
        assert_eq!(dl.percent, None);

        let pct = parse_winget_progress("  42%  ", &dl).unwrap();
        assert_eq!(pct.stage, "downloading");
        assert_eq!(pct.percent, Some(42));

        let verify = parse_winget_progress("Successfully verified installer hash", &pct).unwrap();
        assert_eq!(verify.stage, "verifying");

        let extract = parse_winget_progress("正在提取存档...", &verify).unwrap();
        assert_eq!(extract.stage, "extracting");

        let install = parse_winget_progress("Starting package install...", &extract).unwrap();
        assert_eq!(install.stage, "installing");

        let done = parse_winget_progress("已成功安装", &install).unwrap();
        assert_eq!(done.stage, "done");
        assert_eq!(done.percent, Some(100));
    }

    #[test]
    fn resolves_cli_from_gateway_pid_and_prefers_sibling_com() {
        let dir = env::temp_dir().join(format!(
            "renpy_magpie_gw_cli_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let desktop_dir = dir.join("desktop");
        let portable_dir = dir.join("portable");
        let config_dir = dir.join("config");
        fs::create_dir_all(&desktop_dir).unwrap();
        fs::create_dir_all(&portable_dir).unwrap();
        fs::create_dir_all(&config_dir).unwrap();

        let desktop_exe = desktop_dir.join("magpie.exe");
        let desktop_com = desktop_dir.join("magpie.com");
        let desktop_bun = desktop_dir.join("magpie-bun.exe");
        let portable_cli = portable_dir.join("magpie-cli-windows-amd64.exe");
        let other_exe = portable_dir.join("notepad.exe");
        for path in [
            &desktop_exe,
            &desktop_com,
            &desktop_bun,
            &portable_cli,
            &other_exe,
        ] {
            fs::write(path, b"").unwrap();
        }

        // 桌面版 magpie.exe 同目录存在 magpie.com 时，优先调用控制台入口 magpie.com。
        assert_eq!(resolve_cli_from_process_exe(&desktop_exe), Some(desktop_com.clone()));
        assert_eq!(resolve_cli_from_process_exe(&desktop_bun), None);
        assert_eq!(resolve_cli_from_process_exe(&portable_cli), Some(portable_cli.clone()));
        assert_eq!(resolve_cli_from_process_exe(&other_exe), None);

        fs::write(config_dir.join("gateway.json"), r#"{"pid": 4242}"#).unwrap();
        let running = vec![RunningProcess {
            pid: 4242,
            parent_pid: 1,
            exe_path: desktop_exe,
        }];
        assert_eq!(cli_from_gateway_file(&config_dir, &running), Some(desktop_com));

        let _ = fs::remove_dir_all(&dir);
    }
}
