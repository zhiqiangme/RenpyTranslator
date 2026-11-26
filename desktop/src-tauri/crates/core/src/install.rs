use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::config::{
    AppPaths, LEGACY_BUNDLED_FONT, default_font, game_data_dir, manager_version, normalize_key,
    read_string, validate_game_root,
};
use crate::fs_guard::{
    atomic_write, no_links, normalize_absolute, parse_json_object, read_json_object, transaction,
    trim_trailing_sep, write_json_object,
};
use crate::updates::parse_version;
use crate::{CoreError, CoreResult};

pub const INSTALLED_FILES: [&str; 7] = [
    "zz_live_translator.rpy",
    "zz_live_translator.rpyc",
    "zz_live_translator_camp_buddy.rpy",
    "zz_live_translator_camp_buddy.rpyc",
    "live_translator/pretranslated.jsonl",
    "live_translator/config.json",
    "live_translator/installation.json",
];

pub const LEGACY_BUNDLED_FONTS: [&str; 1] = [LEGACY_BUNDLED_FONT];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstallationState {
    pub status: String,
    pub bundled: bool,
    pub custom_pack: bool,
    pub custom_directory: String,
}

/// 校验并返回规范化的自定义汉化包目录。
pub fn validate_translation_directory(raw: &str) -> CoreResult<PathBuf> {
    let text = raw.trim().trim_matches('"');
    if text.is_empty() {
        return Err(CoreError::user("请选择自定义汉化包文件夹。"));
    }
    let full = normalize_absolute(Path::new(text))?;
    no_links(&full)?;
    if !full.is_dir() {
        return Err(CoreError::user("汉化包文件夹不存在，请重新选择。"));
    }
    Ok(trim_trailing_sep(&full))
}

/// 合并并校验目录下的全部 JSONL 译文文件（支持递归子目录）；拒绝空条目、类型错误或原文重复。
pub fn merge_translations(directory: &Path, recursive: bool) -> CoreResult<(String, usize)> {
    let root = validate_translation_directory(&directory.to_string_lossy())?;
    let mut files = Vec::new();
    collect_jsonl_files(&root, recursive, &mut files)?;
    files.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()));

    let mut seen = HashSet::<String>::new();
    let mut lines = Vec::<String>::new();

    for path in files {
        no_links(&path)?;
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        let file = fs::File::open(&path)?;
        let reader = BufReader::new(file);
        for (idx, line_res) in reader.lines().enumerate() {
            let line_no = idx + 1;
            let raw_line = line_res.map_err(|e| {
                CoreError::user(format!("译文 JSON 错误：{rel}:{line_no}（{e}）"))
            })?;
            let trimmed_bom = raw_line.strip_prefix('\u{feff}').unwrap_or(&raw_line);
            if trimmed_bom.trim().is_empty() {
                continue;
            }
            let obj: Map<String, Value> = match serde_json::from_str::<Value>(trimmed_bom) {
                Ok(Value::Object(map)) => map,
                Ok(_) => return Err(CoreError::user("译文必须是 JSON 对象。")),
                Err(_) => {
                    return Err(CoreError::user(format!("译文 JSON 错误：{rel}:{line_no}")));
                }
            };
            let source = read_string(&obj, "source")
                .map_err(|_| CoreError::user(format!("译文 JSON 错误：{rel}:{line_no}")))?;
            let translated = read_string(&obj, "translation")
                .map_err(|_| CoreError::user(format!("译文 JSON 错误：{rel}:{line_no}")))?;

            if source.trim().is_empty() || translated.trim().is_empty() || !seen.insert(source) {
                return Err(CoreError::user(format!(
                    "译文为空或原文重复：{rel}:{line_no}"
                )));
            }
            lines.push(trimmed_bom.to_string());
        }
    }

    if lines.is_empty() {
        return Err(CoreError::user("没有可安装的译文。"));
    }
    let count = lines.len();
    let mut merged = lines.join("\n");
    merged.push('\n');
    Ok((merged, count))
}

