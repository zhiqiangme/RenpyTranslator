use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pretranslate::extractor::QueueItem;
use crate::{CoreError, CoreResult};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QualityWarning {
    pub code: String,
    /// `"error"` 表示阻断性问题（如空译文），`"warning"` 表示非阻断提醒（可核对后写入）。
    pub severity: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParsedEntry {
    /// 对应队列的 1-based 编号；若通过标准 JSONL 导入了队列外原文则为 0。
    pub index: usize,
    pub source: String,
    pub speaker_name: String,
    pub file: String,
    pub translation: String,
    pub warnings: Vec<QualityWarning>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParsePreview {
    pub detected_format: String,
    pub format_note: String,
    pub entries: Vec<ParsedEntry>,
    pub missing_indices: Vec<usize>,
    pub out_of_range_indices: Vec<usize>,
    pub error_count: usize,
    pub warning_count: usize,
    pub valid_count: usize,
}

#[derive(Debug, Clone)]
enum RawParsed {
    ByIndex {
        format: String,
        items: Vec<(usize, String)>,
    },
    BySource {
        format: String,
        items: Vec<(String, String)>,
    },
    Positional {
        format: String,
        items: Vec<String>,
    },
}

fn fence_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)```(?:[a-zA-Z0-9_-]+)?\s*\r?\n(.*?)```").unwrap())
}

fn numbered_line_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:\[(\d+)\]|#(\d+)\s+|(\d+)\s*[.、:：)\]])\s*(.*)$").unwrap()
    })
}

fn printf_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"%(?:\([A-Za-z_]\w*\))?[#0\- +]?(?:\d+|\*)?(?:\.(?:\d+|\*))?[diouxXeEfFgGcrsab%]")
            .unwrap()
    })
}

