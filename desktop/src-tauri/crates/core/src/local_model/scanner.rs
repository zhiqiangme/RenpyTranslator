use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fs_guard::{is_inside, no_links};

const MAX_OLLAMA_MANIFEST_BYTES: u64 = 512 * 1024;

use super::{CustomLocalModel, should_disable_thinking_by_name, validate_gguf_file};

/// 扫描结果条目（纯路径引用，不复制任何大文件）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredModel {
    pub id: String,
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub source: String,
    pub disable_thinking: bool,
}

impl From<DiscoveredModel> for CustomLocalModel {
    fn from(d: DiscoveredModel) -> Self {
        Self {
            id: d.id,
            name: d.name,
            path: d.path,
            size_bytes: d.size_bytes,
            source: d.source,
            disable_thinking: d.disable_thinking,
        }
    }
}

/// 自动扫描本机常见工具的已有 GGUF 模型：
/// 1. 当前模型目录（排除已在官方预设中的文件名可由调用方过滤）
/// 2. LM Studio 默认模型目录
/// 3. Ollama manifests → blobs/sha256-*（解析出人类可读名称，直接复用底层 GGUF，无需启动 Ollama）
pub fn scan_existing_models(extra_dirs: &[PathBuf]) -> Vec<DiscoveredModel> {
    let mut found = Vec::new();
    let mut seen_paths = HashSet::<String>::new();

    for dir in extra_dirs {
        collect_gguf_dir(dir, "folder", 4, &mut seen_paths, &mut found);
    }

    if let Some(home) = user_home_dir() {
        for lm_dir in [
            home.join(".lmstudio").join("models"),
            home.join(".cache").join("lm-studio").join("models"),
        ] {
            collect_gguf_dir(&lm_dir, "lmstudio", 5, &mut seen_paths, &mut found);
        }

        let ollama_root = std::env::var("OLLAMA_MODELS")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".ollama").join("models"));
        for item in scan_ollama_models(&ollama_root) {
            let key = item.path.to_ascii_lowercase();
            if seen_paths.insert(key) {
                found.push(item);
            }
        }
    }

    // 扫描 llama.cpp 默认缓存目录（LLAMA_CACHE 或 %LOCALAPPDATA%\llama.cpp）
    if let Some(llama_cache) = llama_cpp_cache_dir() {
        collect_gguf_dir(&llama_cache, "llamacpp", 3, &mut seen_paths, &mut found);
    }

    found.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    found
}

/// 扫描指定文件夹下的 GGUF 模型（自动跳过 mmproj 视觉投影文件与未完成 .part 文件）。
pub fn scan_directory_gguf(dir: &Path, source: &str) -> Vec<DiscoveredModel> {
    let mut found = Vec::new();
    let mut seen_paths = HashSet::<String>::new();
    collect_gguf_dir(dir, source, 4, &mut seen_paths, &mut found);
    found
}

fn collect_gguf_dir(
    dir: &Path,
    source: &str,
    max_depth: usize,
    seen_paths: &mut HashSet<String>,
    out: &mut Vec<DiscoveredModel>,
) {
    if max_depth == 0 || !dir.is_dir() || no_links(dir).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_gguf_dir(&path, source, max_depth - 1, seen_paths, out);
            continue;
        }
        let ext_ok = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gguf"));
        if !ext_ok {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        // 跳过多模态视觉投影权重（mmproj）以及分片模型的非首片（-00002-of- 等）
        let lower_stem = stem.to_ascii_lowercase();
        if lower_stem.contains("mmproj") || is_non_first_split(&lower_stem) {
            continue;
        }
        let Ok(info) = validate_gguf_file(&path) else {
            continue;
        };
        let key = info.path.to_ascii_lowercase();
        if !seen_paths.insert(key) {
            continue;
        }
        let display_name = match source {
            "lmstudio" => format!("{stem}（LM Studio）"),
            "llamacpp" => format!("{stem}（llama.cpp）"),
            _ => stem.to_string(),
        };
        out.push(DiscoveredModel {
            id: make_custom_id(source, &info.path),
            name: display_name,
            disable_thinking: should_disable_thinking_by_name(stem),
            path: info.path,
            size_bytes: info.size_bytes,
            source: source.to_string(),
        });
    }
}

