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
    #[serde(default)]
    pub draft_revision: String,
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
    pub queue_id: String,
    pub overwrite_count: usize,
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
    Objects {
        format: String,
        items: Vec<ObjectReply>,
    },
    Positional {
        format: String,
        items: Vec<String>,
    },
}

#[derive(Debug, Clone)]
struct ObjectReply {
    index: Option<Result<usize, ()>>,
    source: Option<String>,
    translation: String,
}

impl ObjectReply {
    fn from_json(value: &Value, map_index: Option<usize>) -> Option<Self> {
        let source = value.get("source").and_then(Value::as_str).map(str::to_owned);
        let mut index = map_index.map(Ok);
        for field in ["id", "index", "num"].iter().filter_map(|k| value.get(*k)) {
            let number = field.as_u64().and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n > 0)
                .or_else(|| field.as_str().and_then(parse_index_key)).ok_or(());
            if index.is_some_and(|prior| prior != number) {
                index = Some(Err(()));
                break;
            }
            index = Some(number);
        }
        if index.is_none() && source.is_none() {
            return None;
        }
        let translation = value.as_str().or_else(|| {
            ["translation", "text", "zh", "target"].iter()
                .find_map(|k| value.get(*k).and_then(Value::as_str))
        })?.to_owned();
        Some(Self { index, source, translation })
    }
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
    // 去掉空格标志与 Python printf 不存在的 `b` 转换符，消除 "100% sure" / "50% off" / "90% done" / "50% better" 误报。
    RE.get_or_init(|| {
        Regex::new(r"%(?:\([A-Za-z_]\w*\))?[#0\-+]?(?:\d+|\*)?(?:\.(?:\d+|\*))?[diouxXeEfFgGcrs%]")
            .unwrap()
    })
}

fn speaker_tag_leak_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<\s*说话人\s*[:：][^>\n]+>").unwrap())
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
            if let Some(row) = ObjectReply::from_json(value, None) {
                return Some(RawParsed::Objects {
                    format: "标准 JSONL".to_string(),
                    items: vec![row],
                });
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
            let mut rows = Vec::new();
            for (k, v) in map {
                let Some(idx) = parse_index_key(k) else {
                    continue;
                };
                if let Some(row) = ObjectReply::from_json(v, Some(idx)) {
                    rows.push(row);
                }
            }
            if !rows.is_empty() {
                rows.sort_by_key(|r| r.index);
                return Some(RawParsed::Objects {
                    format: "JSON 编号映射".to_string(),
                    items: rows,
                });
            }
            None
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return None;
            }
            // 1. 对象数组：[{"id": 1, "translation": "..."}] 或 [{"source": "...", "translation": "..."}]
            let items: Vec<_> = arr.iter().filter_map(|v| ObjectReply::from_json(v, None)).collect();
            if !items.is_empty() {
                let numbered = items.iter().any(|r| r.index.is_some());
                return Some(RawParsed::Objects {
                    format: if numbered { "JSON 对象数组" } else { "JSON 原文对照数组" }.into(),
                    items,
                });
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
        if let Ok(value) = serde_json::from_str::<Value>(trimmed)
            && let Some(row) = ObjectReply::from_json(&value, None)
        {
            items.push(row);
        }
    }

    // 只有当有效 JSONL 行占主流（或者至少 1 行且总行数一致）时按标准 JSONL 处理。
    if !items.is_empty() && (items.len() >= 2 || items.len() == non_empty_lines) {
        return Some(RawParsed::Objects {
            format: "标准 JSONL".to_string(),
            items,
        });
    }
    None
}