/// 清理 JSON 对象/数组闭合前的多余尾随逗号（网页 AI 常见小瑕疵），不破坏字符串字面量内部。
fn strip_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut in_str = false;
    let mut escape = false;
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if in_str {
            out.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && matches!(chars[j], '}' | ']') {
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn parse_json_tolerant(raw: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        return Some(v);
    }
    let cleaned = strip_trailing_commas(raw);
    serde_json::from_str::<Value>(&cleaned).ok()
}

fn parse_index_key(raw: &str) -> Option<usize> {
    let trimmed = raw
        .trim()
        .trim_start_matches(['[', '#'])
        .trim_end_matches(']')
        .trim();
    let n = trimmed.parse::<usize>().ok()?;
    (n > 0).then_some(n)
}

fn extract_from_json_value(value: &Value) -> Option<RawParsed> {
    match value {
        Value::Object(map) => {
            // 优先兼容 {"source": "...", "translation": "..."} 单行对象（避免被当作编号表）
            if map.contains_key("source") && map.contains_key("translation") {
                if let (Some(src), Some(tr)) = (
                    map.get("source").and_then(Value::as_str),
                    map.get("translation").and_then(Value::as_str),
                ) {
                    return Some(RawParsed::BySource {
                        format: "标准 JSONL".to_string(),
                        items: vec![(src.to_string(), tr.to_string())],
                    });
                }
            }

            // 兼容外层包裹：{"translations": {...}} 或 {"translations": [...]}
            for wrapper in ["translations", "items", "results", "data"] {
                if let Some(inner) = map.get(wrapper)
                    && let Some(parsed) = extract_from_json_value(inner)
                {
                    return Some(parsed);
                }
            }

            // 编号映射：{"1": "译文1", "2": "译文2"}
            let mut pairs = Vec::new();
            for (k, v) in map {
                let Some(idx) = parse_index_key(k) else {
                    continue;
                };
                if let Some(s) = v.as_str() {
                    pairs.push((idx, s.to_string()));
                } else if let Some(obj) = v.as_object()
                    && let Some(s) = obj
                        .get("translation")
                        .or_else(|| obj.get("text"))
                        .or_else(|| obj.get("zh"))
                        .or_else(|| obj.get("target"))
                        .and_then(Value::as_str)
                {
                    pairs.push((idx, s.to_string()));
                }
            }
            if !pairs.is_empty() {
                pairs.sort_by_key(|(idx, _)| *idx);
                return Some(RawParsed::ByIndex {
                    format: "JSON 编号映射".to_string(),
                    items: pairs,
                });
            }
            None
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return None;
            }
            // 1. 对象数组：[{"id": 1, "translation": "..."}] 或 [{"source": "...", "translation": "..."}]
            if arr.iter().any(Value::is_object) {
                let mut by_idx = Vec::new();
                let mut by_src = Vec::new();
                for item in arr {
                    let Some(obj) = item.as_object() else {
                        continue;
                    };
                    let tr = obj
                        .get("translation")
                        .or_else(|| obj.get("text"))
                        .or_else(|| obj.get("zh"))
                        .or_else(|| obj.get("target"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let Some(tr) = tr else {
                        continue;
                    };
                    if let Some(src) = obj.get("source").and_then(Value::as_str) {
                        by_src.push((src.to_string(), tr));
                        continue;
                    }
                    let idx_val = obj
                        .get("id")
                        .or_else(|| obj.get("index"))
                        .or_else(|| obj.get("num"))
                        .and_then(|v| match v {
                            Value::Number(n) => n.as_u64().map(|x| x as usize),
                            Value::String(s) => parse_index_key(s),
                            _ => None,
                        });
                    if let Some(idx) = idx_val
                        && idx > 0
                    {
                        by_idx.push((idx, tr));
                    }
                }
                if !by_idx.is_empty() {
                    by_idx.sort_by_key(|(i, _)| *i);
                    return Some(RawParsed::ByIndex {
                        format: "JSON 对象数组".to_string(),
                        items: by_idx,
                    });
                }
                if !by_src.is_empty() {
                    return Some(RawParsed::BySource {
                        format: "JSON 原文对照数组".to_string(),
                        items: by_src,
                    });
                }
            }

            // 2. 纯字符串数组：["译文1", "译文2"]（按位置与当前分片对齐）
            if arr.iter().all(Value::is_string) {
                let strs: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                    .collect();
                return Some(RawParsed::Positional {
                    format: "JSON 字符串数组".to_string(),
                    items: strs,
                });
            }
            None
        }
        _ => None,
    }
}

fn try_parse_jsonl(clean: &str) -> Option<RawParsed> {
    let mut items = Vec::new();
    let mut non_empty_lines = 0usize;

    for line in clean.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            continue;
        }
        non_empty_lines += 1;
        if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
            continue;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let (Some(src), Some(tr)) = (
            obj.get("source").and_then(Value::as_str),
            obj.get("translation").and_then(Value::as_str),
        ) {
            items.push((src.to_string(), tr.to_string()));
        }
    }

    // 只有当有效 JSONL 行占主流（或者至少 1 行且总行数一致）时按标准 JSONL 处理。
    if !items.is_empty() && (items.len() >= 2 || items.len() == non_empty_lines) {
        return Some(RawParsed::BySource {
            format: "标准 JSONL".to_string(),
            items,
        });
    }
    None
}

fn extract_json_candidates(clean: &str) -> Vec<String> {
    let mut out = Vec::new();
    out.push(clean.to_string());

    for caps in fence_regex().captures_iter(clean) {
        if let Some(m) = caps.get(1) {
            let block = m.as_str().trim();
            if !block.is_empty() {
                out.push(block.to_string());
            }
        }
    }

    if let (Some(s), Some(e)) = (clean.find('{'), clean.rfind('}'))
        && e > s
    {
        out.push(clean[s..=e].to_string());
    }
    if let (Some(s), Some(e)) = (clean.find('['), clean.rfind(']'))
        && e > s
    {
        out.push(clean[s..=e].to_string());
    }
    out
}

