use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{game_data_dir, validate_game_root};
use crate::fs_guard::no_links;
use crate::pretranslate::rpa::{read_rpa_scripts_with_layout, rpyc, visit_compiled};
use crate::{CoreError, CoreResult};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueueItem {
    /// 1-based 全局编号，供外部 AI 编号对照回填。
    pub index: usize,
    pub source: String,
    pub kind: String,
    pub speaker: String,
    pub speaker_name: String,
    pub file: String,
    pub line: usize,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractStats {
    #[serde(default)]
    pub compiled_read: usize,
    #[serde(default)]
    pub compiled_failed: usize,
    #[serde(default)]
    pub compiled_texts: usize,
    pub disk_rpy_files: usize,
    pub rpa_files_scanned: usize,
    pub rpa_rpy_files: usize,
    pub rpyc_files_found: usize,
    pub rpyc_only: bool,
    pub characters_found: usize,
    pub total_candidates: usize,
    pub skipped_existing: usize,
    pub queued_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ExtractOutput {
    pub items: Vec<QueueItem>,
    pub stats: ExtractStats,
    pub detected_characters: Vec<String>,
}

struct ScriptSource {
    rel_path: String,
    file_name: String,
    content: String,
    compiled: Option<rpyc::TextTree>,
}

struct Patterns {
    character_named: Regex,
    character_definition: Regex,
    character_inherited: Regex,
    dialogue: Regex,
    quoted_dialogue: Regex,
    triple_say_start: Regex,
    monologue_directive: Regex,
    narration: Regex,
    menu: Regex,
    screen_text: Regex,
    translation_call: Regex,
    dynamic_list_start: Regex,
    show_screen_text: Regex,
    reaction_map_start: Regex,
    reaction_pair: Regex,
    python_string: Regex,
    python_block_start: Regex,
    translate_block_start: Regex,
    label: Regex,
    ascii_letter: Regex,
    file_like: Regex,
    short_code: Regex,
    error_id: Regex,

}

const MAX_IMPORT_FILE_BYTES: u64 = 32 * 1024 * 1024;

fn patterns() -> &'static Patterns {
    static PATS: OnceLock<Patterns> = OnceLock::new();
    PATS.get_or_init(|| {
        let lit = r#"(?:[uU]?[rR]?|[rR][uU]?)(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')"#;
        let quoted = format!(r"(?P<quoted>{lit})");
        let character_def = r"^\s*(?:(?:\$|define(?:\s+-?\d+)?)\s+)?(?P<var>[A-Za-z_][\w.]*)\s*=\s*(?:Dynamic|ADV|NVL)?Character\(";
        let speaker_attrs = r"(?P<speaker>[A-Za-z_][\w.]*)(?:\s+(?:@|[@-]?[A-Za-z_]\w*))*";
        let say_tail = r#"(?:\s+(?:with\s+[A-Za-z_][\w.]*(?:\([^)]*\))?|\([^)]*\)|nointeract|multiple\s+\d+))*\s*(?:#.*)?$"#;
        Patterns {
            // 支持 define / $ / init python 内直接赋值，兼容 Character / DynamicCharacter / ADVCharacter / NVLCharacter 及 name= 关键字参数。
            character_named: Regex::new(&format!(
                r"{character_def}\s*(?:name\s*=\s*)?(?:_\(\s*)?{quoted}"
            ))
            .unwrap(),
            character_definition: Regex::new(character_def).unwrap(),
            character_inherited: Regex::new(&format!(
                r"(?m){character_def}\s*kind\s*=\s*(?P<kind>[A-Za-z_][\w.]*)\s*[,)]"
            )).unwrap(),
            // 允许立绘属性带 `-` / `@` 修饰符（如 `e -happy "Hi"`、`e @ smile "Hi"`）及常见 say 尾随从句。
            dialogue: Regex::new(&format!(
                r"^\s*{speaker_attrs}\s+{quoted}{say_tail}"
            ))
            .unwrap(),
            // 支持字符串说话人（如 `"Stranger" "Who are you?"`）。
            quoted_dialogue: Regex::new(&format!(
                r"^\s*(?P<speaker_q>{lit})\s+{quoted}{say_tail}"
            ))
            .unwrap(),
            triple_say_start: Regex::new(&format!(
                r#"^\s*(?:(?:{speaker_attrs}|(?P<speaker_q>{lit}))\s+)?(?P<raw>[uU]?[rR]?|[rR][uU]?)(?P<delim>"""|''')(?P<rest>.*)$"#,
            )).unwrap(),
            monologue_directive: Regex::new(
                r"^rpy\s+monologue\s+(single|double|none)\s*(?:#.*)?$",
            )
            .unwrap(),
            narration: Regex::new(&format!(r"^\s*{quoted}{say_tail}")).unwrap(),
            menu: Regex::new(&format!(
                r"^\s*{quoted}\s*(?:if\s+[^:]+)?\s*:\s*(?:#.*)?$"
            ))
            .unwrap(),
            screen_text: Regex::new(&format!(
                r"^\s*(?:text|textbutton|label|tooltip)\s+{quoted}"
            ))
            .unwrap(),
            translation_call: Regex::new(&format!(
                r"(?:^|[^A-Za-z0-9_])_(?:p)?\(\s*{quoted}\s*\)"
            ))
            .unwrap(),
            dynamic_list_start: Regex::new(
                r"^\s*(?:default\s+)?(?P<name>[A-Za-z_]\w*)\s*=\s*\[",
            )
            .unwrap(),
            show_screen_text: Regex::new(&format!(
                r#"renpy\.show_screen\(\s*[uU]?["'](?P<screen>[A-Za-z_]\w*)["']\s*,\s*{quoted}"#
            ))
            .unwrap(),
            reaction_map_start: Regex::new(r"^\s*(?P<name>[A-Za-z_]\w*)\s*=\s*\{").unwrap(),
            reaction_pair: Regex::new(&format!(
                r"^\s*[\[(]\s*{quoted}\s*,\s*{lit}"
            ))
            .unwrap(),
            python_string: Regex::new(lit).unwrap(),
            python_block_start: Regex::new(
                r"^\s*(?:init(?:\s+-?\d+)?\s+)?python(?:\s+(?:early|hide|in\s+[A-Za-z_][\w.]*))?\s*:\s*(?:#.*)?$",
            )
            .unwrap(),
            translate_block_start: Regex::new(
                r"^\s*translate\s+[A-Za-z_]\w*\s+.*:\s*(?:#.*)?$",
            )
            .unwrap(),
            label: Regex::new(r"^\s*label\s+([A-Za-z_]\w*)\s*:").unwrap(),
            ascii_letter: Regex::new(r"[A-Za-z]").unwrap(),
            file_like: Regex::new(
                r"(?i)\.(?:png|jpe?g|webp|gif|mp[34]|ogg|wav|rpyc?|rpa|ttf|otf)$",
            )
            .unwrap(),
            short_code: Regex::new(r"^[A-Z0-9_+.-]+$").unwrap(),
            error_id: Regex::new(r"^error_\d+$").unwrap(),

        }
    })
}

/// 统计一行文本在字符串字面量和 `#` 注释之外的括号净深度变化，用于准确识别单行/多行数组与字典闭合。
fn bracket_delta_outside_strings(line: &str, open: u8, close: u8) -> i32 {
    scan_line(line, open, close).1
}

// 注释和列表深度共享引号及转义处理，避免把颜色值里的井号截断。
fn scan_line(line: &str, open: u8, close: u8) -> (&str, i32) {
    let bytes = line.as_bytes();
    let mut delta = 0i32;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    for (index, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        if b == b'#' {
            return (&line[..index], delta);
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            continue;
        }
        if b == open {
            delta += 1;
        } else if b == close {
            delta -= 1;
        }
    }
    (line, delta)
}

fn is_say_speaker(characters: &HashMap<String, String>, speaker: &str) -> bool {
    characters.contains_key(speaker)
        || matches!(speaker, "extend" | "centered" | "narrator" | "nvl_narrator")
}

fn read_triple_body<'a>(
    mut line: &'a str,
    delim: &str,
    lines: &mut impl Iterator<Item = (usize, &'a str)>,
) -> Option<String> {
    let mut body = String::new();
    loop {
        let mut escaped = false;
        for (offset, ch) in line.char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if line[offset..].starts_with(delim) {
                body.push_str(&line[..offset]);
                return Some(body);
            }
        }
        body.push_str(line);
        body.push('\n');
        line = lines.next()?.1;
    }
}

