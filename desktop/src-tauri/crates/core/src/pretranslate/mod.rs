pub mod export;
pub mod extractor;
pub mod parser;
pub mod prompt;
pub mod rpa;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::config::{AppPaths, game_data_dir, validate_game_root};
use crate::fs_guard::{atomic_write, is_inside, no_links, normalize_absolute, trim_trailing_sep};
use crate::pretranslate::export::{ExportPackOptions, ExportPackResult, generate_standalone_pack};
use crate::pretranslate::extractor::{
    ExtractStats, QueueItem, extract_game_queue_with_paths, import_queue_from_file, load_jsonl_map,
    load_ordered_with_names,
};
use crate::pretranslate::parser::{ParsePreview, QualityWarning, parse_and_validate, validate_entry};
use crate::pretranslate::prompt::{ExportChunksResult, build_chunk_prompt, export_chunks_to_dir};
use crate::{CoreError, CoreResult};

pub const DEFAULT_CHUNK_SIZE: usize = 120;
pub const MIN_CHUNK_SIZE: usize = 50;
pub const MAX_CHUNK_SIZE: usize = 300;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PretranslateSessionMeta {
    pub game_root: String,
    pub game_name: String,
    pub chunk_size: usize,
    pub include_already_translated: bool,
    pub extracted_at: String,
    pub stats: ExtractStats,
    pub detected_characters: Vec<String>,
    pub protected_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChunkSummary {
    /// 0-based 分片序号
    pub chunk_index: usize,
    /// 1-based 起始与结束条目编号
    pub start_index: usize,
    pub end_index: usize,
    pub total: usize,
    pub translated: usize,
    pub warning_count: usize,
    pub file_hint: String,
    /// `"empty"` | `"partial"` | `"done"` | `"warning"`
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PretranslateSessionView {
    pub queue_id: String,
    pub exists: bool,
    pub game_root: String,
    pub game_name: String,
    pub workspace_dir: String,
    pub chunk_size: usize,
    pub include_already_translated: bool,
    pub extracted_at: String,
    pub stats: ExtractStats,
    pub detected_characters: Vec<String>,
    pub protected_names: Vec<String>,
    pub total_items: usize,
    pub translated_count: usize,
    pub draft_total_count: usize,
    pub game_pretranslated_count: usize,
    pub game_cache_count: usize,
    pub default_pack_root: String,
    pub chunks: Vec<ChunkSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChunkItemView {
    #[serde(flatten)]
    pub item: QueueItem,
    pub translation: String,
    pub draft_revision: String,
    pub warnings: Vec<QualityWarning>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChunkDetail {
    pub queue_id: String,
    pub chunk_index: usize,
    pub start_index: usize,
    pub end_index: usize,
    pub items: Vec<ChunkItemView>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DraftEntryInput {
    pub source: String,
    pub translation: String,
}

/// 仅供桌面提交使用。磁盘上的 JSONL 仍只有原文和译文。
#[derive(Debug, Deserialize)]
pub struct DraftChange {
    #[serde(flatten)]
    pub entry: DraftEntryInput,
    pub draft_revision: String,
}

// 草稿不能保存空译文，空版本专指预览时还没有该条草稿。
fn draft_revision(draft: &HashMap<String, String>, source: &str) -> String {
    draft.get(source).map(|text| hex::encode(Sha256::digest(text.as_bytes()))).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct CommitDraftResult {
    pub saved_count: usize,
    pub skipped_empty_count: usize,
    pub session: PretranslateSessionView,
}

pub fn clamp_chunk_size(raw: usize) -> usize {
    if raw == 0 {
        DEFAULT_CHUNK_SIZE
    } else {
        raw.clamp(MIN_CHUNK_SIZE, MAX_CHUNK_SIZE)
    }
}

pub fn extract_game_display_name(game_root: &Path) -> String {
    if let Some(title) = crate::packs::display_title(game_root) { return title; }
    game_root
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Ren'Py 游戏")
        .to_string()
}

pub fn protected_names_from_config(config: &Map<String, Value>) -> Vec<String> {
    configured_protected_names(config).unwrap_or_default()
}

fn configured_protected_names(config: &Map<String, Value>) -> Option<Vec<String>> {
    let arr = config.get("protected_names")?.as_array()?;
    Some(
        arr.iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
    )
}

/// 根据游戏根目录的规范化小写哈希定位持久化的预译文工作区目录。
pub fn workspace_dir_for_game(paths: &AppPaths, game_root: &Path) -> CoreResult<PathBuf> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    Ok(workspace_path(paths, &valid_root))
}

fn workspace_path(paths: &AppPaths, valid_root: &Path) -> PathBuf {
    let lowered = valid_root.to_string_lossy().to_ascii_lowercase();
    let mut hasher = Sha256::new();
    hasher.update(lowered.as_bytes());
    let hash_hex = hex::encode(hasher.finalize());
    paths.pretranslate_workspaces_dir().join(&hash_hex[..16])
}

/// 搬家后旧路径可能不存在。将工作区复制到新位置，保留旧稿且绝不合并覆盖目标。
pub fn reconnect_workspace(paths: &AppPaths, previous: &Path, current: &Path) -> CoreResult<()> {
    let previous = crate::fs_guard::normalize_absolute(previous)?;
    let current = validate_game_root(&current.to_string_lossy())?;
    let old = workspace_path(paths, &previous);
    let new = workspace_path(paths, &current);
    no_links(&old)?;
    no_links(&new)?;
    if new.try_exists()? && (!new.is_dir() || fs::read_dir(&new)?.next().is_some()) {
        return Err(CoreError::user("当前目录已有预译文工作区，不能覆盖。"));
    }
    // 旧版重置会删除元数据，仅保留按原游戏路径哈希定位的 draft.jsonl。
    let mut meta = load_session_meta(&old)?;
    if let Some(record) = &meta {
        if !record.game_root.eq_ignore_ascii_case(&previous.to_string_lossy()) {
            return Err(CoreError::user("旧工作区的目录记录不匹配。"));
        }
    } else if load_draft_map(&old)?.is_empty() {
        return Err(CoreError::user("该历史目录没有预译文工作区。"));
    }
    let stage = paths.pretranslate_workspaces_dir().join(uuid::Uuid::new_v4().simple().to_string());
    fs::create_dir(&stage)?;
    let result = (|| {
        for name in ["queue.json", "draft.jsonl"] {
            let file = old.join(name);
            no_links(&file)?;
            if file.is_file() { fs::copy(file, stage.join(name))?; }
        }
        if let Some(record) = &mut meta {
            record.game_root = current.to_string_lossy().into_owned();
            record.game_name = extract_game_display_name(&current);
            save_session_meta(&stage, record)?;
        }
        // Windows 不允许重命名到已有目录。remove_dir 只会移除仍然为空的目录。
        if new.try_exists()? {
            fs::remove_dir(&new)?;
        }
        fs::rename(&stage, &new)?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_dir_all(&stage); }
    result
}

fn session_meta_path(ws: &Path) -> PathBuf {
    ws.join("session.json")
}

fn queue_path(ws: &Path) -> PathBuf {
    ws.join("queue.json")
}

fn draft_path(ws: &Path) -> PathBuf {
    ws.join("draft.jsonl")
}

pub fn load_session_meta(ws: &Path) -> CoreResult<Option<PretranslateSessionMeta>> {
    let path = session_meta_path(ws);
    if !path.is_file() {
        return Ok(None);
    }
    no_links(&path)?;
    let raw = fs::read_to_string(&path)?;
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let meta: PretranslateSessionMeta =
        serde_json::from_str(clean).map_err(|_| CoreError::user("预译文会话元数据损坏，请重新扫描提取。"))?;
    Ok(Some(meta))
}

pub fn save_session_meta(ws: &Path, meta: &PretranslateSessionMeta) -> CoreResult<()> {
    no_links(ws)?;
    fs::create_dir_all(ws)?;
    no_links(ws)?;
    let body = serde_json::to_string_pretty(meta).map_err(|e| CoreError::Other(e.to_string()))?
        + "\n";
    atomic_write(&session_meta_path(ws), &body)
}

pub fn load_queue(ws: &Path) -> CoreResult<Vec<QueueItem>> {
    let path = queue_path(ws);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    no_links(&path)?;
    let raw = fs::read_to_string(&path)?;
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let items: Vec<QueueItem> =
        serde_json::from_str(clean).map_err(|_| CoreError::user("待译队列文件损坏，请重新扫描提取。"))?;
    Ok(items)
}

pub fn save_queue(ws: &Path, items: &[QueueItem]) -> CoreResult<()> {
    no_links(ws)?;
    fs::create_dir_all(ws)?;
    no_links(ws)?;
    let body = serde_json::to_string(items).map_err(|e| CoreError::Other(e.to_string()))?;
    atomic_write(&queue_path(ws), &body)
}

pub fn load_draft_map(ws: &Path) -> CoreResult<HashMap<String, String>> {
    // 草稿是玩家的原始编辑。容错跳行后整份重写会永久丢失可修复的内容。
    let path = draft_path(ws);
    no_links(&path)?;
    let mut draft = HashMap::new();
    if !path.try_exists()? {
        return Ok(draft);
    }
    let file = fs::File::open(&path)?;
    use std::io::BufRead;
    for (idx, line) in std::io::BufReader::new(file).lines().enumerate() {
        let invalid = || CoreError::user(format!(
            "草稿第 {} 行读取失败、格式不正确或原文重复。已停止覆盖，请备份后修复：{}",
            idx + 1, path.display()
        ));
        let raw = line.map_err(|_| invalid())?;
        let line = raw.trim_start_matches('\u{feff}').trim();
        if line.is_empty() { continue; }
        let row: DraftEntryInput = serde_json::from_str(line).map_err(|_| invalid())?;
        if row.source.trim().is_empty() || row.translation.trim().is_empty()
            || draft.insert(row.source, row.translation).is_some() {
            return Err(invalid());
        }
    }
    Ok(draft)
}

/// 原子持久化草稿译文到 `draft.jsonl`，保持稳定顺序且零重复原文。
pub fn save_draft_map(
    ws: &Path,
    draft: &HashMap<String, String>,
    queue: &[QueueItem],
) -> CoreResult<()> {
    no_links(ws)?;
    fs::create_dir_all(ws)?;
    no_links(ws)?;
    let mut emitted = std::collections::HashSet::<String>::with_capacity(draft.len());
    let mut lines = Vec::<String>::with_capacity(draft.len());

    for item in queue {
        if let Some(tr) = draft.get(&item.source)
            && !tr.trim().is_empty()
            && emitted.insert(item.source.clone())
        {
            lines.push(
                serde_json::to_string(&json!({
                    "source": item.source,
                    "translation": tr,
                }))
                .map_err(|e| CoreError::Other(e.to_string()))?,
            );
        }
    }

    let mut extra: Vec<&String> = draft
        .keys()
        .filter(|k| !emitted.contains(*k))
        .collect();
    extra.sort();
    for src in extra {
        if let Some(tr) = draft.get(src)
            && !src.trim().is_empty()
            && !tr.trim().is_empty()
        {
            lines.push(
                serde_json::to_string(&json!({
                    "source": src,
                    "translation": tr,
                }))
                .map_err(|e| CoreError::Other(e.to_string()))?,
            );
        }
    }

    let mut content = lines.join("\n");
    if !content.is_empty() {
        content.push('\n');
    }
    atomic_write(&draft_path(ws), &content)
}

// 编号只对特定顺序的原文有效。长度前缀避免分隔符歧义，迁移目录不改变编号。
pub fn queue_id(queue: &[QueueItem]) -> String {
    let mut hash = Sha256::new();
    for item in queue {
        hash.update((item.index as u64).to_le_bytes());
        hash.update((item.source.len() as u64).to_le_bytes());
        hash.update(item.source.as_bytes());
    }
    hex::encode(&hash.finalize()[..12])
}

fn summarize_chunks(
    queue: &[QueueItem],
    draft: &HashMap<String, String>,
    protected_names: &[String],
    chunk_size: usize,
) -> Vec<ChunkSummary> {
    if queue.is_empty() {
        return Vec::new();
    }
    let size = clamp_chunk_size(chunk_size);
    let mut summaries = Vec::new();

    for (chunk_idx, slice) in queue.chunks(size).enumerate() {
        let start_index = slice.first().map(|i| i.index).unwrap_or(0);
        let end_index = slice.last().map(|i| i.index).unwrap_or(0);
        let mut translated = 0usize;
        let mut warning_count = 0usize;

        for item in slice {
            if let Some(tr) = draft.get(&item.source)
                && !tr.trim().is_empty()
            {
                translated += 1;
                let ws = validate_entry(&item.source, tr, protected_names);
                if !ws.is_empty() {
                    warning_count += 1;
                }
            }
        }

        let first_file = slice.first().map(|i| i.file.as_str()).unwrap_or("");
        let last_file = slice.last().map(|i| i.file.as_str()).unwrap_or("");
        let file_hint = if first_file == last_file {
            first_file.to_string()
        } else {
            format!("{first_file} … {last_file}")
        };

        let status = if warning_count > 0 {
            "warning"
        } else if translated == 0 {
            "empty"
        } else if translated >= slice.len() {
            "done"
        } else {
            "partial"
        };

        summaries.push(ChunkSummary {
            chunk_index: chunk_idx,
            start_index,
            end_index,
            total: slice.len(),
            translated,
            warning_count,
            file_hint,
            status: status.to_string(),
        });
    }
    summaries
}

fn build_session_view_inner(
    paths: &AppPaths,
    valid_root: &Path,
    ws: &Path,
    meta: Option<PretranslateSessionMeta>,
    queue: &[QueueItem],
    draft: &HashMap<String, String>,
    game_config: &Map<String, Value>,
) -> CoreResult<PretranslateSessionView> {
    let data_dir = game_data_dir(valid_root)?;
    let game_pretranslated_count = load_jsonl_map(&data_dir.join("pretranslated.jsonl"))
        .map(|m| m.len())
        .unwrap_or(0);
    let game_cache_count = load_ordered_with_names(
        &data_dir.join("cache.jsonl"), true, &protected_names_from_config(game_config),
    )
        .map(|m| m.len())
        .unwrap_or(0);

    let cfg_protected = configured_protected_names(game_config);
    let game_name = extract_game_display_name(valid_root);

    let Some(meta) = meta else {
        return Ok(PretranslateSessionView {
            queue_id: String::new(),
            exists: false,
            game_root: valid_root.to_string_lossy().to_string(),
            game_name,
            workspace_dir: ws.to_string_lossy().to_string(),
            chunk_size: DEFAULT_CHUNK_SIZE,
            include_already_translated: false,
            extracted_at: String::new(),
            stats: ExtractStats::default(),
            detected_characters: Vec::new(),
            protected_names: cfg_protected.unwrap_or_default(),
            total_items: 0,
            translated_count: 0,
            draft_total_count: draft.len(),
            game_pretranslated_count,
            game_cache_count,
            default_pack_root: paths.pretranslate_packs_dir().to_string_lossy().to_string(),
            chunks: Vec::new(),
        });
    };

    let effective_protected = cfg_protected.unwrap_or(meta.protected_names);

    let translated_count = queue
        .iter()
        .filter(|item| draft.get(&item.source).is_some_and(|t| !t.trim().is_empty()))
        .count();
    let chunks = summarize_chunks(queue, draft, &effective_protected, meta.chunk_size);

    Ok(PretranslateSessionView {
        queue_id: queue_id(queue),
        exists: true,
        game_root: valid_root.to_string_lossy().to_string(),
        game_name: meta.game_name,
        workspace_dir: ws.to_string_lossy().to_string(),
        chunk_size: clamp_chunk_size(meta.chunk_size),
        include_already_translated: meta.include_already_translated,
        extracted_at: meta.extracted_at,
        stats: meta.stats,
        detected_characters: meta.detected_characters,
        protected_names: effective_protected,
        total_items: queue.len(),
        translated_count,
        draft_total_count: draft.len(),
        game_pretranslated_count,
        game_cache_count,
        default_pack_root: paths.pretranslate_packs_dir().to_string_lossy().to_string(),
        chunks,
    })
}

pub fn load_session_view(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
) -> CoreResult<PretranslateSessionView> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let meta = load_session_meta(&ws)?;
    let queue = if meta.is_some() {
        load_queue(&ws)?
    } else {
        Vec::new()
    };
    let draft = load_draft_map(&ws)?;
    build_session_view_inner(paths, &valid_root, &ws, meta, &queue, &draft, game_config)
}

pub fn extract_and_save_session(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    include_already_translated: bool,
    chunk_size: usize,
) -> CoreResult<PretranslateSessionView> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let names = protected_names_from_config(game_config);
    let output = extract_game_queue_with_paths(paths, &valid_root, include_already_translated, &names)?;

    let meta = PretranslateSessionMeta {
        game_root: valid_root.to_string_lossy().to_string(),
        game_name: extract_game_display_name(&valid_root),
        chunk_size: clamp_chunk_size(chunk_size),
        include_already_translated,
        extracted_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        stats: output.stats,
        detected_characters: output.detected_characters,
        protected_names: protected_names_from_config(game_config),
    };

    save_session_meta(&ws, &meta)?;
    save_queue(&ws, &output.items)?;
    let draft = load_draft_map(&ws)?;
    build_session_view_inner(
        paths,
        &valid_root,
        &ws,
        Some(meta),
        &output.items,
        &draft,
        game_config,
    )
}

/// 兜底：从游戏 `cache.jsonl` 或用户指定的外部 `.jsonl` / `.txt` 原文清单导入队列。
pub fn import_queue_file_into_session(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    source_file: &Path,
    chunk_size: usize,
) -> CoreResult<PretranslateSessionView> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let items = import_queue_from_file(source_file)?;

    let stats = ExtractStats {
        total_candidates: items.len(),
        queued_count: items.len(),
        warnings: vec![format!(
            "已从外部/缓存文件导入 {} 条原文：{}",
            items.len(),
            source_file.display()
        )],
        ..Default::default()
    };

    let meta = PretranslateSessionMeta {
        game_root: valid_root.to_string_lossy().to_string(),
        game_name: extract_game_display_name(&valid_root),
        chunk_size: clamp_chunk_size(chunk_size),
        include_already_translated: true,
        extracted_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        stats,
        detected_characters: Vec::new(),
        protected_names: protected_names_from_config(game_config),
    };

    save_session_meta(&ws, &meta)?;
    save_queue(&ws, &items)?;
    let draft = load_draft_map(&ws)?;
    build_session_view_inner(
        paths,
        &valid_root,
        &ws,
        Some(meta),
        &items,
        &draft,
        game_config,
    )
}

pub fn update_chunk_size(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    chunk_size: usize,
) -> CoreResult<PretranslateSessionView> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let Some(mut meta) = load_session_meta(&ws)? else {
        return load_session_view(paths, &valid_root, game_config);
    };
    meta.chunk_size = clamp_chunk_size(chunk_size);
    save_session_meta(&ws, &meta)?;
    let queue = load_queue(&ws)?;
    let draft = load_draft_map(&ws)?;
    build_session_view_inner(
        paths,
        &valid_root,
        &ws,
        Some(meta),
        &queue,
        &draft,
        game_config,
    )
}

pub fn reset_session(paths: &AppPaths, game_root: &Path, clear_draft: bool) -> CoreResult<()> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    if !ws.is_dir() {
        return Ok(());
    }
    no_links(&ws)?;
    for path in [session_meta_path(&ws), queue_path(&ws)] {
        if path.is_file() {
            fs::remove_file(path)?;
        }
    }
    if clear_draft {
        let dp = draft_path(&ws);
        if dp.is_file() {
            fs::remove_file(dp)?;
        }
    }
    Ok(())
}

fn slice_chunk(
    queue: &[QueueItem],
    chunk_size: usize,
    chunk_index: usize,
) -> CoreResult<&[QueueItem]> {
    let size = clamp_chunk_size(chunk_size);
    let start = chunk_index.saturating_mul(size);
    if start >= queue.len() {
        return Err(CoreError::user("所选分片编号超出当前队列范围。"));
    }
    let end = (start + size).min(queue.len());
    Ok(&queue[start..end])
}

pub fn get_chunk_detail(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    chunk_index: usize,
) -> CoreResult<ChunkDetail> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let meta = load_session_meta(&ws)?
        .ok_or_else(|| CoreError::user("请先扫描提取当前游戏的待译原文。"))?;
    let queue = load_queue(&ws)?;
    let draft = load_draft_map(&ws)?;
    let slice = slice_chunk(&queue, meta.chunk_size, chunk_index)?;

    let protected = configured_protected_names(game_config).unwrap_or(meta.protected_names);

    let items = slice
        .iter()
        .map(|item| {
            let translation = draft.get(&item.source).cloned().unwrap_or_default();
            let warnings = if translation.trim().is_empty() {
                Vec::new()
            } else {
                validate_entry(&item.source, &translation, &protected)
            };
            ChunkItemView {
                item: item.clone(),
                draft_revision: draft_revision(&draft, &item.source),
                translation,
                warnings,
            }
        })
        .collect();

    Ok(ChunkDetail {
        queue_id: queue_id(&queue),
        chunk_index,
        start_index: slice.first().map(|i| i.index).unwrap_or(0),
        end_index: slice.last().map(|i| i.index).unwrap_or(0),
        items,
    })
}

