use std::fs;
use std::path::{Component, Path, Prefix};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use renpy_translator_core::api::translate_texts_batch;
use renpy_translator_core::config::{game_data_dir, read_string, validate_game_root};
use renpy_translator_core::fs_guard::{is_inside, no_links, normalize_absolute, read_json_object};
use renpy_translator_core::local_model::is_local_gateway_url;
use renpy_translator_core::pretranslate::export::{ExportPackOptions, ExportPackResult};
use renpy_translator_core::pretranslate::parser::ParsePreview;
use renpy_translator_core::pretranslate::prompt::ExportChunksResult;
use renpy_translator_core::pretranslate::{
    ChunkDetail, CommitDraftResult, DraftEntryInput, PretranslateSessionView,
    build_prompt_for_chunk, clamp_chunk_size, commit_draft_entries, export_bundled_skill,
    export_chunks, export_standalone_pack, extract_and_save_session, get_chunk_detail,
    import_queue_file_into_session, load_draft_map, load_queue, load_session_meta,
    load_session_view, preview_import_text, protected_names_from_config, read_bundled_skill,
    reset_session, save_draft_map, update_chunk_size, workspace_dir_for_game,
};
use renpy_translator_core::CoreError;
use serde::Serialize;
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, State};

use crate::commands::{AppState, ConfigFormInput, build_validated_config};

static NEXT_BATCH_CANCEL_ID: AtomicU64 = AtomicU64::new(1);
const MAX_IMPORT_RESULT_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CONSECUTIVE_BATCH_FAILURES: usize = 3;

