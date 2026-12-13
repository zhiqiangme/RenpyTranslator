use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::config::{
    AppPaths, LEGACY_BUNDLED_FONT, bundled_protected_names, default_font, game_data_dir,
    manager_version, normalize_key, pack_protected_names, read_string, validate_game_root,
};
use crate::fs_guard::{
    BACKUP_ABSENT_FILE, atomic_write, atomic_write_bytes, is_inside, no_links, normalize_absolute,
    parse_json_object, read_json_object, transaction, trim_trailing_sep, write_json_object,
};
use crate::packs::{
    CUSTOM_FOLDER_PACK_ID, GENERIC_PACK_ID, is_valid_extra_script_name, detect_bundled_pack, LEGACY_CAMP_BUDDY_SCRIPT,
    load_bundled_packs,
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
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub config_corrupt: bool,
    #[serde(default)]
    pub config_missing: bool,
    #[serde(default)]
    pub update_available: bool,
    /// 当前安装记录的资源包标识（"custom" / "folder" / 内置包 id）；未安装或记录无法识别时为空。
    pub pack: String,
    pub bundled: bool,
    pub bundled_pack_id: Option<String>,
    /// 未安装汉化的目录按游戏特征唯一命中某个内置专属译文时返回，供界面自动预选。
    pub detected_pack_id: Option<String>,
    pub detection_reason: Option<String>,
    pub custom_pack: bool,
    pub custom_directory: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CacheStats {
    pub runtime_exists: bool,
    pub runtime_entries: usize,
    pub runtime_bytes: u64,
    pub pretranslated_exists: bool,
    pub pretranslated_entries: usize,
    pub pretranslated_bytes: u64,
    pub backup_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupEntry {
    pub id: String,
    pub created_at: String,
    pub files: Vec<String>,
    pub absent_files: Vec<String>,
    pub total_bytes: u64,
}

fn merge_protected_names(config: &mut Map<String, Value>, names: Vec<String>) -> CoreResult<()> {
    let existing = config
        .entry("protected_names")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| CoreError::user("保护人名必须是 JSON 字符串数组。"))?;
    let mut seen: HashSet<_> = existing
        .iter()
        .filter_map(Value::as_str)
        .map(|name| name.trim().to_lowercase())
        .collect();
    existing.extend(
        names
            .into_iter()
            .filter(|name| seen.insert(name.trim().to_lowercase()))
            .map(Value::String),
    );
    Ok(())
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
    let names = pack_protected_names(&root)?.unwrap_or_default();
    merge_with_names(&root, recursive, &names)
}

fn merge_with_names(directory: &Path, recursive: bool, names: &[String]) -> CoreResult<(String, usize)> {
    let root = validate_translation_directory(&directory.to_string_lossy())?;
    let mut files = Vec::new();
    collect_jsonl_files(&root, recursive, &mut files)?;
    merge_files(&root, files, names)
}

/// 正式包只合并当前发行清单中的分卷，覆盖安装遗留的旧分卷和用户文件不参与合并。
/// 源码开发目录、旧资源及用户选择的自定义包仍支持原有的递归读取方式。
pub fn merge_bundled(paths: &AppPaths, id: &str, names: &[String]) -> CoreResult<(String, usize)> {
    let root = paths.bundled_pack_dir(id);
    let index = paths.resources.join("release-files.json");
    no_links(&index)?;
    if !index.try_exists()? {
        return merge_with_names(&root, true, names);
    }
    let prefix = format!("Resources/translations/{id}/");
    let files = crate::release::read_index(&index)?.into_keys()
        .filter_map(|name| name.strip_prefix(&prefix)
            .filter(|rel| rel.to_ascii_lowercase().ends_with(".jsonl"))
            .map(|rel| root.join(rel)))
        .collect();
    merge_files(&root, files, names)
}

fn merge_files(root: &Path, mut files: Vec<PathBuf>, names: &[String]) -> CoreResult<(String, usize)> {
    files.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()));

    let mut seen = HashSet::<String>::new();
    let mut lines = Vec::<String>::new();

    for path in files {
        no_links(&path)?;
        let rel = path
            .strip_prefix(root)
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

            crate::pretranslate::parser::ensure_translation(&source, &translated, names)
                .map_err(|err| CoreError::user(format!("{rel}:{line_no} {}", err.explain())))?;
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

// 批量升级会直接传入旧配置路径。必须在校验和清理前把旧字体切换到可用的系统字体。
fn is_legacy_font(root: &Path, font: &str) -> CoreResult<bool> {
    let dir = root.join("game");
    let resolved = normalize_absolute(&dir.join(font.replace('\\', "/")))?;
    Ok(resolved.to_string_lossy().replace('\\', "/").eq_ignore_ascii_case(
        &dir.join(LEGACY_BUNDLED_FONT).to_string_lossy().replace('\\', "/")))
}

/// 与实际安装共用一套角色名单和分卷校验。仅修改传入的配置副本。
pub fn validate_pack_for_game(
    paths: &AppPaths,
    game_root: Option<&Path>,
    mut config: Map<String, Value>,
    selected_pack: Option<&crate::packs::BundledPack>,
    source_dir: Option<&Path>,
) -> CoreResult<usize> {
    let mut prev = Map::new();
    if let Some(root) = game_root {
        let file = game_data_dir(root)?.join("installation.json");
        no_links(&file)?;
        prev = read_json_object(&file).unwrap_or_default();
    }
    prepare_translations(paths, game_root, &mut config, &prev, selected_pack, source_dir)
        .map(|(_, count)| count)
}

fn prepare_translations(
    paths: &AppPaths,
    game_root: Option<&Path>,
    config: &mut Map<String, Value>,
    prev: &Map<String, Value>,
    selected_pack: Option<&crate::packs::BundledPack>,
    source_dir: Option<&Path>,
) -> CoreResult<(String, usize)> {
    let previous_pack = prev.get("pack").and_then(Value::as_str);
    let old_names = prev.get("pack_protected_names").or(config.get("pack_protected_names"))
        .and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>())
        .or_else(|| previous_pack.and_then(|id| bundled_protected_names(paths, id).ok()))
        .unwrap_or_default();
    // 通用或外置包仍可用于已知游戏。该游戏在清单中的角色始终受到保护。
    let identity = selected_pack.cloned().or_else(|| game_root.and_then(|root| detect_bundled_pack(paths, root)));
    let runtime_rules = identity.as_ref().map(|p| p.runtime.clone()).unwrap_or_default();
    config.insert("game_compatibility".into(), serde_json::json!(&runtime_rules));
    let mut names = match &identity {
        Some(p) => bundled_protected_names(paths, &p.id)?,
        None => Vec::new(),
    };
    if let Some(src) = &source_dir {
        names.extend(pack_protected_names(src)?.unwrap_or_default());
    }
    let mut seen_names = HashSet::new();
    names.retain(|name| seen_names.insert(name.to_lowercase()));
    if let Some(current) = config.get_mut("protected_names").and_then(Value::as_array_mut) {
        current.retain(|entry| !entry.as_str().is_some_and(|n| old_names.iter().any(|v| v.eq_ignore_ascii_case(n))
            && !seen_names.contains(&n.to_lowercase())));
    }
    merge_protected_names(config, names.clone())?;
    config.insert("pack_protected_names".into(), serde_json::json!(&names));
    let effective = crate::pretranslate::protected_names_from_config(config);
    if let Some(src) = source_dir {
        merge_with_names(src, true, &effective)
    } else if let Some(pack) = selected_pack {
        merge_bundled(paths, &pack.id, &effective)
    } else {
        Ok((String::new(), 0))
    }
}

