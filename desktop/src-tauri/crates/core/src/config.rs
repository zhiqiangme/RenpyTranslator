use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::fs_guard::{
    atomic_write, is_inside, no_links, normalize_absolute, read_json_object, trim_trailing_sep,
    write_json_object,
};
use crate::regex_check::parse_string_array;
use crate::secret;
use crate::{CoreError, CoreResult};

pub const INSTALL_SUCCESS_HINT: &str = "install_success";
pub const MAGPIE_TRAY_HINT: &str = "magpie_tray_hint";
pub const THEME_SETTING_KEY: &str = "theme";

/// 系统字体预设顺序：默认微软雅黑，其后宋体、等线（Win10 及以上）、楷体。
pub const SYSTEM_FONTS: [&str; 4] = ["msyh.ttc", "simsun.ttc", "Deng.ttf", "simkai.ttf"];

/// 旧版随模组内置的鸿蒙字体；新版改用系统字体，安装时据此清理游戏目录中的残留副本。
pub const LEGACY_BUNDLED_FONT: &str = "live_translator/fonts/HarmonyOS_Sans_SC.ttf";

/// 自定义字体在系统预设之后另占一个索引。
pub const CUSTOM_FONT_PRESET: usize = SYSTEM_FONTS.len();

/// 当前管理器版本（编译时从环境变量 RENPY_TRANSLATOR_VERSION 或 packaging/version.txt 注入）。
pub fn manager_version() -> &'static str {
    env!("RENPY_TRANSLATOR_VERSION")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppThemeMode {
    System,
    Light,
    Dark,
}

impl AppThemeMode {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("light") => Self::Light,
            Some("dark") => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色模式",
            Self::Dark => "深色模式",
        }
    }

    pub fn resolve_dark(self, system_prefers_dark: bool) -> bool {
        match self {
            Self::System => system_prefers_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

/// 读取 Windows 系统应用主题偏好（AppsUseLightTheme == 0 表示深色模式）。
#[cfg(windows)]
pub fn system_prefers_dark() -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    let subkey: Vec<u16> = OsStr::new(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
    )
    .encode_wide()
    .chain(std::iter::once(0))
    .collect();
    let value_name: Vec<u16> = OsStr::new("AppsUseLightTheme")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut hkey: HKEY = std::ptr::null_mut();
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if open_status != 0 {
        return false;
    }

    let mut data: u32 = 1;
    let mut data_size = std::mem::size_of::<u32>() as u32;
    let mut value_type: u32 = 0;
    let query_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            (&mut data as *mut u32).cast::<u8>(),
            &mut data_size,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }

    query_status == 0 && value_type == REG_DWORD && data == 0
}

#[cfg(not(windows))]
pub fn system_prefers_dark() -> bool {
    false
}

/// 应用运行时路径集合：同时兼容发布目录（<exe>/Resources）与源码开发目录。
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub home: PathBuf,
    pub resources: PathBuf,
    pub backups: PathBuf,
    pub exe_dir: PathBuf,
}

impl AppPaths {
    pub fn detect() -> Self {
        let home = default_home_dir();
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let resources = detect_resources_dir(&exe_dir);
        let backups = home.join("backups");
        Self {
            home,
            resources,
            backups,
            exe_dir,
        }
    }

    /// 供发布包 `--self-test` 严格验收同级 `Resources/` 目录，不回退编译期源码树。
    pub fn detect_strict_bundled() -> Self {
        let home = default_home_dir();
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let resources = exe_dir.join("Resources");
        let backups = home.join("backups");
        Self {
            home,
            resources,
            backups,
            exe_dir,
        }
    }

    pub fn settings_path(&self) -> PathBuf {
        self.home.join("settings.json")
    }

    pub fn games_path(&self) -> PathBuf {
        self.home.join("games.json")
    }

    pub fn updates_dir(&self) -> PathBuf {
        self.home.join("updates")
    }

    pub fn default_config_path(&self) -> PathBuf {
        self.resources.join("config.default.json")
    }

    pub fn bundled_local_models_path(&self) -> PathBuf {
        self.resources.join("local-models.json")
    }

    pub fn local_model_settings_path(&self) -> PathBuf {
        self.home.join("local_model.json")
    }

