use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::header::{ETAG, IF_NONE_MATCH};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::{manager_version, read_string};
use crate::fs_guard::{atomic_write, no_links, read_json_object, write_json_object};
use crate::catalog_http::{
    MAX_CATALOG_BYTES, REFRESH_INTERVAL_SECS, is_trusted_catalog_url, read_bounded_utf8,
};
use crate::{CoreError, CoreResult};

use super::{DownloadSource, is_safe_hf_repo, is_safe_preset_filename};

pub const SUPPORTED_LOCAL_CATALOG_SCHEMA: i64 = 1;
const BUNDLED_LOCAL_MODELS: &str = include_str!("../../../../../../local-models.json");

pub const LOCAL_MODEL_REMOTE_URLS: [&str; 2] = [
    "https://cdn.jsdelivr.net/gh/zhiqiangme/RenpyTranslator@master/local-models.json",
    "https://raw.githubusercontent.com/zhiqiangme/RenpyTranslator/master/local-models.json",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalModelPreset {
    pub id: String,
    pub name: String,
    pub quant: String,
    pub tier: String,
    /// Hugging Face 实际发布文件的字节数。
    pub size_bytes: u64,
    pub min_vram_mb: u64,
    pub recommended_vram_min_mb: u64,
    pub recommended_vram_max_mb: u64,
    pub min_ram_mb: u64,
    pub uncensored: bool,
    pub disable_thinking: bool,
    pub recommended_batch_size: u32,
    pub repo: String,
    pub filename: String,
    #[serde(default)]
    pub sha256: String,
    pub description: String,
}

impl LocalModelPreset {
    pub fn download_url(&self, source: DownloadSource) -> String {
        format!(
            "{}/{}/resolve/main/{}",
            source.hf_base_url(),
            self.repo.trim_matches('/'),
            self.filename.trim_start_matches('/')
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalModelCatalog {
    pub schema_version: i64,
    pub updated_at: String,
    pub models: Vec<LocalModelPreset>,
    pub source: String,
    pub from_cache: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalCatalogRefreshResult {
    pub updated: bool,
    pub skipped: bool,
    pub catalog: Option<LocalModelCatalog>,
    pub message: String,
}

pub fn parse_local_catalog(
    json: &str,
    source: &str,
    from_cache: bool,
) -> CoreResult<LocalModelCatalog> {
    if json.len() > MAX_CATALOG_BYTES {
        return Err(CoreError::user("本地模型清单体积超出限制。"));
    }
    let clean = json.strip_prefix('\u{feff}').unwrap_or(json);
    let value: Value = serde_json::from_str(clean).map_err(|err| {
        CoreError::user(format!("本地模型清单 JSON 格式错误（第 {} 行）。", err.line()))
    })?;
    let Some(root) = value.as_object() else {
        return Err(CoreError::user("本地模型清单顶层必须是 JSON 对象。"));
    };
    let Some(schema_version) = root.get("schema_version").and_then(Value::as_i64) else {
        return Err(CoreError::user("本地模型清单缺少有效的 schema_version。"));
    };
    if schema_version != SUPPORTED_LOCAL_CATALOG_SCHEMA {
        return Err(CoreError::user(format!(
            "本地模型清单结构版本（v{schema_version}）与当前管理器不兼容。"
        )));
    }
    let updated_at = read_string(root, "updated_at")?.trim().to_string();
    if updated_at.is_empty() {
        return Err(CoreError::user("本地模型清单缺少 updated_at 日期。"));
    }
    let Some(list) = root.get("models").and_then(Value::as_array) else {
        return Err(CoreError::user("本地模型清单缺少有效的 models 列表。"));
    };
    if list.is_empty() {
        return Err(CoreError::user("本地模型清单不能为空。"));
    }

    let mut models = Vec::with_capacity(list.len());
    let mut seen = HashSet::new();
    for item in list {
        let mut preset: LocalModelPreset = serde_json::from_value(item.clone())
            .map_err(|err| CoreError::user(format!("本地模型清单项字段无效：{err}")))?;
        if preset.id.trim().is_empty()
            || preset.id.chars().any(char::is_whitespace)
            || !seen.insert(preset.id.to_ascii_lowercase())
        {
            return Err(CoreError::user(format!(
                "本地模型清单包含无效或重复的模型 ID：{}",
                preset.id
            )));
        }
        if !is_safe_hf_repo(&preset.repo) || !is_safe_preset_filename(&preset.filename) {
            return Err(CoreError::user(format!(
                "本地模型 {} 的仓库或文件名无效。",
                preset.id
            )));
        }
        if !preset.sha256.trim().is_empty()
            && (preset.sha256.trim().len() != 64
                || !preset
                    .sha256
                    .trim()
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit()))
        {
            return Err(CoreError::user(format!(
                "本地模型 {} 的 sha256 格式无效。",
                preset.id
            )));
        }
        if preset.recommended_vram_min_mb > preset.recommended_vram_max_mb {
            return Err(CoreError::user(format!(
                "本地模型 {} 的推荐显存区间无效。",
                preset.id
            )));
        }
        if preset.sha256.trim().is_empty() {
            upgrade_legacy_preset(&mut preset);
        }
        models.push(preset);
    }

    Ok(LocalModelCatalog {
        schema_version,
        updated_at,
        models,
        source: source.to_string(),
        from_cache,
    })
}

fn upgrade_legacy_preset(preset: &mut LocalModelPreset) {
    // 已缓存的 v1 清单可能仍含估算体积或旧的 Gemma 文件名。
    // 只修正与内置清单确认是同一个上游文件的条目。
    static BUNDLED_MODELS: OnceLock<Vec<LocalModelPreset>> = OnceLock::new();
    let models = BUNDLED_MODELS.get_or_init(|| {
        serde_json::from_str::<Value>(BUNDLED_LOCAL_MODELS)
            .ok()
            .and_then(|value| serde_json::from_value(value["models"].clone()).ok())
            .unwrap_or_default()
    });
    if let Some(known) = models.iter().find(|known| {
        known.id == preset.id
            && known.repo == preset.repo
            && (known.filename == preset.filename
                || known.repo.starts_with("bartowski/mlabonne_")
                    && known.filename.strip_prefix("mlabonne_") == Some(preset.filename.as_str()))
    }) {
        preset.filename.clone_from(&known.filename);
        preset.sha256.clone_from(&known.sha256);
        preset.size_bytes = known.size_bytes;
    }
}

/// 严格加载内置 local-models.json（不回退缓存与硬编码兜底，供 --self-test 验收打包资源）。
pub fn load_bundled_local_catalog_strict(bundled_path: &Path) -> CoreResult<LocalModelCatalog> {
    if !bundled_path.is_file() {
        return Err(CoreError::user(format!(
            "缺失内置本地模型清单：{}",
            bundled_path.display()
        )));
    }
    no_links(bundled_path)?;
    let meta = fs::metadata(bundled_path)?;
    if meta.len() as usize > MAX_CATALOG_BYTES {
        return Err(CoreError::user("内置本地模型清单体积超出限制。"));
    }
    let text = fs::read_to_string(bundled_path)?;
    parse_local_catalog(&text, "内置", false)
}

pub fn load_local_catalog(cache_directory: &Path, bundled_path: &Path) -> LocalModelCatalog {
    let cache_path = cache_directory.join("local-models.cache.json");
    let meta = read_meta(&cache_directory.join("local-models.meta.json"));
    let cached_label = if meta.source.is_empty() {
        "云端缓存"
    } else {
        meta.source.as_str()
    };

    let cached = try_load_file(&cache_path, cached_label, true);
    let bundled = try_load_file(bundled_path, "内置", false);

    match (cached, bundled) {
        (Some(c), Some(b)) => {
            if b.updated_at > c.updated_at { b } else { c }
        }
        (Some(c), None) => c,
        (None, Some(b)) => b,
        (None, None) => fallback_local_catalog(),
    }
}

fn try_load_file(path: &Path, source: &str, from_cache: bool) -> Option<LocalModelCatalog> {
    if !path.is_file() || no_links(path).is_err() {
        return None;
    }
    let meta = fs::metadata(path).ok()?;
    if meta.len() as usize > MAX_CATALOG_BYTES {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    parse_local_catalog(&text, source, from_cache).ok()
}

pub async fn refresh_local_catalog(
    cache_directory: &Path,
    urls: &[&str],
    force: bool,
    allow_untrusted_for_test: bool,
) -> CoreResult<LocalCatalogRefreshResult> {
    let cache_path = cache_directory.join("local-models.cache.json");
    let meta_path = cache_directory.join("local-models.meta.json");
    let meta = read_meta(&meta_path);

    if !force
        && cache_path.is_file()
        && let Some(last_checked) = meta.checked_at_utc
        && (Utc::now() - last_checked).num_seconds() < REFRESH_INTERVAL_SECS
    {
        return Ok(LocalCatalogRefreshResult {
            updated: false,
            skipped: true,
            catalog: None,
            message: "本地模型清单在刷新周期内，暂不拉取。".to_string(),
        });
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent(format!("RenpyTranslator/{}", manager_version()))
        .build()?;

    let mut last_error = "无法连接到本地模型清单源。".to_string();

    for &url in urls {
        if !allow_untrusted_for_test && !is_trusted_catalog_url(url) {
            last_error = "本地模型清单来源不在受信任白名单内。".to_string();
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
                    let msg = format!("本地模型清单已是最新（{}）。", unchanged.updated_at);
                    return Ok(LocalCatalogRefreshResult {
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
                let raw = match read_bounded_utf8(
                    resp,
                    MAX_CATALOG_BYTES,
                    "本地模型清单体积超出限制。",
                )
                .await
                {
                    Ok(s) => s,
                    Err(e) => {
                        last_error = e.explain();
                        continue;
                    }
                };
                let parsed = match parse_local_catalog(&raw, url, true) {
                    Ok(p) => p,
                    Err(e) => {
                        last_error = e.explain();
                        continue;
                    }
                };
                no_links(cache_directory)?;
                fs::create_dir_all(cache_directory)?;
                no_links(cache_directory)?;
                atomic_write(&cache_path, &raw)?;
                write_meta(&meta_path, &etag, url, Utc::now());
                let msg = format!("本地模型清单已更新（{}）。", parsed.updated_at);
                return Ok(LocalCatalogRefreshResult {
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
            "刷新本地模型清单失败，将继续使用当前清单。{last_error}"
        )));
    }
    Ok(LocalCatalogRefreshResult {
        updated: false,
        skipped: false,
        catalog: None,
        message: format!("后台刷新本地模型清单失败：{last_error}"),
    })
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

pub fn fallback_local_catalog() -> LocalModelCatalog {
    parse_local_catalog(BUNDLED_LOCAL_MODELS, "内置兜底", false).expect("内置本地模型清单必须有效")
}
