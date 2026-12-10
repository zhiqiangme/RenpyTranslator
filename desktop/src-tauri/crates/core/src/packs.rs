use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use crate::config::AppPaths;
use crate::fs_guard::no_links;
use crate::pretranslate::rpa::list_rpa_entry_names;
use crate::{CoreError, CoreResult};

pub const GENERIC_PACK_ID: &str = "custom";
pub const CUSTOM_FOLDER_PACK_ID: &str = "folder";
pub const LEGACY_CAMP_BUDDY_SCRIPT: &str = "zz_live_translator_camp_buddy.rpy";

/// 限制扫描目录深度、选项文件大小与 RPA 索引读取数量，确保加载游戏目录快速且只读安全。
const MAX_GAME_SCAN_DEPTH: usize = 3;
const MAX_RPA_ARCHIVES_TO_PROBE: usize = 8;
const MAX_OPTIONS_FILE_BYTES: u64 = 512 * 1024;
const MAX_RPYC_DECOMPRESSED_BYTES: u64 = 1024 * 1024;
const MAX_RPYC_SLOTS: usize = 16;
const MAX_RPYC_EXTRACTED_STRINGS: usize = 4096;

/// 纯素材或运行时子目录不包含游戏主剧本，扫描脚本特征时直接跳过。
const IGNORED_GAME_SUBDIRS: [&str; 15] = [
    "tl",
    "live_translator",
    "cache",
    "saves",
    "images",
    "audio",
    "music",
    "sfx",
    "sound",
    "voice",
    "voices",
    "videos",
    "video",
    "gui",
    "fonts",
];

/// 常见纯媒体 RPA 封包名，识别脚本特征时优先跳过以减少无意义的索引解压。
const IGNORED_MEDIA_RPAS: [&str; 12] = [
    "images.rpa",
    "audio.rpa",
    "music.rpa",
    "sfx.rpa",
    "sound.rpa",
    "voice.rpa",
    "voices.rpa",
    "video.rpa",
    "videos.rpa",
    "movies.rpa",
    "fonts.rpa",
    "gui.rpa",
];