    pub fn default_local_models_dir(&self) -> PathBuf {
        self.home.join("models")
    }

    pub fn default_local_runtime_dir(&self) -> PathBuf {
        self.home.join("runtime")
    }

    pub fn pretranslate_workspaces_dir(&self) -> PathBuf {
        self.home.join("pretranslate")
    }

    pub fn pretranslate_packs_dir(&self) -> PathBuf {
        self.home.join("pretranslate_packs")
    }

    pub fn bundled_pretranslate_skill_path(&self) -> PathBuf {
        self.resources
            .join("skills")
            .join("renpy-pretranslate")
            .join("SKILL.md")
    }

    pub fn bundled_packs_manifest_path(&self) -> PathBuf {
        self.resources.join("translations").join("packs.json")
    }

    pub fn bundled_pack_dir(&self, pack_id: &str) -> PathBuf {
        self.resources.join("translations").join(pack_id)
    }

    pub fn bundled_game_script(&self, name: &str) -> PathBuf {
        self.resources.join("game").join(name)
    }

    pub fn resource_version_path(&self) -> PathBuf {
        let direct = self.resources.join("version.txt");
        if direct.is_file() {
            direct
        } else {
            self.resources.join("packaging").join("version.txt")
        }
    }

    pub fn resource_version(&self) -> String {
        std::fs::read_to_string(self.resource_version_path())
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| manager_version().to_string())
    }
}

pub fn default_home_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        return PathBuf::from(local).join("RenpyTranslator");
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME"))
        && !home.trim().is_empty()
    {
        return PathBuf::from(home).join(".renpy-translator");
    }
    PathBuf::from("RenpyTranslator")
}

fn is_valid_resources_root(dir: &Path) -> bool {
    dir.join("config.default.json").is_file()
        && dir.join("game").join("zz_live_translator.rpy").is_file()
}

fn detect_resources_dir(exe_dir: &Path) -> PathBuf {
    let prod = exe_dir.join("Resources");
    if is_valid_resources_root(&prod) {
        return prod;
    }
    // 开发与 cargo test 回退：向上查找仓库根目录
    for start in [exe_dir, Path::new(env!("CARGO_MANIFEST_DIR"))] {
        let mut cur = Some(start);
        while let Some(dir) = cur {
            if is_valid_resources_root(dir) {
                return dir.to_path_buf();
            }
            let nested = dir.join("Resources");
            if is_valid_resources_root(&nested) {
                return nested;
            }
            cur = dir.parent();
        }
    }
    prod
}

pub fn read_string(obj: &Map<String, Value>, key: &str) -> CoreResult<String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(CoreError::user(format!("配置字段 {key} 必须是字符串。"))),
    }
}

pub fn read_bool(obj: &Map<String, Value>, key: &str) -> CoreResult<bool> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(CoreError::user(format!(
            "配置字段 {key} 必须是 true 或 false。"
        ))),
    }
}

pub fn hint_hidden(path: &Path, key: &str) -> bool {
    if !path.is_file() {
        return false;
    }
    read_json_object(path)
        .ok()
        .and_then(|obj| obj.get(key).and_then(Value::as_bool))
        .unwrap_or(false)
}

pub fn set_hint_hidden(path: &Path, key: &str, hidden: bool) -> CoreResult<()> {
    let mut settings = if path.is_file() {
        read_json_object(path).unwrap_or_default()
    } else {
        Map::new()
    };
    settings.insert(key.to_string(), Value::Bool(hidden));
    write_json_object(path, &settings)
}

pub fn read_setting(path: &Path, key: &str, fallback: &str) -> String {
    if !path.is_file() {
        return fallback.to_string();
    }
    read_json_object(path)
        .ok()
        .and_then(|obj| obj.get(key).and_then(Value::as_str).map(ToOwned::to_owned))
        .unwrap_or_else(|| fallback.to_string())
}

pub fn write_setting(path: &Path, key: &str, value: &str) -> CoreResult<()> {
    let mut settings = if path.is_file() {
        read_json_object(path).unwrap_or_default()
    } else {
        Map::new()
    };
    settings.insert(key.to_string(), Value::String(value.to_string()));
    write_json_object(path, &settings)
}