pub fn build_prompt_for_chunk(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    chunk_index: usize,
    only_indices: Option<&[usize]>,
    only_untranslated: bool,
) -> CoreResult<String> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let meta = load_session_meta(&ws)?
        .ok_or_else(|| CoreError::user("请先扫描提取当前游戏的待译原文。"))?;
    let queue = load_queue(&ws)?;
    let draft = load_draft_map(&ws)?;
    let slice = slice_chunk(&queue, meta.chunk_size, chunk_index)?;

    let protected = configured_protected_names(game_config).unwrap_or(meta.protected_names);

    let mut is_retry = false;
    let selected: Vec<&QueueItem> = if let Some(indices) = only_indices
        && !indices.is_empty()
    {
        is_retry = true;
        let wanted: std::collections::HashSet<usize> = indices.iter().copied().collect();
        slice.iter().filter(|i| wanted.contains(&i.index) && !draft.contains_key(&i.source)).collect()
    } else if only_untranslated {
        slice
            .iter()
            .filter(|i| draft.get(&i.source).is_none_or(|t| t.trim().is_empty()))
            .collect()
    } else {
        slice.iter().collect()
    };

    if selected.is_empty() {
        return Err(CoreError::user("当前分片没有需要翻译的条目。"));
    }

    let first_id = selected.first().map(|i| i.index).unwrap_or(0);
    let last_id = selected.last().map(|i| i.index).unwrap_or(0);
    let chunk_label = format!("第 {} 片（#{} ~ #{}）", chunk_index + 1, first_id, last_id);
    Ok(build_chunk_prompt(
        &selected,
        &protected,
        &meta.game_name,
        &chunk_label,
        &queue_id(&queue),
        is_retry,
    ))
}