/// 非游戏本体启动器的常见工具程序名，不参与按可执行文件名匹配游戏。
const IGNORED_LAUNCHER_STEMS: [&str; 9] = [
    "unins000",
    "unins001",
    "uninstall",
    "python",
    "pythonw",
    "zsync",
    "zsyncmake",
    "dxwebsetup",
    "vcredist",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackDetectRules {
    #[serde(default)]
    pub script_stems: Vec<String>,
    #[serde(default)]
    pub name_phrases: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BundledPack {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub extra_scripts: Vec<String>,
    #[serde(default)]
    pub detect: PackDetectRules,
}

impl BundledPack {
    pub fn info(&self) -> BundledPackInfo {
        BundledPackInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            has_extra_scripts: !self.extra_scripts.is_empty(),
        }
    }
}

/// 暴露给前端下拉选项与确认提示的内置专属译文元数据。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BundledPackInfo {
    pub id: String,
    pub name: String,
    pub has_extra_scripts: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct BundledPacksManifest {
    schema_version: u32,
    packs: Vec<BundledPack>,
}

fn is_valid_pack_id(id: &str) -> bool {
    !id.is_empty()
        && id != GENERIC_PACK_ID
        && id != CUSTOM_FOLDER_PACK_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

fn is_valid_extra_script_name(name: &str) -> bool {
    if name.is_empty()
        || name.eq_ignore_ascii_case("zz_live_translator.rpy")
        || name.contains(['/', '\\', ':', '\0'])
        || name.contains("..")
    {
        return false;
    }
    name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".rpy")
}

/// 读取并校验 `Resources/translations/packs.json`（或开发目录中的 `translations/packs.json`）。
pub fn load_bundled_packs(paths: &AppPaths) -> CoreResult<Vec<BundledPack>> {
    let manifest_path = paths.bundled_packs_manifest_path();
    no_links(&manifest_path)?;
    let raw = fs::read_to_string(&manifest_path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            CoreError::user(format!(
                "缺少内置译文清单：{}",
                manifest_path.display()
            ))
        } else {
            CoreError::Io(err)
        }
    })?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let manifest: BundledPacksManifest = serde_json::from_str(trimmed)
        .map_err(|_| CoreError::user("内置译文清单 packs.json 格式无效。"))?;

    if manifest.schema_version != 1 {
        return Err(CoreError::user(format!(
            "不支持的内置译文清单版本：{}",
            manifest.schema_version
        )));
    }
    if manifest.packs.is_empty() {
        return Err(CoreError::user("内置译文清单 packs.json 不能为空。"));
    }

    let mut seen_ids = HashSet::new();
    let mut validated = Vec::with_capacity(manifest.packs.len());
    for mut pack in manifest.packs {
        pack.id = pack.id.trim().to_string();
        pack.name = pack.name.trim().to_string();
        if !is_valid_pack_id(&pack.id) {
            return Err(CoreError::user(format!(
                "内置译文清单包含无效标识：{}",
                pack.id
            )));
        }
        if !seen_ids.insert(pack.id.clone()) {
            return Err(CoreError::user(format!(
                "内置译文清单包含重复标识：{}",
                pack.id
            )));
        }
        if pack.name.is_empty() {
            return Err(CoreError::user(format!(
                "内置译文 {} 缺少显示名称。",
                pack.id
            )));
        }
        for script in &mut pack.extra_scripts {
            *script = script.trim().to_string();
            if !is_valid_extra_script_name(script) {
                return Err(CoreError::user(format!(
                    "内置译文 {} 包含无效附属脚本名：{script}",
                    pack.id
                )));
            }
        }
        pack.detect.script_stems = pack
            .detect
            .script_stems
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        pack.detect.name_phrases = pack
            .detect
            .name_phrases
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        validated.push(pack);
    }

    Ok(validated)
}

/// 按标识查找内置专属译文配置。
pub fn find_bundled_pack(paths: &AppPaths, pack_id: &str) -> CoreResult<BundledPack> {
    let trimmed = pack_id.trim();
    let packs = load_bundled_packs(paths)?;
    packs
        .into_iter()
        .find(|p| p.id == trimmed)
        .ok_or_else(|| CoreError::user(format!("未找到内置专属译文：{trimmed}")))
}

/// 收集全部内置包声明的专属脚本（含历史 Camp Buddy 确认屏幕兜底），用于切换模式与卸载清理。
pub fn all_known_extra_scripts(packs: &[BundledPack]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut list = Vec::new();
    for pack in packs {
        for script in &pack.extra_scripts {
            if seen.insert(script.to_ascii_lowercase()) {
                list.push(script.clone());
            }
        }
    }
    if seen.insert(LEGACY_CAMP_BUDDY_SCRIPT.to_ascii_lowercase()) {
        list.push(LEGACY_CAMP_BUDDY_SCRIPT.to_string());
    }
    list
}