fn collect_jsonl_files(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> CoreResult<()> {
    no_links(dir)?;
    let mut subdirs = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                subdirs.push(path);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
        {
            out.push(path);
        }
    }
    for sub in subdirs {
        collect_jsonl_files(&sub, true, out)?;
    }
    Ok(())
}

/// 安装、升级或修复游戏汉化模组与译文，返回导入译文条数。
pub fn install(
    paths: &AppPaths,
    backups_root: &Path,
    root: &Path,
    mut config: Map<String, Value>,
    bundled: bool,
    font: &str,
    custom_directory: Option<&str>,
) -> CoreResult<usize> {
    if bundled && custom_directory.is_some() {
        return Err(CoreError::user("内置译文和自定义汉化包不能同时安装。"));
    }
    let source_dir = match custom_directory {
        Some(raw) => Some(validate_translation_directory(raw)?),
        None => None,
    };

    // 全部译文先校验完成，再修改游戏文件。
    let (merged_text, merged_count) = if let Some(ref src) = source_dir {
        merge_translations(src, true)?
    } else if bundled {
        merge_translations(&paths.bundled_translations_dir(), false)?
    } else {
        (String::new(), 0)
    };

    let imports_translations = bundled || source_dir.is_some();
    let script = fs::read_to_string(paths.bundled_game_script("zz_live_translator.rpy"))?;
    let camp_buddy_script = if bundled {
        Some(fs::read_to_string(
            paths.bundled_game_script("zz_live_translator_camp_buddy.rpy"),
        )?)
    } else {
        None
    };

    normalize_key(&mut config, "", false)?;
    if bundled {
        let bundled_defaults = read_json_object(&paths.default_config_path())?;
        if let Some(names) = bundled_defaults.get("protected_names") {
            config.insert("protected_names".into(), names.clone());
        }
    }

    let game_root = validate_game_root(&root.to_string_lossy())?;
    let font_path = if font.trim().is_empty() {
        default_font()
    } else {
        font.replace('\\', "/")
    };
    config.insert("font".into(), Value::String(font_path.clone()));

    let resolved_font = if Path::new(&font_path).is_absolute() {
        PathBuf::from(&font_path)
    } else {
        game_root.join("game").join(&font_path)
    };
    if !resolved_font.is_file() {
        return Err(CoreError::user("所选字体不存在。"));
    }

    let targets: Vec<String> = INSTALLED_FILES
        .iter()
        .chain(LEGACY_BUNDLED_FONTS.iter())
        .map(|s| (*s).to_string())
        .collect();

    let resource_ver = paths.resource_version();

    transaction(backups_root, &game_root, &targets, || {
        let game_dir = game_root.join("game");
        let data_dir = game_data_dir(&game_root)?;

        atomic_write(&game_dir.join("zz_live_translator.rpy"), &script)?;
        let rpyc = game_dir.join("zz_live_translator.rpyc");
        if rpyc.exists() {
            fs::remove_file(&rpyc)?;
        }

        // 专属屏幕独立安装；切回通用模式或自定义包时一并清除其编译缓存，恢复原游戏屏幕。
        let confirm = game_dir.join("zz_live_translator_camp_buddy.rpy");
        let confirm_c = game_dir.join("zz_live_translator_camp_buddy.rpyc");
        if let Some(ref content) = camp_buddy_script {
            atomic_write(&confirm, content)?;
        } else if confirm.exists() {
            fs::remove_file(&confirm)?;
        }
        if confirm_c.exists() {
            fs::remove_file(&confirm_c)?;
        }

        // 清理旧版随包内置字体副本；空目录一并移除，保留用户自备字体目录。
        for item in LEGACY_BUNDLED_FONTS {
            let legacy = game_dir.join(item);
            if legacy.exists() {
                fs::remove_file(&legacy)?;
            }
        }
        let legacy_fonts_dir = data_dir.join("fonts");
        if legacy_fonts_dir.is_dir()
            && fs::read_dir(&legacy_fonts_dir)
                .map(|mut it| it.next().is_none())
                .unwrap_or(false)
        {
            let _ = fs::remove_dir(&legacy_fonts_dir);
        }

        if imports_translations {
            atomic_write(&data_dir.join("pretranslated.jsonl"), &merged_text)?;
        }
        write_json_object(&data_dir.join("config.json"), &config)?;

        let mut owned = vec!["zz_live_translator.rpy"];
        if bundled {
            owned.push("zz_live_translator_camp_buddy.rpy");
        }
        if imports_translations {
            owned.push("live_translator/pretranslated.jsonl");
        }

        let mut hashes = Map::new();
        for item in owned {
            let file_path = game_dir.join(item);
            if file_path.is_file() {
                hashes.insert(item.to_string(), Value::String(sha256_hex_file(&file_path)?));
            }
        }

        let pack = if bundled {
            "camp-buddy-scoutmaster"
        } else if source_dir.is_some() {
            "folder"
        } else {
            "custom"
        };
        let mut manifest = Map::new();
        manifest.insert(
            "manager_version".into(),
            Value::String(manager_version().to_string()),
        );
        manifest.insert("resource_version".into(), Value::String(resource_ver));
        manifest.insert("pack".into(), Value::String(pack.to_string()));
        manifest.insert(
            "custom_directory".into(),
            Value::String(
                source_dir
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default(),
            ),
        );
        manifest.insert("files".into(), Value::Object(hashes));

        write_json_object(&data_dir.join("installation.json"), &manifest)?;
        Ok(())
    })?;

    Ok(merged_count)
}