pub fn read_games_history(path: &Path) -> CoreResult<Vec<String>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(path)?;
    let clean = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let value: Value = serde_json::from_str(clean)
        .map_err(|_| CoreError::user("历史目录读取失败，可重新添加。"))?;
    let Some(arr) = value.as_array() else {
        return Err(CoreError::user("历史目录读取失败，可重新添加。"));
    };
    let mut result = Vec::new();
    for item in arr {
        if let Some(s) = item.as_str() {
            result.push(s.to_string());
        }
    }
    Ok(result)
}

pub fn write_games_history(path: &Path, games: &[String]) -> CoreResult<()> {
    let arr: Vec<Value> = games.iter().cloned().map(Value::String).collect();
    let json = serde_json::to_string(&Value::Array(arr))
        .map_err(|e| CoreError::Other(e.to_string()))?;
    atomic_write(path, &json)
}

/// 从历史游戏目录记录中移除指定路径（大小写与尾随斜杠不敏感），并返回更新后的列表。
pub fn remove_game_from_history(path: &Path, target: &str) -> CoreResult<Vec<String>> {
    let trimmed = target.trim().trim_matches('"');
    if trimmed.is_empty() {
        return read_games_history(path);
    }
    let normalized_target = normalize_absolute(Path::new(trimmed))
        .map(|p| trim_trailing_sep(&p).to_string_lossy().to_string())
        .unwrap_or_else(|_| trimmed.trim_end_matches(['\\', '/']).to_string());

    let current = read_games_history(path).unwrap_or_default();
    let filtered: Vec<String> = current
        .into_iter()
        .filter(|item| {
            let norm_item = normalize_absolute(Path::new(item))
                .map(|p| trim_trailing_sep(&p).to_string_lossy().to_string())
                .unwrap_or_else(|_| item.trim_end_matches(['\\', '/']).to_string());
            !norm_item.eq_ignore_ascii_case(&normalized_target)
        })
        .collect();
    write_games_history(path, &filtered)?;
    Ok(filtered)
}

pub fn fonts_dir() -> PathBuf {
    if let Ok(windir) = std::env::var("WINDIR")
        && !windir.trim().is_empty()
    {
        return PathBuf::from(windir).join("Fonts");
    }
    PathBuf::from(r"C:\Windows\Fonts")
}

/// 默认系统字体：优先微软雅黑，本机缺失时按预设顺序回退。
pub fn default_font() -> String {
    let dir = fonts_dir();
    for name in SYSTEM_FONTS {
        let p = dir.join(name);
        if p.is_file() {
            return p.to_string_lossy().replace('\\', "/");
        }
    }
    dir.join(SYSTEM_FONTS[0])
        .to_string_lossy()
        .replace('\\', "/")
}

/// 预设索引对应的系统字体路径；0 或越界退回默认解析。
pub fn system_font(preset: usize) -> String {
    if preset == 0 || preset >= SYSTEM_FONTS.len() {
        return default_font();
    }
    fonts_dir()
        .join(SYSTEM_FONTS[preset])
        .to_string_lossy()
        .replace('\\', "/")
}

/// 识别字体路径对应的预设索引；只识别完整预设路径，自定义字体返回 CUSTOM_FONT_PRESET。
pub fn font_preset(font: &str) -> usize {
    let normalized = font.replace('\\', "/");
    let dir = fonts_dir().to_string_lossy().replace('\\', "/");
    if font.trim().is_empty()
        || normalized.eq_ignore_ascii_case(LEGACY_BUNDLED_FONT)
        || normalized.eq_ignore_ascii_case(&format!("{dir}/simhei.ttf"))
    {
        return 0;
    }
    for (idx, name) in SYSTEM_FONTS.iter().enumerate() {
        if normalized.eq_ignore_ascii_case(&format!("{dir}/{name}")) {
            return idx;
        }
    }
    CUSTOM_FONT_PRESET
}

/// 判断文件扩展名是否为受支持的字体文件（.ttf / .otf / .ttc）。
pub fn is_supported_font_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("ttf")
                || ext.eq_ignore_ascii_case("otf")
                || ext.eq_ignore_ascii_case("ttc")
        })
}

