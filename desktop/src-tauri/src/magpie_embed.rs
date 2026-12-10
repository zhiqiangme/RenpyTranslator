use std::env;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use renpy_translator_core::fs_guard::{read_json_object, write_json_object};
use renpy_translator_core::local_model::job_object::{
    is_pid_alive_with_time, process_creation_time,
};
use renpy_translator_core::process::{find_running_magpie_cli_processes, terminate_process_tree};
use renpy_translator_core::{magpie, secret};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri::webview::{NewWindowResponse, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Rect, State, Url, WebviewUrl};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

use crate::commands::AppState;
use crate::magpie_commands::{background_command, magpie_cli};

const LABEL: &str = "magpie-config";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MagpieExitAction {
    None,
    AutoStop,
    PromptOrphan,
}

#[derive(Clone, Debug)]
struct OwnedMagpieProcess {
    pid: u32,
    creation_time: Option<u64>,
}

#[derive(Default)]
struct MagpieLifecycle {
    /// 本次运行由翻译器拉起的 Magpie CLI 进程；正常退出时自动关闭。
    owned: Option<OwnedMagpieProcess>,
    /// 上次非正常退出（强杀/崩溃）且本次启动时检测到无界面版 Magpie CLI 在线；
    /// 无法确定是否为上次遗漏，退出时弹窗询问用户。
    ambiguous_orphan: bool,
    /// 启动时读取到的上次记录的 PID，用于在强退遗漏场景中精准匹配。
    previous_tracked_pid: Option<(u32, Option<u64>)>,
}

#[derive(Default)]
pub struct MagpieEmbed {
    url: AsyncMutex<Option<Url>>,
    lifecycle: StdMutex<MagpieLifecycle>,
}

#[derive(Deserialize)]
pub struct WebBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl WebBounds {
    fn position(&self) -> LogicalPosition<f64> {
        LogicalPosition::new(self.x, self.y)
    }

    fn size(&self) -> LogicalSize<f64> {
        LogicalSize::new(self.width.max(1.0), self.height.max(1.0))
    }
}

fn local_app_data() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

fn session_file_path(home: &Path) -> PathBuf {
    home.join("magpie-web.json")
}

fn local_url(port: u16, key: Option<&str>) -> Result<Url, String> {
    let mut url = Url::parse(&format!("http://127.0.0.1:{port}/"))
        .map_err(|_| "Magpie 网页地址无效。".to_string())?;
    if let Some(key) = key {
        url.query_pairs_mut().append_pair("k", key);
    }
    Ok(url)
}

fn read_session_url_creds(path: &Path) -> Option<(u16, String)> {
    let json = read_json_object(path).ok()?;
    let port = u16::try_from(json.get("port")?.as_u64()?).ok()?;
    let encrypted = json.get("key")?.as_str()?;
    Some((port, secret::unprotect(encrypted).ok()?))
}

fn read_tracked_pid(json: &Map<String, Value>) -> Option<(u32, Option<u64>)> {
    let pid = u32::try_from(json.get("pid")?.as_u64()?).ok()?;
    let creation_time = json.get("creation_time").and_then(Value::as_u64);
    Some((pid, creation_time))
}

fn write_clean_exit_marker(home: &Path, clean_exit: bool, clear_session: bool) {
    let path = session_file_path(home);
    let _ = fs::create_dir_all(home);
    let mut state = if clear_session {
        Map::new()
    } else {
        read_json_object(&path).unwrap_or_default()
    };
    state.insert("app_clean_exit".into(), Value::Bool(clean_exit));
    let _ = write_json_object(&path, &state);
}

impl MagpieEmbed {
    /// 启动时检查上次退出状态与本机 Magpie CLI 状态：
    /// - 上次正常退出：启动时已在线的 Magpie Desktop / CLI 均视为用户自行运行，退出时不停止也不弹窗。
    /// - 上次强制关闭且启动时发现无界面版 Magpie CLI 在线：标记为不确定遗留进程，退出时弹窗询问。
    pub fn init_on_startup(&self, home: &Path) {
        let path = session_file_path(home);
        let existing = read_json_object(&path).ok();
        let prev_clean_exit = match existing.as_ref() {
            Some(map) => map
                .get("app_clean_exit")
                .and_then(Value::as_bool)
                // 兼容旧版本已写入 port/key 但尚无 app_clean_exit 字段的遗留会话。
                .unwrap_or_else(|| !(map.contains_key("port") && map.contains_key("key"))),
            None => true,
        };
        let prev_tracked_pid = existing.as_ref().and_then(read_tracked_pid);
        let lad = local_app_data();
        let headless_running =
            !find_running_magpie_cli_processes(lad.as_deref(), prev_tracked_pid).is_empty();

        if let Ok(mut lc) = self.lifecycle.lock() {
            lc.owned = None;
            lc.previous_tracked_pid = prev_tracked_pid;
            lc.ambiguous_orphan = !prev_clean_exit && headless_running;
        }
        write_clean_exit_marker(home, false, false);
    }

