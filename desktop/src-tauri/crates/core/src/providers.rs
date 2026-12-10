use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use reqwest::header::{ETAG, IF_NONE_MATCH};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;

use crate::config::{manager_version, read_string};
use crate::fs_guard::{atomic_write, no_links, read_json_object, write_json_object};
use crate::{CoreError, CoreResult};

pub const SUPPORTED_SCHEMA_VERSION: i64 = 1;
/// 限制模型清单体积（1 MB），防止异常或超大响应耗尽内存。
pub const MAX_CATALOG_BYTES: usize = 1024 * 1024;
/// 后台静默刷新冷却时间：24 小时。
pub const REFRESH_INTERVAL_SECS: i64 = 24 * 60 * 60;

/// 主源走 jsDelivr CDN 以改善国内访问体验，失败时自动回退 GitHub 原始文件地址。
pub const REMOTE_URLS: [&str; 2] = [
    "https://cdn.jsdelivr.net/gh/zhiqiangme/RenpyTranslator@master/providers.json",
    "https://raw.githubusercontent.com/zhiqiangme/RenpyTranslator/master/providers.json",
];

const TRUSTED_PREFIXES: [&str; 3] = [
    "https://zhiqiangme.github.io/RenpyTranslator/",
    "https://cdn.jsdelivr.net/gh/zhiqiangme/RenpyTranslator@",
    "https://raw.githubusercontent.com/zhiqiangme/RenpyTranslator/",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
}

