use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{AppPaths, game_data_dir, validate_game_root};
use crate::fs_guard::{atomic_write, is_inside, no_links, normalize_absolute, trim_trailing_sep};
use crate::install::merge_translations;
use crate::pretranslate::extractor::load_jsonl_ordered;
use crate::{CoreError, CoreResult};

#[derive(Debug, Clone, Deserialize)]
pub struct ExportPackOptions {
    pub custom_output_dir: Option<String>,
    pub merge_existing_pretranslated: bool,
    pub merge_existing_cache: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportPackResult {
    pub output_dir: String,
    pub jsonl_path: String,
    pub total_entries: usize,
    pub draft_entries: usize,
    pub merged_existing_entries: usize,
}

pub(super) fn sanitize_folder_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            out.push(ch);
        } else if (ch.is_whitespace() || ch == '.') && !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches(['-', '_']);
    if trimmed.is_empty() {
        "renpy-game".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn resolve_standalone_pack_dir(
    paths: &AppPaths,
    valid_game_root: &Path,
    game_name: &str,
    custom_output_dir: Option<&str>,
) -> CoreResult<PathBuf> {
    let slug = sanitize_folder_slug(game_name);
    let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
    let folder_name = format!("{slug}-{stamp}");

    let raw_custom = custom_output_dir.unwrap_or("").trim().trim_matches('"');
    let base = if raw_custom.is_empty() {
        paths.pretranslate_packs_dir()
    } else {
        trim_trailing_sep(&normalize_absolute(Path::new(raw_custom))?)
    };
    no_links(&base)?;
    if is_inside(valid_game_root, &base) {
        return Err(CoreError::user(
            "独立预译文副本不能导出到游戏目录内部，请选择游戏目录之外的文件夹。",
        ));
    }
    // 安装器会递归合并目录。每次使用同级的新目录，不能在旧包内部嵌套另一个包。
    for parent in base.ancestors() {
        if parent.join("pretranslated.jsonl").is_file() || parent.join("protected-names.json").is_file() {
            return Err(CoreError::user("输出位置位于已有汉化包中，请选择包外的父目录。"));
        }
    }
    fs::create_dir_all(&base)?;
    no_links(&base)?;
    for entry in fs::read_dir(&base)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl")) {
            return Err(CoreError::user("输出目录含有 JSONL，请选择独立的副本存放目录。"));
        }
    }
    create_export_dir(&base, &folder_name)
}