/// 解析所有 Markdown 围栏代码块；多个同类型 JSON 代码块自动合并，避免丢失第 2..N 块。
fn try_parse_fenced_json_blocks(clean: &str) -> Option<RawParsed> {
    let mut parsed_blocks: Vec<RawParsed> = Vec::new();
    for caps in fence_regex().captures_iter(clean) {
        if let Some(m) = caps.get(1) {
            let block = m.as_str().trim();
            if block.is_empty() {
                continue;
            }
            if let Some(val) = parse_json_tolerant(block)
                && let Some(hit) = extract_from_json_value(&val)
            {
                parsed_blocks.push(hit);
            }
        }
    }
    if parsed_blocks.is_empty() {
        return None;
    }
    if parsed_blocks.len() == 1 {
        return parsed_blocks.into_iter().next();
    }

    let first_is_obj = matches!(parsed_blocks[0], RawParsed::Objects { .. });
    if first_is_obj && parsed_blocks.iter().all(|b| matches!(b, RawParsed::Objects { .. })) {
        let mut merged = Vec::new();
        let format = match &parsed_blocks[0] {
            RawParsed::Objects { format, .. } => format.clone(),
            _ => unreachable!(),
        };
        for b in parsed_blocks {
            if let RawParsed::Objects { items, .. } = b {
                merged.extend(items);
            }
        }
        return Some(RawParsed::Objects {
            format,
            items: merged,
        });
    }

    parsed_blocks.into_iter().next()
}

/// 在无代码块围栏的正文中按括号平衡扫描 JSON 对象/数组片段，
/// 跳过散落在 AI 说明里的 `{i}` / `{b}` 等 Ren'Py 标签。
fn extract_balanced_json_candidates(clean: &str) -> Vec<String> {
    let bytes = clean.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let open = bytes[i];
        if open != b'{' && open != b'[' {
            i += 1;
            continue;
        }
        let close = if open == b'{' { b'}' } else { b']' };
        let mut depth = 0usize;
        let mut in_str = false;
        let mut esc = false;
        let mut j = i;
        let mut matched_end = None;

        while j < bytes.len() {
            let b = bytes[j];
            if in_str {
                if esc {
                    esc = false;
                } else if b == b'\\' {
                    esc = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == open {
                depth += 1;
            } else if b == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    matched_end = Some(j);
                    break;
                }
            }
            j += 1;
        }

        if let Some(end) = matched_end {
            let slice = &clean[i..=end];
            if slice.len() >= 4 {
                out.push(slice.to_string());
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    // 优先尝试最长的平衡 JSON 块，避免前面短小的示例片段劫持真正的大译文块。
    out.sort_by_key(|s| std::cmp::Reverse(s.len()));
    out
}

fn looks_like_closing_note_header(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    trimmed == "---"
        || trimmed == "***"
        || trimmed.starts_with("说明：")
        || trimmed.starts_with("说明:")
        || trimmed.starts_with("备注：")
        || trimmed.starts_with("备注:")
        || trimmed.starts_with("注意：")
        || trimmed.starts_with("注意:")
        || trimmed.starts_with("翻译说明")
        || trimmed.starts_with("修改说明")
        || trimmed.starts_with("【说明")
        || trimmed.starts_with("【备注")
        || lower.starts_with("note:")
        || lower.starts_with("notes:")
        || lower.starts_with("explanation:")
}

fn looks_like_closing_chatter(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    trimmed.starts_with("希望")
        || trimmed.starts_with("以上")
        || trimmed.starts_with("如有")
        || trimmed.starts_with("如果")
        || trimmed.starts_with("需要")
        || trimmed.starts_with("已完成")
        || lower.starts_with("hope this helps")
        || lower.starts_with("let me know")
}

fn try_parse_numbered_lines(clean: &str) -> Option<RawParsed> {
    let re = numbered_line_regex();
    let mut items: Vec<(usize, String)> = Vec::new();
    let mut saw_blank_since_item = false;

    for raw_line in clean.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            continue;
        }
        if trimmed.is_empty() {
            if !items.is_empty() {
                saw_blank_since_item = true;
            }
            continue;
        }
        // 已开始收录编号条目后遇到“说明：/备注：/---”等收尾说明标题，立即停止，避免把说明里的 `1. 已保留标签` 当成译文覆盖 #1。
        if !items.is_empty() && looks_like_closing_note_header(trimmed) {
            break;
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
                saw_blank_since_item = false;
                continue;
            }
        }
        if let Some((_, last_text)) = items.last_mut() {
            if saw_blank_since_item && looks_like_closing_chatter(trimmed) {
                break;
            }
            if !last_text.is_empty() {
                last_text.push('\n');
            }
            last_text.push_str(trimmed);
            saw_blank_since_item = false;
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

const PAIRED_RENPY_TAGS: [&str; 15] = [
    "b",
    "i",
    "u",
    "s",
    "a",
    "k",
    "color",
    "size",
    "font",
    "alpha",
    "outlinecolor",
    "cps",
    "rt",
    "rb",
    "plain",
];

fn renpy_tag_base_name(tag_inner: &str) -> (&str, bool) {
    let trimmed = tag_inner.trim();
    if let Some(rest) = trimmed.strip_prefix('/') {
        (rest.split('=').next().unwrap_or("").trim(), true)
    } else {
        (trimmed.split('=').next().unwrap_or("").trim(), false)
    }
}

/// 提取 Ren'Py `{...}` 标签并校验语法闭合与配对嵌套顺序（防范 `{/b}你好{b}` 等会在 Ren'Py 崩错的标签）。
fn inspect_renpy_tags(text: &str) -> (Vec<String>, bool, bool) {
    let chars: Vec<char> = text.chars().collect();
    let mut tags = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut syntax_invalid = false;
    let mut nesting_invalid = false;
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                i += 2;
                continue;
            }
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != '}' && chars[i] != '{' {
                i += 1;
            }
            if i < chars.len() && chars[i] == '}' {
                let tag: String = chars[start..=i].iter().collect();
                let inner: String = chars[start + 1..i].iter().collect();
                let (base, is_close) = renpy_tag_base_name(&inner);
                let base_lower = base.to_ascii_lowercase();
                if PAIRED_RENPY_TAGS.contains(&base_lower.as_str()) {
                    if is_close {
                        if let Some(pos) = stack.iter().rposition(|t| t == &base_lower) {
                            if pos + 1 != stack.len() {
                                nesting_invalid = true;
                            }
                            stack.remove(pos);
                        } else {
                            nesting_invalid = true;
                        }
                    } else {
                        stack.push(base_lower);
                    }
                }
                tags.push(tag);
                i += 1;
            } else {
                syntax_invalid = true;
            }
        } else {
            // Ren'Py 只转义左括号，"{{text}" 的右括号是普通文字。
            i += 1;
        }
    }
    if !stack.is_empty() {
        nesting_invalid = true;
    }
    (tags, syntax_invalid, nesting_invalid)
}