/// 安装、升级或修复游戏汉化模组与译文，返回导入译文条数。
pub fn install(
    paths: &AppPaths,
    backups_root: &Path,
    root: &Path,
    mut config: Map<String, Value>,
    bundled_pack: Option<&str>,
    font: &str,
    custom_directory: Option<&str>,
) -> CoreResult<usize> {
    let bundled_id = bundled_pack.map(str::trim).filter(|s| !s.is_empty());
    if bundled_id.is_some() && custom_directory.is_some() {
        return Err(CoreError::user("内置译文和自定义汉化包不能同时安装。"));
    }
    let source_dir = match custom_directory {
        Some(raw) => Some(validate_translation_directory(raw)?),
        None => None,
    };

    let all_packs = if bundled_id.is_some() {
        load_bundled_packs(paths)?
    } else {
        load_bundled_packs(paths).unwrap_or_default()
    };
    let selected_pack = match bundled_id {
        Some(id) => Some(
            all_packs
                .iter()
                .find(|p| p.id == id)
                .cloned()
                .ok_or_else(|| CoreError::user(format!("未找到内置专属译文：{id}")))?,
        ),
        None => None,
    };

    let imports_translations = selected_pack.is_some() || source_dir.is_some();
    let script = fs::read_to_string(paths.bundled_game_script("zz_live_translator.rpy"))?;
    let mut selected_extra_scripts: Vec<(String, String)> = Vec::new();
    if let Some(ref pack) = selected_pack {
        for extra_name in &pack.extra_scripts {
            let content = fs::read_to_string(paths.bundled_game_script(extra_name))?;
            selected_extra_scripts.push((extra_name.clone(), content));
        }
    }

    let game_root = validate_game_root(&root.to_string_lossy())?;
    let prev_path = game_data_dir(&game_root)?.join("installation.json");
    no_links(&prev_path)?;
    let prev = read_json_object(&prev_path).unwrap_or_default();
    normalize_key(&mut config, "", false)?;
    crate::config::normalize_font_options(&mut config);
    let (merged_text, merged_count) = prepare_translations(
        paths, Some(&game_root), &mut config, &prev, selected_pack.as_ref(), source_dir.as_deref(),
    )?;

    let font_path = if font.trim().is_empty() || is_legacy_font(&game_root, font)? {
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

    let mut all_extra_scripts = vec![LEGACY_CAMP_BUDDY_SCRIPT.to_string()];
    if let Some(files) = prev.get("files").and_then(Value::as_object) {
        all_extra_scripts.extend(files.keys().filter(|name| is_valid_extra_script_name(name)).cloned());
    }
    all_extra_scripts.extend(selected_extra_scripts.iter().map(|(name, _)| name.clone()));
    all_extra_scripts.sort();
    all_extra_scripts.dedup();
    let mut target_seen = HashSet::new();
    let mut targets = Vec::new();
    for item in INSTALLED_FILES.iter().chain(LEGACY_BUNDLED_FONTS.iter()) {
        if target_seen.insert(item.to_ascii_lowercase()) {
            targets.push((*item).to_string());
        }
    }
    for extra in &all_extra_scripts {
        if target_seen.insert(extra.to_ascii_lowercase()) {
            targets.push(extra.clone());
        }
        let compiled = format!("{extra}c");
        if target_seen.insert(compiled.to_ascii_lowercase()) {
            targets.push(compiled);
        }
    }

    for (name, content) in &selected_extra_scripts {
        let target = game_root.join("game").join(name);
        no_links(&target)?;
        let owned = prev.get("files").and_then(Value::as_object).is_some_and(|files| files.contains_key(name));
        let compiled = game_root.join("game").join(format!("{name}c"));
        no_links(&compiled)?;
        if !owned && name != LEGACY_CAMP_BUDDY_SCRIPT
            && (target.exists() || compiled.exists()) && fs::read_to_string(&target).ok().as_ref() != Some(content) {
            return Err(CoreError::user(format!("专属脚本与已有文件同名，已保留原文件：{name}")));
        }
    }

    let resource_ver = paths.resource_version();

    transaction(backups_root, &game_root, &targets, || {
        let game_dir = game_root.join("game");
        let data_dir = game_data_dir(&game_root)?;

        atomic_write(&game_dir.join("zz_live_translator.rpy"), &script)?;
        let rpyc = game_dir.join("zz_live_translator.rpyc");
        if rpyc.exists() {
            fs::remove_file(&rpyc)?;
        }

        // 各游戏的专属屏幕独立安装；切换到无该屏幕的其他模式或游戏包时一并清除其编译缓存。
        for extra_name in &all_extra_scripts {
            let extra_path = game_dir.join(extra_name);
            let extra_compiled = game_dir.join(format!("{extra_name}c"));
            if let Some((_, content)) = selected_extra_scripts
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(extra_name))
            {
                atomic_write(&extra_path, content)?;
            } else if extra_path.exists() {
                fs::remove_file(&extra_path)?;
            }
            if extra_compiled.exists() {
                fs::remove_file(&extra_compiled)?;
            }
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

        let mut owned: Vec<String> = vec!["zz_live_translator.rpy".to_string()];
        for (extra_name, _) in &selected_extra_scripts {
            owned.push(extra_name.clone());
        }
        if imports_translations {
            owned.push("live_translator/pretranslated.jsonl".to_string());
        }

        let mut hashes = Map::new();
        for item in owned {
            let file_path = game_dir.join(&item);
            if file_path.is_file() {
                hashes.insert(item, Value::String(sha256_hex_file(&file_path)?));
            }
        }

        let pack = if let Some(ref bp) = selected_pack {
            bp.id.as_str()
        } else if source_dir.is_some() {
            CUSTOM_FOLDER_PACK_ID
        } else {
            GENERIC_PACK_ID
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
        manifest.insert("game_compatibility".into(), config["game_compatibility"].clone());
        manifest.insert("pack_protected_names".into(), config["pack_protected_names"].clone());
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

/// 无可用快照时只重建损坏的配置，保留游戏规则，不继承新游戏的模型和密钥。
pub fn reset_damaged_config(paths: &AppPaths, root: &Path) -> CoreResult<()> {
    let game = validate_game_root(&root.to_string_lossy())?;
    let mut cfg = crate::config::default_config(paths)?;
    cfg.insert("model".into(), Value::String(String::new()));
    let manifest = game_data_dir(&game)?.join("installation.json");
    no_links(&manifest)?;
    if let Ok(record) = read_json_object(&manifest) {
        if let Some(rules) = record.get("game_compatibility").filter(|v| v.is_object()) {
            cfg.insert("game_compatibility".into(), rules.clone());
        }
        if let Some(names) = record.get("pack_protected_names").filter(|v| v.is_array()) {
            cfg.insert("pack_protected_names".into(), names.clone());
        }
    }
    crate::config::apply_game_names(paths, &game, &mut cfg)?;
    if !inspect_installation(paths, &game)?.config_corrupt {
        return Err(CoreError::user("配置状态已变化，请重新读取游戏。"));
    }
    save_config(&paths.backups, &game, &cfg)
}

/// 卸载汉化；remove_data = false 时保留配置、缓存、预译文及用户自备文件。
pub fn uninstall(backups_root: &Path, root: &Path, remove_data: bool) -> CoreResult<()> {
    let game_root = validate_game_root(&root.to_string_lossy())?;
    let game_dir = game_root.join("game");
    let data_dir = game_data_dir(&game_root)?;

    let mut extra_scripts = Vec::new();
    let manifest_path = data_dir.join("installation.json");
    if manifest_path.is_file()
        && no_links(&manifest_path).is_ok()
        && let Ok(obj) = read_json_object(&manifest_path)
        && let Some(files) = obj.get("files").and_then(Value::as_object)
    {
        for key in files.keys() {
            if is_valid_extra_script_name(key) {
                extra_scripts.push(key.clone());
                extra_scripts.push(format!("{key}c"));
            }
        }
    }

    let targets: Vec<String> = if remove_data {
        let mut set = HashSet::new();
        let mut list = Vec::new();
        for item in INSTALLED_FILES
            .iter()
            .map(|s| (*s).to_string())
            .chain(extra_scripts)
        {
            if set.insert(item.clone()) {
                list.push(item);
            }
        }
        if data_dir.is_dir() {
            collect_relative_files(&game_dir, &data_dir, &mut set, &mut list)?;
        }
        list
    } else {
        let mut set = HashSet::new();
        let mut list = Vec::new();
        for item in [
            "zz_live_translator.rpy",
            "zz_live_translator.rpyc",
            "zz_live_translator_camp_buddy.rpy",
            "zz_live_translator_camp_buddy.rpyc",
            "live_translator/installation.json",
        ]
        .into_iter()
        .map(str::to_string)
        .chain(extra_scripts)
        {
            if set.insert(item.clone()) {
                list.push(item);
            }
        }
        list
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

/// 检查游戏目录中的安装记录与文件完整性；未安装汉化时顺带按游戏特征识别内置专属译文。
pub fn inspect_installation(paths: &AppPaths, root: &Path) -> CoreResult<InstallationState> {
    let game_root = validate_game_root(&root.to_string_lossy())?;
    let game_dir = game_root.join("game");
    let manifest = game_data_dir(&game_root)?.join("installation.json");
    let cfg_path = game_dir.join("live_translator/config.json");
    no_links(&cfg_path)?;
    let installed = crate::config::has_mod_files(&game_root);
    let config_missing = installed && !cfg_path.is_file();
    let repair_config = "已安装 · 配置缺失，需要修复。请恢复备份或重新配置";
    let config = if cfg_path.is_file() {
        // 拒绝访问等 IO 错误照常上报，只有能读到但无法解析的配置进入恢复模式。
        let bytes = fs::read(&cfg_path)?;
        std::str::from_utf8(&bytes).ok().and_then(|s| parse_json_object(s, "config.json").ok())
    } else {
        Some(Map::new())
    };
    let config_corrupt = config.is_none();

    if config_corrupt || !manifest.is_file() {
        let status = if config_corrupt {
            "config.json 损坏，已暂停安装和配置写入。请恢复备份，或修正配置后重新读取。"
        } else if config_missing {
            repair_config
        } else if installed {
            "已安装旧版汉化 · 可直接升级"
        } else {
            "未安装汉化"
        };
        let matched = if installed || config_corrupt {
            None
        } else {
            crate::packs::identify_bundled_pack(paths, &game_root)
        };
        return Ok(InstallationState {
            status: status.to_string(),
            installed,
            config_corrupt,
            config_missing,
            update_available: false,
            pack: String::new(),
            bundled: false,
            bundled_pack_id: None,
            detected_pack_id: matched.as_ref().map(|(p, _)| p.id.clone()),
            detection_reason: matched.map(|(_, why)| why),
            custom_pack: false,
            custom_directory: String::new(),
        });
    }

    no_links(&manifest)?;
    let raw_text = fs::read_to_string(&manifest)?;
    let obj = parse_json_object(&raw_text, "installation.json").ok();

    let all_packs = load_bundled_packs(paths).unwrap_or_default();
    let pack = obj
        .as_ref()
        .and_then(|m| m.get("pack"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let matched_bundled = all_packs.iter().find(|p| p.id == pack);
    let bundled = matched_bundled.is_some();
    let bundled_pack_id = matched_bundled.map(|p| p.id.clone());
    let custom_pack = pack == CUSTOM_FOLDER_PACK_ID;
    let known_pack = pack == GENERIC_PACK_ID || custom_pack || bundled;
    let normalized_pack = if known_pack {
        pack.to_string()
    } else {
        String::new()
    };
    let custom_directory = obj
        .as_ref()
        .and_then(|m| m.get("custom_directory"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let damaged = || InstallationState {
        installed,
        config_corrupt,
        config_missing,
        update_available: false,
        status: "安装记录损坏或不完整 · 可直接安装 / 修复，请确认资源模式".to_string(),
        pack: normalized_pack.clone(),
        bundled,
        bundled_pack_id: bundled_pack_id.clone(),
        detected_pack_id: None,
        detection_reason: None,
        custom_pack,
        custom_directory: custom_directory.clone(),
    };

    if config_missing {
        return Ok(InstallationState {
            status: repair_config.to_string(),
            ..damaged()
        });
    }
    let Some(ref obj) = obj else {
        return Ok(damaged());
    };
    if !known_pack {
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

    let mut required: Vec<&str> = vec!["zz_live_translator.rpy"];
    if matched_bundled.is_some() {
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
        if !INSTALLED_FILES.contains(&key.as_str()) && !is_valid_extra_script_name(key) {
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

    let configured_font = config
        .and_then(|cfg| read_string(&cfg, "font").ok()).unwrap_or_default();
    let legacy_font = !configured_font.is_empty() && is_legacy_font(&game_root, &configured_font)?;
    if !legacy_font && !configured_font.is_empty() && !game_dir.join(&configured_font).is_file() {
        changed += 1;
    }
    // 历史版本没有独立包版本号。比较实际可安装内容，另一个游戏的更新不会影响本游戏。
    let mut outdated = legacy_font || hashes.get("zz_live_translator.rpy").and_then(Value::as_str)
        != sha256_hex_file(&paths.bundled_game_script("zz_live_translator.rpy")).ok().as_deref();
    if let Some(bp) = matched_bundled {
        let (merged, _) = merge_bundled(paths, &bp.id, &[])?;
        outdated |= hashes.get("live_translator/pretranslated.jsonl").and_then(Value::as_str)
            != Some(sha256_hex_bytes(merged.as_bytes()).as_str());
        outdated |= hashes.keys().any(|n| is_valid_extra_script_name(n) && !bp.extra_scripts.contains(n));
        for n in &bp.extra_scripts {
            outdated |= hashes.get(n).and_then(Value::as_str) != sha256_hex_file(&paths.bundled_game_script(n)).ok().as_deref();
        }
    }
    let detected = if matched_bundled.is_none() { detect_bundled_pack(paths, &game_root) } else { None };
    if let Some(bp) = matched_bundled.or(detected.as_ref()) {
        outdated |= obj.get("game_compatibility") != Some(&serde_json::json!(&bp.runtime));
        let required = bundled_protected_names(paths, &bp.id)?;
        let old = obj.get("pack_protected_names");
        if custom_pack {
            // 自定义包可再加入自己的角色。额外名字不是资源过期的证据。
            outdated |= required.iter().any(|name| !old.and_then(Value::as_array)
                .is_some_and(|names| names.iter().any(|v| v.as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))));
        } else {
            outdated |= old != Some(&serde_json::json!(required));
        }
    }
    if !matched_bundled.is_some_and(|p| p.extra_scripts.iter().any(|s| s == LEGACY_CAMP_BUDDY_SCRIPT)) {
        for n in [LEGACY_CAMP_BUDDY_SCRIPT.to_string(), format!("{LEGACY_CAMP_BUDDY_SCRIPT}c")] {
            if game_dir.join(n).is_file() { changed += 1; }
        }
    }
    let status = if changed > 0 {
        format!("已安装 · 资源 {version} · {changed} 个文件需要修复")
    } else if outdated {
        format!("已安装 · 资源 {version} · 文件完整 · 可升级")
    } else {
        format!("已安装 · 资源 {version} · 文件完整")
    };
    Ok(InstallationState {
        status,
        installed,
        config_corrupt,
        config_missing,
        update_available: outdated && changed == 0,
        pack: normalized_pack,
        bundled,
        bundled_pack_id,
        detected_pack_id: None,
        detection_reason: None,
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

fn count_jsonl_file(path: &Path) -> CoreResult<(bool, usize, u64)> {
    if !path.exists() {
        return Ok((false, 0, 0));
    }
    no_links(path)?;
    if !path.is_file() {
        return Ok((false, 0, 0));
    }
    let bytes = fs::metadata(path)?.len();
    let file = fs::File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut buf = Vec::with_capacity(512);
    let mut count = 0usize;
    loop {
        buf.clear();
        let read = reader.read_until(b'\n', &mut buf)?;
        if read == 0 {
            break;
        }
        let slice = buf.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&buf);
        if slice.iter().any(|b| !b.is_ascii_whitespace()) {
            count += 1;
        }
    }
    Ok((true, count, bytes))
}

/// 统计当前游戏的运行时缓存、预翻译包条数与体积，以及可用备份快照数量。
pub fn inspect_cache_stats(backups_root: &Path, root: &Path) -> CoreResult<CacheStats> {
    let data_dir = game_data_dir(root)?;
    let (runtime_exists, runtime_entries, runtime_bytes) =
        count_jsonl_file(&data_dir.join("cache.jsonl"))?;
    let (pretranslated_exists, pretranslated_entries, pretranslated_bytes) =
        count_jsonl_file(&data_dir.join("pretranslated.jsonl"))?;
    let backup_count = list_backups(backups_root, root)
        .map(|items| items.len())
        .unwrap_or(0);

    Ok(CacheStats {
        runtime_exists,
        runtime_entries,
        runtime_bytes,
        pretranslated_exists,
        pretranslated_entries,
        pretranslated_bytes,
        backup_count,
    })
}

fn collect_backup_files(
    backup_dir: &Path,
    cur: &Path,
    files: &mut Vec<String>,
    total_bytes: &mut u64,
) -> CoreResult<()> {
    no_links(cur)?;
    for entry in fs::read_dir(cur)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_backup_files(backup_dir, &path, files, total_bytes)?;
        } else {
            no_links(&path)?;
            let Ok(rel) = path.strip_prefix(backup_dir) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if rel_str.eq_ignore_ascii_case("target.txt")
                || rel_str.eq_ignore_ascii_case(BACKUP_ABSENT_FILE)
            {
                continue;
            }
            *total_bytes = total_bytes.saturating_add(entry.metadata()?.len());
            files.push(rel_str);
        }
    }
    Ok(())
}

fn legacy_absent_files(backup_dir: &Path, files: &HashSet<String>) -> Vec<String> {
    const MANIFEST: &str = "live_translator/installation.json";
    const CONFIG: &str = "live_translator/config.json";
    const PRETRANSLATED: &str = "live_translator/pretranslated.jsonl";
    if !files.contains("zz_live_translator.rpy") || !files.contains(MANIFEST) {
        return Vec::new();
    }
    let Ok(manifest) = read_json_object(&backup_dir.join(MANIFEST)) else {
        return Vec::new();
    };
    let pack = manifest.get("pack").and_then(Value::as_str);
    if !matches!(pack, Some("custom" | "folder")) {
        return Vec::new();
    }
    let mut candidates = vec![
        "zz_live_translator_camp_buddy.rpy",
        "zz_live_translator_camp_buddy.rpyc",
    ];
    // 普通卸载的旧备份也包含安装记录，但不会备份配置和预译文。
    if pack == Some("custom") && files.contains(CONFIG) {
        candidates.push(PRETRANSLATED);
    }
    candidates
        .into_iter()
        .filter(|path| !files.contains(*path))
        .map(str::to_string)
        .collect()
}

fn backup_contents(backup_dir: &Path) -> CoreResult<(Vec<String>, Vec<String>, u64)> {
    let mut files = Vec::new();
    let mut total_bytes = 0;
    collect_backup_files(backup_dir, backup_dir, &mut files, &mut total_bytes)?;
    let mut seen: HashSet<String> = files.iter().map(|path| path.to_lowercase()).collect();
    let absent_path = backup_dir.join(BACKUP_ABSENT_FILE);
    let mut absent_files = if absent_path.try_exists()? {
        let raw = fs::read_to_string(&absent_path)?;
        serde_json::from_str::<Vec<String>>(&raw)
            .map_err(|_| CoreError::user("备份中的文件状态记录损坏。"))?
    } else {
        legacy_absent_files(backup_dir, &seen)
    };
    for path in &absent_files {
        if path.contains(['\\', ':', '\0'])
            || path
                .split('/')
                .any(|part| part.is_empty() || part.ends_with(['.', ' ']))
            || !seen.insert(path.to_lowercase())
        {
            return Err(CoreError::user("备份中的文件状态记录无效。"));
        }
    }
    files.sort();
    absent_files.sort();
    Ok((files, absent_files, total_bytes))
}

fn backup_matches_game(backup_dir: &Path, game_root: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(backup_dir.join("target.txt")) else {
        return false;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let norm_backup = normalize_absolute(Path::new(trimmed))
        .map(|p| trim_trailing_sep(&p))
        .unwrap_or_else(|_| PathBuf::from(trimmed));
    norm_backup
        .to_string_lossy()
        .eq_ignore_ascii_case(&game_root.to_string_lossy())
}

/// 列出指定游戏有文件可还原或可移除的快照（按时间倒序）。
pub fn list_backups(backups_root: &Path, root: &Path) -> CoreResult<Vec<BackupEntry>> {
    let game_root = validate_game_root(&root.to_string_lossy())?;
    if !backups_root.is_dir() {
        return Ok(Vec::new());
    }
    no_links(backups_root)?;

    let mut items: Vec<(SystemTime, BackupEntry)> = Vec::new();
    for entry in fs::read_dir(backups_root)? {
        let Ok(entry) = entry else {
            continue;
        };
        let dir = entry.path();
        if !dir.is_dir() || no_links(&dir).is_err() {
            continue;
        }
        if !backup_matches_game(&dir, &game_root) {
            continue;
        }

        let Ok((files, absent_files, total_bytes)) = backup_contents(&dir) else {
            continue;
        };
        if files.is_empty() && absent_files.is_empty() {
            continue;
        }

        let id = entry.file_name().to_string_lossy().to_string();
        let created = entry
            .metadata()
            .ok()
            .and_then(|m| m.created().or_else(|_| m.modified()).ok())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let created_at = DateTime::<Local>::from(created)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();

        items.push((
            created,
            BackupEntry {
                id,
                created_at,
                files,
                absent_files,
                total_bytes,
            },
        ));
    }

    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.id.cmp(&a.1.id)));
    Ok(items.into_iter().map(|(_, item)| item).collect())
}

/// 从指定历史快照事务化恢复当前游戏的文件（恢复前同样检查运行中进程并自动备份当前文件）。
pub fn restore_backup(backups_root: &Path, root: &Path, backup_id: &str) -> CoreResult<usize> {
    let game_root = validate_game_root(&root.to_string_lossy())?;
    let trimmed_id = backup_id.trim();
    let mut comps = Path::new(trimmed_id).components();
    let valid_single_seg = matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none();
    if trimmed_id.is_empty()
        || !valid_single_seg
        || trimmed_id.contains(['/', '\\', ':'])
    {
        return Err(CoreError::user("无效的备份标识。"));
    }

    no_links(backups_root)?;
    let backup_dir = backups_root.join(trimmed_id);
    if !backup_dir.is_dir() {
        return Err(CoreError::user("所选备份快照已不存在，请刷新列表后重试。"));
    }
    no_links(&backup_dir)?;

    if !backup_matches_game(&backup_dir, &game_root) {
        return Err(CoreError::user("所选备份不属于当前游戏目录。"));
    }

    let (rel_files, mut absent_files, _) = backup_contents(&backup_dir)?;
    if let Some(cfg) = rel_files.iter().find(|p| p.eq_ignore_ascii_case("live_translator/config.json")) {
        read_json_object(&backup_dir.join(cfg)).map_err(|_| CoreError::user(
            "此快照中的 config.json 无法读取或已损坏，请选择其他快照。"
        ))?;
    }
    if rel_files.is_empty() && absent_files.is_empty() {
        return Err(CoreError::user("所选备份不包含可恢复的文件。"));
    }

    let game_dir = game_root.join("game");
    let mut seen_targets: HashSet<String> = rel_files
        .iter()
        .chain(&absent_files)
        .map(|path| path.to_lowercase())
        .collect();

    // 完整安装快照可能早于新增附属脚本。只清理当前安装记录中确实认领的文件。
    if seen_targets.contains("live_translator/installation.json") {
        let manifest = game_dir.join("live_translator/installation.json");
        no_links(&manifest)?;
        if let Ok(record) = read_json_object(&manifest)
            && let Some(files) = record.get("files").and_then(Value::as_object) {
            for n in files.keys().filter(|n| is_valid_extra_script_name(n)) {
                if seen_targets.insert(n.to_ascii_lowercase()) {
                    absent_files.push(n.clone());
                    if seen_targets.insert(format!("{n}c").to_ascii_lowercase()) { absent_files.push(format!("{n}c")); }
                }
            }
        }
    }

    // 旧快照可能没有字节码。恢复源码时清理当前缓存，已备份的字节码随快照还原。
    for rel in &rel_files {
        if rel.to_ascii_lowercase().ends_with(".rpy") {
            let compiled = format!("{rel}c");
            if seen_targets.insert(compiled.to_lowercase()) {
                absent_files.push(compiled);
            }
        }
    }
    let tx_targets: Vec<String> = rel_files.iter().chain(&absent_files).cloned().collect();
    for rel in &tx_targets {
        let dst = normalize_absolute(&game_dir.join(rel))?;
        if !is_inside(&game_dir, &dst) || dst == game_dir {
            return Err(CoreError::user("备份中包含非法目标路径。"));
        }
        no_links(&dst)?;
        if dst.is_dir() {
            return Err(CoreError::user("备份中的文件路径已被文件夹占用。"));
        }
    }

    transaction(backups_root, &game_root, &tx_targets, || {
        let mut changed_count = rel_files.len();
        for rel in &rel_files {
            let src = backup_dir.join(rel);
            no_links(&src)?;
            atomic_write_bytes(&game_dir.join(rel), &fs::read(&src)?)?;
        }
        for rel in &absent_files {
            let target = game_dir.join(rel);
            if target.is_file() {
                fs::remove_file(&target)?;
                changed_count += 1;
            }
        }
        Ok(changed_count)
    })
}
