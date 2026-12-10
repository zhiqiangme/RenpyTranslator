use std::net::TcpListener;
use std::path::Path;
use std::time::Duration;

use renpy_translator_core::fs_guard::{read_json_object, write_json_object};
use renpy_translator_core::{magpie, secret};
use serde::Deserialize;
use serde_json::{Map, Value};
use tauri::webview::{NewWindowResponse, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Rect, State, Url, WebviewUrl};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::commands::AppState;
use crate::magpie_commands::{background_command, magpie_cli};

const LABEL: &str = "magpie-config";

#[derive(Default)]
pub struct MagpieEmbed(Mutex<Option<Url>>);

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

fn local_url(port: u16, key: Option<&str>) -> Result<Url, String> {
    let mut url = Url::parse(&format!("http://127.0.0.1:{port}/"))
        .map_err(|_| "Magpie 网页地址无效。".to_string())?;
    if let Some(key) = key {
        url.query_pairs_mut().append_pair("k", key);
    }
    Ok(url)
}

fn read_session(path: &Path) -> Option<(u16, String)> {
    let json = read_json_object(path).ok()?;
    let port = u16::try_from(json.get("port")?.as_u64()?).ok()?;
    let encrypted = json.get("key")?.as_str()?;
    Some((port, secret::unprotect(encrypted).ok()?))
}

async fn start_page(home: &Path) -> Result<Url, String> {
    let session = home.join("magpie-web.json");
    // 如果管理器上次关闭后游戏仍在使用网关，复用原进程和 WebView 登录地址。
    if let Some((port, key)) = read_session(&session) {
        if magpie::web_key_accepted(port, &key).await {
            return local_url(port, Some(&key));
        }
    }
    let Some(exe) = magpie_cli() else {
        if magpie::web_is_running().await {
            return local_url(3430, None);
        }
        return Err("请先安装 Magpie CLI，或在 Magpie 应用中启用浏览器访问。".into());
    };

    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|err| err.to_string())?;
    let port = listener.local_addr().map_err(|err| err.to_string())?.port();
    let key = Uuid::new_v4().simple().to_string();
    let encrypted = secret::protect(&key).map_err(|err| err.to_string())?;
    let state = Map::from_iter([
        ("port".into(), Value::from(port)),
        ("key".into(), encrypted.into()),
    ]);
    write_json_object(&session, &state).map_err(|err| err.to_string())?;
    drop(listener);
    // 官方 Magpie 进程继续服务已启动的游戏。网页绑定回环地址，密钥由 DPAPI 保存以便复用。
    let mut child = background_command(exe)
        .args(["web", "--no-open", "--addr", &format!("127.0.0.1:{port}")])
        .env("MAGPIE_WEB_KEY", &key)
        .env_remove("MAGPIE_WEB_SIGN_IN")
        .spawn()
        .map_err(|err| format!("启动 Magpie 网页失败：{err}"))?;
    for _ in 0..25 {
        if magpie::web_key_accepted(port, &key).await {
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
    Err("Magpie 网页尚未就绪，请稍后重试。".into())
}

#[tauri::command]
pub async fn magpie_prepare_embed(
    app: AppHandle,
    state: State<'_, AppState>,
    embed: State<'_, MagpieEmbed>,
) -> Result<(), String> {
    let mut session = embed.0.lock().await;
    let url = start_page(&state.paths.home).await?;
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
        .0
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
