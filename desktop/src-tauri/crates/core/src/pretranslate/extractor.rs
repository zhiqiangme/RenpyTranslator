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
use crate::pretranslate::rpa::read_rpa_scripts;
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
}

struct Patterns {
    character_named: Regex,
    character_none: Regex,
    dialogue: Regex,
    quoted_dialogue: Regex,
    triple_dialogue_start: Regex,
    triple_narration_start: Regex,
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
    day1_to_6: Regex,
}

const MAX_IMPORT_FILE_BYTES: u64 = 32 * 1024 * 1024;

fn patterns() -> &'static Patterns {
    static PATS: OnceLock<Patterns> = OnceLock::new();
    PATS.get_or_init(|| {
        let lit = r#"(?:[uU]?[rR]?|[rR][uU]?)(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')"#;
        let quoted = format!(r"(?P<quoted>{lit})");
        let say_tail = r#"(?:\s+(?:with\s+[A-Za-z_][\w.]*(?:\([^)]*\))?|\([^)]*\)|nointeract|multiple\s+\d+))*\s*(?:#.*)?$"#;
        Patterns {
            // 支持 define / $ / init python 内直接赋值，兼容 Character / DynamicCharacter / ADVCharacter / NVLCharacter 及 name= 关键字参数。
            character_named: Regex::new(&format!(
                r"^\s*(?:(?:\$|define(?:\s+-?\d+)?)\s+)?(?P<var>[A-Za-z_]\w*)\s*=\s*(?:Dynamic|ADV|NVL)?Character\(\s*(?:name\s*=\s*)?(?:_\(\s*)?{quoted}"
            ))
            .unwrap(),
            character_none: Regex::new(
                r"^\s*(?:(?:\$|define(?:\s+-?\d+)?)\s+)?(?P<var>[A-Za-z_]\w*)\s*=\s*(?:Dynamic|ADV|NVL)?Character\(\s*(?:name\s*=\s*)?None\b",
            )
            .unwrap(),
            // 允许立绘属性带 `-` / `@` 修饰符（如 `e -happy "Hi"`、`e @ smile "Hi"`）及常见 say 尾随从句。
            dialogue: Regex::new(&format!(
                r"^\s*(?P<prefix>[A-Za-z_]\w*(?:\s+[@-]?[A-Za-z_]\w*)*)\s+{quoted}{say_tail}"
            ))
            .unwrap(),
            // 支持字符串说话人（如 `"Stranger" "Who are you?"`）。
            quoted_dialogue: Regex::new(&format!(
                r"^\s*(?P<speaker_q>{lit})\s+{quoted}{say_tail}"
            ))
            .unwrap(),
            triple_dialogue_start: Regex::new(
                r#"^\s*(?P<prefix>[A-Za-z_]\w*(?:\s+[@-]?[A-Za-z_]\w*)*)\s+(?:[uU]?[rR]?|[rR][uU]?)(?P<delim>"""|''')(?P<rest>.*)$"#,
            )
            .unwrap(),
            triple_narration_start: Regex::new(
                r#"^\s*(?:[uU]?[rR]?|[rR][uU]?)(?P<delim>"""|''')(?P<rest>.*)$"#,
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
                r"^\s*(?:default\s+)?(?P<name>details_info|success_msg)\s*=\s*\[",
            )
            .unwrap(),
            show_screen_text: Regex::new(&format!(
                r#"renpy\.show_screen\(\s*(?:[uU]?"(?:yoshi_says|hyunjin_says)"|[uU]?'(?:yoshi_says|hyunjin_says)')\s*,\s*{quoted}"#
            ))
            .unwrap(),
            reaction_map_start: Regex::new(r"^\s*text_reactions_[A-Za-z_]\w*\s*=\s*\{").unwrap(),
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
            day1_to_6: Regex::new(r"^day[1-6]\.rpy$").unwrap(),
        }
    })
}