/// 按完整表达式比较插值。左方括号可以双写转义，表达式内还允许索引和带引号的键。
fn inspect_renpy_vars(text: &str) -> (Vec<String>, bool) {
    let mut vars = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, '[')) = chars.find(|(_, c)| *c == '[') {
        if chars.next_if(|(_, c)| *c == '[').is_some() {
            continue;
        }
        let mut depth = 1;
        let mut quote = None;
        while let Some((pos, c)) = chars.next() {
            if let Some(delimiter) = quote {
                if c == '\\' {
                    chars.next();
                } else if c == delimiter {
                    quote = None;
                }
            } else if matches!(c, '\'' | '"') {
                quote = Some(c);
            } else if c == '[' {
                depth += 1;
            } else if c == ']' {
                depth -= 1;
                if depth == 0 {
                    vars.push(text[start..=pos].to_owned());
                    break;
                }
            }
        }
        if depth != 0 {
            return (vars, true);
        }
    }
    vars.sort();
    (vars, false)
}

/// 剥离 Ren'Py `{...}` 标签与 `[...]` 变量后提取纯文本，供回显检测避免被标签干扰。
fn strip_renpy_markup(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                out.push('{');
                i += 2;
                continue;
            }
            while i < chars.len() && chars[i] != '}' {
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
        } else if chars[i] == '[' {
            if i + 1 < chars.len() && chars[i + 1] == '[' {
                out.push('[');
                i += 2;
                continue;
            }
            while i < chars.len() && chars[i] != ']' {
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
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

/// 大小写不敏感地判断英文专有名词是否作为完整单词出现（在中文语境如“跟着Keitaro走”同样成立，
/// 同时可避免 `Yoshi` 误匹配 `Yoshinori` 或 `Jin` 误匹配 `Hyunjin`）。
fn contains_ascii_word_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let hay_lower = haystack.to_ascii_lowercase();
    let ndl_lower = needle.to_ascii_lowercase();
    let bytes = hay_lower.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = hay_lower[start..].find(&ndl_lower) {
        let pos = start + rel;
        let end = pos + ndl_lower.len();
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
        while start < hay_lower.len() && !hay_lower.is_char_boundary(start) {
            start += 1;
        }
        if start >= hay_lower.len() {
            break;
        }
    }
    false
}

fn looks_like_ai_refusal(translation: &str) -> bool {
    let trimmed = translation.trim();
    let lower = trimmed.to_ascii_lowercase();
    const REFUSAL_PATTERNS: [&str; 12] = [
        "i cannot fulfill",
        "i can't fulfill",
        "i cannot translate",
        "i can't translate",
        "i'm sorry, but i can",
        "i apologize, but i cannot",
        "as an ai",
        "抱歉，我无法",
        "对不起，我无法",
        "无法翻译此类",
        "无法翻译这段",
        "作为人工智能",
    ];
    REFUSAL_PATTERNS.iter().any(|p| lower.contains(p))
}

/// 对单条译文执行质量护栏校验（空译文、Ren'Py 标签与嵌套、方括号变量、printf 占位符、保护人名、说话人标签泄漏、拒答与原样复读）。
pub fn missing_names(source: &str, translation: &str, protected_names: &[String]) -> Vec<String> {
    let mut missing_names = Vec::new();
    for name in protected_names {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        if contains_ascii_word_ci(source, trimmed) && !contains_ascii_word_ci(translation, trimmed)
        {
            missing_names.push(trimmed.to_string());
        }
    }
    missing_names
}

pub fn ensure_translation(source: &str, translation: &str, names: &[String]) -> CoreResult<()> {
    if let Some(error) = format_errors(source, translation).first() {
        return Err(CoreError::user(format!("{} 原文：{}", error.message, source)));
    }
    let missing = missing_names(source, translation, names);
    if missing.is_empty() { Ok(()) } else {
        Err(CoreError::user(format!("译文缺少角色原名 {}。原文：{}", missing.join("、"), source)))
    }
}

fn format_errors(source: &str, translation: &str) -> Vec<QualityWarning> {
    let mut warnings = Vec::new();
    if !source.contains(['[', '{', '%']) && !translation.contains(['[', '{', '%']) {
        return warnings;
    }

    let (mut src_tags, _, _) = inspect_renpy_tags(source);
    let (mut tr_tags, tr_tag_syntax_bad, tr_tag_nesting_bad) = inspect_renpy_tags(translation);
    // 原文可能是省略结束标签的片段。保留相同标签序列，但禁止译文新引入错误嵌套。
    let reordered = src_tags != tr_tags;
    src_tags.sort();
    tr_tags.sort();
    if tr_tag_syntax_bad {
        warnings.push(QualityWarning {
            code: "tag_mismatch".to_string(),
            severity: "error".to_string(),
            message: "译文存在未闭合的 Ren'Py 文本标签。".to_string(),
        });
    } else if src_tags != tr_tags {
        warnings.push(QualityWarning {
            code: "tag_mismatch".to_string(),
            severity: "error".to_string(),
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
    } else if tr_tag_nesting_bad && reordered {
        warnings.push(QualityWarning {
            code: "tag_mismatch".to_string(),
            severity: "error".to_string(),
            message: "译文中的 Ren'Py 成对标签顺序颠倒或嵌套未闭合（如 {/b}...{b}），可能导致游戏报错。".to_string(),
        });
    }

    let (src_vars, _) = inspect_renpy_vars(source);
    let (tr_vars, tr_var_syntax_bad) = inspect_renpy_vars(translation);
    if tr_var_syntax_bad {
        warnings.push(QualityWarning {
            code: "var_mismatch".to_string(),
            severity: "error".to_string(),
            message: "译文存在未闭合的 Ren'Py 变量，普通左方括号须写成 [[。".to_string(),
        });
    } else if src_vars != tr_vars {
        warnings.push(QualityWarning {
            code: "var_mismatch".to_string(),
            severity: "error".to_string(),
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
            severity: "error".to_string(),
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

    warnings
}

pub fn validate_entry(
    source: &str,
    translation: &str,
    protected_names: &[String],
) -> Vec<QualityWarning> {
    let trimmed_tr = translation.trim();
    if trimmed_tr.is_empty() {
        return vec![QualityWarning {
            code: "empty".to_string(),
            severity: "error".to_string(),
            message: "译文为空，无法写入草稿。".to_string(),
        }];
    }
    let mut warnings = format_errors(source, translation);
    let missing_names = missing_names(source, translation, protected_names);
    if !missing_names.is_empty() {
        warnings.push(QualityWarning {
            code: "protected_name_missing".to_string(),
            severity: "error".to_string(),
            message: format!("缺少角色原名：{}", missing_names.join("、")),
        });
    }

    if speaker_tag_leak_regex().is_match(trimmed_tr) {
        warnings.push(QualityWarning {
            code: "speaker_tag_leak".to_string(),
            severity: "warning".to_string(),
            message: "译文误保留了提示词中的 `<说话人: ...>` 上下文标签，请删除。".to_string(),
        });
    }

    if looks_like_ai_refusal(trimmed_tr) {
        warnings.push(QualityWarning {
            code: "refusal".to_string(),
            severity: "warning".to_string(),
            message: "译文疑似为 AI 拒答/安全提示，请人工核对或换模型重翻。".to_string(),
        });
    }

    let plain_src = strip_renpy_markup(source);
    let plain_tr = strip_renpy_markup(trimmed_tr);
    let ascii_letters = plain_src.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let is_pure_protected_name = protected_names
        .iter()
        .any(|n| n.trim().eq_ignore_ascii_case(plain_src.trim()));
    if plain_tr.trim() == plain_src.trim() && ascii_letters >= 4 && !is_pure_protected_name {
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

    // 解析优先级：标准 JSONL -> 整段合法 JSON -> Markdown 代码块（多块自动合并）-> 纯文本编号行 -> 平衡括号扫描 JSON。
    // 将纯文本编号行置于贪婪子串 JSON 扫描之前，避免编号回复中夹带 `["Yes"]` 或 `{"1": "示例"}` 时劫持整篇解析。
    let parsed = try_parse_jsonl(clean)
        .or_else(|| parse_json_tolerant(clean).and_then(|val| extract_from_json_value(&val)))
        .or_else(|| try_parse_fenced_json_blocks(clean))
        .or_else(|| {
            let numbered = try_parse_numbered_lines(clean);
            let balanced_json = extract_balanced_json_candidates(clean)
                .into_iter()
                .find_map(|cand| parse_json_tolerant(&cand).and_then(|v| extract_from_json_value(&v)));
            match (numbered, balanced_json) {
                (Some(n), Some(j)) => {
                    let n_len = match &n {
                        RawParsed::ByIndex { items, .. } => items.len(),
                        RawParsed::Objects { items, .. } => items.len(),
                        RawParsed::Positional { items, .. } => items.len(),
                    };
                    let j_len = match &j {
                        RawParsed::ByIndex { items, .. } => items.len(),
                        RawParsed::Objects { items, .. } => items.len(),
                        RawParsed::Positional { items, .. } => items.len(),
                    };
                    if j_len > n_len { Some(j) } else { Some(n) }
                }
                (Some(n), None) => Some(n),
                (None, Some(j)) => Some(j),
                (None, None) => None,
            }
        })
        .ok_or_else(|| {
            CoreError::user(
                "未能识别回复格式。支持 JSON 编号映射（{\"1\": \"译文\"}）、JSON 数组、[1] 编号行以及标准 JSONL。",
            )
        })?;

    let queue_by_index: HashMap<usize, &QueueItem> = expected_items
        .iter()
        .map(|&item| (item.index, item))
        .collect();
    let queue_by_source: HashMap<&str, &QueueItem> = all_queue
        .iter()
        .map(|item| (item.source.as_str(), item))
        .collect();
    let expected_set: HashSet<usize> = expected_items.iter().map(|i| i.index).collect();

    let detected_format: String;
    let queue_id = super::queue_id(all_queue);
    // 同一回复可能包含多个代码块。任何显式的旧编号集都应阻断整次导回。
    static QUEUE_FIELD: OnceLock<Regex> = OnceLock::new();
    let field = QUEUE_FIELD.get_or_init(|| Regex::new(r#""queue_id"\s*:\s*"([^"]*)""#).unwrap());
    let mut verified = false;
    for capture in field.captures_iter(clean) {
        if capture[1] != queue_id {
            return Err(CoreError::user("回复的 queue_id 与当前待译队列不一致，请检查游戏及原文文件。"));
        }
        verified = true;
    }
    let source_bound = matches!(&parsed, RawParsed::Objects { items, .. }
        if items.iter().all(|row| row.source.is_some()));
    let format_note = if !verified && !source_bound {
        "回复只有编号或位置，没有队列标识。请逐条核对原文与译文，避免旧回复错位。".into()
    } else { String::new() };
    let mut entries = Vec::<ParsedEntry>::new();
    let mut out_of_range_indices = Vec::<usize>::new();
    let mut matched_expected = HashSet::<usize>::new();

    // 只要回复携带编号，就走当前分片的编号校验；无编号 JSONL 仍可按原文导入整包。
    let parsed = match parsed {
        RawParsed::Objects { format, items } if items.iter().any(|row| row.index.is_some()) => {
            let mut numbered = Vec::with_capacity(items.len());
            for row in items {
                let source = row.source.as_deref();
                let idx = match row.index {
                    Some(Ok(idx)) => idx,
                    Some(Err(())) => return Err(CoreError::user("回复中的编号无效或相互冲突，请核对当前分片。")),
                    None => source.and_then(|s| queue_by_source.get(s)).map(|q| q.index)
                        .ok_or_else(|| CoreError::user("编号回复中包含队列外的无编号原文，请核对当前分片。"))?,
                };
                if let (Some(source), Some(q)) = (source, queue_by_index.get(&idx))
                    && source != q.source
                {
                    return Err(CoreError::user(format!(
                        "编号 #{idx} 与回复中的原文不一致，请核对当前分片后再导入。"
                    )));
                }
                numbered.push((idx, row.translation));
            }
            RawParsed::ByIndex { format, items: numbered }
        }
        other => other,
    };

    match parsed {
        RawParsed::ByIndex { format, items } => {
            detected_format = format;
            // 严禁在编号全不命中当前分片时静默重编号：防止把第 1 片贴进第 2 片，或把补翻子集 1..N 误覆盖第 2 片前 N 条。
            if !expected_set.is_empty()
                && !items.is_empty()
                && !items.iter().any(|(idx, _)| expected_set.contains(idx))
            {
                let got_min = items.iter().map(|(i, _)| *i).min().unwrap_or(0);
                let got_max = items.iter().map(|(i, _)| *i).max().unwrap_or(0);
                let exp_first = expected_items.first().map(|i| i.index).unwrap_or(0);
                let exp_last = expected_items.last().map(|i| i.index).unwrap_or(0);
                return Err(CoreError::user(format!(
                    "解析结果中的编号（#{got_min} ~ #{got_max}）与当前分片（#{exp_first} ~ #{exp_last}）完全不匹配，已拦截以防错位覆盖。请确认是否切到了正确分片，或要求 AI 保持当前分片原始编号。"
                )));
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
                matched_expected.insert(idx);
                let warnings = validate_entry(&q.source, &translation, protected_names);
                entries.push(ParsedEntry {
                    draft_revision: String::new(),
                    index: q.index,
                    source: q.source.clone(),
                    speaker_name: q.speaker_name.clone(),
                    file: q.file.clone(),
                    translation,
                    warnings,
                });
            }
        }
        RawParsed::Objects { format, items } => {
            detected_format = format;
            // 同原文重复出现时与 ByIndex / load_jsonl_map 一致：后者覆盖前者，同时保留首次出现顺序。
            let mut dedup_map: HashMap<String, String> = HashMap::new();
            let mut order: Vec<String> = Vec::new();
            for row in items {
                let src = row.source.unwrap_or_default();
                if src.trim().is_empty() {
                    continue;
                }
                if !dedup_map.contains_key(&src) {
                    order.push(src.clone());
                }
                dedup_map.insert(src, row.translation);
            }
            for src in order {
                let tr = dedup_map.remove(&src).unwrap_or_default();
                if let Some(q) = queue_by_source.get(src.as_str()) {
                    if expected_set.contains(&q.index) {
                        matched_expected.insert(q.index);
                    }
                    let warnings = validate_entry(&q.source, &tr, protected_names);
                    entries.push(ParsedEntry {
                        draft_revision: String::new(),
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
                        draft_revision: String::new(),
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
            for (q, tr) in expected_items.iter().zip(items) {
                matched_expected.insert(q.index);
                let warnings = validate_entry(&q.source, &tr, protected_names);
                entries.push(ParsedEntry {
                    draft_revision: String::new(),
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
        queue_id,
        overwrite_count: 0,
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