/// 解析 Ollama 的 manifests/registry/namespace/model/tag 清单，映射回 blobs/sha256-* GGUF 文件。
pub fn scan_ollama_models(ollama_root: &Path) -> Vec<DiscoveredModel> {
    let manifests_root = ollama_root.join("manifests");
    let blobs_root = ollama_root.join("blobs");
    if !manifests_root.is_dir() || !blobs_root.is_dir() {
        return Vec::new();
    }
    if no_links(&manifests_root).is_err() || no_links(&blobs_root).is_err() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut stack = vec![(manifests_root.clone(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > 6 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if no_links(&path).is_ok() {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !path.is_file() || no_links(&path).is_err() {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() > MAX_OLLAMA_MANIFEST_BYTES {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let Some(layers) = val.get("layers").and_then(Value::as_array) else {
                continue;
            };
            let Some(digest) = layers.iter().find_map(|layer| {
                let mt = layer.get("mediaType").and_then(Value::as_str)?;
                if mt == "application/vnd.ollama.image.model" {
                    layer.get("digest").and_then(Value::as_str)
                } else {
                    None
                }
            }) else {
                continue;
            };
            let Some(hex_digest) = digest.strip_prefix("sha256:") else {
                continue;
            };
            // 严格限制为 64 位十六进制 SHA-256 摘要，阻断恶意 manifest 路径穿越。
            if hex_digest.len() != 64 || !hex_digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let blob_path = blobs_root.join(format!("sha256-{hex_digest}"));
            if !is_inside(&blobs_root, &blob_path) {
                continue;
            }
            let Ok(info) = validate_gguf_file(&blob_path) else {
                continue;
            };

            let model_label = format_ollama_manifest_name(&manifests_root, &path);
            out.push(DiscoveredModel {
                id: make_custom_id("ollama", &info.path),
                name: format!("{model_label}（Ollama）"),
                disable_thinking: should_disable_thinking_by_name(&model_label),
                path: info.path,
                size_bytes: info.size_bytes,
                source: "ollama".to_string(),
            });
        }
    }
    out
}

fn format_ollama_manifest_name(manifests_root: &Path, file: &Path) -> String {
    let Ok(rel) = file.strip_prefix(manifests_root) else {
        return file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("ollama-model")
            .to_string();
    };
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    // 常见结构：registry.ollama.ai / library / qwen3.5 / 9b -> qwen3.5:9b
    if parts.len() >= 4 {
        let namespace = &parts[parts.len() - 3];
        let model = &parts[parts.len() - 2];
        let tag = &parts[parts.len() - 1];
        if namespace.eq_ignore_ascii_case("library") {
            return format!("{model}:{tag}");
        }
        return format!("{namespace}/{model}:{tag}");
    }
    if parts.len() >= 2 {
        return format!("{}:{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    }
    parts.join("/")
}

fn is_non_first_split(lower_stem: &str) -> bool {
    // 严格在字节切片上匹配形如 xxx-00002-of-00003（首片 00001 允许加载），
    // 避免文件名含多字节 UTF-8（如中文）时字节下标切片 panic。
    let bytes = lower_stem.as_bytes();
    if let Some(pos) = lower_stem.rfind("-of-")
        && pos >= 6
        && bytes[pos - 6] == b'-'
    {
        let part_num = &bytes[pos - 5..pos];
        let total_part = &bytes[pos + 4..];
        let part_is_digits = part_num.iter().all(u8::is_ascii_digit);
        let total_is_digits =
            !total_part.is_empty() && total_part.iter().all(u8::is_ascii_digit);
        if part_is_digits && total_is_digits && part_num != b"00001" {
            return true;
        }
    }
    false
}

pub fn make_custom_id(source: &str, path: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(path.to_ascii_lowercase().as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("custom-{source}-{}", &digest[..12])
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn llama_cpp_cache_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("LLAMA_CACHE")
        && !custom.trim().is_empty()
    {
        return Some(PathBuf::from(custom.trim()));
    }
    std::env::var("LOCALAPPDATA")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|base| PathBuf::from(base).join("llama.cpp"))
}
