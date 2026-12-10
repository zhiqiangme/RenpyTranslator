use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use renpy_translator_core::magpie;
use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

const WINGET_PACKAGE: &str = "yetone.Magpie.CLI";

#[derive(Serialize)]
pub struct MagpieStatus {
    base_url: String,
    version: Option<String>,
    cli_available: bool,
    web_available: bool,
    winget_available: bool,
}

fn configured_port() -> u16 {
    let config_dir = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".config")));
    config_dir
        .and_then(|dir| fs::read(dir.join("magpie").join("settings.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|settings| settings.get("port").and_then(serde_json::Value::as_u64))
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .unwrap_or(magpie::DEFAULT_PORT)
}

fn local_app_data() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

fn winget_path() -> Option<PathBuf> {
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

fn magpie_cli() -> Option<PathBuf> {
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
    path_command(CLI_FILES)
}

fn background_command(executable: PathBuf) -> Command {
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

#[tauri::command]
pub async fn magpie_status(address: String) -> Result<MagpieStatus, String> {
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
    })
}

#[tauri::command]
pub async fn magpie_install_cli() -> Result<(), String> {
    let winget = winget_path().ok_or("未找到 WinGet，可从 Magpie 官网下载。")?;
    tokio::task::spawn_blocking(move || {
        let status = background_command(winget)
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
            .status()
            .map_err(|err| format!("启动 WinGet 失败：{err}"))?;
        if !status.success() && magpie_cli().is_none() {
            return Err(format!(
                "WinGet 安装 Magpie 失败（{status}），可重试或从官网下载。"
            ));
        }
        if magpie_cli().is_none() {
            return Err("WinGet 已结束，但未找到 Magpie CLI。可重新启动管理器后检测。".into());
        }
        Ok(())
    })
    .await
    .map_err(|err| format!("无法完成 WinGet 安装：{err}"))?
}

#[tauri::command]
pub async fn magpie_open_config(app: AppHandle) -> Result<(), String> {
    let web_was_running = magpie::web_is_running().await;
    let Some(exe) = magpie_cli() else {
        if web_was_running {
            return open_existing_page(&app);
        }
        return Err("未找到 Magpie CLI。可通过 WinGet 安装，或打开已有的 Magpie 应用。".into());
    };
    // 由官方命令打开含登录信息的页面，翻译器无需读取、保存或转发网页密钥。
    let mut child = background_command(exe)
        .arg("web")
        .spawn()
        .map_err(|err| format!("启动 Magpie 网页配置失败：{err}"))?;
    for _ in 0..20 {
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            return if status.success() {
                Ok(())
            } else if web_was_running {
                open_existing_page(&app)
            } else {
                Err("Magpie 网页启动失败。可在终端运行 magpie web 查看原因。".into())
            };
        }
        if !web_was_running && magpie::web_is_running().await {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    if web_was_running {
        return open_existing_page(&app);
    }
    Err("Magpie 网页正在启动。稍后可重新检测，或在终端运行 magpie web 查看状态。".into())
}

fn open_existing_page(app: &AppHandle) -> Result<(), String> {
    app.opener()
        .open_url(magpie::WEB_URL, None::<&str>)
        .map_err(|err| format!("打开 Magpie 配置失败：{err}"))
}