/// 事务化保存游戏配置文件。
pub fn save_config(
    backups_root: &Path,
    root: &Path,
    config: &Map<String, Value>,
) -> CoreResult<()> {
    let game_root = validate_game_root(&root.to_string_lossy())?;
    let targets = vec!["live_translator/config.json".to_string()];
    transaction(backups_root, &game_root, &targets, || {
        write_json_object(&game_data_dir(&game_root)?.join("config.json"), config)
    })
}

/// 卸载汉化；remove_data = false 时保留配置、缓存、预译文及用户自备文件。
pub fn uninstall(backups_root: &Path, root: &Path, remove_data: bool) -> CoreResult<()> {
    let game_root = validate_game_root(&root.to_string_lossy())?;
    let game_dir = game_root.join("game");
    let data_dir = game_data_dir(&game_root)?;

    let targets: Vec<String> = if remove_data {
        let mut set = HashSet::new();
        let mut list = Vec::new();
        for item in INSTALLED_FILES {
            let s = item.to_string();
            if set.insert(s.clone()) {
                list.push(s);
            }
        }
        if data_dir.is_dir() {
            collect_relative_files(&game_dir, &data_dir, &mut set, &mut list)?;
        }
        list
    } else {
        vec![
            "zz_live_translator.rpy".to_string(),
            "zz_live_translator.rpyc".to_string(),
            "zz_live_translator_camp_buddy.rpy".to_string(),
            "zz_live_translator_camp_buddy.rpyc".to_string(),
            "live_translator/installation.json".to_string(),
        ]
    };

    transaction(backups_root, &game_root, &targets, || {
        for item in &targets {
            let path = game_dir.join(item);
            if path.is_file() {
                fs::remove_file(&path)?;
            }
        }
        Ok(())
    })
}

fn collect_relative_files(
    game_dir: &Path,
    dir: &Path,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) -> CoreResult<()> {
    no_links(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_relative_files(game_dir, &path, seen, out)?;
        } else {
            no_links(&path)?;
            if let Ok(rel) = path.strip_prefix(game_dir) {
                let s = rel.to_string_lossy().replace('\\', "/");
                if seen.insert(s.clone()) {
                    out.push(s);
                }
            }
        }
    }
    Ok(())
}