/// 校验本地自定义字体文件并返回写入配置的规范化路径：
/// 若字体位于当前游戏的 `<game_root>/game/` 内，转为相对 `game/` 的便携路径；否则使用正斜杠绝对路径。
pub fn validate_custom_font(raw_font: &str, game_root: Option<&Path>) -> CoreResult<String> {
    let text = raw_font.trim().trim_matches('"');
    if text.is_empty() {
        return Err(CoreError::user("请选择本地字体文件（.ttf / .otf / .ttc）。"));
    }

    let candidate = if Path::new(text).is_absolute() {
        normalize_absolute(Path::new(text))?
    } else if let Some(root) = game_root {
        let valid_root = validate_game_root(&root.to_string_lossy())?;
        normalize_absolute(&valid_root.join("game").join(text))?
    } else {
        normalize_absolute(Path::new(text))?
    };

    no_links(&candidate)?;
    if !candidate.is_file() {
        return Err(CoreError::user("所选字体不存在。"));
    }
    if !is_supported_font_extension(&candidate) {
        return Err(CoreError::user(
            "不支持的字体格式，请选择 .ttf、.otf 或 .ttc 字体文件。",
        ));
    }

    if let Some(root) = game_root
        && let Ok(valid_root) = validate_game_root(&root.to_string_lossy())
    {
        let game_dir = valid_root.join("game");
        if is_inside(&game_dir, &candidate)
            && candidate != game_dir
            && let Ok(rel) = candidate.strip_prefix(&game_dir)
        {
            return Ok(rel.to_string_lossy().replace('\\', "/"));
        }
    }

    Ok(candidate.to_string_lossy().replace('\\', "/"))
}

/// 窗口拖放路径识别结果：支持游戏目录、字体、GGUF/.basalt/Profile 模型、llama.cpp/Basalt/Strata 引擎目录及 JSONL 汉化包。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DroppedItem {
    GameRoot { root: String },
    FontFile { path: String },
    GgufModel { path: String },
    BasaltModel { path: String },
    BasaltConfig { path: String },
    StrataProfile { path: String },
    LlamaCpp { path: String },
    BasaltEngine { path: String },
    StrataEngine { path: String },
    TranslationPack { directory: String },
}

