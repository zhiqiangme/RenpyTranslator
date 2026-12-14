use std::env;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Mutex as StdMutex;
use std::thread;
use std::time::Duration;

use renpy_translator_core::fs_guard::{read_json_object, write_json_object};
use renpy_translator_core::local_model::job_object::{
    is_pid_alive_with_time, process_creation_time,
};
use renpy_translator_core::process::{
    RunningProcess, is_magpie_desktop_exe, magpie_gateway_shared_with_desktop,
    snapshot_running_processes, terminate_process_tree, tracked_magpie_cli,
};
use renpy_translator_core::magpie::DESKTOP_WEB_PORT;
use renpy_translator_core::{magpie, secret};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri::webview::{NewWindowResponse, WebviewBuilder};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, State, Url, WebviewUrl,
};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

use crate::commands::AppState;
use crate::magpie_commands::{
    MagpieStatus, background_command, inspect_magpie_status, listener_table, magpie_cli,
    magpie_config_dir, owns_listener,
};
use crate::tray;

const LABEL: &str = "magpie-config";
const MAGPIE_HOST_EVENT: &str = "magpie-status-changed";

#[derive(Clone, Copy, Debug, Serialize)]
pub struct MagpieHostEvent {
    pub hosted: bool,
}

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

impl OwnedMagpieProcess {
    fn shared_with_desktop(&self) -> bool {
        magpie_gateway_shared_with_desktop(
            &snapshot_running_processes(),
            self.pid,
            local_app_data().as_deref(),
        )
    }
}

#[derive(Default)]
struct MagpieLifecycle {
    /// 本次运行由翻译器拉起的 Magpie CLI 进程，停止前需检查桌面客户端是否也在使用。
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

// 网页清单可以被其他服务模仿。只向当前配置目录对应的桌面进程提供浏览器密钥。
fn desktop_web_key(
    dir: &Path,
    app_data: &Path,
    running: &[RunningProcess],
    table: &str,
    port: u16,
) -> Option<String> {
    let gateway = read_json_object(&dir.join("gateway.json")).ok()?;
    let pid = u32::try_from(gateway.get("pid")?.as_u64()?).ok()?;
    let peer = ([127, 0, 0, 1], port).into();
    if !running
        .iter()
        .any(|p| p.pid == pid && is_magpie_desktop_exe(&p.exe_path, Some(app_data)))
        || !owns_listener(table, peer, pid)
    {
        return None;
    }
    let page = read_json_object(&dir.join("web-page.json")).ok()?;
    let key = page.get("key")?.as_str()?;
    // Magpie 浏览器密钥沿用 MAGPIE_WEB_KEY 的最短长度和 URL 安全字符集。
    if page.get("mode")?.as_str()? != "local"
        || key.len() < 16
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    {
        return None;
    }
    Some(key.to_owned())
}

async fn current_desktop_key() -> Option<String> {
    tokio::task::spawn_blocking(|| {
        desktop_web_key(
            &magpie_config_dir()?,
            &local_app_data()?,
            &snapshot_running_processes(),
            &listener_table().ok()?,
            DESKTOP_WEB_PORT,
        )
    })
    .await
    .ok()?
}

async fn external_url(
    port: u16,
    read_key: impl AsyncFn() -> Option<String>,
) -> Result<Url, String> {
    if let Some(key) = read_key().await {
        if magpie::web_key_accepted(port, &key).await {
            return local_url(port, Some(&key));
        }
        // 桌面版重启或重置密钥时配置可能刚更新，只重试一次不同的密钥。
        if let Some(next) = read_key().await
            && next != key
            && magpie::web_key_accepted(port, &next).await
        {
            return local_url(port, Some(&next));
        }
    }
    local_url(port, None)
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
    if clean_exit {
        // 保留可复用的加密网页凭据，但后续即使翻译器崩溃也不能重新认领已交给客户端的网关。
        state.remove("pid");
        state.remove("creation_time");
    }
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
        let prev_tracked_pid = existing.as_ref().filter(|_| !prev_clean_exit).and_then(read_tracked_pid);
        let lad = local_app_data();
        let headless_running =
            tracked_magpie_cli(lad.as_deref(), prev_tracked_pid).is_some();

        if let Ok(mut lc) = self.lifecycle.lock() {
            lc.owned = None;
            lc.previous_tracked_pid = prev_tracked_pid;
            lc.ambiguous_orphan = !prev_clean_exit && headless_running;
        }
        write_clean_exit_marker(home, false, false);
    }

