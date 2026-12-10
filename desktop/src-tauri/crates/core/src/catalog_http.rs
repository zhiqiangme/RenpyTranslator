use futures_util::StreamExt;
use url::Url;

use crate::{CoreError, CoreResult};

pub const MAX_CATALOG_BYTES: usize = 1024 * 1024;
pub const REFRESH_INTERVAL_SECS: i64 = 24 * 60 * 60;

const TRUSTED_PREFIXES: [&str; 3] = [
    "https://zhiqiangme.github.io/RenpyTranslator/",
    "https://cdn.jsdelivr.net/gh/zhiqiangme/RenpyTranslator@",
    "https://raw.githubusercontent.com/zhiqiangme/RenpyTranslator/",
];

pub fn is_trusted_catalog_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(uri) = Url::parse(trimmed) else {
        return false;
    };
    if uri.scheme() != "https"
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return false;
    }
    TRUSTED_PREFIXES.iter().any(|p| trimmed.starts_with(p))
}

pub(crate) async fn read_bounded_utf8(
    response: reqwest::Response,
    limit: usize,
    limit_message: &str,
) -> CoreResult<String> {
    if let Some(len) = response.content_length()
        && len as usize > limit
    {
        return Err(CoreError::user(limit_message));
    }

    let mut stream = response.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res?;
        if buf.len() + chunk.len() > limit {
            return Err(CoreError::user(limit_message));
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|_| CoreError::user("响应内容不是有效的 UTF-8 文本。"))
}