/// 识别用户拖入窗口的文件或目录类型，全链路执行符号链接与目录联接拦截。
pub fn inspect_dropped_path(raw: &str, current_game_root: Option<&Path>) -> CoreResult<DroppedItem> {
    let text = raw.trim().trim_matches('"');
    if text.is_empty() {
        return Err(CoreError::user("未检测到有效的拖入路径。"));
    }
    let full = normalize_absolute(Path::new(text))
        .map_err(|_| CoreError::user("拖入的路径无效，请重新选择。"))?;
    no_links(&full)?;

    if !full.exists() {
        return Err(CoreError::user("拖入的文件或文件夹不存在。"));
    }

    // 1. 字体文件与 GGUF 本地模型优先识别
    if full.is_file() && is_supported_font_extension(&full) {
        let font_path = validate_custom_font(&full.to_string_lossy(), current_game_root)?;
        return Ok(DroppedItem::FontFile { path: font_path });
    }
    if full.is_file()
        && full
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
    {
        let info = crate::local_model::validate_gguf_file(&full)?;
        return Ok(DroppedItem::GgufModel { path: info.path });
    }
    if full.is_file()
        && full
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("basalt"))
    {
        let info = crate::local_model::validate_basalt_file(&full)?;
        return Ok(DroppedItem::BasaltModel { path: info.path });
    }
    if full.is_file()
        && full
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    {
        let lower_name = full
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        // 与 local_import_model 保持一致：优先按文件名线索匹配，其余 .json 按严格内容 schema 识别，
        // 避免任意命名的 basalt / strata 配置在拖入窗口时被漏判。
        if lower_name.contains("basalt") {
            if let Ok(info) = crate::local_model::validate_basalt_config(&full) {
                return Ok(DroppedItem::BasaltConfig { path: info.path });
            }
        } else if lower_name.starts_with("strata-") {
            if let Ok(info) = crate::local_model::validate_strata_profile(&full) {
                return Ok(DroppedItem::StrataProfile { path: info.path });
            }
        } else {
            if let Ok(info) = crate::local_model::validate_basalt_config(&full) {
                return Ok(DroppedItem::BasaltConfig { path: info.path });
            }
            if let Ok(info) = crate::local_model::validate_strata_profile(&full) {
                return Ok(DroppedItem::StrataProfile { path: info.path });
            }
        }
    }

    // 1.5 已有推理引擎：llama.cpp / Basalt / Strata 的可执行文件或目录（排除 Ren'Py 游戏目录）
    if full.is_file() {
        let lower_name = full
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        if lower_name == "llama-server.exe" {
            return Ok(DroppedItem::LlamaCpp {
                path: full.to_string_lossy().to_string(),
            });
        }
        if lower_name == "basalt.exe"
            && crate::local_model::external::locate_basalt_installation(&full).is_ok()
        {
            return Ok(DroppedItem::BasaltEngine {
                path: full.to_string_lossy().to_string(),
            });
        }
        if matches!(lower_name.as_str(), "strata.exe" | "strata.cmd" | "strata.py")
            && crate::local_model::external::locate_strata_installation(&full).is_ok()
        {
            return Ok(DroppedItem::StrataEngine {
                path: full.to_string_lossy().to_string(),
            });
        }
    }
    if full.is_dir() && !(full.join("game").is_dir() && full.join("renpy").is_dir()) {
        if crate::local_model::external::locate_llama_server(&full).is_ok() {
            return Ok(DroppedItem::LlamaCpp {
                path: trim_trailing_sep(&full).to_string_lossy().to_string(),
            });
        }
        if crate::local_model::external::locate_basalt_installation(&full).is_ok() {
            return Ok(DroppedItem::BasaltEngine {
                path: trim_trailing_sep(&full).to_string_lossy().to_string(),
            });
        }
        if crate::local_model::external::locate_strata_installation(&full).is_ok() {
            return Ok(DroppedItem::StrataEngine {
                path: trim_trailing_sep(&full).to_string_lossy().to_string(),
            });
        }
    }

    // 2. 检查本身或其上最多两级父目录是否为包含 game + renpy 的游戏根目录
    //    兼容拖入 GameRoot、GameRoot/Game.exe、GameRoot/game、GameRoot/game/live_translator 等常见拖放习惯。
    let start_dir = if full.is_file() {
        full.parent().map(Path::to_path_buf)
    } else {
        Some(trim_trailing_sep(&full))
    };

    if let Some(dir) = start_dir {
        let mut cursor: Option<&Path> = Some(dir.as_path());
        for _ in 0..3 {
            let Some(candidate) = cursor else {
                break;
            };
            if candidate.join("game").is_dir()
                && candidate.join("renpy").is_dir()
                && let Ok(valid_root) = validate_game_root(&candidate.to_string_lossy())
            {
                return Ok(DroppedItem::GameRoot {
                    root: valid_root.to_string_lossy().to_string(),
                });
            }
            cursor = candidate.parent();
        }
    }

    // 3. 若为目录且递归包含 .jsonl 译文文件，识别为自定义汉化包目录
    if full.is_dir() && dir_contains_jsonl(&full)? {
        let clean = trim_trailing_sep(&full);
        return Ok(DroppedItem::TranslationPack {
            directory: clean.to_string_lossy().to_string(),
        });
    }

    Err(CoreError::user(
        "未能识别拖入的内容：请拖入 Ren'Py 游戏目录（或游戏 .exe）、本地字体文件（.ttf / .otf / .ttc）、本地模型（.gguf / .basalt / basalt_config.json / strata-*.json）、推理引擎文件夹（llama.cpp / Basalt / Strata）或含 JSONL 的汉化包文件夹。",
    ))
}