fn try_parse_numbered_lines(clean: &str) -> Option<RawParsed> {
    let re = numbered_line_regex();
    let mut items: Vec<(usize, String)> = Vec::new();

    for raw_line in clean.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            continue;
        }
        if let Some(caps) = re.captures(raw_line) {
            let num_str = caps
                .get(1)
                .or_else(|| caps.get(2))
                .or_else(|| caps.get(3))
                .map(|m| m.as_str())
                .unwrap_or("");
            if let Ok(idx) = num_str.parse::<usize>()
                && idx > 0
            {
                let text = caps.get(4).map(|m| m.as_str()).unwrap_or("").trim();
                items.push((idx, text.to_string()));
                continue;
            }
        }
        if let Some((_, last_text)) = items.last_mut()
            && !trimmed.is_empty()
        {
            if !last_text.is_empty() {
                last_text.push('\n');
            }
            last_text.push_str(trimmed);
        }
    }

    if items.is_empty() {
        None
    } else {
        Some(RawParsed::ByIndex {
            format: "纯文本编号行".to_string(),
            items,
        })
    }
}

/// 提取 Ren'Py `{...}` 标签列表（自动忽略 `{{` / `}}` 转义字面花括号）。
fn extract_renpy_tags(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tags = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                i += 2;
                continue;
            }
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != '}' {
                i += 1;
            }
            if i < chars.len() && chars[i] == '}' {
                let tag: String = chars[start..=i].iter().collect();
                tags.push(tag);
                i += 1;
            }
        } else if chars[i] == '}' && i + 1 < chars.len() && chars[i + 1] == '}' {
            i += 2;
        } else {
            i += 1;
        }
    }
    tags.sort();
    tags
}

/// 提取 Ren'Py `[...]` 变量插值列表（自动忽略 `[[` / `]]` 转义方括号）。
fn extract_renpy_vars(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut vars = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if i + 1 < chars.len() && chars[i + 1] == '[' {
                i += 2;
                continue;
            }
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != ']' {
                i += 1;
            }
            if i < chars.len() && chars[i] == ']' {
                let var: String = chars[start..=i].iter().collect();
                vars.push(var);
                i += 1;
            }
        } else if chars[i] == ']' && i + 1 < chars.len() && chars[i + 1] == ']' {
            i += 2;
        } else {
            i += 1;
        }
    }
    vars.sort();
    vars
}

/// 提取 printf 占位符（忽略 `%%` 字面百分号）。
fn extract_printf_placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for m in printf_regex().find_iter(text) {
        let s = m.as_str();
        if s != "%%" {
            out.push(s.to_string());
        }
    }
    out.sort();
    out
}

/// 判断英文专有名词是否作为完整单词出现在原文中，避免 `Jin` 误匹配 `Hyunjin`。
fn contains_ascii_word(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = pos + needle.len().max(1);
        if start >= haystack.len() {
            break;
        }
    }
    false
}

/// 对单条译文执行质量护栏校验（空译文、Ren'Py 标签、方括号变量、printf 占位符、保护人名、原样复读）。
pub fn validate_entry(
    source: &str,
    translation: &str,
    protected_names: &[String],
) -> Vec<QualityWarning> {
    let mut warnings = Vec::new();
    let trimmed_tr = translation.trim();
    if trimmed_tr.is_empty() {
        warnings.push(QualityWarning {
            code: "empty".to_string(),
            severity: "error".to_string(),
            message: "译文为空，无法写入草稿。".to_string(),
        });
        return warnings;
    }

    let src_tags = extract_renpy_tags(source);
    let tr_tags = extract_renpy_tags(translation);
    if src_tags != tr_tags {
        warnings.push(QualityWarning {
            code: "tag_mismatch".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "Ren'Py 文本标签不一致：原文 {} vs 译文 {}",
                if src_tags.is_empty() {
                    "无".to_string()
                } else {
                    src_tags.join(" ")
                },
                if tr_tags.is_empty() {
                    "无".to_string()
                } else {
                    tr_tags.join(" ")
                }
            ),
        });
    }

    let src_vars = extract_renpy_vars(source);
    let tr_vars = extract_renpy_vars(translation);
    if src_vars != tr_vars {
        warnings.push(QualityWarning {
            code: "var_mismatch".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "Ren'Py 变量占位符不一致：原文 {} vs 译文 {}",
                if src_vars.is_empty() {
                    "无".to_string()
                } else {
                    src_vars.join(" ")
                },
                if tr_vars.is_empty() {
                    "无".to_string()
                } else {
                    tr_vars.join(" ")
                }
            ),
        });
    }

    let src_printf = extract_printf_placeholders(source);
    let tr_printf = extract_printf_placeholders(translation);
    if src_printf != tr_printf {
        warnings.push(QualityWarning {
            code: "printf_mismatch".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "printf 占位符不一致：原文 {} vs 译文 {}",
                if src_printf.is_empty() {
                    "无".to_string()
                } else {
                    src_printf.join(" ")
                },
                if tr_printf.is_empty() {
                    "无".to_string()
                } else {
                    tr_printf.join(" ")
                }
            ),
        });
    }

    let mut missing_names = Vec::new();
    for name in protected_names {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        if contains_ascii_word(source, trimmed) && !translation.contains(trimmed) {
            missing_names.push(trimmed.to_string());
        }
    }
    if !missing_names.is_empty() {
        warnings.push(QualityWarning {
            code: "protected_name_missing".to_string(),
            severity: "warning".to_string(),
            message: format!("疑似丢失保护人名：{}", missing_names.join("、")),
        });
    }

    let ascii_letters = source.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let is_pure_protected_name = protected_names
        .iter()
        .any(|n| n.trim().eq_ignore_ascii_case(source.trim()));
    if trimmed_tr == source.trim() && ascii_letters >= 4 && !is_pure_protected_name {
        warnings.push(QualityWarning {
            code: "echo".to_string(),
            severity: "warning".to_string(),
            message: "译文与英文原文完全一致（疑似未翻译或原样复读）。".to_string(),
        });
    }

    warnings
}