pub fn export_chunks(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    output_dir: &Path,
    chunk_index: Option<usize>,
    format: &str,
) -> CoreResult<ExportChunksResult> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let meta = load_session_meta(&ws)?
        .ok_or_else(|| CoreError::user("请先扫描提取当前游戏的待译原文。"))?;
    let queue = load_queue(&ws)?;
    let draft = load_draft_map(&ws)?;
    let size = clamp_chunk_size(meta.chunk_size);

    let protected = configured_protected_names(game_config).unwrap_or(meta.protected_names);

    let mut chunks_to_export: Vec<(usize, Vec<&QueueItem>)> = Vec::new();
    if let Some(idx) = chunk_index {
        let slice = slice_chunk(&queue, size, idx)?;
        chunks_to_export.push((idx, slice.iter().collect()));
    } else {
        for (idx, slice) in queue.chunks(size).enumerate() {
            let pending: Vec<&QueueItem> = slice
                .iter()
                .filter(|item| draft.get(&item.source).is_none_or(|t| t.trim().is_empty()))
                .collect();
            if !pending.is_empty() {
                chunks_to_export.push((idx, pending));
            }
        }
    }

    let clean_dir = trim_trailing_sep(&normalize_absolute(output_dir)?);
    if is_inside(&valid_root, &clean_dir) {
        return Err(CoreError::user(
            "分片提示词文件不能导出到游戏目录内部，请选择游戏目录之外的文件夹。",
        ));
    }
    export_chunks_to_dir(
        &clean_dir,
        &meta.game_name,
        &protected,
        &chunks_to_export,
        &queue_id(&queue),
        format,
    )
}