/// 按游戏特征自动识别目录对应的内置专属译文：
/// 优先级：游戏脚本文件名（含 RPA-3.0 索引）> options.rpy/.rpyc 元数据 > 根目录启动程序名 > 游戏根目录名。
/// 任一优先级同时命中多个不同游戏包时视为歧义，返回 None 避免误选。
pub fn detect_bundled_pack(paths: &AppPaths, game_root: &Path) -> Option<BundledPack> {
    let packs = load_bundled_packs(paths).ok()?;
    if packs.is_empty() {
        return None;
    }

    let game_dir = game_root.join("game");
    if !game_dir.is_dir() {
        return None;
    }

    // 1. 先检查磁盘上已解包的 .rpy / .rpyc 脚本名（最快且不受目录改名影响）
    let mut disk_stems = HashSet::new();
    let mut rpa_candidates = Vec::new();
    collect_game_dir_clues(&game_dir, 0, &mut disk_stems, &mut rpa_candidates);

    match match_by_script_stems(&packs, &disk_stems) {
        MatchOutcome::Unique(pack) => return Some(pack),
        MatchOutcome::Ambiguous => return None,
        MatchOutcome::None => {}
    }

    // 2. 磁盘未直接命中时，只读扫描非纯媒体 RPA-3.0 封包索引中的脚本文件名
    if !rpa_candidates.is_empty() {
        rpa_candidates.sort_by_key(|p| {
            let lower = p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.to_ascii_lowercase())
                .unwrap_or_default();
            // 优先扫描 scripts.rpa / archive.rpa 等主脚本封包
            let priority = if lower.contains("script") {
                0u8
            } else if lower.contains("archive") {
                1u8
            } else {
                2u8
            };
            (priority, lower)
        });

        let mut combined_stems = disk_stems;
        for rpa_path in rpa_candidates.into_iter().take(MAX_RPA_ARCHIVES_TO_PROBE) {
            if let Ok(entries) = list_rpa_entry_names(&rpa_path) {
                for rel in entries {
                    if let Some(stem) = extract_script_stem(&rel) {
                        combined_stems.insert(stem);
                    }
                }
            }
        }

        match match_by_script_stems(&packs, &combined_stems) {
            MatchOutcome::Unique(pack) => return Some(pack),
            MatchOutcome::Ambiguous => return None,
            MatchOutcome::None => {}
        }
    }

    // 3. 检查 game/options.rpy 与 game/options.rpyc 中的游戏标题与构建名
    let option_strings = collect_options_metadata(&game_dir);
    if !option_strings.is_empty() {
        match match_by_name_phrases(&packs, &option_strings) {
            MatchOutcome::Unique(pack) => return Some(pack),
            MatchOutcome::Ambiguous => return None,
            MatchOutcome::None => {}
        }
    }

    // 4. 检查游戏根目录下的启动程序 / 脚本名（*.exe / *.py / *.sh）
    let launcher_names = collect_launcher_stems(game_root);
    if !launcher_names.is_empty() {
        match match_by_name_phrases(&packs, &launcher_names) {
            MatchOutcome::Unique(pack) => return Some(pack),
            MatchOutcome::Ambiguous => return None,
            MatchOutcome::None => {}
        }
    }

    // 5. 最后回退到游戏根目录文件夹名（例如 Union_Max）
    if let Some(folder_name) = game_root.file_name().and_then(|n| n.to_str()) {
        let candidates = [folder_name.to_string()];
        if let MatchOutcome::Unique(pack) = match_by_name_phrases(&packs, &candidates) {
            return Some(pack);
        }
    }

    None
}

enum MatchOutcome {
    None,
    Unique(BundledPack),
    Ambiguous,
}

fn match_by_script_stems(packs: &[BundledPack], stems: &HashSet<String>) -> MatchOutcome {
    if stems.is_empty() {
        return MatchOutcome::None;
    }
    let mut best_hits = 0usize;
    let mut winners: Vec<&BundledPack> = Vec::new();
    for pack in packs {
        if pack.detect.script_stems.is_empty() {
            continue;
        }
        // 至少命中 2 个专属脚本文件（清单不足 2 项时要求全部命中），避免单文件重名误判。
        let threshold = pack.detect.script_stems.len().min(2);
        let hits = pack
            .detect
            .script_stems
            .iter()
            .filter(|stem| stems.contains(*stem))
            .count();
        if hits < threshold {
            continue;
        }
        if hits > best_hits {
            best_hits = hits;
            winners.clear();
            winners.push(pack);
        } else if hits == best_hits {
            winners.push(pack);
        }
    }
    match winners.as_slice() {
        [] => MatchOutcome::None,
        [single] => MatchOutcome::Unique((*single).clone()),
        _ => MatchOutcome::Ambiguous,
    }
}

