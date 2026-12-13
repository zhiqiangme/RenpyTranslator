use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::fs_guard::{atomic_write, no_links};
use crate::pretranslate::export::{create_export_dir, sanitize_folder_slug};
use crate::pretranslate::extractor::QueueItem;
use crate::{CoreError, CoreResult};

/// 将原文中的控制字符转义为可见单行形式，避免换行破坏编号提示词的逐条对齐。
fn format_source_for_prompt(source: &str) -> String {
    source
        .replace('\\', "\\\\")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

/// 生成可直接复制给网页版强 AI（Claude / Gemini / ChatGPT / DeepSeek）的编号翻译提示词。
pub fn build_chunk_prompt(
    items: &[&QueueItem],
    protected_names: &[String],
    game_name: &str,
    chunk_label: &str,
    queue_id: &str,
    is_retry_missing: bool,
) -> String {
    let mut out = String::with_capacity(items.len() * 96 + 1024);
    let title = if is_retry_missing {
        format!("以下是视觉小说《{game_name}》{chunk_label} 中遗漏或需要补翻的英文台词/界面文本，请仅翻译这些编号并补全。")
    } else {
        format!("你是专业视觉小说本地化译者。请将以下游戏《{game_name}》（{chunk_label}）的英文原文逐条翻译为自然、地道、贴合人物口吻的简体中文。")
    };
    out.push_str(&title);
    out.push_str("\n\n【翻译要求】\n");
    out.push_str("1. 忠实传达原文的语气、情绪、称谓与亲疏关系，不审查、不删减、不自行添加解释。\n");
    out.push_str("2. 必须原样保留所有 Ren'Py 文本标签（如 {b}、{/b}、{i}、{color=...}、{w}、{nw}）、方括号变量（如 [player]、[name!t]）、printf 占位符（如 %s、%(count)d）以及转义换行符 \\n。\n");

    if !protected_names.is_empty() {
        out.push_str("3. 以下专有英文人名必须保持英文原样，不得翻译、音译或改写：\n   ");
        out.push_str(&protected_names.join("、"));
        out.push('\n');
    } else {
        out.push_str("3. 人物姓名必须保留英文原样，不得翻译或音译。\n");
    }

    out.push_str("4. 部分条目前带有 `<说话人: XXX>` 标记，仅供判断说话者身份与语气，严禁把 `<说话人: ...>` 写进译文。\n");
    out.push_str("5. 仅返回严格 JSON，原样带回 queue_id，translations 的键为原编号，值为简体中文译文。\n");
    out.push_str(&format!("```json\n{{\"queue_id\":\"{queue_id}\",\"translations\":{{\"1\":\"译文示例1\",\"2\":\"译文示例2\"}}}}\n```\n"));
    out.push_str("6. 编号必须与下方完全一致，不要漏条、合条或输出额外说明。\n\n");
    out.push_str(&format!("【待译原文（共 {} 条）】\n", items.len()));

    for item in items {
        let rendered = format_source_for_prompt(&item.source);
        if item.speaker_name.trim().is_empty() {
            out.push_str(&format!("[{}] {}\n", item.index, rendered));
        } else {
            out.push_str(&format!(
                "[{}] <说话人: {}> {}\n",
                item.index,
                item.speaker_name.trim(),
                rendered
            ));
        }
    }
    out
}

#[derive(Debug, Serialize)]
struct ExportedJsonTask<'a> {
    queue_id: &'a str,
    game_name: &'a str,
    chunk_label: String,
    output_contract: &'static str,
    protected_names: &'a [String],
    items: Vec<ExportedJsonItem<'a>>,
}

#[derive(Debug, Serialize)]
struct ExportedJsonItem<'a> {
    id: usize,
    speaker: &'a str,
    kind: &'a str,
    file: &'a str,
    source: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportChunksResult {
    pub output_dir: String,
    pub files: Vec<String>,
    pub exported_chunks: usize,
    pub exported_items: usize,
}

/// 将指定分片或全部未完成分片导出为 `.txt`（可直接上传的完整提示词）或 `.json` 任务包。
pub fn export_chunks_to_dir(
    output_dir: &Path,
    game_name: &str,
    protected_names: &[String],
    chunks: &[(usize, Vec<&QueueItem>)],
    queue_id: &str,
    format: &str,
) -> CoreResult<ExportChunksResult> {
    if chunks.is_empty() {
        return Err(CoreError::user("没有可导出的未译分片。"));
    }
    let fmt = match format.trim().to_ascii_lowercase().as_str() {
        "json" => "json",
        _ => "txt",
    };

    // 必须先做全路径防符号链接/目录联接校验，再创建目录，避免穿透联接在外部建目录。
    no_links(output_dir)?;
    if output_dir.exists() {
        if !output_dir.is_dir() {
            return Err(CoreError::user("所选导出路径不是文件夹。"));
        }
    } else {
        std::fs::create_dir_all(output_dir)?;
    }
    no_links(output_dir)?;

    let game = sanitize_folder_slug(game_name);
    let queue: String = sanitize_folder_slug(queue_id).chars().take(12).collect();
    let output_dir = create_export_dir(output_dir, &format!("{game}-chunks-{queue}"))?;
    let mut files: Vec<String> = Vec::with_capacity(chunks.len());
    let mut exported_items = 0usize;

    for (chunk_idx, items) in chunks {
        if items.is_empty() {
            continue;
        }
        let first_id = items.first().map(|i| i.index).unwrap_or(0);
        let last_id = items.last().map(|i| i.index).unwrap_or(0);
        let chunk_label = format!("第 {} 片（#{} ~ #{}）", chunk_idx + 1, first_id, last_id);
        let file_name = format!(
            "chunk-{:03}_{}-{}.{}",
            chunk_idx + 1,
            first_id,
            last_id,
            fmt
        );
        let dest: PathBuf = output_dir.join(&file_name);

        let content = if fmt == "json" {
            let task = ExportedJsonTask {
                queue_id,
                game_name,
                chunk_label,
                output_contract: r#"返回严格 JSON 对象 {"queue_id":"<原样带回 queue_id>","translations":{"<id>":"<简体中文译文>"}}，保留 Ren'Py 标签/变量与保护人名，不要复写英文原文。"#,
                protected_names,
                items: items
                    .iter()
                    .map(|item| ExportedJsonItem {
                        id: item.index,
                        speaker: &item.speaker_name,
                        kind: &item.kind,
                        file: &item.file,
                        source: &item.source,
                    })
                    .collect(),
            };
            serde_json::to_string_pretty(&task)
                .map_err(|e| CoreError::Other(e.to_string()))?
                + "\n"
        } else {
            build_chunk_prompt(items, protected_names, game_name, &chunk_label, queue_id, false)
        };

        atomic_write(&dest, &content)?;
        exported_items += items.len();
        files.push(dest.to_string_lossy().to_string());
    }

    Ok(ExportChunksResult {
        output_dir: output_dir.to_string_lossy().to_string(),
        files,
        exported_chunks: chunks.len(),
        exported_items,
    })
}