    pub fn exit_action(&self) -> MagpieExitAction {
        let (owned, ambiguous, prev_tracked) = match self.lifecycle.lock() {
            Ok(lc) => (lc.owned.clone(), lc.ambiguous_orphan, lc.previous_tracked_pid),
            Err(_) => return MagpieExitAction::None,
        };
        if let Some(proc_info) = owned
            && is_pid_alive_with_time(proc_info.pid, proc_info.creation_time)
        {
            return MagpieExitAction::AutoStop;
        }
        if ambiguous {
            let lad = local_app_data();
            if !find_running_magpie_cli_processes(lad.as_deref(), prev_tracked).is_empty() {
                return MagpieExitAction::PromptOrphan;
            }
        }
        MagpieExitAction::None
    }

    /// 退出翻译器时按归属策略清理 Magpie CLI 并写入正常退出标记：
    /// - 本次由翻译器自行拉起的 CLI 自动终止；
    /// - 强制关闭遗留的 CLI 仅在用户选择“是”（`stop_orphan_cli == Some(true)`）时终止；
    /// - 启动前已运行的 Magpie Desktop 或用户自启 CLI 永不终止。
    pub fn shutdown_on_exit(&self, home: &Path, stop_orphan_cli: Option<bool>) {
        let (owned, prev_tracked) = match self.lifecycle.lock() {
            Ok(mut lc) => {
                lc.ambiguous_orphan = false;
                (lc.owned.take(), lc.previous_tracked_pid.take())
            }
            Err(_) => (None, None),
        };

        if let Some(proc_info) = owned {
            if stop_orphan_cli != Some(false) {
                terminate_process_tree(proc_info.pid, proc_info.creation_time);
            }
            write_clean_exit_marker(home, true, true);
            return;
        }

        if stop_orphan_cli == Some(true) {
            let lad = local_app_data();
            for (pid, creation_time) in
                find_running_magpie_cli_processes(lad.as_deref(), prev_tracked)
            {
                terminate_process_tree(pid, creation_time);
            }
            write_clean_exit_marker(home, true, true);
            return;
        }

        write_clean_exit_marker(home, true, false);
    }

    async fn start_page(&self, home: &Path) -> Result<Url, String> {
        let session = session_file_path(home);
        // 复用仍在响应的有效回环会话（可能是上次遗留或外部保留的实例）。
        if let Some((port, key)) = read_session_url_creds(&session)
            && magpie::web_key_accepted(port, &key).await
        {
            return local_url(port, Some(&key));
        }
        // 若桌面版或外部 Magpie 已在默认 3430 端口开放网页，直接复用，不再重复拉起 CLI。
        if magpie::web_is_running().await {
            return local_url(3430, None);
        }
        let Some(exe) = magpie_cli() else {
            return Err("请先安装 Magpie CLI，或在 Magpie 应用中启用浏览器访问。".into());
        };

        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|err| err.to_string())?;
        let port = listener.local_addr().map_err(|err| err.to_string())?.port();
        let key = Uuid::new_v4().simple().to_string();
        let encrypted = secret::protect(&key).map_err(|err| err.to_string())?;
        drop(listener);

        let mut child = background_command(exe)
            .args(["web", "--no-open", "--addr", &format!("127.0.0.1:{port}")])
            .env("MAGPIE_WEB_KEY", &key)
            .env_remove("MAGPIE_WEB_SIGN_IN")
            .spawn()
            .map_err(|err| format!("启动 Magpie 网页失败：{err}"))?;
        let pid = child.id();
        let creation_time = process_creation_time(pid);

        let mut state = Map::from_iter([
            ("port".into(), Value::from(port)),
            ("key".into(), encrypted.into()),
            ("pid".into(), Value::from(pid)),
            ("app_clean_exit".into(), Value::Bool(false)),
        ]);
        if let Some(ct) = creation_time {
            state.insert("creation_time".into(), Value::from(ct));
        }
        write_json_object(&session, &state).map_err(|err| err.to_string())?;