fn match_by_name_phrases(packs: &[BundledPack], candidates: &[String]) -> MatchOutcome {
    let tokenized_candidates: Vec<Vec<String>> = candidates
        .iter()
        .map(|s| tokenize_words(s))
        .filter(|toks| !toks.is_empty())
        .collect();
    if tokenized_candidates.is_empty() {
        return MatchOutcome::None;
    }

    let mut winners: Vec<&BundledPack> = Vec::new();
    for pack in packs {
        let matched = pack.detect.name_phrases.iter().any(|phrase| {
            let phrase_tokens = tokenize_words(phrase);
            if phrase_tokens.is_empty() {
                return false;
            }
            let phrase_compact: String = phrase_tokens.concat();
            tokenized_candidates
                .iter()
                .any(|cand| tokens_match_phrase(cand, &phrase_tokens, &phrase_compact))
        });
        if matched {
            winners.push(pack);
        }
    }

    match winners.as_slice() {
        [] => MatchOutcome::None,
        [single] => MatchOutcome::Unique((*single).clone()),
        _ => MatchOutcome::Ambiguous,
    }
}

/// 将任意标识符拆分为小写词序列，支持下划线/空格/连字符、驼峰边界以及字母与数字边界。
/// 例如：`Union_Max` / `UnionMax` / `UnionMax-1.0` 均能得到连续词元 `["union", "max", ...]`。
fn tokenize_words(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();

    for i in 0..chars.len() {
        let ch = chars[i];
        if !ch.is_ascii_alphanumeric() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }

        let split_before = if current.is_empty() {
            false
        } else {
            let prev = chars[i - 1];
            let next = chars.get(i + 1).copied();
            let alpha_digit_boundary = prev.is_ascii_digit() != ch.is_ascii_digit();
            let lower_to_upper = prev.is_ascii_lowercase() && ch.is_ascii_uppercase();
            let acronym_to_word = prev.is_ascii_uppercase()
                && ch.is_ascii_uppercase()
                && next.is_some_and(|n| n.is_ascii_lowercase());
            alpha_digit_boundary || lower_to_upper || acronym_to_word
        };

        if split_before && !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
        current.push(ch.to_ascii_lowercase());
    }

    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn tokens_match_phrase(
    candidate_tokens: &[String],
    phrase_tokens: &[String],
    phrase_compact: &str,
) -> bool {
    if phrase_tokens.is_empty() {
        return false;
    }
    if candidate_tokens.len() >= phrase_tokens.len()
        && candidate_tokens
            .windows(phrase_tokens.len())
            .any(|window| window == phrase_tokens)
    {
        return true;
    }
    // 兼容无分隔符的全小写拼写（如 `unionmax`、`campbuddyscoutmasterseason`），同时避免子串误判。
    phrase_tokens.len() >= 2 && candidate_tokens.iter().any(|tok| tok == phrase_compact)
}

fn extract_script_stem(rel_path: &str) -> Option<String> {
    let lower = rel_path.replace('\\', "/").to_ascii_lowercase();
    if lower.starts_with("tl/")
        || lower.starts_with("live_translator/")
        || lower.contains("/zz_live_translator")
        || lower.starts_with("zz_live_translator")
    {
        return None;
    }
    let file_name = lower.rsplit('/').next()?;
    if let Some(stem) = file_name.strip_suffix(".rpyc") {
        if !stem.is_empty() {
            return Some(stem.to_string());
        }
    } else if let Some(stem) = file_name.strip_suffix(".rpy")
        && !stem.is_empty()
    {
        return Some(stem.to_string());
    }
    None
}