    /// 判断当前是否仍有由管理器托管并存活的 Magpie CLI 进程；若进程已外部退出则顺手清理状态。
    pub fn is_hosting_cli(&self) -> bool {
        let Ok(mut lc) = self.lifecycle.lock() else {
            return false;
        };
        let alive = lc
            .owned
            .as_ref()
            .is_some_and(|p| is_pid_alive_with_time(p.pid, p.creation_time));
        if !alive {
            lc.owned = None;
        }
        alive
    }

    pub fn exit_action(&self) -> MagpieExitAction {
        let (owned, ambiguous, prev_tracked) = match self.lifecycle.lock() {
            Ok(mut lc) => {
                if let Some(ref proc_info) = lc.owned
                    && !is_pid_alive_with_time(proc_info.pid, proc_info.creation_time)
                {
                    lc.owned = None;
                }
                (lc.owned.clone(), lc.ambiguous_orphan, lc.previous_tracked_pid)
            }
            Err(_) => return MagpieExitAction::None,
        };
        if let Some(proc_info) = owned
            && is_pid_alive_with_time(proc_info.pid, proc_info.creation_time)
        {
            return MagpieExitAction::AutoStop;
        }
        if ambiguous {
            let lad = local_app_data();
            if tracked_magpie_cli(lad.as_deref(), prev_tracked).is_some() {
                return MagpieExitAction::PromptOrphan;
            }
        }
        MagpieExitAction::None
    }

