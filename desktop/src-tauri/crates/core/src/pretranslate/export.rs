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

fn sanitize_folder_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            out.push(ch);
        } else if ch.is_whitespace() || ch == '.' {
            if !out.ends_with('-') {
                out.push('-');
            }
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
    let mut target = if raw_custom.is_empty() {
        paths.pretranslate_packs_dir().join(&folder_name)
    } else {
        let base = trim_trailing_sep(&normalize_absolute(Path::new(raw_custom))?);
        no_links(&base)?;
        if base.exists() {
            if !base.is_dir() {
                return Err(CoreError::user("所选输出路径不是文件夹。"));
            }
            // 绝不覆盖已有目录中的文件：若用户选择的目录已有内容，自动在其下创建时间戳子目录。
            let has_entries = fs::read_dir(&base)
                .map(|mut it| it.next().is_some())
                .unwrap_or(true);
            if has_entries {
                base.join(&folder_name)
            } else {
                base
            }
        } else {
            base
        }
    };

    if is_inside(valid_game_root, &target) {
        return Err(CoreError::user(
            "独立预译文副本不能导出到游戏目录内部，请选择游戏目录之外的文件夹。",
        ));
    }

    // 同一秒重复导出时自动追加序号，避免覆盖前次生成的副本。
    if target.exists() {
        let has_entries = fs::read_dir(&target)
            .map(|mut it| it.next().is_some())
            .unwrap_or(true);
        if has_entries {
            let parent = target
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| paths.pretranslate_packs_dir());
            let stem = target
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&folder_name)
                .to_string();
            for seq in 2..=999 {
                let candidate = parent.join(format!("{stem}-{seq}"));
                if !candidate.exists() {
                    target = candidate;
                    break;
                }
            }
        }
    }

    no_links(&target)?;
    fs::create_dir_all(&target)?;
    no_links(&target)?;
    Ok(target)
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

    // 合并优先级：运行时缓存（自动剔除英文原样回显）< 原游戏已有预译文 < 本次预译文草稿。
    let mut merged: HashMap<String, String> = HashMap::new();
    let mut existing_order: Vec<String> = Vec::new();

    if options.merge_existing_cache {
        let cache_entries = load_jsonl_ordered(&data_dir.join("cache.jsonl"), true)?;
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

    let cfg = crate::config::load_game_config(paths, &valid_root)?;
    let names = super::protected_names_from_config(&cfg);
    let mut jsonl_lines = Vec::<String>::with_capacity(final_order.len());
    for src in &final_order {
        if let Some(tr) = merged.get(src) {
            super::parser::ensure_names(src, tr, &names)?;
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