fn collect_game_dir_clues(
    dir: &Path,
    depth: usize,
    stems: &mut HashSet<String>,
    rpa_candidates: &mut Vec<PathBuf>,
) {
    if depth > MAX_GAME_SCAN_DEPTH || no_links(dir).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(|s| s.to_ascii_lowercase()) else {
            continue;
        };
        if file_type.is_dir() {
            if depth < MAX_GAME_SCAN_DEPTH && !IGNORED_GAME_SUBDIRS.contains(&name.as_str()) {
                collect_game_dir_clues(&path, depth + 1, stems, rpa_candidates);
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        if depth == 0 && name.ends_with(".rpa") {
            if !IGNORED_MEDIA_RPAS.contains(&name.as_str()) {
                rpa_candidates.push(path);
            }
            continue;
        }
        if let Some(stem) = extract_script_stem(&name) {
            stems.insert(stem);
        }
    }
}

fn collect_options_metadata(game_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();

    let options_rpy = game_dir.join("options.rpy");
    if options_rpy.is_file()
        && no_links(&options_rpy).is_ok()
        && fs::metadata(&options_rpy)
            .map(|m| m.len() <= MAX_OPTIONS_FILE_BYTES)
            .unwrap_or(false)
        && let Ok(text) = fs::read_to_string(&options_rpy)
    {
        extract_options_rpy_values(&text, &mut out);
    }

    let options_rpyc = game_dir.join("options.rpyc");
    if options_rpyc.is_file()
        && no_links(&options_rpyc).is_ok()
        && fs::metadata(&options_rpyc)
            .map(|m| m.len() <= MAX_OPTIONS_FILE_BYTES)
            .unwrap_or(false)
        && let Ok(bytes) = fs::read(&options_rpyc)
    {
        extract_rpyc_pickle_strings(&bytes, &mut out);
    }

    out
}

fn extract_options_rpy_values(text: &str, out: &mut Vec<String>) {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !(trimmed.contains("config.name")
            || trimmed.contains("build.name")
            || trimmed.contains("config.save_directory"))
        {
            continue;
        }
        extract_quoted_literals(trimmed, out);
    }
}

fn extract_quoted_literals(line: &str, out: &mut Vec<String>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let quote = bytes[i];
        if quote == b'#' {
            break;
        }
        if quote != b'"' && quote != b'\'' {
            i += 1;
            continue;
        }
        i += 1;
        let start = i;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == quote {
                break;
            }
            i += 1;
        }
        if i <= bytes.len() && i > start {
            let slice = &line[start..i];
            if !slice.trim().is_empty() {
                out.push(slice.to_string());
            }
        }
        if i < bytes.len() {
            i += 1;
        }
    }
}