    /// 退出翻译器时按归属策略清理 Magpie CLI 并写入正常退出标记：
    /// - 本次由翻译器自行拉起的 CLI 自动终止，已与桌面客户端共用的网关除外；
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
            // 用户可能在退出预检或确认弹窗之后才打开客户端，必须在实际停止前重新检查。
            let stop = stop_orphan_cli != Some(false) && !proc_info.shared_with_desktop();
            if stop {
                terminate_process_tree(proc_info.pid, proc_info.creation_time);
            }
            write_clean_exit_marker(home, true, stop);
            return;
        }

        if stop_orphan_cli == Some(true) {
            let lad = local_app_data();
            if let Some((pid, created)) = tracked_magpie_cli(lad.as_deref(), prev_tracked) {
                terminate_process_tree(pid, Some(created));
                write_clean_exit_marker(home, true, true);
                return;
            }
        }

        write_clean_exit_marker(home, true, false);
    }

    /// 仅在被托管的 Magpie CLI 异常或外部退出时回收状态、更新托盘并通知前端。
    fn handle_owned_exited(
        &self,
        app: &AppHandle,
        home: &Path,
        pid: u32,
        creation_time: Option<u64>,
    ) {
        let cleared = match self.lifecycle.lock() {
            Ok(mut lc) => {
                let matches = lc
                    .owned
                    .as_ref()
                    .is_some_and(|p| p.pid == pid && p.creation_time == creation_time);
                if matches {
                    lc.owned = None;
                }
                matches
            }
            Err(_) => false,
        };
        if !cleared {
            return;
        }

        // 管理器仍在运行，清空已失效的会话凭据但保持 app_clean_exit=false 以便继续检测异常强退。
        write_clean_exit_marker(home, false, true);
        let app_for_url = app.clone();
        tauri::async_runtime::spawn(async move {
            let embed = app_for_url.state::<MagpieEmbed>();
            let mut session = embed.url.lock().await;
            if !embed.is_hosting_cli() {
                if let Some(view) = app_for_url.get_webview(LABEL) {
                    let _ = view.close();
                }
                *session = None;
            }
        });
        tray::sync_tray(app);
        let _ = app.emit(MAGPIE_HOST_EVENT, MagpieHostEvent { hosted: false });
    }

    fn spawn_exit_watcher(
        mut child: Child,
        app: AppHandle,
        home: PathBuf,
        pid: u32,
        creation_time: Option<u64>,
    ) {
        let _ = thread::Builder::new()
            .name("magpie-cli-watch".to_string())
            .spawn(move || {
                let _ = child.wait();
                let embed = app.state::<MagpieEmbed>();
                embed.handle_owned_exited(&app, &home, pid, creation_time);
            });
    }

    async fn start_page(&self, app: &AppHandle, home: &Path) -> Result<Url, String> {
        let session = session_file_path(home);
        // 复用仍在响应的有效回环会话（同次运行已拉起，或上次崩溃遗留且通过本机 DPAPI 密钥校验的实例）。
        if let Some((port, key)) = read_session_url_creds(&session)
            && magpie::web_key_accepted(port, &key).await
        {
            if let Ok(mut lc) = self.lifecycle.lock()
                && lc.owned.is_none()
                && let Some((pid, Some(created))) = lc.previous_tracked_pid
                && is_pid_alive_with_time(pid, Some(created))
            {
                lc.owned = Some(OwnedMagpieProcess {
                    pid,
                    creation_time: Some(created),
                });
                lc.ambiguous_orphan = false;
            }
            return local_url(port, Some(&key));
        }
        // 若桌面版或外部 Magpie 已在默认 3430 端口开放网页，直接复用，不再重复拉起 CLI。
        if magpie::web_is_running().await {
            return external_url(DESKTOP_WEB_PORT, current_desktop_key).await;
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
        if let Err(err) = write_json_object(&session, &state) {
            terminate_process_tree(pid, creation_time);
            return Err(err.to_string());
        }

        for _ in 0..25 {
            if magpie::web_key_accepted(port, &key).await {
                if let Ok(mut lc) = self.lifecycle.lock() {
                    lc.owned = Some(OwnedMagpieProcess { pid, creation_time });
                    lc.ambiguous_orphan = false;
                }
                Self::spawn_exit_watcher(child, app.clone(), home.to_path_buf(), pid, creation_time);
                return local_url(port, Some(&key));
            }
            if child.try_wait().map_err(|err| err.to_string())?.is_some() {
                if magpie::web_is_running().await {
                    return external_url(DESKTOP_WEB_PORT, current_desktop_key).await;
                }
                return Err("Magpie 网页启动失败。可从终端运行 magpie web 查看原因。".into());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        // 启动超时时清理未就绪的子进程，避免后台残留。
        terminate_process_tree(pid, creation_time);
        Err("Magpie 网页尚未就绪，请稍后重试。".into())
    }

    /// 确保 Magpie Web/网关会话已就绪，并同步系统托盘与前端托管状态。
    pub async fn prepare_page(&self, app: &AppHandle, home: &Path) -> Result<(), String> {
        let mut session = self.url.lock().await;
        let url = self.start_page(app, home).await?;
        if session.as_ref() != Some(&url) {
            if let Some(view) = app.get_webview(LABEL) {
                view.close().map_err(|err| err.to_string())?;
            }
            *session = Some(url);
        }
        drop(session);
        let hosted = self.is_hosting_cli();
        tray::sync_tray(app);
        let _ = app.emit(MAGPIE_HOST_EVENT, MagpieHostEvent { hosted });
        Ok(())
    }

    /// 停止仅由管理器托管拉起的 Magpie CLI，绝不终止 Magpie 桌面版或外部自启实例。
    pub async fn stop_owned(&self, app: &AppHandle, home: &Path) -> Result<bool, String> {
        let mut session = self.url.lock().await;
        // 停止失败时保留会话和托管状态，允许再次尝试。退出监听器可能先一步清理。
        let owned = self.lifecycle.lock().map_err(|_| "托管状态不可用。")?.owned.clone();
        let Some(proc_info) = owned else {
            return Ok(false);
        };
        let pid = proc_info.pid;
        let creation_time = proc_info.creation_time;
        tokio::task::spawn_blocking(move || {
            if proc_info.shared_with_desktop() {
                return Err("Magpie 桌面客户端正在运行，已保留共用网关。请先退出客户端。".into());
            }
            terminate_process_tree(pid, creation_time);
            if is_pid_alive_with_time(pid, creation_time) {
                Err("停止 Magpie CLI 失败，进程仍在运行，请稍后重试。".to_string())
            } else {
                Ok(())
            }
        }).await.map_err(|err| err.to_string())??;
        self.lifecycle.lock().map_err(|_| "托管状态不可用。")?.owned = None;
        if let Some(view) = app.get_webview(LABEL) {
            let _ = view.close();
        }
        *session = None;
        write_clean_exit_marker(home, false, true);
        drop(session);
        tray::sync_tray(app);
        let _ = app.emit(MAGPIE_HOST_EVENT, MagpieHostEvent { hosted: false });
        Ok(true)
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
    embed.prepare_page(&app, &state.paths.home).await
}

#[tauri::command]
pub async fn magpie_start_gateway(
    app: AppHandle,
    state: State<'_, AppState>,
    embed: State<'_, MagpieEmbed>,
    address: String,
) -> Result<MagpieStatus, String> {
    let initial = inspect_magpie_status(address.clone(), embed.is_hosting_cli()).await?;
    if initial.version.is_some() {
        return Ok(initial);
    }
    embed.prepare_page(&app, &state.paths.home).await?;
    let mut latest = inspect_magpie_status(address.clone(), embed.is_hosting_cli()).await?;
    for _ in 0..15 {
        if latest.version.is_some() {
            return Ok(latest);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        latest = inspect_magpie_status(address.clone(), embed.is_hosting_cli()).await?;
    }
    Ok(latest)
}

#[tauri::command]
pub async fn magpie_stop_gateway(
    app: AppHandle,
    state: State<'_, AppState>,
    embed: State<'_, MagpieEmbed>,
) -> Result<bool, String> {
    embed.stop_owned(&app, &state.paths.home).await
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
    let mut initial_url = embed
        .url
        .lock()
        .await
        .clone()
        .ok_or("Magpie 网页尚未就绪。")?;
    // prepare 和真正创建 WebView 之间可能隔很久，不能向接管端口的新进程发送缓存的密钥。
    if initial_url.port() == Some(DESKTOP_WEB_PORT) && initial_url.query().is_some() {
        let key = current_desktop_key().await;
        if initial_url != local_url(DESKTOP_WEB_PORT, key.as_deref())? {
            initial_url = local_url(DESKTOP_WEB_PORT, None)?;
        }
    }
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
        .map_err(|_| "无法嵌入 Magpie 网页。".to_owned())?;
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
    fn desktop_key_requires_the_profile_desktop_process_on_the_web_port() {
        let dir = env::temp_dir().join(format!("magpie_web_test_{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("gateway.json"), r#"{"pid":41}"#).unwrap();
        let page = dir.join("web-page.json");
        let desktop = RunningProcess {
            pid: 41,
            parent_pid: 0,
            exe_path: dir.join("Programs/magpie/magpie.exe"),
        };
        let listener = "TCP 127.0.0.1:3430 0.0.0.0:0 LISTENING 41";
        let read = |process, table| {
            desktop_web_key(
                &dir,
                &dir,
                std::slice::from_ref(process),
                table,
                DESKTOP_WEB_PORT,
            )
        };
        assert!(read(&desktop, listener).is_none());
        fs::write(&page, r#"{"mode":"local","key":"test-browser-key"}"#).unwrap();
        assert_eq!(
            read(&desktop, listener).as_deref(),
            Some("test-browser-key")
        );
        assert!(read(&desktop, "TCP 127.0.0.1:3430 0.0.0.0:0 LISTENING 42").is_none());
        let other = RunningProcess {
            exe_path: dir.join("Other/magpie.exe"),
            ..desktop.clone()
        };
        assert!(read(&other, listener).is_none());
        fs::write(&page, r#"{"mode":"off","key":"test-browser-key"}"#).unwrap();
        assert!(read(&desktop, listener).is_none());
        fs::write(&page, r#"{"mode":"local","key":"bad"}"#).unwrap();
        assert!(read(&desktop, listener).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn external_page_retries_rotated_key_and_falls_back_without_credentials() {
        use std::cell::Cell;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut lines = BufReader::new(&mut stream).lines();
                let request = lines.next_line().await.unwrap().unwrap();
                while lines
                    .next_line()
                    .await
                    .unwrap()
                    .is_some_and(|s| !s.is_empty())
                {}
                let response = match request.as_str() {
                    "GET /manifest.json HTTP/1.1" => {
                        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"name\":\"magpie\"}"
                    }
                    "GET /?k=new-browser-key1 HTTP/1.1" => {
                        "HTTP/1.1 303 See Other\r\nSet-Cookie: session=test\r\nLocation: /\r\nConnection: close\r\n\r\n"
                    }
                    _ => "HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n",
                };
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let key = Cell::new("old-browser-key1");
        let url = external_url(port, async || Some(key.replace("new-browser-key1").into()))
            .await
            .unwrap();
        assert_eq!(url.query(), Some("k=new-browser-key1"));
        let denied = external_url(port, async || Some("old-browser-key1".into()))
            .await
            .unwrap();
        assert_eq!(denied, local_url(port, None).unwrap());
        assert_eq!(external_url(port, async || None).await.unwrap(), denied);
        server.abort();
    }

    #[cfg(windows)]
    #[test]
    fn desktop_opened_after_gateway_survives_translator_exit() {
        // 用等待管道输入的本机程序模拟两个独立进程，不触碰用户正在使用的 Magpie。
        let dir = env::temp_dir().join(format!("magpie_embed_test_{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        let start = |name: &str| {
            let exe = dir.join(name);
            let more = PathBuf::from(env::var_os("SystemRoot").unwrap()).join("System32/more.com");
            fs::copy(more, &exe).unwrap();
            background_command(exe)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        };
        let embed = MagpieEmbed::default();
        let mut gateway = start("magpie.com");
        let pid = gateway.id();
        let creation_time = process_creation_time(pid).unwrap();
        embed.lifecycle.lock().unwrap().owned = Some(OwnedMagpieProcess {
            pid,
            creation_time: Some(creation_time),
        });
        let session = Map::from_iter([
            ("pid".into(), Value::from(pid)),
            ("creation_time".into(), Value::from(creation_time)),
            ("port".into(), Value::from(12345)),
            ("key".into(), Value::from("encrypted-test-key")),
        ]);
        write_json_object(&session_file_path(&dir), &session).unwrap();
        assert_eq!(embed.exit_action(), MagpieExitAction::AutoStop);

        let mut desktop = start("magpie.exe");
        embed.shutdown_on_exit(&dir, None);
        // 托盘退出后还会收到 Tauri 的 Exit 事件。
        embed.shutdown_on_exit(&dir, None);
        assert!(gateway.try_wait().unwrap().is_none());
        assert!(desktop.try_wait().unwrap().is_none());
        assert!(!embed.is_hosting_cli());
        let saved = read_json_object(&session_file_path(&dir)).unwrap();
        assert_eq!(saved["app_clean_exit"], true);
        assert!(!saved.contains_key("pid") && !saved.contains_key("creation_time"));
        assert_eq!(saved["port"], session["port"]);
        assert_eq!(saved["key"], session["key"]);

        // 后续启动翻译器时仅复用网页，不能重新接管网关。另行托管的独立 CLI 仍应退出。
        let next = MagpieEmbed::default();
        next.init_on_startup(&dir);
        assert!(next.lifecycle.lock().unwrap().previous_tracked_pid.is_none());
        let mut cli = start("magpie-cli-windows-amd64.exe");
        next.lifecycle.lock().unwrap().owned = Some(OwnedMagpieProcess {
            pid: cli.id(),
            creation_time: process_creation_time(cli.id()),
        });
        next.shutdown_on_exit(&dir, None);
        assert!(cli.try_wait().unwrap().is_some());
        assert!(gateway.try_wait().unwrap().is_none());
        assert!(desktop.try_wait().unwrap().is_none());

        desktop.wait().unwrap();
        gateway.wait().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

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

    #[test]
    fn dead_owned_process_clears_hosting_state() {
        let embed = MagpieEmbed::default();
        assert!(!embed.is_hosting_cli());
        {
            let mut lc = embed.lifecycle.lock().unwrap();
            // 使用明显不可能存活且创建时间不匹配的 PID，验证 is_hosting_cli 会自动清理失效句柄。
            lc.owned = Some(OwnedMagpieProcess {
                pid: u32::MAX - 3,
                creation_time: Some(1),
            });
        }
        assert!(!embed.is_hosting_cli());
        assert_eq!(embed.exit_action(), MagpieExitAction::None);
        assert!(embed.lifecycle.lock().unwrap().owned.is_none());
    }
}