fn monologue_sources(body: &str, raw: bool, separator: &str) -> Vec<(usize, String)> {
    if raw {
        return vec![(0, body.to_string())];
    }
    static RULES: OnceLock<(Regex, Regex, Regex, Regex)> = OnceLock::new();
    let (indent, wrapped, spaces, escapes) = RULES.get_or_init(|| {
        (
            Regex::new(r"[ \t]*\n[ \t]*").unwrap(),
            Regex::new(r"[ \n]+").unwrap(),
            Regex::new(r" +").unwrap(),
            Regex::new(r"\\(u([0-9a-fA-F]{1,4})|.)").unwrap(),
        )
    });
    // Ren'Py 先按实际空行分段，再压缩段内折行、处理转义；字面量 \n 不参与分段。
    let body = indent.replace_all(body, "\n");
    let mut line_offset = 0;
    let paragraphs = if separator.is_empty() {
        vec![body.as_ref()]
    } else {
        body.split(separator).collect()
    };
    paragraphs
        .into_iter()
        .filter_map(|part| {
            let trimmed = part.trim_start();
            let offset = line_offset + part[..part.len() - trimmed.len()].matches('\n').count();
            line_offset += part.matches('\n').count() + separator.len();
            let trimmed = trimmed.trim_end();
            if trimmed.is_empty() {
                return None;
            }
            let whitespace = if separator.is_empty() {
                spaces
            } else {
                wrapped
            };
            let text = whitespace.replace_all(trimmed, " ");
            let decoded = escapes.replace_all(&text, |caps: &regex::Captures<'_>| match &caps[1] {
                "{" => "{{".into(),
                "[" => "[[".into(),
                "%" => "%%".into(),
                "n" => "\n".into(),
                value => caps
                    .get(2)
                    .and_then(|hex| u32::from_str_radix(hex.as_str(), 16).ok())
                    .and_then(char::from_u32)
                    .map_or_else(|| value.to_string(), |ch| ch.to_string()),
            });
            Some((offset, decoded.into_owned()))
        })
        .collect()
}