/// 备份并清空运行时缓存 cache.jsonl（保留预译文）。
pub fn clear_cache(backups_root: &Path, root: &Path) -> CoreResult<()> {
    let game_root = validate_game_root(&root.to_string_lossy())?;
    let targets = vec!["live_translator/cache.jsonl".to_string()];
    transaction(backups_root, &game_root, &targets, || {
        atomic_write(&game_data_dir(&game_root)?.join("cache.jsonl"), "")
    })
}

/// 导出运行时缓存到指定路径。
pub fn export_cache(root: &Path, destination: &Path) -> CoreResult<()> {
    let cache = game_data_dir(root)?.join("cache.jsonl");
    if !cache.is_file() {
        return Err(CoreError::user("当前没有缓存。"));
    }
    no_links(&cache)?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&cache, destination)?;
    Ok(())
}

/// 检查游戏目录中的安装记录与文件完整性。
pub fn inspect_installation(root: &Path) -> CoreResult<InstallationState> {
    let game_root = validate_game_root(&root.to_string_lossy())?;
    let game_dir = game_root.join("game");
    let script = game_dir.join("zz_live_translator.rpy");
    let manifest = game_data_dir(&game_root)?.join("installation.json");

    if !manifest.is_file() {
        let status = if script.is_file() {
            "已安装旧版汉化 · 可直接升级"
        } else {
            "未安装汉化"
        };
        return Ok(InstallationState {
            status: status.to_string(),
            bundled: false,
            custom_pack: false,
            custom_directory: String::new(),
        });
    }

    no_links(&manifest)?;
    let raw_text = fs::read_to_string(&manifest)?;
    let obj = parse_json_object(&raw_text, "installation.json").ok();

    let pack = obj
        .as_ref()
        .and_then(|m| m.get("pack"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let bundled = pack == "camp-buddy-scoutmaster";
    let custom_pack = pack == "folder";
    let custom_directory = obj
        .as_ref()
        .and_then(|m| m.get("custom_directory"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let damaged = || InstallationState {
        status: "安装记录损坏或不完整 · 可直接安装 / 修复，请确认资源模式".to_string(),
        bundled,
        custom_pack,
        custom_directory: custom_directory.clone(),
    };

    let Some(ref obj) = obj else {
        return Ok(damaged());
    };
    if !matches!(pack, "custom" | "camp-buddy-scoutmaster" | "folder") {
        return Ok(damaged());
    }
    let Some(hashes) = obj.get("files").and_then(Value::as_object) else {
        return Ok(damaged());
    };
    let Some(version) = obj.get("resource_version").and_then(Value::as_str) else {
        return Ok(damaged());
    };
    if parse_version(version).is_none() {
        return Ok(damaged());
    }

    let mut required = vec!["zz_live_translator.rpy"];
    if bundled {
        required.push("zz_live_translator_camp_buddy.rpy");
        required.push("live_translator/pretranslated.jsonl");
    }
    if custom_pack {
        required.push("live_translator/pretranslated.jsonl");
    }
    if required.iter().any(|k| !hashes.contains_key(*k)) {
        return Ok(damaged());
    }

    let mut changed = 0usize;
    for (key, value) in hashes {
        if !INSTALLED_FILES.contains(&key.as_str()) {
            continue;
        }
        let path = game_dir.join(key);
        no_links(&path)?;
        let Some(expected) = value.as_str() else {
            return Ok(damaged());
        };
        if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(damaged());
        }
        if !path.is_file() || !sha256_hex_file(&path)?.eq_ignore_ascii_case(expected) {
            changed += 1;
        }
    }

    let status = if changed == 0 {
        format!("已安装 · 资源 {version} · 文件完整")
    } else {
        format!("已安装 · 资源 {version} · {changed} 个文件需要修复")
    };
    Ok(InstallationState {
        status,
        bundled,
        custom_pack,
        custom_directory,
    })
}

pub fn sha256_hex_file(path: &Path) -> CoreResult<String> {
    let bytes = fs::read(path)?;
    Ok(sha256_hex_bytes(&bytes))
}

pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode_upper(hasher.finalize())
}