pub fn preview_import_text(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    chunk_index: usize,
    raw_text: &str,
) -> CoreResult<ParsePreview> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let meta = load_session_meta(&ws)?
        .ok_or_else(|| CoreError::user("请先扫描提取当前游戏的待译原文。"))?;
    let queue = load_queue(&ws)?;
    let expected: Vec<&QueueItem> = if queue.is_empty() {
        Vec::new()
    } else {
        slice_chunk(&queue, meta.chunk_size, chunk_index)?
            .iter()
            .collect()
    };

    let protected = configured_protected_names(game_config).unwrap_or(meta.protected_names);

    let mut preview = parse_and_validate(raw_text, &expected, &queue, &protected)?;
    let draft = load_draft_map(&ws)?;
    preview.missing_indices.retain(|idx| !expected.iter()
        .any(|item| item.index == *idx && draft.contains_key(&item.source)));
    for row in &mut preview.entries {
        row.draft_revision = draft_revision(&draft, &row.source);
        if !row.draft_revision.is_empty() {
            preview.overwrite_count += 1;
        }
    }
    Ok(preview)
}

pub fn commit_draft_entries(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    entries: &[DraftEntryInput],
) -> CoreResult<CommitDraftResult> {
    commit_draft(paths, game_root, game_config, entries.iter().map(|e| (e, None)), None)
}