        for _ in 0..25 {
            if magpie::web_key_accepted(port, &key).await {
                if let Ok(mut lc) = self.lifecycle.lock() {
                    lc.owned = Some(OwnedMagpieProcess { pid, creation_time });
                    lc.ambiguous_orphan = false;
                }
                return local_url(port, Some(&key));
            }
            if child.try_wait().map_err(|err| err.to_string())?.is_some() {
                if magpie::web_is_running().await {
                    return local_url(3430, None);
                }
                return Err("Magpie 网页启动失败。可从终端运行 magpie web 查看原因。".into());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        // 启动超时时清理未就绪的子进程，避免后台残留。
        terminate_process_tree(pid, creation_time);
        Err("Magpie 网页尚未就绪，请稍后重试。".into())
    }
}

#[tauri::command]
pub fn magpie_exit_action(embed: State<'_, MagpieEmbed>) -> MagpieExitAction {
    embed.exit_action()
}

#[tauri::command]
pub async fn magpie_prepare_embed(
    app: AppHandle,
    state: State<'_, AppState>,
    embed: State<'_, MagpieEmbed>,
) -> Result<(), String> {
    let mut session = embed.url.lock().await;
    let url = embed.start_page(&state.paths.home).await?;
    if session.as_ref() != Some(&url) {
        if let Some(view) = app.get_webview(LABEL) {
            view.close().map_err(|err| err.to_string())?;
        }
        *session = Some(url);
    }
    Ok(())
}

#[tauri::command]
pub async fn magpie_show_embed(
    app: AppHandle,
    state: State<'_, AppState>,
    embed: State<'_, MagpieEmbed>,
    bounds: WebBounds,
) -> Result<(), String> {
    if let Some(view) = app.get_webview(LABEL) {
        view.set_bounds(Rect {
            position: bounds.position().into(),
            size: bounds.size().into(),
        })
        .map_err(|err| err.to_string())?;
        return view.show().map_err(|err| err.to_string());
    }
    let initial_url = embed
        .url
        .lock()
        .await
        .clone()
        .ok_or("Magpie 网页尚未就绪。")?;
    let origin = initial_url.origin();
    let open_from_page = app.clone();
    let open_popup = app.clone();
    let builder = WebviewBuilder::new(LABEL, WebviewUrl::External(initial_url))
        .data_directory(state.paths.home.join("magpie-webview"))
        .on_navigation(move |url| {
            if url.origin() == origin {
                return true;
            }
            open_https(&open_from_page, url);
            false
        })
        .on_new_window(move |url, _| {
            open_https(&open_popup, &url);
            NewWindowResponse::Deny
        });
    let window = app.get_window("main").ok_or("找不到翻译器窗口。")?;
    window
        .add_child(builder, bounds.position(), bounds.size())
        .map_err(|err| format!("无法嵌入 Magpie：{err}"))?;
    Ok(())
}

#[tauri::command]
pub fn magpie_hide_embed(app: AppHandle) -> Result<(), String> {
    if let Some(view) = app.get_webview(LABEL) {
        view.hide().map_err(|err| err.to_string())?;
    }
    Ok(())
}

fn open_https(app: &AppHandle, url: &Url) {
    if url.scheme() == "https" && url.username().is_empty() && url.password().is_none() {
        let _ = app.opener().open_url(url.as_str(), None::<&str>);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_exit_does_not_flag_ambiguous_orphan() {
        let dir = env::temp_dir().join(format!("magpie_embed_test_{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        write_clean_exit_marker(&dir, true, true);

        let embed = MagpieEmbed::default();
        embed.init_on_startup(&dir);
        assert_eq!(embed.exit_action(), MagpieExitAction::None);

        // 启动后应立即将 app_clean_exit 写为 false，方便检测强退。
        let saved = read_json_object(&session_file_path(&dir)).unwrap();
        assert_eq!(saved.get("app_clean_exit").and_then(Value::as_bool), Some(false));

        // 正常退出后恢复为 true。
        embed.shutdown_on_exit(&dir, None);
        let after_exit = read_json_object(&session_file_path(&dir)).unwrap();
        assert_eq!(
            after_exit.get("app_clean_exit").and_then(Value::as_bool),
            Some(true)
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