/// 通过创建目录取得本次导出的独占位置，避免重复或并发导出覆盖已编辑文件。
pub(super) fn create_export_dir(base: &Path, folder_name: &str) -> CoreResult<PathBuf> {
    for seq in 1..=999 {
        let target = if seq == 1 { base.join(folder_name) } else { base.join(format!("{folder_name}-{seq}")) };
        match fs::create_dir(&target) {
            Ok(()) => return Ok(target),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(CoreError::user("同名副本过多，请稍后重试。"))
}

/// 生成独立预译文副本目录（标准 `.jsonl`），并通过现有 `install::merge_translations` 严格校验。
pub fn generate_standalone_pack(
    paths: &AppPaths,
    game_root: &Path,
    game_name: &str,
    draft_map: &HashMap<String, String>,
    ordered_sources: &[String],
    options: &ExportPackOptions,
) -> CoreResult<ExportPackResult> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let data_dir = game_data_dir(&valid_root)?;

    let cfg = crate::config::load_game_config(paths, &valid_root)?;
    let names = super::protected_names_from_config(&cfg);
    // 合并优先级：运行时缓存（自动剔除英文原样回显）< 原游戏已有预译文 < 本次预译文草稿。
    let mut merged: HashMap<String, String> = HashMap::new();
    let mut existing_order: Vec<String> = Vec::new();

    if options.merge_existing_cache {
        let cache_entries = super::extractor::load_ordered_with_names(&data_dir.join("cache.jsonl"), true, &names)?;
        for (src, tr) in cache_entries {
            if !merged.contains_key(&src) {
                existing_order.push(src.clone());
            }
            merged.insert(src, tr);
        }
    }

    if options.merge_existing_pretranslated {
        let pre_entries = load_jsonl_ordered(&data_dir.join("pretranslated.jsonl"), false)?;
        for (src, tr) in pre_entries {
            if !merged.contains_key(&src) {
                existing_order.push(src.clone());
            }
            merged.insert(src, tr);
        }
    }

    let existing_before_draft = merged.len();

    let mut applied_draft = 0usize;
    for (src, tr) in draft_map {
        if src.trim().is_empty() || tr.trim().is_empty() {
            continue;
        }
        merged.insert(src.clone(), tr.clone());
        applied_draft += 1;
    }

    if merged.is_empty() {
        return Err(CoreError::user(
            "当前没有可导出的译文，请先导入草稿或勾选合并游戏已有预译文/缓存。",
        ));
    }

    // 保持稳定可读的行顺序：优先按提取队列顺序输出，其次保留原游戏顺序，最后按字典序输出其余条目。
    let mut final_order = Vec::<String>::with_capacity(merged.len());
    let mut emitted = std::collections::HashSet::<String>::with_capacity(merged.len());

    for src in ordered_sources {
        if merged.contains_key(src) && emitted.insert(src.clone()) {
            final_order.push(src.clone());
        }
    }
    for src in existing_order {
        if merged.contains_key(&src) && emitted.insert(src.clone()) {
            final_order.push(src);
        }
    }
    let mut leftover: Vec<String> = merged
        .keys()
        .filter(|k| !emitted.contains(*k))
        .cloned()
        .collect();
    leftover.sort();
    final_order.extend(leftover);

    let mut jsonl_lines = Vec::<String>::with_capacity(final_order.len());
    for src in &final_order {
        if let Some(tr) = merged.get(src) {
            super::parser::ensure_translation(src, tr, &names)?;
            let line = serde_json::to_string(&json!({
                "source": src,
                "translation": tr,
            }))
            .map_err(|e| CoreError::Other(e.to_string()))?;
            jsonl_lines.push(line);
        }
    }
    let mut body = jsonl_lines.join("\n");
    body.push('\n');

    let out_dir = resolve_standalone_pack_dir(
        paths,
        &valid_root,
        game_name,
        options.custom_output_dir.as_deref(),
    )?;
    let jsonl_path = out_dir.join("pretranslated.jsonl");
    atomic_write(&jsonl_path, &body)?;

    atomic_write(&out_dir.join("protected-names.json"), &serde_json::to_string_pretty(&names).map_err(|e| CoreError::Other(e.to_string()))?)?;

    // 写入简短说明文件（非 .jsonl，不影响 merge_translations，方便用户备份与分享）。
    let readme = format!(
        "Ren'Py 预译文汉化包副本\n游戏：{game_name}\n生成时间：{}\n总计译文：{} 条（本次草稿 {} 条，合并已有 {} 条）\n\n使用方式：\n将本文件夹直接拖入 Ren'Py 汉化管理器窗口，或在「游戏管理」页选择「自定义汉化包」指向此目录并点击安装。\n",
        Local::now().format("%Y-%m-%d %H:%M:%S"),
        jsonl_lines.len(),
        applied_draft,
        existing_before_draft,
    );
    let _ = atomic_write(&out_dir.join("README.txt"), &readme);

    // 直接复用安装器严格校验，确保生成的副本 100% 可一键安装。
    let (_, verified_count) = merge_translations(&out_dir, true)?;

    Ok(ExportPackResult {
        output_dir: out_dir.to_string_lossy().to_string(),
        jsonl_path: jsonl_path.to_string_lossy().to_string(),
        total_entries: verified_count,
        draft_entries: applied_draft,
        merged_existing_entries: existing_before_draft,
    })
}