pub fn commit_checked_draft(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    changes: &[DraftChange],
    expected_queue_id: &str,
) -> CoreResult<CommitDraftResult> {
    let entries = changes.iter().map(|change| (&change.entry, Some(change.draft_revision.as_str())));
    commit_draft(paths, game_root, game_config, entries, Some(expected_queue_id))
}

fn commit_draft<'a>(
    paths: &AppPaths,
    game_root: &Path,
    game_config: &Map<String, Value>,
    entries: impl Iterator<Item = (&'a DraftEntryInput, Option<&'a str>)>,
    expected_queue_id: Option<&str>,
) -> CoreResult<CommitDraftResult> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let meta = load_session_meta(&ws)?;
    let queue = if meta.is_some() {
        load_queue(&ws)?
    } else {
        Vec::new()
    };
    if let Some(expected) = expected_queue_id
        && (meta.is_none() || expected != queue_id(&queue)) {
        return Err(CoreError::user("待译队列已经变更，请重新解析后提交。"));
    }
    let mut draft = load_draft_map(&ws)?;

    let names = configured_protected_names(game_config)
        .or_else(|| meta.as_ref().map(|m| m.protected_names.clone())).unwrap_or_default();
    let mut saved_count = 0usize;
    let mut skipped_empty_count = 0usize;
    for (index, (entry, expected_revision)) in entries.enumerate() {
        if entry.source.trim().is_empty() || entry.translation.trim().is_empty() {
            skipped_empty_count += 1;
            continue;
        }
        parser::ensure_translation(&entry.source, &entry.translation, &names)?;
        // 桌面命令与自动批翻共用写锁。在同一次读取上核对参与提交的行，
        // 任一冲突都不写盘，其他行的独立修订则照常保留。
        if let Some(revision) = expected_revision
            && revision != draft_revision(&draft, &entry.source)
            && draft.get(&entry.source) != Some(&entry.translation)
        {
            return Err(CoreError::user(format!(
                "第 {} 条待写入的草稿已变更，本次没有覆盖任何译文。请重新解析或刷新分片后核对。",
                index + 1
            )));
        }
        draft.insert(entry.source.clone(), entry.translation.clone());
        saved_count += 1;
    }

    if saved_count == 0 {
        return Err(CoreError::user("没有可写入草稿的有效译文条目。"));
    }

    save_draft_map(&ws, &draft, &queue)?;
    let session =
        build_session_view_inner(paths, &valid_root, &ws, meta, &queue, &draft, game_config)?;
    Ok(CommitDraftResult {
        saved_count,
        skipped_empty_count,
        session,
    })
}