/// 从 Ren'Py `.rpyc`（RPC2 槽位或旧版直接 zlib 流）中解压 AST 字节流并提取 Pickle 短字符串常量。
fn extract_rpyc_pickle_strings(raw: &[u8], out: &mut Vec<String>) {
    let mut compressed_slices: Vec<&[u8]> = Vec::new();
    const RPC2_MAGIC: &[u8] = b"RENPY RPC2";

    if raw.starts_with(RPC2_MAGIC) {
        let mut cursor = RPC2_MAGIC.len();
        for _ in 0..MAX_RPYC_SLOTS {
            if cursor + 12 > raw.len() {
                break;
            }
            let slot = u32::from_le_bytes(raw[cursor..cursor + 4].try_into().unwrap());
            let start = u32::from_le_bytes(raw[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
            let length = u32::from_le_bytes(raw[cursor + 8..cursor + 12].try_into().unwrap()) as usize;
            cursor += 12;
            if slot == 0 {
                break;
            }
            if matches!(slot, 1 | 2)
                && let Some(end) = start.checked_add(length)
                && end <= raw.len()
            {
                compressed_slices.push(&raw[start..end]);
            }
        }
    } else {
        compressed_slices.push(raw);
    }

    for slice in compressed_slices {
        let mut decoder = ZlibDecoder::new(slice).take(MAX_RPYC_DECOMPRESSED_BYTES + 1);
        let mut decompressed = Vec::new();
        if decoder.read_to_end(&mut decompressed).is_err()
            || decompressed.len() as u64 > MAX_RPYC_DECOMPRESSED_BYTES
        {
            continue;
        }
        scan_pickle_utf8_strings(&decompressed, out);
    }
}

fn scan_pickle_utf8_strings(buf: &[u8], out: &mut Vec<String>) {
    let mut i = 0;
    while i < buf.len() && out.len() < MAX_RPYC_EXTRACTED_STRINGS {
        let op = buf[i];
        let (header_len, payload_len) = match op {
            // SHORT_BINUNICODE (0x8c) / SHORT_BINSTRING (b'U')：1 字节无符号长度
            0x8c | b'U' => {
                if i + 2 > buf.len() {
                    i += 1;
                    continue;
                }
                (2usize, usize::from(buf[i + 1]))
            }
            // BINUNICODE (b'X') / BINSTRING (b'T')：4 字节小端长度
            b'X' | b'T' => {
                if i + 5 > buf.len() {
                    i += 1;
                    continue;
                }
                let len = u32::from_le_bytes(buf[i + 1..i + 5].try_into().unwrap()) as usize;
                (5usize, len)
            }
            _ => {
                i += 1;
                continue;
            }
        };

        if (3..=256).contains(&payload_len)
            && let Some(end) = i.checked_add(header_len).and_then(|s| s.checked_add(payload_len))
            && end <= buf.len()
            && let Ok(text) = std::str::from_utf8(&buf[i + header_len..end])
            && text
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\t' | '\r' | '\n'))
        {
            out.push(text.to_string());
        }
        i += 1;
    }
}

fn collect_launcher_stems(game_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(game_root) else {
        return out;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() || ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let ext_ok = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| {
                e.eq_ignore_ascii_case("exe")
                    || e.eq_ignore_ascii_case("py")
                    || e.eq_ignore_ascii_case("sh")
            });
        if !ext_ok {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = stem.to_ascii_lowercase();
        if IGNORED_LAUNCHER_STEMS.contains(&lower.as_str()) {
            continue;
        }
        out.push(stem.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_tokenizer_and_phrase_matching() {
        let match_union = |cand: &str| {
            let p = tokenize_words("Union Max");
            let compact: String = p.concat();
            tokens_match_phrase(&tokenize_words(cand), &p, &compact)
        };
        assert!(match_union("Union_Max"));
        assert!(match_union("Union Max"));
        assert!(match_union("UnionMax"));
        assert!(match_union("UnionMax-1.0-pc"));
        assert!(match_union("unionmax"));
        assert!(match_union("unionmax_win64"));
        assert!(match_union("_(\"Union Max\")"));
        assert!(!match_union("ReunionMax"));
        assert!(!match_union("UnionMaximum"));

        let cb_phrases: Vec<(Vec<String>, String)> = [
            "Camp Buddy Scoutmaster Season",
            "Camp Buddy Scoutmaster",
            "Camp Buddy SM",
            "Scoutmaster Season",
        ]
        .iter()
        .map(|s| {
            let toks = tokenize_words(s);
            let compact = toks.concat();
            (toks, compact)
        })
        .collect();
        let match_cb = |cand: &str| {
            let c = tokenize_words(cand);
            cb_phrases
                .iter()
                .any(|(toks, compact)| tokens_match_phrase(&c, toks, compact))
        };
        assert!(match_cb("Camp Buddy: Scoutmaster Season"));
        assert!(match_cb("CampBuddyScoutmasterSeason"));
        assert!(match_cb("campbuddyscoutmasterseason"));
        assert!(match_cb("Camp_Buddy_Scoutmaster_Season-1.7-pc"));
        assert!(match_cb("CampBuddySM"));
        assert!(match_cb("Camp Buddy SM"));
        assert!(!match_cb("Camp Buddy"));
        assert!(!match_cb("CampBuddy-3.0-pc"));
    }
}