impl ModelOption {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
        }
    }

    pub fn display(&self) -> String {
        if self.label.trim().is_empty() || self.label == self.id {
            self.id.clone()
        } else {
            format!("{}（{}）", self.id, self.label)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub url: String,
    pub model: String,
    pub models: Vec<ModelOption>,
}

impl Provider {
    pub fn custom() -> Self {
        Self {
            id: "custom".to_string(),
            name: "自定义".to_string(),
            url: String::new(),
            model: String::new(),
            models: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderCatalog {
    pub schema_version: i64,
    pub updated_at: String,
    pub items: Vec<Provider>,
    pub source: String,
    pub from_cache: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogRefreshResult {
    pub updated: bool,
    pub skipped: bool,
    pub catalog: Option<ProviderCatalog>,
    pub message: String,
}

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

pub fn normalize_https_url(raw: &str, field_name: &str) -> CoreResult<String> {
    let text = raw.trim();
    let uri = Url::parse(text).map_err(|_| {
        CoreError::user(format!(
            "{field_name} 必须是合规的 HTTPS 地址，不能包含账号、查询参数或片段。"
        ))
    })?;
    if uri.scheme() != "https"
        || uri.host_str().is_none()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return Err(CoreError::user(format!(
            "{field_name} 必须是合规的 HTTPS 地址，不能包含账号、查询参数或片段。"
        )));
    }
    Ok(text.trim_end_matches('/').to_string())
}

pub fn parse_catalog(json: &str, source: &str, from_cache: bool) -> CoreResult<ProviderCatalog> {
    if json.len() > MAX_CATALOG_BYTES {
        return Err(CoreError::user("模型清单体积超出限制。"));
    }

    let clean = json.strip_prefix('\u{feff}').unwrap_or(json);
    let value: Value = serde_json::from_str(clean).map_err(|err| {
        CoreError::user(format!("模型清单 JSON 格式错误（第 {} 行）。", err.line()))
    })?;
    let Some(root) = value.as_object() else {
        return Err(CoreError::user("模型清单顶层必须是 JSON 对象。"));
    };

    let Some(schema_version) = root.get("schema_version").and_then(Value::as_i64) else {
        return Err(CoreError::user("模型清单缺少有效的 schema_version。"));
    };
    if schema_version != SUPPORTED_SCHEMA_VERSION {
        return Err(CoreError::user(format!(
            "模型清单结构版本（v{schema_version}）与当前管理器不兼容。"
        )));
    }

    let updated_at = read_string(root, "updated_at")?.trim().to_string();
    if updated_at.is_empty() {
        return Err(CoreError::user("模型清单缺少 updated_at 日期。"));
    }

    let Some(list) = root.get("providers").and_then(Value::as_array) else {
        return Err(CoreError::user("模型清单缺少有效的 providers 列表。"));
    };
    if list.is_empty() {
        return Err(CoreError::user("模型清单缺少有效的 providers 列表。"));
    }

    let mut items = vec![Provider::custom()];
    let mut seen_ids = HashSet::<String>::new();
    let mut seen_urls = HashSet::<String>::new();

    for node in list {
        let Some(obj) = node.as_object() else {
            return Err(CoreError::user("模型清单中的服务商项必须是 JSON 对象。"));
        };
        let id = read_string(obj, "id")?.trim().to_string();
        if id.is_empty() || id.chars().any(char::is_whitespace) || id.eq_ignore_ascii_case("custom")
        {
            return Err(CoreError::user(format!("模型清单包含无效的服务商标识：{id}")));
        }
        if !seen_ids.insert(id.to_ascii_lowercase()) {
            return Err(CoreError::user(format!("模型清单包含重复的服务商标识：{id}")));
        }

        let name = read_string(obj, "name")?.trim().to_string();
        if name.is_empty() {
            return Err(CoreError::user(format!("服务商 {id} 缺少名称。")));
        }

        let url = normalize_https_url(
            &read_string(obj, "base_url")?,
            &format!("服务商 {name} 的 base_url"),
        )?;
        if !seen_urls.insert(url.to_ascii_lowercase()) {
            return Err(CoreError::user(format!("模型清单包含重复的服务商地址：{url}")));
        }

        let default_model = read_string(obj, "default_model")?.trim().to_string();
        if default_model.is_empty() {
            return Err(CoreError::user(format!("服务商 {name} 缺少默认模型。")));
        }

        let mut models = Vec::new();
        let mut seen_models = HashSet::<String>::new();
        if let Some(model_nodes) = obj.get("models").and_then(Value::as_array) {
            for model_node in model_nodes {
                let Some(model_obj) = model_node.as_object() else {
                    return Err(CoreError::user(format!(
                        "服务商 {name} 的模型项必须是 JSON 对象。"
                    )));
                };
                let model_id = read_string(model_obj, "id")?.trim().to_string();
                if model_id.is_empty() {
                    return Err(CoreError::user(format!("服务商 {name} 包含空的模型标识。")));
                }
                if !seen_models.insert(model_id.clone()) {
                    continue;
                }
                let label = read_string(model_obj, "label")?.trim().to_string();
                models.push(ModelOption::new(model_id, label));
            }
        }
        if !seen_models.contains(&default_model) {
            models.insert(0, ModelOption::new(default_model.clone(), "推荐"));
        }

        items.push(Provider {
            id,
            name,
            url,
            model: default_model,
            models,
        });
    }

    Ok(ProviderCatalog {
        schema_version,
        updated_at,
        items,
        source: source.to_string(),
        from_cache,
    })
}

/// 严格加载内置 providers.json（不回退云端缓存或内置兜底），供 `--self-test` 验收发布包。
pub fn load_bundled_catalog_strict(bundled_path: &Path) -> CoreResult<ProviderCatalog> {
    if !bundled_path.is_file() {
        return Err(CoreError::user(format!(
            "缺失内置服务商清单：{}",
            bundled_path.display()
        )));
    }
    no_links(bundled_path)?;
    let meta = fs::metadata(bundled_path)?;
    if meta.len() as usize > MAX_CATALOG_BYTES {
        return Err(CoreError::user("内置服务商清单体积超出限制。"));
    }
    let text = fs::read_to_string(bundled_path)?;
    parse_catalog(&text, "内置", false)
}

/// 三层加载模型清单：云端缓存 vs 内置清单（较新日期优先） vs 兜底清单。
pub fn load_catalog(cache_directory: &Path, bundled_path: &Path) -> ProviderCatalog {
    let cache_path = cache_directory.join("providers.cache.json");
    let meta_source = read_meta(&cache_directory.join("providers.meta.json")).source;
    let cached_label = if meta_source.is_empty() {
        "云端缓存"
    } else {
        meta_source.as_str()
    };

    let cached = try_load_file(&cache_path, cached_label, true);
    let bundled = try_load_file(bundled_path, "内置", false);

    match (cached, bundled) {
        (Some(c), Some(b)) => {
            // 软件升级后内置清单日期可能新于旧的本地云端缓存，此时优先采用内置新清单。
            if b.updated_at > c.updated_at { b } else { c }
        }
        (Some(c), None) => c,
        (None, Some(b)) => b,
        (None, None) => fallback_catalog(),
    }
}

fn try_load_file(path: &Path, source: &str, from_cache: bool) -> Option<ProviderCatalog> {
    if !path.is_file() {
        return None;
    }
    no_links(path).ok()?;
    let meta = fs::metadata(path).ok()?;
    if meta.len() as usize > MAX_CATALOG_BYTES {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    parse_catalog(&text, source, from_cache).ok()
}

pub async fn refresh_catalog(
    cache_directory: &Path,
    bundled_path: &Path,
    urls: &[&str],
    force: bool,
    allow_untrusted_for_test: bool,
) -> CoreResult<CatalogRefreshResult> {
    let cache_path = cache_directory.join("providers.cache.json");
    let meta_path = cache_directory.join("providers.meta.json");
    let meta = read_meta(&meta_path);

    if !force
        && cache_path.is_file()
        && let Some(last_checked) = meta.checked_at_utc
        && (Utc::now() - last_checked).num_seconds() < REFRESH_INTERVAL_SECS
    {
        return Ok(CatalogRefreshResult {
            updated: false,
            skipped: true,
            catalog: None,
            message: "模型清单在刷新周期内，暂不拉取。".to_string(),
        });
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent(format!("RenpyTranslator/{}", manager_version()))
        .build()?;

    let mut last_error = "无法连接到模型清单源。".to_string();

    for &url in urls {
        if !allow_untrusted_for_test && !is_trusted_catalog_url(url) {
            last_error = "模型清单来源不在受信任白名单内。".to_string();
            continue;
        }

        let mut req = client.get(url);
        if cache_path.is_file() && meta.source == url && !meta.etag.trim().is_empty() {
            req = req.header(IF_NONE_MATCH, meta.etag.as_str());
        }

        match req.send().await {
            Ok(resp) => {
                if resp.status() == reqwest::StatusCode::NOT_MODIFIED
                    && let Some(unchanged) = try_load_file(&cache_path, url, true)
                {
                    write_meta(&meta_path, &meta.etag, url, Utc::now());
                    let msg = format!("模型清单已是最新（{}）。", unchanged.updated_at);
                    return Ok(CatalogRefreshResult {
                        updated: false,
                        skipped: false,
                        catalog: Some(unchanged),
                        message: msg,
                    });
                }

                if !resp.status().is_success() {
                    last_error = format!("清单源返回 HTTP {}。", resp.status().as_u16());
                    continue;
                }

                let etag = resp
                    .headers()
                    .get(ETAG)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();

                let raw = match read_bounded_utf8(resp, MAX_CATALOG_BYTES, "模型清单体积超出限制。").await {
                    Ok(s) => s,
                    Err(e) => {
                        last_error = e.explain();
                        continue;
                    }
                };

                let parsed = match parse_catalog(&raw, url, true) {
                    Ok(p) => p,
                    Err(e) => {
                        last_error = e.explain();
                        continue;
                    }
                };

                let current = load_catalog(cache_directory, bundled_path);
                if current.updated_at != "内置兜底" && parsed.updated_at < current.updated_at {
                    write_meta(&meta_path, &meta.etag, &meta.source, Utc::now());
                    return Ok(CatalogRefreshResult {
                        updated: false,
                        skipped: false,
                        catalog: None,
                        message: format!("继续使用较新的模型清单（{}）。", current.updated_at),
                    });
                }

                fs::create_dir_all(cache_directory)?;
                no_links(cache_directory)?;
                atomic_write(&cache_path, &raw)?;
                write_meta(&meta_path, &etag, url, Utc::now());
                let msg = format!("模型清单已更新（{}）。", parsed.updated_at);
                return Ok(CatalogRefreshResult {
                    updated: true,
                    skipped: false,
                    catalog: Some(parsed),
                    message: msg,
                });
            }
            Err(err) => {
                last_error = CoreError::Http(err).explain();
            }
        }
    }

    if force {
        return Err(CoreError::user(format!(
            "刷新模型清单失败，将继续使用当前清单。{last_error}"
        )));
    }
    Ok(CatalogRefreshResult {
        updated: false,
        skipped: false,
        catalog: None,
        message: format!("后台刷新模型清单失败：{last_error}"),
    })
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

struct CacheMeta {
    etag: String,
    source: String,
    checked_at_utc: Option<DateTime<Utc>>,
}

fn read_meta(path: &Path) -> CacheMeta {
    let empty = || CacheMeta {
        etag: String::new(),
        source: String::new(),
        checked_at_utc: None,
    };
    if !path.is_file() || no_links(path).is_err() {
        return empty();
    }
    let Ok(obj) = read_json_object(path) else {
        return empty();
    };
    let etag = read_string(&obj, "etag").unwrap_or_default();
    let source = read_string(&obj, "source").unwrap_or_default();
    let checked_text = read_string(&obj, "checked_at_utc").unwrap_or_default();
    let checked_at_utc = DateTime::parse_from_rfc3339(&checked_text)
        .ok()
        .map(|dt| dt.with_timezone(&Utc));
    CacheMeta {
        etag,
        source,
        checked_at_utc,
    }
}

fn write_meta(path: &Path, etag: &str, source: &str, checked_at_utc: DateTime<Utc>) {
    let mut map = Map::new();
    map.insert("etag".into(), Value::String(etag.to_string()));
    map.insert("source".into(), Value::String(source.to_string()));
    map.insert(
        "checked_at_utc".into(),
        Value::String(checked_at_utc.to_rfc3339()),
    );
    let _ = write_json_object(path, &map);
}

/// 极端情况下内置 Resources/providers.json 缺失或损坏时的最低限度兜底。
pub fn fallback_catalog() -> ProviderCatalog {
    ProviderCatalog {
        schema_version: SUPPORTED_SCHEMA_VERSION,
        updated_at: "内置兜底".to_string(),
        items: vec![
            Provider::custom(),
            Provider {
                id: "anthropic".into(),
                name: "Anthropic Claude".into(),
                url: "https://api.anthropic.com/v1".into(),
                model: "claude-haiku-5-5".into(),
                models: vec![ModelOption::new("claude-haiku-5-5", "推荐")],
            },
            Provider {
                id: "deepseek".into(),
                name: "DeepSeek".into(),
                url: "https://api.deepseek.com".into(),
                model: "deepseek-flash".into(),
                models: vec![ModelOption::new("deepseek-flash", "推荐")],
            },
            Provider {
                id: "openai".into(),
                name: "OpenAI".into(),
                url: "https://api.openai.com/v1".into(),
                model: "gpt-6-luna".into(),
                models: vec![ModelOption::new("gpt-6-luna", "推荐")],
            },
        ],
        source: "内置兜底".to_string(),
        from_cache: false,
    }
}