/// 统计一行文本在字符串字面量和 `#` 注释之外的括号净深度变化，用于准确识别单行/多行数组与字典闭合。
fn bracket_delta_outside_strings(line: &str, open: u8, close: u8) -> i32 {
    let bytes = line.as_bytes();
    let mut delta = 0i32;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    for &b in bytes {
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
            break;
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
    delta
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
    if stripped.chars().count() <= 4 && p.short_code.is_match(stripped) {
        return false;
    }
    true
}

fn file_priority(rel_path: &str, file_name: &str) -> (u8, String, String) {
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
    } else if patterns().day1_to_6.is_match(&lower_name) {
        2
    } else if lower_name.starts_with("day") {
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
    rpyc_count: &mut usize,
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
                    *rpyc_count += 1;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// 判断缓存条目是否为运行期英文原样回显（与 zz_live_translator.rpy 的过滤语义保持一致）。
pub fn is_runtime_echo(source: &str, translation: &str) -> bool {
    let s = source.trim();
    let t = translation.trim();
    s == t && s.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 4
}

/// 按首次出现顺序读取 JSONL 映射（重复键后者覆盖），可选剔除运行期英文回显条目。
pub fn load_jsonl_ordered(path: &Path, filter_echo: bool) -> CoreResult<Vec<(String, String)>> {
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
        if filter_echo && is_runtime_echo(src, tr) {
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
    let valid_root = validate_game_root(&game_root.to_string_lossy())?;
    let game_dir = valid_root.join("game");
    let data_dir = game_data_dir(&valid_root)?;

    let mut disk_rpy_paths = Vec::new();
    let mut rpa_paths = Vec::new();
    let mut disk_rpyc_count = 0usize;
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
    rpa_paths.sort();

    let mut stats = ExtractStats {
        disk_rpy_files: disk_rpy_paths.len(),
        rpyc_files_found: disk_rpyc_count,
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
                rel_path: rel,
                file_name,
                content,
            },
        );
    }

    for rpa_path in &rpa_paths {
        stats.rpa_files_scanned += 1;
        let rpa_name = rpa_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive.rpa");
        match read_rpa_scripts(rpa_path) {
            Ok(scan) => {
                stats.rpyc_files_found += scan.rpyc_count;
                for script in scan.rpy_files {
                    let key = script.relative_path.to_ascii_lowercase();
                    if scripts_by_rel.contains_key(&key) {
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
                            rel_path: script.relative_path,
                            file_name,
                            content: script.content,
                        },
                    );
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

    if scripts_by_rel.is_empty() && stats.rpyc_files_found > 0 {
        stats.rpyc_only = true;
        return Ok(ExtractOutput {
            items: Vec::new(),
            stats,
            detected_characters: Vec::new(),
        });
    }

    let mut existing_sources = HashSet::<String>::new();
    if !include_already_translated {
        if let Ok(entries) = load_jsonl_ordered(&data_dir.join("pretranslated.jsonl"), false) {
            existing_sources.extend(entries.into_iter().map(|(s, _)| s));
        }
        // 读取 cache.jsonl 时剔除英文原样回显，避免未翻成功的运行期回显跳过提取。
        if let Ok(entries) = load_jsonl_ordered(&data_dir.join("cache.jsonl"), true) {
            existing_sources.extend(entries.into_iter().map(|(s, _)| s));
        }
    }

    let mut scripts: Vec<ScriptSource> = scripts_by_rel.into_values().collect();
    scripts.sort_by(|a, b| {
        file_priority(&a.rel_path, &a.file_name).cmp(&file_priority(&b.rel_path, &b.file_name))
    });

    let p = patterns();

    // 第一遍：收集所有 Character(...) / DynamicCharacter / ADVCharacter / NVLCharacter 定义。
    let mut characters: HashMap<String, String> = HashMap::new();
    for script in &scripts {
        for line in script.content.lines() {
            if let Some(caps) = p.character_named.captures(line)
                && let (Some(var), Some(quoted)) = (caps.name("var"), caps.name("quoted"))
                && let Some(name) = decode_python_string_literal(quoted.as_str())
            {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    characters.insert(var.as_str().to_string(), trimmed.to_string());
                }
            } else if let Some(caps) = p.character_none.captures(line)
                && let Some(var) = caps.name("var")
            {
                characters.entry(var.as_str().to_string()).or_default();
            }
        }
    }
    stats.characters_found = characters.len();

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

    for script in &scripts {
        let mut label = String::new();
        let mut dynamic_list_name = String::new();
        let mut dynamic_list_depth = 0i32;
        let mut reaction_map_active = false;
        let mut reaction_map_depth = 0i32;
        let mut python_block_indent: Option<usize> = None;
        let mut translate_block_indent: Option<usize> = None;
        // 多行三引号台词状态：(kind, speaker, speaker_display_override, delim, start_line, buffer)
        let mut pending_triple: Option<(&'static str, String, String, &'static str, usize, String)> =
            None;

        for (idx, line) in script.content.lines().enumerate() {
            let line_no = idx + 1;
            let stripped = line.trim_start();
            let line_indent = line.len().saturating_sub(stripped.len());

            // 续接多行三引号台词/旁白
            if let Some((kind, speaker, speaker_override, delim, start_line, mut buf)) =
                pending_triple.take()
            {
                if let Some(end_pos) = line.find(delim) {
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(&line[..end_pos]);
                    let source = buf.trim_matches('\r').to_string();
                    if should_keep_source(&source) && seen_candidates.insert(source.clone()) {
                        stats.total_candidates += 1;
                        if existing_sources.contains(&source) {
                            stats.skipped_existing += 1;
                        } else {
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
                                line: start_line,
                                label: label.clone(),
                            });
                        }
                    }
                } else {
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(line);
                    pending_triple =
                        Some((kind, speaker, speaker_override, delim, start_line, buf));
                }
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

            let mut extracted: Vec<(&'static str, String, String, String)> = Vec::new();

            if let Some(caps) = p.dynamic_list_start.captures(line)
                && let Some(m) = caps.name("name")
            {
                dynamic_list_name = m.as_str().to_string();
                dynamic_list_depth = bracket_delta_outside_strings(line, b'[', b']');
                for sm in p.python_string.find_iter(line) {
                    if let Some(decoded) = decode_python_string_literal(sm.as_str()) {
                        if dynamic_list_name == "details_info" && p.error_id.is_match(&decoded) {
                            continue;
                        }
                        extracted.push(("minigame", String::new(), String::new(), decoded));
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
                            if dynamic_list_name == "details_info" && p.error_id.is_match(&decoded)
                            {
                                continue;
                            }
                            extracted.push(("minigame", String::new(), String::new(), decoded));
                        }
                    }
                    dynamic_list_depth += bracket_delta_outside_strings(line, b'[', b']');
                    if dynamic_list_depth <= 0 {
                        dynamic_list_name.clear();
                        dynamic_list_depth = 0;
                    }
                }
            }

            if p.reaction_map_start.is_match(line) {
                reaction_map_active = true;
                reaction_map_depth = bracket_delta_outside_strings(line, b'{', b'}');
                if !stripped.starts_with('#')
                    && let Some(caps) = p.reaction_pair.captures(line)
                    && let Some(q) = caps.name("quoted")
                    && let Some(decoded) = decode_python_string_literal(q.as_str())
                {
                    extracted.push(("minigame", String::new(), String::new(), decoded));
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
                        extracted.push(("minigame", String::new(), String::new(), decoded));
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
                && let Some(q) = caps.name("quoted")
                && let Some(decoded) = decode_python_string_literal(q.as_str())
            {
                extracted.push(("minigame", String::new(), String::new(), decoded));
            }

            if !in_python_block && !stripped.starts_with('#') {
                // 处理三引号多行台词/旁白
                if let Some(caps) = p.triple_dialogue_start.captures(line)
                    && let (Some(prefix), Some(delim_m), Some(rest_m)) =
                        (caps.name("prefix"), caps.name("delim"), caps.name("rest"))
                {
                    let speaker = prefix.as_str().split_whitespace().next().unwrap_or("");
                    if characters.contains_key(speaker)
                        || matches!(speaker, "extend" | "centered" | "narrator" | "nvl_narrator")
                    {
                        let delim = if delim_m.as_str() == "\"\"\"" {
                            "\"\"\""
                        } else {
                            "'''"
                        };
                        let rest = rest_m.as_str();
                        if let Some(end_pos) = rest.find(delim) {
                            extracted.push((
                                "dialogue",
                                speaker.to_string(),
                                String::new(),
                                rest[..end_pos].to_string(),
                            ));
                        } else {
                            pending_triple = Some((
                                "dialogue",
                                speaker.to_string(),
                                String::new(),
                                delim,
                                line_no,
                                rest.to_string(),
                            ));
                            continue;
                        }
                    }
                } else if let Some(caps) = p.triple_narration_start.captures(line)
                    && let (Some(delim_m), Some(rest_m)) = (caps.name("delim"), caps.name("rest"))
                {
                    let delim = if delim_m.as_str() == "\"\"\"" {
                        "\"\"\""
                    } else {
                        "'''"
                    };
                    let rest = rest_m.as_str();
                    if let Some(end_pos) = rest.find(delim) {
                        extracted.push((
                            "narration",
                            String::new(),
                            String::new(),
                            rest[..end_pos].to_string(),
                        ));
                    } else {
                        pending_triple = Some((
                            "narration",
                            String::new(),
                            String::new(),
                            delim,
                            line_no,
                            rest.to_string(),
                        ));
                        continue;
                    }
                } else {
                    let dialogue_hit = p.dialogue.captures(line).and_then(|caps| {
                        let prefix = caps.name("prefix")?.as_str();
                        let speaker = prefix.split_whitespace().next()?;
                        if characters.contains_key(speaker)
                            || matches!(
                                speaker,
                                "extend" | "centered" | "narrator" | "nvl_narrator"
                            )
                        {
                            let decoded = decode_python_string_literal(caps.name("quoted")?.as_str())?;
                            Some((speaker.to_string(), String::new(), decoded))
                        } else {
                            None
                        }
                    }).or_else(|| {
                        p.quoted_dialogue.captures(line).and_then(|caps| {
                            let spk = decode_python_string_literal(caps.name("speaker_q")?.as_str())?;
                            let decoded = decode_python_string_literal(caps.name("quoted")?.as_str())?;
                            Some((String::new(), spk.trim().to_string(), decoded))
                        })
                    });

                    if let Some((speaker, speaker_override, decoded)) = dialogue_hit {
                        extracted.push(("dialogue", speaker, speaker_override, decoded));
                    } else if let Some(caps) = p.menu.captures(line) {
                        if let Some(q) = caps.name("quoted")
                            && let Some(decoded) = decode_python_string_literal(q.as_str())
                        {
                            extracted.push(("menu", String::new(), String::new(), decoded));
                        }
                    } else if let Some(caps) = p.narration.captures(line) {
                        if let Some(q) = caps.name("quoted")
                            && let Some(decoded) = decode_python_string_literal(q.as_str())
                        {
                            extracted.push(("narration", String::new(), String::new(), decoded));
                        }
                    } else if let Some(caps) = p.screen_text.captures(line)
                        && let Some(q) = caps.name("quoted")
                        && let Some(decoded) = decode_python_string_literal(q.as_str())
                    {
                        extracted.push(("ui", String::new(), String::new(), decoded));
                    }
                }
            }

            if !stripped.starts_with('#') {
                for caps in p.translation_call.captures_iter(line) {
                    if let Some(q) = caps.name("quoted")
                        && let Some(decoded) = decode_python_string_literal(q.as_str())
                    {
                        extracted.push(("ui", String::new(), String::new(), decoded));
                    }
                }
            }

            for (kind, speaker, speaker_override, source) in extracted {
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
                    line: line_no,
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
        let looks_like_json = is_jsonl_file || (trimmed.starts_with('{') && trimmed.ends_with('}'));
        let (source, kind, speaker, speaker_name, file, line_no, label) = if looks_like_json {
            let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
                // 损坏或非对象 JSONL 行直接跳过，绝不把原始 JSON 文本当成游戏台词。
                continue;
            };
            let Some(src) = obj.get("source").and_then(Value::as_str) else {
                continue;
            };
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