fn dir_contains_jsonl(dir: &Path) -> CoreResult<bool> {
    no_links(dir)?;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if dir_contains_jsonl(&path)? {
                return Ok(true);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
        {
            no_links(&path)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// 校验并返回规范化后的 Ren'Py 游戏根目录。
pub fn validate_game_root(root: &str) -> CoreResult<PathBuf> {
    let text = root.trim().trim_matches('"');
    if text.is_empty() {
        return Err(CoreError::user("请先选择或填写 Ren'Py 游戏根目录。"));
    }
    let full = normalize_absolute(Path::new(text))
        .map_err(|_| CoreError::user("游戏目录路径无效，请重新选择。"))?;
    no_links(&full)?;
    if !full.join("game").is_dir() || !full.join("renpy").is_dir() {
        return Err(CoreError::user(
            "请选择包含 game 和 renpy 文件夹的游戏根目录。",
        ));
    }
    no_links(&full.join("game").join("live_translator"))?;
    Ok(trim_trailing_sep(&full))
}

pub fn game_data_dir(root: &Path) -> CoreResult<PathBuf> {
    Ok(validate_game_root(&root.to_string_lossy())?
        .join("game")
        .join("live_translator"))
}

pub fn default_config(paths: &AppPaths) -> CoreResult<Map<String, Value>> {
    let mut cfg = read_json_object(&paths.default_config_path())?;
    cfg.insert("api_key".into(), Value::String(String::new()));
    cfg.insert("api_key_encrypted".into(), Value::String(String::new()));
    // 兼容旧版资源目录，通用默认值始终不继承其中的 CB 人名。
    cfg.insert("protected_names".into(), Value::Array(Vec::new()));
    Ok(cfg)
}

/// 读取指定内置专属译文包的保护人名（供安装和参数重置共用）。
pub fn bundled_protected_names(paths: &AppPaths, pack_id: &str) -> CoreResult<Vec<String>> {
    let pack = crate::packs::find_bundled_pack(paths, pack_id)?;
    pack_protected_names(&paths.bundled_pack_dir(&pack.id))?
        .ok_or_else(|| CoreError::user(format!("缺少 {} 专属的 protected-names.json。", pack.name)))
}

/// 读取包根目录的保护人名。已有自定义包可以省略此文件。
pub fn pack_protected_names(directory: &Path) -> CoreResult<Option<Vec<String>>> {
    let path = directory.join("protected-names.json");
    no_links(&path)?;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    parse_string_array(&text, "protected_names").map(Some)
}

/// 合并玩家增补和游戏包的必保名单。未安装时也供工作台、导出和批翻使用。
pub fn enforce_pack_names(config: &mut Map<String, Value>) {
    let required = config.get("pack_protected_names").and_then(Value::as_array).cloned().unwrap_or_default();
    if required.is_empty() { return; }
    if let Some(names) = config.entry("protected_names").or_insert_with(|| serde_json::json!([])).as_array_mut() {
        for v in required {
            if let Some(n) = v.as_str() && !names.iter().any(|x| x.as_str().is_some_and(|s| s.eq_ignore_ascii_case(n))) {
                names.push(v);
            }
        }
    }
}

pub fn apply_game_names(paths: &AppPaths, root: &Path, cfg: &mut Map<String, Value>) -> CoreResult<()> {
    if !cfg.contains_key("pack_protected_names") {
        let manifest = root.join("game/live_translator/installation.json");
        no_links(&manifest)?;
        let record = read_json_object(&manifest).unwrap_or_default();
        let bundled = record.get("pack").and_then(Value::as_str).and_then(|id| crate::packs::find_bundled_pack(paths,id).ok())
            .or_else(|| crate::packs::detect_bundled_pack(paths, root));
        if let Some(p) = bundled {
            cfg.insert("pack_protected_names".into(), serde_json::json!(bundled_protected_names(paths, &p.id)?));
        }
    }
    enforce_pack_names(cfg);
    Ok(())
}

/// 只复制可跨游戏共享的字段。密钥、角色名和游戏内相对字体绝不写入默认模板。
pub fn shared_defaults(cfg: &Map<String, Value>) -> Map<String, Value> {
    let mut result = Map::new();
    for key in ["base_url","use_magpie","model","batch_size","batch_wait_ms","request_timeout_seconds",
        "retry_cooldown_seconds","temperature","max_output_tokens","thinking_enabled","json_response_format",
        "pending_text","system_prompt","enabled","toggle_key","hud_key"] {
        if let Some(v) = cfg.get(key) { result.insert(key.into(), v.clone()); }
    }
    result.insert("use_magpie".into(), Value::Bool(cfg.get("use_magpie").and_then(Value::as_bool) == Some(true)));
    if let Some(font) = cfg.get("font").and_then(Value::as_str)
        && Path::new(font).is_absolute() && Path::new(font).is_file() {
        result.insert("font".into(), Value::String(font.into()));
    }
    result
}

/// 旧版自定义字体项没有表单编辑器，不能让无效值随升级原样写回游戏。
pub(crate) fn normalize_font_options(config: &mut Map<String, Value>) {
    for key in ["font_replacements", "font_keep_patterns"] {
        if let Some(value) = config.get_mut(key) {
            if let Some(items) = value.as_array_mut() {
                items.retain(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()));
            } else {
                config.remove(key);
            }
        }
    }
}

/// 旧版可能只有脚本，曾启动过的游戏还可能只剩 Ren'Py 编译缓存。
pub(crate) fn has_mod_files(root: &Path) -> bool {
    let game = root.join("game");
    game.join("live_translator/installation.json").is_file()
        || game.join("zz_live_translator.rpy").is_file()
        || game.join("zz_live_translator.rpyc").is_file()
}

/// 读取游戏配置；缺失时返回默认配置；旧版缺少的新字段按游戏默认值补齐（密钥字段不补）。
pub fn load_game_config(paths: &AppPaths, root: &Path) -> CoreResult<Map<String, Value>> {
    load_game_config_with_source(paths, root).map(|(config, _)| config)
}

/// 在同一次读取中记录配置来源，用于区分未配置的新游戏与主动保存了空模型的游戏。
pub fn load_game_config_with_source(
    paths: &AppPaths,
    root: &Path,
) -> CoreResult<(Map<String, Value>, bool)> {
    let path = game_data_dir(root)?.join("config.json");
    no_links(&path)?;
    if !path.try_exists()? {
        let mut cfg = default_config(paths)?;
        if has_mod_files(root) {
            // 配置丢失时无法推断玩家是否同意实时翻译。修复前不继承模板的模型或端点。
            cfg.insert("model".into(), Value::String(String::new()));
        } else {
            let template = paths.home.join("game-defaults.json");
            no_links(&template)?;
            if template.is_file() {
                cfg.extend(shared_defaults(&read_json_object(&template)?));
            }
        }
        apply_game_names(paths, root, &mut cfg)?;
        return Ok((cfg, false));
    }
    let mut config = read_json_object(&path)?;
    normalize_font_options(&mut config);
    // 空值不能阻止 apply_game_names 从安装记录或游戏特征恢复角色名单。
    if config.get("pack_protected_names").is_some_and(|v| !v.is_array()) {
        config.remove("pack_protected_names");
    }
    if config.get("use_magpie").and_then(Value::as_bool) != Some(true) {
        // 旧版部分配置可能依赖先前的默认接口和模型补齐。
        config.entry("base_url").or_insert_with(|| Value::String("https://api.deepseek.com".into()));
        config.entry("model").or_insert_with(|| Value::String("deepseek-flash".into()));
    }
    for (key, value) in default_config(paths)? {
        // 旧配置未选过 Magpie 时仍按自己的 API 地址识别服务商。
        if key != "api_key" && key != "api_key_encrypted" && key != "use_magpie" {
            config.entry(key).or_insert(value);
        }
    }
    apply_game_names(paths, root, &mut config)?;
    Ok((config, true))
}

/// 统一将明文或新填写的 API Key 用 DPAPI 加密写入 api_key_encrypted 并清空明文字段。
pub fn normalize_key(
    config: &mut Map<String, Value>,
    new_key: &str,
    clear: bool,
) -> CoreResult<()> {
    let mut encrypted = read_string(config, "api_key_encrypted")?;
    if encrypted.contains("请勿") {
        encrypted.clear();
    }
    let old = read_string(config, "api_key")?;
    if clear {
        encrypted.clear();
    } else if !new_key.trim().is_empty() {
        encrypted = secret::protect(new_key.trim())?;
    } else if encrypted.is_empty() && !old.is_empty() && !old.contains('填') {
        encrypted = secret::protect(&old)?;
    }
    config.insert("api_key_encrypted".into(), Value::String(encrypted));
    config.insert("api_key".into(), Value::String(String::new()));
    Ok(())
}