#[derive(Debug, Clone, Serialize)]
pub struct PretranslateBatchProgress {
    pub completed_items: usize,
    pub total_items: usize,
    pub current_batch: usize,
    pub total_batches: usize,
    pub saved_in_run: usize,
    pub failed_items: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutoBatchResult {
    pub cancelled: bool,
    pub translated_in_run: usize,
    pub failed_in_run: usize,
    pub last_error: String,
    pub session: PretranslateSessionView,
}

fn to_err(err: CoreError) -> String {
    err.explain()
}

/// 读取与 `root` 对应的游戏配置：若 `root` 与当前已加载游戏一致则复用内存配置，
/// 否则从该游戏目录读取 `config.json`（避免跨游戏借用错误的人名保护列表）。
fn game_config_for_root(state: &AppState, root: &str) -> Result<Map<String, Value>, String> {
    let norm_req = normalize_absolute(Path::new(root.trim().trim_matches('"')))
        .ok()
        .map(|p| p.to_string_lossy().to_ascii_lowercase());
    {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        let norm_loaded = normalize_absolute(Path::new(&inner.loaded_root))
            .ok()
            .map(|p| p.to_string_lossy().to_ascii_lowercase());
        if norm_req.is_some() && norm_req == norm_loaded {
            return Ok(inner.config.clone());
        }
    }
    if let Ok(valid) = validate_game_root(root)
        && let Ok(data_dir) = game_data_dir(&valid)
    {
        let cfg_path = data_dir.join("config.json");
        if cfg_path.is_file()
            && no_links(&cfg_path).is_ok()
            && let Ok(obj) = read_json_object(&cfg_path)
        {
            return Ok(obj);
        }
    }
    Ok(Map::new())
}

fn is_fatal_batch_error(err_msg: &str) -> bool {
    let lower = err_msg.to_ascii_lowercase();
    err_msg.contains("401")
        || err_msg.contains("402")
        || err_msg.contains("403")
        || err_msg.contains("404")
        || err_msg.contains("429")
        || err_msg.contains("500")
        || err_msg.contains("502")
        || err_msg.contains("503")
        || err_msg.contains("504")
        || err_msg.contains("API Key")
        || err_msg.contains("超时")
        || err_msg.contains("限流")
        || err_msg.contains("配额")
        || err_msg.contains("余额")
        || err_msg.contains("连接")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("connection")
        || lower.contains("dns")
}

async fn run_cancellable_batch<F, T>(
    cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
    fut: F,
) -> Option<T>
where
    F: std::future::Future<Output = T>,
{
    if *cancel_rx.borrow_and_update() {
        return None;
    }
    tokio::select! {
        res = fut => Some(res),
        _ = async {
            while !*cancel_rx.borrow_and_update() {
                if cancel_rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        } => None,
    }
}

fn begin_batch_cancel(state: &AppState) -> (u64, tokio::sync::watch::Receiver<bool>) {
    let token = NEXT_BATCH_CANCEL_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = tokio::sync::watch::channel(false);
    if let Ok(mut guard) = state.pretranslate_batch_cancel.lock() {
        *guard = Some((token, tx));
    }
    (token, rx)
}

fn end_batch_cancel(state: &AppState, token: u64) {
    if let Ok(mut guard) = state.pretranslate_batch_cancel.lock()
        && guard.as_ref().is_some_and(|(id, _)| *id == token)
    {
        *guard = None;
    }
}

#[tauri::command]
pub async fn pretranslate_get_session(
    state: State<'_, AppState>,
    root: String,
) -> Result<PretranslateSessionView, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || load_session_view(&paths, Path::new(&root), &cfg))
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_extract(
    state: State<'_, AppState>,
    root: String,
    include_already_translated: bool,
    chunk_size: usize,
) -> Result<PretranslateSessionView, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        extract_and_save_session(
            &paths,
            Path::new(&root),
            &cfg,
            include_already_translated,
            chunk_size,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_import_queue_file(
    state: State<'_, AppState>,
    root: String,
    file_path: String,
    chunk_size: usize,
) -> Result<PretranslateSessionView, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        import_queue_file_into_session(
            &paths,
            Path::new(&root),
            &cfg,
            Path::new(&file_path),
            chunk_size,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_import_game_cache_queue(
    state: State<'_, AppState>,
    root: String,
    chunk_size: usize,
) -> Result<PretranslateSessionView, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let valid_root = validate_game_root(&root)?;
        let cache = game_data_dir(&valid_root)?.join("cache.jsonl");
        if !cache.is_file() {
            return Err(CoreError::user(
                "该游戏尚未生成运行时缓存（game/live_translator/cache.jsonl），请先游玩一段剧情或选择外部原文文件导入。",
            ));
        }
        import_queue_file_into_session(&paths, &valid_root, &cfg, &cache, chunk_size)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_set_chunk_size(
    state: State<'_, AppState>,
    root: String,
    chunk_size: usize,
) -> Result<PretranslateSessionView, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        update_chunk_size(&paths, Path::new(&root), &cfg, chunk_size)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_reset_session(
    state: State<'_, AppState>,
    root: String,
    clear_draft: bool,
) -> Result<PretranslateSessionView, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        reset_session(&paths, Path::new(&root), clear_draft)?;
        load_session_view(&paths, Path::new(&root), &cfg)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_get_chunk_detail(
    state: State<'_, AppState>,
    root: String,
    chunk_index: usize,
) -> Result<ChunkDetail, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        get_chunk_detail(&paths, Path::new(&root), &cfg, chunk_index)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_build_prompt(
    state: State<'_, AppState>,
    root: String,
    chunk_index: usize,
    only_indices: Option<Vec<usize>>,
    only_untranslated: bool,
) -> Result<String, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        build_prompt_for_chunk(
            &paths,
            Path::new(&root),
            &cfg,
            chunk_index,
            only_indices.as_deref(),
            only_untranslated,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_export_chunks(
    state: State<'_, AppState>,
    root: String,
    output_dir: String,
    chunk_index: Option<usize>,
    format: String,
) -> Result<ExportChunksResult, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        export_chunks(
            &paths,
            Path::new(&root),
            &cfg,
            Path::new(&output_dir),
            chunk_index,
            &format,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_preview_import(
    state: State<'_, AppState>,
    root: String,
    chunk_index: usize,
    raw_text: String,
) -> Result<ParsePreview, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        preview_import_text(&paths, Path::new(&root), &cfg, chunk_index, &raw_text)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_preview_import_file(
    state: State<'_, AppState>,
    root: String,
    chunk_index: usize,
    file_path: String,
) -> Result<ParsePreview, String> {
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let full = normalize_absolute(Path::new(file_path.trim().trim_matches('"')))?;
        no_links(&full)?;
        if !full.is_file() {
            return Err(CoreError::user("所选译文结果文件不存在。"));
        }
        let meta = fs::metadata(&full)?;
        if meta.len() > MAX_IMPORT_RESULT_FILE_BYTES {
            return Err(CoreError::user("所选结果文件体积超过 32 MB 上限，请拆分后导入。"));
        }
        let raw_text = fs::read_to_string(&full)?;
        preview_import_text(&paths, Path::new(&root), &cfg, chunk_index, &raw_text)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_commit_draft(
    state: State<'_, AppState>,
    root: String,
    entries: Vec<DraftEntryInput>,
) -> Result<CommitDraftResult, String> {
    let _batch_guard = state
        .pretranslate_batch_lock
        .try_lock()
        .map_err(|_| "自动批翻正在运行中，请先暂停后再手动提交草稿。".to_string())?;
    let paths = state.paths.clone();
    let cfg = game_config_for_root(&state, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        commit_draft_entries(&paths, Path::new(&root), &cfg, &entries)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_export_pack(
    state: State<'_, AppState>,
    root: String,
    options: ExportPackOptions,
) -> Result<ExportPackResult, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        export_standalone_pack(&paths, Path::new(&root), &options)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

/// 使用当前游戏已配置的云端 API 或第一期本机托管模型，按批次顺序自动离线预翻译；每完成一批即原子写入草稿，支持随时中止续翻。
#[tauri::command]
pub async fn pretranslate_auto_batch(
    app: AppHandle,
    state: State<'_, AppState>,
    root: String,
    mut form: ConfigFormInput,
    only_chunk_index: Option<usize>,
) -> Result<AutoBatchResult, String> {
    // 单飞锁：防止并发启动两个自动批翻任务导致取消通道失效与草稿文件互相覆写。
    let _batch_guard = state
        .pretranslate_batch_lock
        .try_lock()
        .map_err(|_| "已有自动批翻任务正在运行，请先等待完成或点击暂停。".to_string())?;

    let (loaded_root, base_cfg) = {
        let inner = state.inner.lock().map_err(|_| "内部状态锁定失败。")?;
        (inner.loaded_root.clone(), inner.config.clone())
    };
    // 严格以传入的已加载游戏目录 `root` 为准，避免用户改了输入框未加载导致串目录。
    let target_root = validate_game_root(&root).map_err(to_err)?;
    form.root = target_root.to_string_lossy().to_string();

    let local_settings = state.local_manager.current_settings();
    let (valid_root_str, mut batch_cfg) =
        build_validated_config(&loaded_root, &base_cfg, &form, local_settings.port)
            .map_err(to_err)?;

    let base_url = read_string(&batch_cfg, "base_url").map_err(to_err)?;
    if is_local_gateway_url(&base_url, local_settings.port) {
        if !local_settings.enabled {
            return Err("当前指向本机托管网关，请先在「本地模型」页开启本机模型托管并选好模型。".to_string());
        }
        state
            .local_manager
            .apply_settings(local_settings.clone())
            .await
            .map_err(to_err)?;
    }

    // 把保护人名规则附加到系统提示词中，与游戏内实时翻译模组保持一致。
    let protected = protected_names_from_config(&batch_cfg);
    if !protected.is_empty() {
        let mut sys = read_string(&batch_cfg, "system_prompt").map_err(to_err)?;
        sys.push_str("\n以下英文人名必须原样保留，不得翻译或音译：");
        sys.push_str(&protected.join("、"));
        batch_cfg.insert("system_prompt".into(), Value::String(sys));
    }

    let paths = state.paths.clone();
    let root_path = Path::new(&valid_root_str).to_path_buf();
    let ws = workspace_dir_for_game(&paths, &root_path).map_err(to_err)?;
    let meta = load_session_meta(&ws)
        .map_err(to_err)?
        .ok_or_else(|| "请先扫描提取当前游戏的待译原文。".to_string())?;
    let queue = load_queue(&ws).map_err(to_err)?;
    let mut draft = load_draft_map(&ws).map_err(to_err)?;

    let scope_items: Vec<String> = if let Some(chunk_idx) = only_chunk_index {
        let size = clamp_chunk_size(meta.chunk_size);
        let start = chunk_idx.saturating_mul(size);
        if start >= queue.len() {
            return Err("所选分片编号超出当前队列范围。".to_string());
        }
        let end = (start + size).min(queue.len());
        queue[start..end]
            .iter()
            .filter(|i| draft.get(&i.source).is_none_or(|t| t.trim().is_empty()))
            .map(|i| i.source.clone())
            .collect()
    } else {
        queue
            .iter()
            .filter(|i| draft.get(&i.source).is_none_or(|t| t.trim().is_empty()))
            .map(|i| i.source.clone())
            .collect()
    };

    if scope_items.is_empty() {
        let session = load_session_view(&paths, &root_path, &batch_cfg).map_err(to_err)?;
        return Ok(AutoBatchResult {
            cancelled: false,
            translated_in_run: 0,
            failed_in_run: 0,
            last_error: String::new(),
            session,
        });
    }

    // 每批发送条数受限于 1..=20，避免单次请求输出超长截断。
    let api_batch_size = batch_cfg
        .get("batch_size")
        .and_then(Value::as_u64)
        .unwrap_or(8)
        .clamp(1, 20) as usize;
    let total_items = scope_items.len();
    let batches: Vec<&[String]> = scope_items.chunks(api_batch_size).collect();
    let total_batches = batches.len();

    let (token, mut cancel_rx) = begin_batch_cancel(&state);
    let mut completed_items = 0usize;
    let mut translated_in_run = 0usize;
    let mut failed_in_run = 0usize;
    let mut consecutive_failures = 0usize;
    let mut last_error = String::new();
    let mut cancelled = false;

    for (batch_idx, chunk) in batches.iter().enumerate() {
        if *cancel_rx.borrow_and_update() {
            cancelled = true;
            break;
        }

        let _ = app.emit(
            "pretranslate-batch-progress",
            PretranslateBatchProgress {
                completed_items,
                total_items,
                current_batch: batch_idx + 1,
                total_batches,
                saved_in_run: translated_in_run,
                failed_items: failed_in_run,
                message: format!(
                    "正在自动批翻第 {}/{} 批（累计已保存 {} 条）…",
                    batch_idx + 1,
                    total_batches,
                    translated_in_run
                ),
            },
        );

        let Some(res) =
            run_cancellable_batch(&mut cancel_rx, translate_texts_batch(&batch_cfg, chunk)).await
        else {
            cancelled = true;
            break;
        };

        match res {
            Ok(translations) => {
                let mut added_in_batch = 0usize;
                for (src, tr) in chunk.iter().zip(translations.into_iter()) {
                    if !tr.trim().is_empty() {
                        draft.insert(src.clone(), tr);
                        added_in_batch += 1;
                    } else {
                        failed_in_run += 1;
                    }
                }
                if added_in_batch > 0 {
                    let ws_c = ws.clone();
                    let draft_c = draft.clone();
                    let queue_c = queue.clone();
                    match tauri::async_runtime::spawn_blocking(move || {
                        save_draft_map(&ws_c, &draft_c, &queue_c)
                    })
                    .await
                    {
                        Ok(Ok(())) => {
                            translated_in_run += added_in_batch;
                            consecutive_failures = 0;
                        }
                        Ok(Err(err)) => {
                            last_error = err.explain();
                            break;
                        }
                        Err(err) => {
                            last_error = format!("保存草稿失败：{err}");
                            break;
                        }
                    }
                }
            }
            Err(err) => {
                let err_msg = err.explain();
                if is_fatal_batch_error(&err_msg) {
                    failed_in_run += chunk.len();
                    last_error = err_msg;
                    break;
                }

                if chunk.len() > 1 {
                    let mut added_in_fallback = 0usize;
                    let mut fatal_hit = false;
                    for item in *chunk {
                        let single_slice = [item.clone()];
                        let Some(single_res) = run_cancellable_batch(
                            &mut cancel_rx,
                            translate_texts_batch(&batch_cfg, &single_slice),
                        )
                        .await
                        else {
                            cancelled = true;
                            break;
                        };
                        match single_res {
                            Ok(mut out) if !out.is_empty() && !out[0].trim().is_empty() => {
                                draft.insert(item.clone(), out.remove(0));
                                added_in_fallback += 1;
                            }
                            Err(e) => {
                                let em = e.explain();
                                failed_in_run += 1;
                                last_error = em.clone();
                                if is_fatal_batch_error(&em) {
                                    fatal_hit = true;
                                    break;
                                }
                                // 单条失败后做短暂退避，防止接口抖动时无间隔猛击服务商。
                                if run_cancellable_batch(
                                    &mut cancel_rx,
                                    tokio::time::sleep(Duration::from_millis(300)),
                                )
                                .await
                                .is_none()
                                {
                                    cancelled = true;
                                    break;
                                }
                            }
                            Ok(_) => {
                                failed_in_run += 1;
                            }
                        }
                    }
                    if added_in_fallback > 0 {
                        let ws_c = ws.clone();
                        let draft_c = draft.clone();
                        let queue_c = queue.clone();
                        match tauri::async_runtime::spawn_blocking(move || {
                            save_draft_map(&ws_c, &draft_c, &queue_c)
                        })
                        .await
                        {
                            Ok(Ok(())) => {
                                translated_in_run += added_in_fallback;
                                consecutive_failures = 0;
                            }
                            Ok(Err(err)) => {
                                last_error = err.explain();
                                break;
                            }
                            Err(err) => {
                                last_error = format!("保存草稿失败：{err}");
                                break;
                            }
                        }
                    } else {
                        consecutive_failures += 1;
                    }
                    if cancelled || fatal_hit || consecutive_failures >= MAX_CONSECUTIVE_BATCH_FAILURES {
                        break;
                    }
                } else {
                    // batch_size == 1 时单条非致命异常只跳过本条，连续失败满 3 次才熔断中止。
                    failed_in_run += 1;
                    last_error = err_msg;
                    consecutive_failures += 1;
                    if consecutive_failures >= MAX_CONSECUTIVE_BATCH_FAILURES {
                        break;
                    }
                }
            }
        }

        completed_items += chunk.len();
    }

    end_batch_cancel(&state, token);

    let session = load_session_view(&paths, &root_path, &batch_cfg).map_err(to_err)?;
    let _ = app.emit(
        "pretranslate-batch-progress",
        PretranslateBatchProgress {
            completed_items,
            total_items,
            current_batch: total_batches,
            total_batches,
            saved_in_run: translated_in_run,
            failed_items: failed_in_run,
            message: if cancelled {
                format!("已暂停自动批翻，本次已安全保存 {translated_in_run} 条草稿。")
            } else {
                format!("自动批翻结束：成功 {translated_in_run} 条，跳过/失败 {failed_in_run} 条。")
            },
        },
    );

    Ok(AutoBatchResult {
        cancelled,
        translated_in_run,
        failed_in_run,
        last_error,
        session,
    })
}

#[tauri::command]
pub fn pretranslate_cancel_auto_batch(state: State<'_, AppState>) -> bool {
    if let Ok(guard) = state.pretranslate_batch_cancel.lock()
        && let Some((_, ref tx)) = *guard
    {
        let _ = tx.send(true);
        return true;
    }
    false
}

#[tauri::command]
pub fn pretranslate_read_skill(state: State<'_, AppState>) -> Result<String, String> {
    read_bundled_skill(&state.paths).map_err(to_err)
}

#[tauri::command]
pub async fn pretranslate_export_skill(
    state: State<'_, AppState>,
    target_dir: String,
) -> Result<String, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        export_bundled_skill(&paths, Path::new(&target_dir))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(to_err)
}

#[tauri::command]
pub fn pretranslate_open_dir(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let trimmed = path.trim().trim_matches('"');
    // 阻断 UNC 网络路径与设备命名空间路径，避免触发 SMB/NTLM 外部认证或非本地路径访问。
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err("不支持打开网络共享或设备路径，请选择本机文件夹。".to_string());
    }
    let full = normalize_absolute(Path::new(trimmed)).map_err(to_err)?;
    if matches!(
        full.components().next(),
        Some(Component::Prefix(p))
            if matches!(
                p.kind(),
                Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) | Prefix::DeviceNS(_)
            )
    ) {
        return Err("不支持打开网络共享或设备路径，请选择本机文件夹。".to_string());
    }
    no_links(&full).map_err(to_err)?;
    if !full.exists() {
        // 仅允许自动补建软件数据目录（工作区 / 默认成品包目录）下的子目录，拒绝向任意外部路径建目录。
        if is_inside(&state.paths.home, &full) {
            fs::create_dir_all(&full).map_err(|e| CoreError::Io(e).explain())?;
            no_links(&full).map_err(to_err)?;
        } else {
            return Err("目标文件夹不存在。".to_string());
        }
    }
    if !full.is_dir() {
        return Err("目标路径不是文件夹。".to_string());
    }
    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(&full)
            .spawn()
            .map_err(|e| CoreError::Io(e).explain())?;
    }
    Ok(())
}
