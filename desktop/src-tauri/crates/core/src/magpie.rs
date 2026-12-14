use std::time::Duration;

use reqwest::redirect::Policy;
use serde::Deserialize;
use url::Url;

use crate::api::validate_api_base_url;
use crate::catalog_http::read_bounded_utf8;
use crate::{CoreError, CoreResult};

pub const DEFAULT_PORT: u16 = 3425;
pub const DESKTOP_WEB_PORT: u16 = 3430;
pub const CLIENT_KEY: &str = "magpie-renpytranslator";

pub fn base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/v1")
}

pub fn validate_base_url(address: &str) -> CoreResult<Url> {
    let normalized = validate_api_base_url(address)?;
    let url = Url::parse(&normalized).map_err(|_| CoreError::user("Magpie 网关地址无效。"))?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
        || url.port() == Some(0)
        || !matches!(url.path(), "/v1" | "/v1/chat/completions")
    {
        return Err(CoreError::user(
            "请填写本机 Magpie 网关的 API 地址，例如 http://127.0.0.1:3425/v1。",
        ));
    }
    Ok(url)
}

#[derive(Deserialize)]
struct Hello {
    name: String,
    version: String,
}

pub async fn probe(address: &str) -> CoreResult<String> {
    probe_endpoint(address).await.map(|(version, _)| version)
}

/// 返回实际连接的回环端点，供写配置前核对网关进程（localhost 可能解析到 IPv4 或 IPv6）。
pub async fn probe_endpoint(address: &str) -> CoreResult<(String, std::net::SocketAddr)> {
    let mut url = validate_base_url(address)?;
    url.set_path("/api/hello");
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(2))
        .build()?
        .get(url)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(CoreError::user("检测到的服务未响应 Magpie 网关探测。"));
    }
    let peer = response.remote_addr().ok_or_else(|| CoreError::user("无法确定 Magpie 网关的连接端点。"))?;
    let body = read_bounded_utf8(response, 4096, "Magpie 网关探测响应过大。").await?;
    let hello: Hello = serde_json::from_str(&body)
        .map_err(|_| CoreError::user("该地址返回的内容不是 Magpie 网关标识。"))?;
    if hello.name != "magpie" || hello.version.trim().is_empty() {
        return Err(CoreError::user("该地址未返回有效的 Magpie 网关标识。"));
    }
    Ok((hello.version, peer))
}

pub async fn web_is_running() -> bool {
    web_available(DESKTOP_WEB_PORT).await
}

pub async fn web_available(port: u16) -> bool {
    async fn check(port: u16) -> CoreResult<bool> {
        // Magpie 的网页清单可在未登录时访问，能够区分同端口上的其他服务。
        let response = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_millis(500))
            .build()?
            .get(format!("http://127.0.0.1:{port}/manifest.json"))
            .send()
            .await?;
        if !response.status().is_success() {
            return Ok(false);
        }
        let body = read_bounded_utf8(response, 4096, "Magpie 网页清单过大。").await?;
        let manifest: serde_json::Value =
            serde_json::from_str(&body).map_err(|err| CoreError::user(err.to_string()))?;
        Ok(manifest["name"].as_str() == Some("magpie"))
    }
    check(port).await.unwrap_or(false)
}

pub async fn web_key_accepted(port: u16, key: &str) -> bool {
    if !web_available(port).await {
        return false;
    }
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_millis(700))
        .build()
    else {
        return false;
    };
    client
        .get(format!("http://127.0.0.1:{port}/"))
        .query(&[("k", key)])
        .send()
        .await
        .is_ok_and(|response| {
            response.status() == reqwest::StatusCode::SEE_OTHER
                && response.headers().contains_key(reqwest::header::SET_COOKIE)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[tokio::test]
    async fn probe_distinguishes_magpie_from_another_loopback_service() {
        assert!(validate_base_url("https://example.com/v1").is_err());
        assert!(validate_base_url("http://127.0.0.1:3425/v1?token=x").is_err());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = base_url(listener.local_addr().unwrap().port());
        let server = tokio::task::spawn_blocking(move || {
            for body in [
                r#"{"name":"magpie","version":"0.1.test"}"#,
                r#"{"name":"other","version":"1.0"}"#,
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                let count = stream.read(&mut request).unwrap();
                assert!(request[..count].starts_with(b"GET /api/hello HTTP/1.1"));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len(),
                )
                .unwrap();
            }
        });
        let version = probe(&address).await;
        let other_service = probe(&address).await;
        server.await.unwrap();
        assert_eq!(version.unwrap(), "0.1.test");
        assert!(other_service.is_err());
    }
}