/// 解析外部 AI 回复文本或文件内容，回填原始 `source` 并执行全套质量护栏校验。
pub fn parse_and_validate(
    raw_input: &str,
    expected_items: &[&QueueItem],
    all_queue: &[QueueItem],
    protected_names: &[String],
) -> CoreResult<ParsePreview> {
    let clean = raw_input.strip_prefix('\u{feff}').unwrap_or(raw_input).trim();
    if clean.is_empty() {
        return Err(CoreError::user("请先粘贴 AI 的回复文本，或选择要导入的结果文件。"));
    }

    let parsed = try_parse_jsonl(clean)
        .or_else(|| {
            for candidate in extract_json_candidates(clean) {
                if let Some(val) = parse_json_tolerant(&candidate)
                    && let Some(hit) = extract_from_json_value(&val)
                {
                    return Some(hit);
                }
            }
            None
        })
        .or_else(|| try_parse_numbered_lines(clean))
        .ok_or_else(|| {
            CoreError::user(
                "未能识别回复格式。支持 JSON 编号映射（{\"1\": \"译文\"}）、JSON 数组、[1] 编号行以及标准 JSONL。",
            )
        })?;

    let queue_by_index: HashMap<usize, &QueueItem> =
        all_queue.iter().map(|item| (item.index, item)).collect();
    let queue_by_source: HashMap<&str, &QueueItem> = all_queue
        .iter()
        .map(|item| (item.source.as_str(), item))
        .collect();
    let expected_set: HashSet<usize> = expected_items.iter().map(|i| i.index).collect();

    let detected_format: String;
    let mut format_note = String::new();
    let mut entries = Vec::<ParsedEntry>::new();
    let mut out_of_range_indices = Vec::<usize>::new();
    let mut matched_expected = HashSet::<usize>::new();

    match parsed {
        RawParsed::ByIndex { format, mut items } => {
            detected_format = format;
            // 若当前分片不是从 #1 开始，但 AI 自动重排成了 1..=len，自动对齐到本片真实编号范围。
            let hits_expected = items.iter().any(|(idx, _)| expected_set.contains(idx));
            let all_within_relative = !expected_items.is_empty()
                && !items.is_empty()
                && expected_items.first().is_some_and(|first| first.index > 1)
                && items
                    .iter()
                    .all(|(idx, _)| *idx >= 1 && *idx <= expected_items.len());
            if !hits_expected && all_within_relative {
                for (idx, _) in &mut items {
                    *idx = expected_items[*idx - 1].index;
                }
                format_note = format!(
                    "检测到 AI 将本片重新从 1 开始编号，已自动对齐至本片范围 #{} ~ #{}。",
                    expected_items.first().map(|i| i.index).unwrap_or(1),
                    expected_items.last().map(|i| i.index).unwrap_or(1)
                );
            }

            // 同编号重复出现时以最后一次为准，防止 AI 自我纠正后出现重复项。
            let mut dedup_map: HashMap<usize, String> = HashMap::new();
            let mut order: Vec<usize> = Vec::new();
            for (idx, tr) in items {
                if !dedup_map.contains_key(&idx) {
                    order.push(idx);
                }
                dedup_map.insert(idx, tr);
            }

            for idx in order {
                let raw_tr = dedup_map.remove(&idx).unwrap_or_default();
                let Some(q) = queue_by_index.get(&idx) else {
                    out_of_range_indices.push(idx);
                    continue;
                };
                // 纯文本编号行里若原文含真实换行、译文写了字面量 `\n`，自动还原为真实换行。
                let translation = if detected_format == "纯文本编号行"
                    && q.source.contains('\n')
                    && raw_tr.contains("\\n")
                    && !raw_tr.contains('\n')
                {
                    raw_tr.replace("\\n", "\n")
                } else {
                    raw_tr
                };
                if expected_set.contains(&idx) {
                    matched_expected.insert(idx);
                }
                let warnings = validate_entry(&q.source, &translation, protected_names);
                entries.push(ParsedEntry {
                    index: q.index,
                    source: q.source.clone(),
                    speaker_name: q.speaker_name.clone(),
                    file: q.file.clone(),
                    translation,
                    warnings,
                });
            }
        }
        RawParsed::BySource { format, items } => {
            detected_format = format;
            let mut seen_src = HashSet::<String>::new();
            for (src, tr) in items {
                if src.trim().is_empty() || !seen_src.insert(src.clone()) {
                    continue;
                }
                if let Some(q) = queue_by_source.get(src.as_str()) {
                    if expected_set.contains(&q.index) {
                        matched_expected.insert(q.index);
                    }
                    let warnings = validate_entry(&q.source, &tr, protected_names);
                    entries.push(ParsedEntry {
                        index: q.index,
                        source: q.source.clone(),
                        speaker_name: q.speaker_name.clone(),
                        file: q.file.clone(),
                        translation: tr,
                        warnings,
                    });
                } else {
                    let warnings = validate_entry(&src, &tr, protected_names);
                    entries.push(ParsedEntry {
                        index: 0,
                        source: src,
                        speaker_name: String::new(),
                        file: "外部导入".to_string(),
                        translation: tr,
                        warnings,
                    });
                }
            }
        }
        RawParsed::Positional { format, items } => {
            detected_format = format;
            if items.len() != expected_items.len() {
                return Err(CoreError::user(format!(
                    "JSON 字符串数组长度（{} 条）与当前分片条数（{} 条）不一致，请改用带编号的 JSON 对象格式。",
                    items.len(),
                    expected_items.len()
                )));
            }
            for (q, tr) in expected_items.iter().zip(items.into_iter()) {
                matched_expected.insert(q.index);
                let warnings = validate_entry(&q.source, &tr, protected_names);
                entries.push(ParsedEntry {
                    index: q.index,
                    source: q.source.clone(),
                    speaker_name: q.speaker_name.clone(),
                    file: q.file.clone(),
                    translation: tr,
                    warnings,
                });
            }
        }
    }

    if entries.is_empty() {
        return Err(CoreError::user(
            "解析到了内容，但没有任何编号或原文匹配当前队列（请确认是否粘贴到了正确的分片）。",
        ));
    }

    let missing_indices: Vec<usize> = expected_items
        .iter()
        .map(|i| i.index)
        .filter(|idx| !matched_expected.contains(idx))
        .collect();

    let mut error_count = 0usize;
    let mut warning_count = 0usize;
    let mut valid_count = 0usize;

    for entry in &entries {
        let has_err = entry.warnings.iter().any(|w| w.severity == "error");
        let has_warn = entry.warnings.iter().any(|w| w.severity == "warning");
        if has_err {
            error_count += 1;
        } else {
            valid_count += 1;
            if has_warn {
                warning_count += 1;
            }
        }
    }

    Ok(ParsePreview {
        detected_format,
        format_note,
        entries,
        missing_indices,
        out_of_range_indices,
        error_count,
        warning_count,
        valid_count,
    })
}