/// 纯 Rust 解码 Python 字符串字面量（保留 Ren'Py `{tag}` / `[var]` / `%%` 语法）。
pub fn decode_python_string_literal(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let quote_pos = trimmed.find(['"', '\''])?;
    let prefix = &trimmed[..quote_pos];
    if !prefix
        .bytes()
        .all(|b| matches!(b, b'u' | b'U' | b'r' | b'R'))
    {
        return None;
    }
    let is_raw = prefix.bytes().any(|b| b == b'r' || b == b'R');
    let rest = &trimmed[quote_pos..];
    let quote = rest.as_bytes().first().copied()?;
    if rest.len() < 2 || rest.as_bytes().last().copied() != Some(quote) {
        return None;
    }
    let inner = &rest[1..rest.len() - 1];
    if is_raw {
        return Some(inner.to_string());
    }

    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let Some(esc) = chars.next() else {
            out.push('\\');
            break;
        };
        match esc {
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'a' => out.push('\u{0007}'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000C}'),
            'v' => out.push('\u{000B}'),
            '\n' => {}
            'x' => {
                if let Some(code) = take_hex(&mut chars, 2)
                    && let Some(c) = char::from_u32(code)
                {
                    out.push(c);
                } else {
                    out.push('\\');
                    out.push('x');
                }
            }
            'u' => {
                if let Some(code) = take_hex(&mut chars, 4)
                    && let Some(c) = char::from_u32(code)
                {
                    out.push(c);
                } else {
                    out.push('\\');
                    out.push('u');
                }
            }
            'U' => {
                if let Some(code) = take_hex(&mut chars, 8)
                    && let Some(c) = char::from_u32(code)
                {
                    out.push(c);
                } else {
                    out.push('\\');
                    out.push('U');
                }
            }
            '0'..='7' => {
                let mut val = (esc as u32) - ('0' as u32);
                for _ in 0..2 {
                    if let Some(&next) = chars.peek()
                        && ('0'..='7').contains(&next)
                    {
                        chars.next();
                        val = (val << 3) | ((next as u32) - ('0' as u32));
                    } else {
                        break;
                    }
                }
                if let Some(c) = char::from_u32(val & 0xFF) {
                    out.push(c);
                }
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    Some(out)
}

fn take_hex(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, count: usize) -> Option<u32> {
    let mut buf = String::with_capacity(count);
    for _ in 0..count {
        let &c = chars.peek()?;
        if !c.is_ascii_hexdigit() {
            return None;
        }
        buf.push(c);
        chars.next();
    }
    u32::from_str_radix(&buf, 16).ok()
}

pub fn should_keep_source(source: &str) -> bool {
    let p = patterns();
    let stripped = source.trim();
    if stripped.is_empty() || !p.ascii_letter.is_match(stripped) {
        return false;
    }
    if stripped.starts_with("http://") || stripped.starts_with("https://") {
        return false;
    }
    if p.file_like.is_match(stripped) {
        return false;
    }
    if stripped.chars().count() <= 4 && p.short_code.is_match(stripped)
        && !matches!(stripped, "OK" | "YES" | "NO" | "ON" | "OFF" | "SAVE" | "LOAD" | "QUIT" | "BACK" | "NEXT" | "EXIT" | "SKIP" | "AUTO" | "HELP" | "PLAY" | "MENU" | "HIDE" | "SHOW" | "STOP" | "GO" | "RUN" | "WAIT" | "OPEN") {
        return false;
    }
    true
}

fn file_priority(rel_path: &str, file_name: &str, rules: &crate::packs::ExtractionRules) -> (u8, String, String) {
    let lower_name = file_name.to_ascii_lowercase();
    let ui_files = [
        "options.rpy",
        "gui.rpy",
        "screens.rpy",
        "mainmenu.rpy",
        "gamemenu.rpy",
        "quickmenu.rpy",
        "save.rpy",
        "load.rpy",
        "about.rpy",
    ];
    let group = if ui_files.contains(&lower_name.as_str()) {
        0
    } else if lower_name == "script.rpy" {
        1
    } else if rules.priority_scripts.contains(&lower_name) {
        2
    } else if rules.priority_prefixes.iter().any(|prefix| lower_name.starts_with(prefix)) {
        3
    } else {
        4
    };
    (group, lower_name, rel_path.to_ascii_lowercase())
}

fn should_skip_game_subpath(rel_lower: &str) -> bool {
    rel_lower == "live_translator"
        || rel_lower.starts_with("live_translator/")
        || rel_lower == "tl"
        || rel_lower.starts_with("tl/")
        || rel_lower == "cache"
        || rel_lower.starts_with("cache/")
        || rel_lower == "saves"
        || rel_lower.starts_with("saves/")
}

fn is_mod_own_script(file_name: &str) -> bool {
    file_name
        .to_ascii_lowercase()
        .starts_with("zz_live_translator")
}

fn walk_game_dir(
    game_dir: &Path,
    cur: &Path,
    disk_rpy: &mut Vec<PathBuf>,
    rpa_files: &mut Vec<PathBuf>,
    rpyc_count: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> CoreResult<()> {
    no_links(cur)?;
    for entry in fs::read_dir(cur)? {
        let entry = entry?;
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(game_dir) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let rel_lower = rel_str.to_ascii_lowercase();
        if should_skip_game_subpath(&rel_lower) {
            continue;
        }
        if no_links(&path).is_err() {
            warnings.push(format!("已跳过符号链接/目录联接：{rel_str}"));
            continue;
        }
        if path.is_dir() {
            walk_game_dir(game_dir, &path, disk_rpy, rpa_files, rpyc_count, warnings)?;
        } else {
            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if is_mod_own_script(fname) {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            match ext.as_deref() {
                Some("rpy") => {
                    disk_rpy.push(path);
                }
                Some("rpa") => {
                    rpa_files.push(path);
                }
                Some("rpyc") => {
                    rpyc_count.push(rel_str);
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// 判断缓存条目是否为运行期英文原样回显（与 zz_live_translator.rpy 的过滤语义保持一致）。
pub fn is_runtime_echo(source: &str, translation: &str) -> bool {
    is_echo_with_names(source, translation, &[])
}

pub fn is_echo_with_names(source: &str, translation: &str, names: &[String]) -> bool {
    let text = source.trim();
    if text != translation.trim() || text.chars().any(|ch| ('\u{3400}'..='\u{9fff}').contains(&ch))
        || text.starts_with("http://") || text.starts_with("https://") {
        return false;
    }
    static MARKUP: OnceLock<Regex> = OnceLock::new();
    static WORD: OnceLock<Regex> = OnceLock::new();
    let markup = MARKUP.get_or_init(|| Regex::new(
        r"\{[^{}]*\}|\[[^\]]*\]|%(?:\([^)]+\))?[-+#0-9.*]*[a-zA-Z%]"
    ).unwrap());
    let plain = markup.replace_all(text, " ");
    let visible = plain.trim();
    let words: Vec<_> = WORD.get_or_init(|| Regex::new(r"[A-Za-z]+(?:'[A-Za-z]+)?").unwrap())
        .find_iter(visible).map(|m| m.as_str()).collect();
    if words.len() < 2 || !words.iter().any(|w| !w.bytes().any(|b| b.is_ascii_uppercase())) {
        return false;
    }
    let title = |w: &str| w.as_bytes()[0].is_ascii_uppercase();
    if title(words[0]) && title(words[words.len() - 1])
        && words.iter().all(|w| title(w) || matches!(*w, "de" | "del" | "der" | "van" | "von" | "of" | "the" | "and")) {
        return false;
    }
    let normalize = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let key = normalize(visible);
    if names.iter().any(|n| normalize(n) == key) { return false; }
    visible.trim_end_matches(['"', '\'', '”', '’', ')']).ends_with(['.', '?', '!', '…', '。', '？', '！'])
        || words.iter().any(|w| matches!(w.to_ascii_lowercase().as_str(), "i" | "we" | "you" | "they" | "the" | "this" | "that" | "please"))
}

/// 按首次出现顺序读取 JSONL 映射（重复键后者覆盖），可选剔除运行期英文回显条目。
pub fn load_jsonl_ordered(path: &Path, filter_echo: bool) -> CoreResult<Vec<(String, String)>> {
    load_ordered_with_names(path, filter_echo, &[])
}

pub(super) fn load_ordered_with_names(
    path: &Path, filter_echo: bool, names: &[String],
) -> CoreResult<Vec<(String, String)>> {
    let mut order = Vec::<String>::new();
    let mut map = HashMap::<String, String>::new();
    if !path.is_file() {
        return Ok(Vec::new());
    }
    no_links(path)?;
    let file = fs::File::open(path)?;
    let reader = BufReader::new(file);
    for line in reader.lines() {
        let Ok(raw) = line else {
            continue;
        };
        let clean = raw.strip_prefix('\u{feff}').unwrap_or(&raw).trim();
        if clean.is_empty() {
            continue;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(clean) else {
            continue;
        };
        let Some(src) = obj.get("source").and_then(Value::as_str) else {
            continue;
        };
        let tr = obj
            .get("translation")
            .and_then(Value::as_str)
            .unwrap_or("");
        if src.trim().is_empty() || tr.trim().is_empty() {
            continue;
        }
        if (filter_echo && is_echo_with_names(src, tr, names)) || !super::parser::missing_names(src, tr, names).is_empty() {
            continue;
        }
        if !map.contains_key(src) {
            order.push(src.to_string());
        }
        map.insert(src.to_string(), tr.to_string());
    }
    Ok(order
        .into_iter()
        .filter_map(|k| map.remove(&k).map(|v| (k, v)))
        .collect())
}

/// 从标准 JSONL 文件读取已翻译的 source 映射（source -> translation）。
pub fn load_jsonl_map(path: &Path) -> CoreResult<HashMap<String, String>> {
    Ok(load_jsonl_ordered(path, false)?.into_iter().collect())
}

/// 从游戏目录的 `.rpy` 与 `.rpa`（只读）提取待译英文文本，并按需跳过已有预译文和运行时缓存。
pub fn extract_game_queue(
    game_root: &Path,
    include_already_translated: bool,
) -> CoreResult<ExtractOutput> {
    let paths = crate::config::AppPaths::detect();
    let names = if include_already_translated { Vec::new() } else {
        let cfg = crate::config::load_game_config(&paths, game_root)?;
        super::protected_names_from_config(&cfg)
    };
    extract_game_queue_with_paths(&paths, game_root, include_already_translated, &names)
}

pub(crate) fn extract_game_queue_with_paths(
    paths: &crate::config::AppPaths, game_root: &Path, include_already_translated: bool, names: &[String],
) -> CoreResult<ExtractOutput> {
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let record = game_data_dir(&valid_root)?.join("installation.json");
    no_links(&record)?;
    let installed = crate::fs_guard::read_json_object(&record).unwrap_or_default();
    let rules = installed.get("pack").and_then(Value::as_str)
        .and_then(|id| crate::packs::find_bundled_pack(paths, id).ok())
        .or_else(|| crate::packs::detect_bundled_pack(paths, &valid_root))
        .map(|p| p.extraction).unwrap_or_default();
    let game_dir = valid_root.join("game");
    let data_dir = game_data_dir(&valid_root)?;

    let mut disk_rpy_paths = Vec::new();
    let mut rpa_paths = Vec::new();
    let mut disk_rpyc_count = Vec::new();
    let mut walk_warnings = Vec::new();
    walk_game_dir(
        &game_dir,
        &game_dir,
        &mut disk_rpy_paths,
        &mut rpa_paths,
        &mut disk_rpyc_count,
        &mut walk_warnings,
    )?;
    disk_rpy_paths.sort();
    // Ren'Py 默认按归档名逆序加载，补丁归档里的同名脚本优先。
    rpa_paths.sort_by(|a, b| b.cmp(a));

    let mut stats = ExtractStats {
        disk_rpy_files: disk_rpy_paths.len(),
        rpyc_files_found: disk_rpyc_count.len(),
        warnings: walk_warnings,
        ..Default::default()
    };

    // 磁盘上的 .rpy 优先于 .rpa 内的同名脚本（与 Ren'Py 加载优先级一致）。
    let mut scripts_by_rel: HashMap<String, ScriptSource> = HashMap::new();

    for path in &disk_rpy_paths {
        let rel = path
            .strip_prefix(&game_dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&rel)
            .to_string();
        let bytes = fs::read(path)?;
        let decoded = String::from_utf8_lossy(&bytes);
        let content = decoded.strip_prefix('\u{feff}').unwrap_or(&decoded).to_string();
        scripts_by_rel.insert(
            rel.to_ascii_lowercase(),
            ScriptSource {
                compiled: None,
                rel_path: rel,
                file_name,
                content,
            },
        );
    }

    // Select a single winner per script stem. Loose files override archives; within one
    // layer, prefer source. A higher-priority patch can also contain compiled-only scripts.
    let mut compiled_by_stem = HashMap::<String, (String, Option<PathBuf>)>::new();
    for rel in disk_rpyc_count {
        let stem = rel[..rel.len() - 1].to_ascii_lowercase();
        if !scripts_by_rel.contains_key(&stem) {
            compiled_by_stem.insert(stem, (rel, None));
        }
    }
    for rpa_path in &rpa_paths {
        stats.rpa_files_scanned += 1;
        let rpa_name = rpa_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive.rpa");
        match read_rpa_scripts_with_layout(rpa_path, &rules.archive_layouts) {
            Ok(scan) => {
                stats.rpyc_files_found += scan.rpyc_count;

                for script in scan.rpy_files {
                    let key = script.relative_path.to_ascii_lowercase();
                    if scripts_by_rel.contains_key(&key) || compiled_by_stem.contains_key(&key) {
                        continue;
                    }
                    let file_name = Path::new(&script.relative_path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&script.relative_path)
                        .to_string();
                    stats.rpa_rpy_files += 1;
                    scripts_by_rel.insert(
                        key,
                        ScriptSource {
                            compiled: None,
                            rel_path: script.relative_path,
                            file_name,
                            content: script.content,
                        },
                    );
                }
                for rel in scan.compiled_scripts {
                    let stem = rel[..rel.len() - 1].to_ascii_lowercase();
                    if !scripts_by_rel.contains_key(&stem) {
                        compiled_by_stem
                            .entry(stem)
                            .or_insert_with(|| (rel, Some(rpa_path.clone())));
                    }
                }
            }
            Err(err) => {
                stats.warnings.push(format!(
                    "未能解析封包 {rpa_name}：{}",
                    err.explain()
                ));
            }
        }
    }

    let mut archives = std::collections::BTreeMap::<PathBuf, HashSet<String>>::new();
    let mut read_compiled = |rel: String, bytes: CoreResult<Vec<u8>>| match bytes
        .and_then(|data| rpyc::decode(&data))
    {
        Ok(tree) => {
            stats.compiled_read += 1;
            stats.compiled_texts += tree.rows.len();
            let file_name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
            scripts_by_rel.insert(
                rel[..rel.len() - 1].to_ascii_lowercase(),
                ScriptSource {
                    rel_path: rel,
                    file_name,
                    content: String::new(),
                    compiled: Some(tree),
                },
            );
        }
        Err(e) => {
            stats.compiled_failed += 1;
            stats
                .warnings
                .push(format!("无法读取编译脚本 {rel}：{}", e.explain()));
        }
    };
    for (_, (rel, archive)) in compiled_by_stem {
        if let Some(path) = archive {
            archives
                .entry(path)
                .or_default()
                .insert(rel.to_ascii_lowercase());
        } else {
            let path = game_dir.join(&rel);
            let bytes = (|| {
                no_links(&path)?;
                if fs::metadata(&path)?.len() > 16 * 1024 * 1024 {
                    return Err(CoreError::user("编译文件过大。"));
                }
                Ok(fs::read(path)?)
            })();
            read_compiled(rel, bytes);
        }
    }
    for (archive, wanted) in archives {
        if let Err(e) = visit_compiled(
            &archive,
            &rules.archive_layouts,
            &wanted,
            &mut read_compiled,
        ) {
            for rel in wanted {
                read_compiled(rel, Err(CoreError::user(e.explain())));
            }
        }
    }
    stats.rpyc_only = scripts_by_rel.is_empty() && stats.rpyc_files_found > 0;

    let mut existing_sources = HashSet::<String>::new();
    if !include_already_translated {
        if let Ok(entries) = load_ordered_with_names(&data_dir.join("pretranslated.jsonl"), false, names) {
            existing_sources.extend(entries.into_iter().map(|(s, _)| s));
        }
        // 读取 cache.jsonl 时剔除英文原样回显，避免未翻成功的运行期回显跳过提取。
        if let Ok(entries) = load_ordered_with_names(&data_dir.join("cache.jsonl"), true, names) {
            existing_sources.extend(entries.into_iter().map(|(s, _)| s));
        }
    }

    let mut scripts: Vec<ScriptSource> = scripts_by_rel.into_values().collect();
    scripts.sort_by(|a, b| {
        file_priority(&a.rel_path, &a.file_name, &rules).cmp(&file_priority(&b.rel_path, &b.file_name, &rules))
    });

    // A compiled screen can display a variable assigned by a different (even plaintext) script.
    let refs: HashSet<_> = scripts
        .iter()
        .filter_map(|s| s.compiled.as_ref())
        .flat_map(|s| s.display_vars.iter().cloned())
        .collect();
    let p = patterns();

    // 第一遍：收集所有 Character(...) / DynamicCharacter / ADVCharacter / NVLCharacter 定义。
    let mut characters: HashMap<String, String> = HashMap::new();
    let mut inherited = HashMap::new();
    for script in &scripts {
        if let Some(tree) = &script.compiled {
            characters.extend(tree.characters.clone());
        }
        for line in script.content.lines() {
            if let Some(caps) = p.character_named.captures(line)
                && let (Some(var), Some(quoted)) = (caps.name("var"), caps.name("quoted"))
                && let Some(name) = decode_python_string_literal(quoted.as_str())
            {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    characters.insert(var.as_str().to_string(), trimmed.to_string());
                }
            } else if let Some(caps) = p.character_definition.captures(line)
                && let Some(var) = caps.name("var")
            {
                characters.entry(var.as_str().to_string()).or_default();
            }
        }
        for caps in p.character_inherited.captures_iter(&script.content) {
            inherited.insert(caps["var"].to_string(), caps["kind"].to_string());
        }
    }
    // kind= 可以跨文件、跨行并形成多级继承；显式给出的名称优先。
    for (speaker, parent) in &inherited {
        if characters.get(speaker).is_some_and(|name| !name.is_empty()) {
            continue;
        }
        let mut ancestors = HashSet::new();
        let mut ancestor = parent;
        while ancestors.insert(ancestor) {
            if let Some(name) = characters.get(ancestor).filter(|name| !name.is_empty()) {
                characters.insert(speaker.clone(), name.clone());
                break;
            }
            let Some(next) = inherited.get(ancestor) else {
                break;
            };
            ancestor = next;
        }
    }
    stats.characters_found = characters.len();
    // character 命名空间的定义可以在 say 中直接使用短名。
    let namespaced_aliases: Vec<_> = characters
        .iter()
        .filter_map(|(name, display)| {
            Some((
                name.strip_prefix("character.")?.to_string(),
                display.clone(),
            ))
        })
        .collect();
    characters.extend(namespaced_aliases);

    let mut detected_characters: Vec<String> = characters
        .values()
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    detected_characters.sort();

    // 第二遍：按文件优先级与行号提取全部待译文本。
    let mut items = Vec::<QueueItem>::new();
    let mut seen_candidates = HashSet::<String>::new();

    for script in &mut scripts {
        let mut tree = script.compiled.take().unwrap_or_default();
        if !refs.is_empty() && !script.content.is_empty() {
            let mut links = rpyc::TextTree::default();
            rpyc::scan_code(&script.content, 1, Some(&refs), &mut links, "");
            tree.assignments = links.assignments;
        }
        for (name, source, line) in tree.assignments {
            if refs.contains(&name) {
                tree.rows.push(rpyc::Row {
                    source,
                    kind: "ui",
                    line,
                    speaker: String::new(),
                    label: String::new(),
                });
            }
        }
        tree.rows.sort_by_key(|r| r.line);
        for row in tree.rows {
            if !should_keep_source(&row.source) || !seen_candidates.insert(row.source.clone()) {
                continue;
            }
            stats.total_candidates += 1;
            if existing_sources.contains(&row.source) {
                stats.skipped_existing += 1;
                continue;
            }
            items.push(QueueItem {
                index: items.len() + 1,
                speaker_name: characters
                    .get(&row.speaker)
                    .cloned()
                    .or_else(|| decode_python_string_literal(&row.speaker))
                    .unwrap_or_default(),
                source: row.source,
                kind: row.kind.into(),
                speaker: row.speaker,
                file: script.rel_path.clone(),
                line: row.line,
                label: row.label,
            });
        }
        let mut label = String::new();
        let mut dynamic_list_name = String::new();
        let mut dynamic_list_depth = 0i32;
        let mut reaction_map_active = false;
        let mut reaction_map_depth = 0i32;
        let mut python_block_indent: Option<usize> = None;
        let mut translate_block_indent: Option<usize> = None;
        let mut monologue_separator = "\n\n";
        let mut lines = script.content.lines().enumerate();
        while let Some((idx, line)) = lines.next() {
            let line_no = idx + 1;
            let line = if p.triple_say_start.is_match(line) { line } else { scan_line(line, b'[', b']').0 };
            let stripped = line.trim_start();
            let line_indent = line.len().saturating_sub(stripped.len());
            if let Some(caps) = p.monologue_directive.captures(line) {
                monologue_separator = match &caps[1] {
                    "single" => "\n",
                    "none" => "",
                    _ => "\n\n",
                };
                continue;
            }

            // 维护 python: / translate: 块缩进作用域，避免把普通 Python 字符串或已有译文块误提为旁白。
            if !stripped.is_empty() && !stripped.starts_with('#') {
                if let Some(indent) = python_block_indent
                    && line_indent <= indent
                {
                    python_block_indent = None;
                }
                if let Some(indent) = translate_block_indent
                    && line_indent <= indent
                {
                    translate_block_indent = None;
                }
            }

            if p.translate_block_start.is_match(line) {
                translate_block_indent = Some(line_indent);
                continue;
            }
            if translate_block_indent.is_some() {
                continue;
            }
            if p.python_block_start.is_match(line) {
                python_block_indent = Some(line_indent);
                continue;
            }
            let in_python_block = python_block_indent.is_some();

            if !in_python_block
                && let Some(caps) = p.label.captures(line)
                && let Some(m) = caps.get(1)
            {
                label = m.as_str().to_string();
            }

            let mut extracted: Vec<(&'static str, String, String, String, usize)> = Vec::new();

            if let Some(caps) = p.dynamic_list_start.captures(line)
                && let Some(m) = caps.name("name")
                && rules.text_lists.iter().any(|n| n == m.as_str())
            {
                dynamic_list_name = m.as_str().to_string();
                dynamic_list_depth = bracket_delta_outside_strings(line, b'[', b']');
                for sm in p.python_string.find_iter(line) {
                    if let Some(decoded) = decode_python_string_literal(sm.as_str()) {
                        if p.error_id.is_match(&decoded) {
                            continue;
                        }
                        extracted.push((
                            "minigame",
                            String::new(),
                            String::new(),
                            decoded,
                            line_no,
                        ));
                    }
                }
                // 单行列表（如 `default success_msg = ["You won!"]`）同行立即闭合，防止泄漏到后续行。
                if dynamic_list_depth <= 0 {
                    dynamic_list_name.clear();
                    dynamic_list_depth = 0;
                }
            } else if !dynamic_list_name.is_empty() {
                if !stripped.starts_with('#') {
                    for sm in p.python_string.find_iter(line) {
                        if let Some(decoded) = decode_python_string_literal(sm.as_str()) {
                            if p.error_id.is_match(&decoded)
                            {
                                continue;
                            }
                            extracted.push((
                                "minigame",
                                String::new(),
                                String::new(),
                                decoded,
                                line_no,
                            ));
                        }
                    }
                    dynamic_list_depth += bracket_delta_outside_strings(line, b'[', b']');
                    if dynamic_list_depth <= 0 {
                        dynamic_list_name.clear();
                        dynamic_list_depth = 0;
                    }
                }
            }

            if p.reaction_map_start.captures(line).is_some_and(|c| rules.reaction_prefixes.iter().any(|p| c["name"].starts_with(p))) {
                reaction_map_active = true;
                reaction_map_depth = bracket_delta_outside_strings(line, b'{', b'}');
                if !stripped.starts_with('#')
                    && let Some(caps) = p.reaction_pair.captures(line)
                    && let Some(q) = caps.name("quoted")
                    && let Some(decoded) = decode_python_string_literal(q.as_str())
                {
                    extracted.push(("minigame", String::new(), String::new(), decoded, line_no));
                }
                if reaction_map_depth <= 0 {
                    reaction_map_active = false;
                    reaction_map_depth = 0;
                }
            } else if reaction_map_active {
                if !stripped.starts_with('#') {
                    if let Some(caps) = p.reaction_pair.captures(line)
                        && let Some(q) = caps.name("quoted")
                        && let Some(decoded) = decode_python_string_literal(q.as_str())
                    {
                        extracted.push((
                            "minigame",
                            String::new(),
                            String::new(),
                            decoded,
                            line_no,
                        ));
                    }
                    reaction_map_depth += bracket_delta_outside_strings(line, b'{', b'}');
                    if reaction_map_depth <= 0 {
                        reaction_map_active = false;
                        reaction_map_depth = 0;
                    }
                }
            }

            if !stripped.starts_with('#')
                && let Some(caps) = p.show_screen_text.captures(line)
                && rules.text_screens.iter().any(|n| n == &caps["screen"])
                && let Some(q) = caps.name("quoted")
                && let Some(decoded) = decode_python_string_literal(q.as_str())
            {
                extracted.push(("minigame", String::new(), String::new(), decoded, line_no));
            }

            if !in_python_block && !stripped.starts_with('#') {
                if let Some(caps) = p.triple_say_start.captures(line)
                    && caps
                        .name("speaker")
                        .is_none_or(|m| is_say_speaker(&characters, m.as_str()))
                {
                    let speaker = caps.name("speaker").map_or("", |m| m.as_str());
                    let speaker_override = caps
                        .name("speaker_q")
                        .and_then(|m| decode_python_string_literal(m.as_str()))
                        .unwrap_or_default();
                    let kind = if speaker.is_empty() && speaker_override.is_empty() {
                        "narration"
                    } else {
                        "dialogue"
                    };
                    let raw = caps["raw"].contains(['r', 'R']);
                    let rest = caps
                        .name("rest")
                        .expect("triple_say_start captures the body");
                    let Some(body) = read_triple_body(rest.as_str(), &caps["delim"], &mut lines)
                    else {
                        break;
                    };
                    extracted.extend(
                        monologue_sources(&body, raw, monologue_separator)
                            .into_iter()
                            .map(|(offset, source)| {
                                (
                                    kind,
                                    speaker.to_string(),
                                    speaker_override.clone(),
                                    source,
                                    line_no + offset,
                                )
                            }),
                    );
                } else {
                    let dialogue_hit = p
                        .dialogue
                        .captures(line)
                        .and_then(|caps| {
                            let speaker = caps.name("speaker")?.as_str();
                            if is_say_speaker(&characters, speaker) {
                                let decoded =
                                    decode_python_string_literal(caps.name("quoted")?.as_str())?;
                                Some((speaker.to_string(), String::new(), decoded))
                            } else {
                                None
                            }
                        })
                        .or_else(|| {
                            let caps = p.quoted_dialogue.captures(line)?;
                            let speaker = decode_python_string_literal(caps.name("speaker_q")?.as_str())?;
                            let decoded = decode_python_string_literal(caps.name("quoted")?.as_str())?;
                            Some((String::new(), speaker.trim().to_string(), decoded))
                        });

                    if let Some((speaker, speaker_override, decoded)) = dialogue_hit {
                        extracted.push(("dialogue", speaker, speaker_override, decoded, line_no));
                    } else if let Some(caps) = p.menu.captures(line) {
                        if let Some(q) = caps.name("quoted")
                            && let Some(decoded) = decode_python_string_literal(q.as_str())
                        {
                            extracted.push((
                                "menu",
                                String::new(),
                                String::new(),
                                decoded,
                                line_no,
                            ));
                        }
                    } else if let Some(caps) = p.narration.captures(line) {
                        if let Some(q) = caps.name("quoted")
                            && let Some(decoded) = decode_python_string_literal(q.as_str())
                        {
                            extracted.push((
                                "narration",
                                String::new(),
                                String::new(),
                                decoded,
                                line_no,
                            ));
                        }
                    } else if let Some(caps) = p.screen_text.captures(line)
                        && let Some(q) = caps.name("quoted")
                        && let Some(decoded) = decode_python_string_literal(q.as_str())
                    {
                        extracted.push(("ui", String::new(), String::new(), decoded, line_no));
                    }
                }
            }

            if !stripped.starts_with('#') {
                for caps in p.translation_call.captures_iter(line) {
                    if let Some(q) = caps.name("quoted")
                        && let Some(decoded) = decode_python_string_literal(q.as_str())
                    {
                        extracted.push(("ui", String::new(), String::new(), decoded, line_no));
                    }
                }
            }

            for (kind, speaker, speaker_override, source, source_line) in extracted {
                if !should_keep_source(&source) || !seen_candidates.insert(source.clone()) {
                    continue;
                }
                stats.total_candidates += 1;
                if existing_sources.contains(&source) {
                    stats.skipped_existing += 1;
                    continue;
                }
                let speaker_name = if !speaker_override.is_empty() {
                    speaker_override
                } else {
                    characters.get(&speaker).cloned().unwrap_or_default()
                };
                items.push(QueueItem {
                    index: items.len() + 1,
                    source,
                    kind: kind.to_string(),
                    speaker,
                    speaker_name,
                    file: script.rel_path.clone(),
                    line: source_line,
                    label: label.clone(),
                });
            }
        }
    }

    stats.queued_count = items.len();
    Ok(ExtractOutput {
        items,
        stats,
        detected_characters,
    })
}

/// 兜底入口：从游戏已积累的 `cache.jsonl` 或外部提取的 `.jsonl` / `.txt` 原文清单导入待译队列（适用于仅含 `.rpyc` 的游戏）。
pub fn import_queue_from_file(path: &Path) -> CoreResult<Vec<QueueItem>> {
    no_links(path)?;
    if !path.is_file() {
        return Err(CoreError::user("所选原文文件不存在。"));
    }
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_IMPORT_FILE_BYTES {
        return Err(CoreError::user("所选原文文件体积超过 32 MB 上限，请拆分后导入。"));
    }
    let is_jsonl_file = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl") || e.eq_ignore_ascii_case("json"));
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("imported")
        .to_string();
    let content = fs::read_to_string(path)?;
    let clean = content.strip_prefix('\u{feff}').unwrap_or(&content);

    let mut seen = HashSet::<String>::new();
    let mut items = Vec::<QueueItem>::new();

    for (idx, line) in clean.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let obj = if is_jsonl_file || trimmed.starts_with('{') {
            serde_json::from_str::<Value>(trimmed).ok()
        } else { None };
        let (source, kind, speaker, speaker_name, file, line_no, label) = if let Some(obj) = obj.as_ref()
            && let Some(src) = obj.get("source").and_then(Value::as_str) {
            (
                src.to_string(),
                obj.get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("imported")
                    .to_string(),
                obj.get("speaker")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                obj.get("speaker_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                obj.get("file")
                    .and_then(Value::as_str)
                    .unwrap_or(&file_name)
                    .to_string(),
                obj.get("line")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
                    .unwrap_or(idx + 1),
                obj.get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            )
        } else if is_jsonl_file {
            // 损坏的 JSONL 不能当成台词。纯文本文件里的 {b}...{/b} 则必须保留。
            continue;
        } else {
            (
                trimmed.to_string(),
                "imported".to_string(),
                String::new(),
                String::new(),
                file_name.clone(),
                idx + 1,
                String::new(),
            )
        };

        if !should_keep_source(&source) || !seen.insert(source.clone()) {
            continue;
        }
        items.push(QueueItem {
            index: items.len() + 1,
            source,
            kind,
            speaker,
            speaker_name,
            file,
            line: line_no,
            label,
        });
    }

    if items.is_empty() {
        return Err(CoreError::user("所选文件中没有找到可导入的英文原文条目。"));
    }
    Ok(items)
}