pub fn export_standalone_pack(
    paths: &AppPaths,
    game_root: &Path,
    options: &ExportPackOptions,
) -> CoreResult<ExportPackResult> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let ws = workspace_dir_for_game(paths, &valid_root)?;
    let meta = load_session_meta(&ws)?;
    let queue = if meta.is_some() {
        load_queue(&ws)?
    } else {
        Vec::new()
    };
    let draft = load_draft_map(&ws)?;
    let game_name = meta
        .map(|m| m.game_name)
        .unwrap_or_else(|| extract_game_display_name(&valid_root));
    let ordered_sources: Vec<String> = queue.into_iter().map(|i| i.source).collect();

    generate_standalone_pack(
        paths,
        &valid_root,
        &game_name,
        &draft,
        &ordered_sources,
        options,
    )
}

/// 读取随发行包分发的外部 AI Agent 预译文 Skill 文档。
pub fn read_bundled_skill(paths: &AppPaths) -> CoreResult<String> {
    let skill_path = paths.bundled_pretranslate_skill_path();
    if !skill_path.is_file() {
        return Err(CoreError::user(
            "未找到内置的外部 AI Skill 文档（skills/renpy-pretranslate/SKILL.md）。",
        ));
    }
    no_links(&skill_path)?;
    Ok(fs::read_to_string(&skill_path)?)
}

/// 导出完整的 `renpy-pretranslate/SKILL.md` 文件夹到用户指定目录，便于直接导入外部 Agent。
pub fn export_bundled_skill(paths: &AppPaths, target_parent_dir: &Path) -> CoreResult<String> {
    let content = read_bundled_skill(paths)?;
    let clean_parent = trim_trailing_sep(&normalize_absolute(target_parent_dir)?);
    no_links(&clean_parent)?;
    if clean_parent.exists() && !clean_parent.is_dir() {
        return Err(CoreError::user("所选目标路径不是文件夹。"));
    }
    let skill_dir = clean_parent.join("renpy-pretranslate");
    no_links(&skill_dir)?;
    fs::create_dir_all(&skill_dir)?;
    no_links(&skill_dir)?;
    let dest = skill_dir.join("SKILL.md");
    atomic_write(&dest, &content)?;
    Ok(skill_dir.to_string_lossy().to_string())
}
