pub mod catalog;
pub mod download;
pub mod external;
pub mod gateway;
pub mod hardware;
pub mod job_object;
pub mod scanner;

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::AppPaths;
use crate::fs_guard::{atomic_write, no_links, normalize_absolute, trim_trailing_sep};
use crate::{CoreError, CoreResult};

/// 本地托管网关默认监听端口（避开常见 8080 / 11434 / 1234，降低冲突率）。
pub const DEFAULT_LOCAL_PORT: u16 = 18321;
/// 写入游戏 config.json 的本地模型占位 ID：由本机网关路由到当前选中的 GGUF，切换模型无需重配游戏。
pub const LOCAL_MODEL_ID: &str = "local-managed";
pub const LOCAL_PROVIDER_ID: &str = "__local_managed__";
/// 退出游戏后默认等待 60 秒再卸载显存，避免改配置重启游戏时重复加载。
pub const DEFAULT_GAME_EXIT_UNLOAD_SECS: u64 = 60;
/// 长时间无翻译请求默认 30 分钟后自动休眠（收到新请求时自动唤醒）。
pub const DEFAULT_IDLE_UNLOAD_MINUTES: u64 = 30;
/// 翻译场景单批默认 4096 上下文，兼顾 8 条批翻与低显存占用。
pub const DEFAULT_LOCAL_CTX_SIZE: u32 = 4096;

/// 本地推理引擎类型：默认 llama.cpp（通用 GGUF），可选接入本机已有 Basalt 或 Strata。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LocalEngineKind {
    #[default]
    #[serde(rename = "llama_cpp", alias = "llamacpp")]
    LlamaCpp,
    Basalt,
    Strata,
}

impl LocalEngineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama_cpp",
            Self::Basalt => "basalt",
            Self::Strata => "strata",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama.cpp（通用 GGUF）",
            Self::Basalt => "Basalt（Blackwell · MoE）",
            Self::Strata => "Strata（多硬件 · MoE 分层）",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama.cpp",
            Self::Basalt => "Basalt",
            Self::Strata => "Strata",
        }
    }

    pub fn log_tag(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama-server",
            Self::Basalt => "basalt",
            Self::Strata => "strata",
        }
    }
}

/// 本地自定义模型条目格式：用于按当前引擎过滤并决定启动方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LocalModelFormat {
    #[default]
    Gguf,
    BasaltPack,
    BasaltConfig,
    StrataProfile,
}

impl LocalModelFormat {
    pub fn engine(self) -> LocalEngineKind {
        match self {
            Self::Gguf => LocalEngineKind::LlamaCpp,
            Self::BasaltPack | Self::BasaltConfig => LocalEngineKind::Basalt,
            Self::StrataProfile => LocalEngineKind::Strata,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gguf => "GGUF",
            Self::BasaltPack => ".basalt 包",
            Self::BasaltConfig => "basalt_config.json",
            Self::StrataProfile => "Strata Profile",
        }
    }
}

/// Basalt 单文件模式下的 KV 缓存精度（默认 auto 不传 --kv，避免与不同模型族支持的精度冲突）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BasaltKvCache {
    #[default]
    Auto,
    Fp16,
    Int8,
    Fp8,
    Nvfp4,
}

impl BasaltKvCache {
    pub fn cli_value(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Fp16 => Some("fp16"),
            Self::Int8 => Some("int8"),
            Self::Fp8 => Some("fp8"),
            Self::Nvfp4 => Some("nvfp4"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeBackend {
    #[default]
    Vulkan,
    Cuda,
    Cpu,
}

impl RuntimeBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vulkan => "vulkan",
            Self::Cuda => "cuda",
            Self::Cpu => "cpu",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Vulkan => "Vulkan（通用加速，推荐）",
            Self::Cuda => "CUDA（NVIDIA 进阶）",
            Self::Cpu => "纯 CPU（无独显兼容）",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DownloadSource {
    #[default]
    Mirror,
    Official,
}

impl DownloadSource {
    pub fn hf_base_url(self) -> &'static str {
        match self {
            Self::Mirror => "https://hf-mirror.com",
            Self::Official => "https://huggingface.co",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomLocalModel {
    pub id: String,
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    /// 来源标签：manual / ollama / lmstudio / llamacpp / basalt / strata / folder
    pub source: String,
    #[serde(default = "default_true")]
    pub disable_thinking: bool,
    #[serde(default)]
    pub format: LocalModelFormat,
    /// 引擎侧注册的模型名称/别名（用于多模型配置或严格校验 model 字段的上游路由）。
    #[serde(default)]
    pub api_model_name: String,
}

fn default_true() -> bool {
    true
}

fn default_port() -> u16 {
    DEFAULT_LOCAL_PORT
}

fn default_exit_secs() -> u64 {
    DEFAULT_GAME_EXIT_UNLOAD_SECS
}

fn default_idle_minutes() -> u64 {
    DEFAULT_IDLE_UNLOAD_MINUTES
}

fn default_ctx_size() -> u32 {
    DEFAULT_LOCAL_CTX_SIZE
}

fn default_gpu_layers() -> i32 {
    -1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalModelSettings {
    #[serde(default)]
    pub enabled: bool,
    /// 当前启用的本地推理引擎（默认 llama.cpp，兼容旧版配置）。
    #[serde(default)]
    pub engine: LocalEngineKind,
    #[serde(default)]
    pub backend: RuntimeBackend,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub models_dir: String,
    #[serde(default)]
    pub runtime_dir: String,
    /// 允许用户手动指定已有 llama-server.exe 路径；为空时使用 runtime_dir 下托管版本。
    #[serde(default)]
    pub custom_server_path: String,
    /// 接入已有 llama.cpp 时读取到的版本说明，仅用于界面展示，不参与运行。
    #[serde(default)]
    pub custom_server_version: String,
    /// 已接入的本机 Basalt 路径（basalt.exe 或根目录，仅探测不主动安装）。
    #[serde(default)]
    pub basalt_server_path: String,
    #[serde(default)]
    pub basalt_server_version: String,
    /// 可选覆盖 Basalt Python 解释器路径；为空时自动优先使用 Basalt 目录下的 .venv。
    #[serde(default)]
    pub basalt_python_path: String,
    /// Basalt 启动单个 .basalt 模型时的 KV 缓存精度（默认 Auto，由模型自带默认决定）。
    #[serde(default)]
    pub basalt_kv_cache: BasaltKvCache,
    /// 已接入的本机 Strata 根目录（仅探测不主动安装）。
    #[serde(default)]
    pub strata_server_path: String,
    #[serde(default)]
    pub strata_server_version: String,
    /// 可选覆盖 Strata Python 解释器路径；为空时自动优先使用 Strata 的 terminal/.venv。
    #[serde(default)]
    pub strata_python_path: String,
    #[serde(default)]
    pub download_source: DownloadSource,
    #[serde(default)]
    pub active_model_id: String,
    #[serde(default)]
    pub custom_models: Vec<CustomLocalModel>,
    #[serde(default = "default_true")]
    pub unload_after_game_exit_enabled: bool,
    #[serde(default = "default_exit_secs")]
    pub unload_after_game_exit_secs: u64,
    #[serde(default = "default_true")]
    pub idle_unload_enabled: bool,
    #[serde(default = "default_idle_minutes")]
    pub idle_unload_minutes: u64,
    #[serde(default = "default_ctx_size")]
    pub ctx_size: u32,
    /// -1 表示尽可能全部卸载到 GPU（对应 llama-server -ngl 99）；0 表示纯 CPU。
    #[serde(default = "default_gpu_layers")]
    pub gpu_layers: i32,
    #[serde(default = "default_true")]
    pub disable_thinking: bool,
    #[serde(default)]
    pub tray_hint_shown: bool,
}

impl LocalModelSettings {
    pub fn with_defaults(paths: &AppPaths) -> Self {
        Self {
            enabled: false,
            engine: LocalEngineKind::LlamaCpp,
            backend: RuntimeBackend::Vulkan,
            port: DEFAULT_LOCAL_PORT,
            models_dir: paths.default_local_models_dir().to_string_lossy().to_string(),
            runtime_dir: paths
                .default_local_runtime_dir()
                .to_string_lossy()
                .to_string(),
            custom_server_path: String::new(),
            custom_server_version: String::new(),
            basalt_server_path: String::new(),
            basalt_server_version: String::new(),
            basalt_python_path: String::new(),
            basalt_kv_cache: BasaltKvCache::Auto,
            strata_server_path: String::new(),
            strata_server_version: String::new(),
            strata_python_path: String::new(),
            download_source: DownloadSource::Mirror,
            active_model_id: String::new(),
            custom_models: Vec::new(),
            unload_after_game_exit_enabled: true,
            unload_after_game_exit_secs: DEFAULT_GAME_EXIT_UNLOAD_SECS,
            idle_unload_enabled: true,
            idle_unload_minutes: DEFAULT_IDLE_UNLOAD_MINUTES,
            ctx_size: DEFAULT_LOCAL_CTX_SIZE,
            gpu_layers: -1,
            disable_thinking: true,
            tray_hint_shown: false,
        }
    }

    pub fn normalize(&mut self, paths: &AppPaths) -> CoreResult<()> {
        if self.port < 1024 {
            return Err(CoreError::user("本地服务端口应在 1024 到 65535 之间。"));
        }
        if self.models_dir.trim().is_empty() {
            self.models_dir = paths.default_local_models_dir().to_string_lossy().to_string();
        } else {
            let norm = normalize_absolute(Path::new(self.models_dir.trim().trim_matches('"')))?;
            no_links(&norm)?;
            self.models_dir = trim_trailing_sep(&norm).to_string_lossy().to_string();
        }

        if self.runtime_dir.trim().is_empty() {
            self.runtime_dir = paths
                .default_local_runtime_dir()
                .to_string_lossy()
                .to_string();
        } else {
            let norm = normalize_absolute(Path::new(self.runtime_dir.trim().trim_matches('"')))?;
            no_links(&norm)?;
            self.runtime_dir = trim_trailing_sep(&norm).to_string_lossy().to_string();
        }

        self.custom_server_path = self.custom_server_path.trim().trim_matches('"').to_string();
        if self.custom_server_path.is_empty() {
            self.custom_server_version.clear();
        } else {
            // 若路径当前存在则自动解析为 llama-server.exe 绝对路径；
            // 若曾配置的外部目录被移除/拔盘，仅做词法规范与防链接检查，避免锁死关闭开关或修改其他配置，
            // 真正绑定（local_use_external_llama）与启动服务时再强校验可执行文件是否存在。
            let raw = Path::new(&self.custom_server_path);
            if let Ok(exe) = external::locate_llama_server(raw) {
                self.custom_server_path = exe.to_string_lossy().to_string();
            } else {
                let norm = normalize_absolute(raw)?;
                no_links(&norm)?;
                self.custom_server_path = trim_trailing_sep(&norm).to_string_lossy().to_string();
            }
        }

        self.basalt_server_path = self.basalt_server_path.trim().trim_matches('"').to_string();
        if self.basalt_server_path.is_empty() {
            self.basalt_server_version.clear();
        } else {
            let raw = Path::new(&self.basalt_server_path);
            if let Ok(layout) = external::locate_basalt_installation(raw) {
                self.basalt_server_path = layout.exe_path.to_string_lossy().to_string();
            } else {
                let norm = normalize_absolute(raw)?;
                no_links(&norm)?;
                self.basalt_server_path = trim_trailing_sep(&norm).to_string_lossy().to_string();
            }
        }
        self.basalt_python_path = normalize_optional_path(&self.basalt_python_path)?;

        self.strata_server_path = self.strata_server_path.trim().trim_matches('"').to_string();
        if self.strata_server_path.is_empty() {
            self.strata_server_version.clear();
        } else {
            let raw = Path::new(&self.strata_server_path);
            if let Ok(layout) = external::locate_strata_installation(raw) {
                self.strata_server_path = layout.root_dir.to_string_lossy().to_string();
            } else {
                let norm = normalize_absolute(raw)?;
                no_links(&norm)?;
                self.strata_server_path = trim_trailing_sep(&norm).to_string_lossy().to_string();
            }
        }
        self.strata_python_path = normalize_optional_path(&self.strata_python_path)?;

        // 清理并去重自定义模型记录，拦截符号链接路径。
        let mut seen_custom = std::collections::HashSet::<String>::new();
        let mut cleaned_custom = Vec::with_capacity(self.custom_models.len());
        for mut item in std::mem::take(&mut self.custom_models) {
            item.id = item.id.trim().to_string();
            item.name = item.name.trim().to_string();
            item.path = item.path.trim().trim_matches('"').to_string();
            item.source = item.source.trim().to_ascii_lowercase();
            item.api_model_name = item.api_model_name.trim().to_string();
            if item.id.is_empty() || item.path.is_empty() {
                continue;
            }
            let Ok(norm) = normalize_absolute(Path::new(&item.path)) else {
                continue;
            };
            if no_links(&norm).is_err() {
                continue;
            }
            item.path = norm.to_string_lossy().to_string();
            if item.name.is_empty() {
                item.name = norm
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("本地模型")
                    .to_string();
            }
            if !matches!(
                item.source.as_str(),
                "manual" | "folder" | "ollama" | "lmstudio" | "llamacpp" | "basalt" | "strata"
            ) {
                item.source = "manual".to_string();
            }
            let dedup_key = format!("{}|{}", item.format.label(), item.path.to_ascii_lowercase());
            if seen_custom.insert(dedup_key) {
                cleaned_custom.push(item);
            }
        }
        self.custom_models = cleaned_custom;

        self.unload_after_game_exit_secs = self.unload_after_game_exit_secs.clamp(10, 3600);
        self.idle_unload_minutes = self.idle_unload_minutes.clamp(1, 720);
        // Basalt/Strata 常用于大上下文模型（如 131072 / 262144），放宽上限同时保留默认 4096。
        self.ctx_size = self.ctx_size.clamp(1024, 262_144);
        self.gpu_layers = self.gpu_layers.clamp(-1, 200);
        Ok(())
    }

    pub fn gateway_base_url(&self) -> String {
        local_gateway_base_url(self.port)
    }

    pub fn models_root(&self) -> PathBuf {
        PathBuf::from(&self.models_dir)
    }

    pub fn runtime_root(&self) -> PathBuf {
        PathBuf::from(&self.runtime_dir)
    }
}

pub fn local_gateway_base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/v1")
}

/// 判断给定 API 地址是否指向本机托管网关端口。
pub fn is_local_gateway_url(raw_url: &str, port: u16) -> bool {
    let trimmed = raw_url.trim().trim_end_matches('/');
    let Ok(uri) = Url::parse(trimmed) else {
        return false;
    };
    if uri.scheme() != "http" {
        return false;
    }
    let host_ok = matches!(
        uri.host_str().map(|s| s.to_ascii_lowercase()).as_deref(),
        Some("127.0.0.1" | "localhost")
    );
    host_ok && uri.port() == Some(port)
}

pub fn load_settings(paths: &AppPaths) -> LocalModelSettings {
    let path = paths.local_model_settings_path();
    let mut defaults = LocalModelSettings::with_defaults(paths);
    if !path.is_file() || no_links(&path).is_err() {
        return defaults;
    }
    let Ok(text) = fs::read_to_string(&path) else {
        return defaults;
    };
    let clean = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Ok(mut loaded) = serde_json::from_str::<LocalModelSettings>(clean) else {
        return defaults;
    };
    if loaded.models_dir.trim().is_empty() {
        loaded.models_dir = defaults.models_dir.clone();
    }
    if loaded.runtime_dir.trim().is_empty() {
        loaded.runtime_dir = defaults.runtime_dir.clone();
    }
    if loaded.port < 1024 {
        loaded.port = DEFAULT_LOCAL_PORT;
    }
    loaded.unload_after_game_exit_secs = loaded.unload_after_game_exit_secs.clamp(10, 3600);
    loaded.idle_unload_minutes = loaded.idle_unload_minutes.clamp(1, 720);
    loaded.ctx_size = loaded.ctx_size.clamp(1024, 262_144);
    loaded.gpu_layers = loaded.gpu_layers.clamp(-1, 200);
    defaults = loaded;
    defaults
}

fn normalize_optional_path(raw: &str) -> CoreResult<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let norm = normalize_absolute(Path::new(trimmed))?;
    no_links(&norm)?;
    Ok(trim_trailing_sep(&norm).to_string_lossy().to_string())
}

pub fn save_settings(paths: &AppPaths, settings: &LocalModelSettings) -> CoreResult<()> {
    let mut normalized = settings.clone();
    normalized.normalize(paths)?;
    let path = paths.local_model_settings_path();
    no_links(&path)?;
    let text = serde_json::to_string_pretty(&normalized)
        .map_err(|e| CoreError::Other(e.to_string()))?;
    atomic_write(&path, &text)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GgufFileInfo {
    pub path: String,
    pub size_bytes: u64,
    pub version: u32,
}

/// 校验本地模型文件：禁止符号链接，检查 GGUF 二进制头魔数（"GGUF"）与版本号（v2/v3）。
/// 同时兼容无扩展名的 Ollama blob 文件（只要文件头是合法 GGUF 即放行）。
pub fn validate_gguf_file(raw_path: &Path) -> CoreResult<GgufFileInfo> {
    let abs = normalize_absolute(raw_path)
        .map_err(|_| CoreError::user("所选模型路径无效，请重新选择。"))?;
    no_links(&abs)?;
    if !abs.is_file() {
        return Err(CoreError::user("所选模型文件不存在。"));
    }
    let meta = fs::metadata(&abs)?;
    if meta.len() < 16 * 1024 {
        return Err(CoreError::user("所选文件体积过小，不是有效的 GGUF 模型文件。"));
    }
    let mut file = File::open(&abs)?;
    let mut header = [0u8; 8];
    file.read_exact(&mut header)
        .map_err(|_| CoreError::user("无法读取模型文件头，请检查文件权限或完整性。"))?;
    if &header[0..4] != b"GGUF" {
        return Err(CoreError::user(
            "该文件不是有效的 GGUF 模型格式（文件头不匹配）。",
        ));
    }
    let version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if !(1..=10).contains(&version) {
        return Err(CoreError::user(format!(
            "不支持的 GGUF 格式版本（v{version}）。"
        )));
    }
    Ok(GgufFileInfo {
        path: abs.to_string_lossy().to_string(),
        size_bytes: meta.len(),
        version,
    })
}

/// 查询目标路径所在磁盘分区的可用字节数（若目录尚未创建，自动向上找已存在的父目录）。
#[cfg(windows)]
pub fn disk_free_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let abs = normalize_absolute(path).ok()?;
    let mut probe: &Path = &abs;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    let wide: Vec<u16> = probe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut total_free: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_avail,
            &mut total_bytes,
            &mut total_free,
        )
    };
    if ok != 0 { Some(free_avail) } else { None }
}

#[cfg(not(windows))]
pub fn disk_free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// 根据模型文件大小与系统硬件判断适配度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFit {
    Recommended,
    FitsVram,
    TightOffload,
    TooLarge,
}

impl ModelFit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Recommended => "推荐本机",
            Self::FitsVram => "显存充足",
            Self::TightOffload => "略紧（需共享内存）",
            Self::TooLarge => "显存偏小",
        }
    }
}

/// 校验预设模型文件名：仅允许单层普通文件名，阻断路径分隔符、`..`、Windows 盘符/ADS 冒号与控制字符。
pub fn is_safe_preset_filename(filename: &str) -> bool {
    let trimmed = filename.trim();
    if trimmed.is_empty() || trimmed != filename || matches!(trimmed, "." | "..") {
        return false;
    }
    if trimmed.contains("..") {
        return false;
    }
    !trimmed.chars().any(|c| {
        matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#')
            || c.is_control()
    })
}

/// 校验 Hugging Face 仓库标识（`owner/repo`），禁止路径穿越与查询/片段注入字符。
pub fn is_safe_hf_repo(repo: &str) -> bool {
    let trimmed = repo.trim();
    if trimmed != repo {
        return false;
    }
    let mut parts = trimmed.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let valid_seg = |s: &str| {
        !s.is_empty()
            && !matches!(s, "." | "..")
            && !s.contains("..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    valid_seg(owner) && valid_seg(name)
}

pub struct PresetModelPaths {
    pub managed_dir: PathBuf,
    existing: PathBuf,
    pub managed: PathBuf,
}

impl PresetModelPaths {
    pub fn new(root: &Path, default_dir: &Path, filename: &str) -> Self {
        // 默认目录由本应用管理。用户选择的目录可能是其他工具的模型库，
        // 其中已有的平铺文件仅供复用，新下载和断点文件放在应用专用子目录。
        let managed_dir = if root == default_dir {
            root.to_path_buf()
        } else {
            root.join(".renpy-translator")
        };
        Self {
            managed: managed_dir.join(filename),
            existing: root.join(filename),
            managed_dir,
        }
    }

    pub fn model_path(&self) -> &Path {
        if !self.managed.exists() && self.existing.is_file() {
            &self.existing
        } else {
            &self.managed
        }
    }

    pub fn ensure_can_delete(&self) -> CoreResult<()> {
        if self.model_path() != self.managed {
            return Err(CoreError::user("此模型位于共享目录，由原工具管理。"));
        }
        no_links(&self.managed)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BasaltFileInfo {
    pub path: String,
    pub size_bytes: u64,
    pub version: u32,
}

/// 校验 `.basalt` 模型包：禁止符号链接，核对 64 KiB 文件头、`BASALTMF` 魔数与 v2 版本号。
pub fn validate_basalt_file(raw_path: &Path) -> CoreResult<BasaltFileInfo> {
    const BASALT_HEADER_BYTES: u64 = 64 * 1024;
    let abs = normalize_absolute(raw_path)
        .map_err(|_| CoreError::user("所选 .basalt 模型路径无效，请重新选择。"))?;
    no_links(&abs)?;
    if !abs.is_file() {
        return Err(CoreError::user("所选 .basalt 模型文件不存在。"));
    }
    let mut file = File::open(&abs)?;
    let meta = file.metadata()?;
    if meta.len() < BASALT_HEADER_BYTES {
        return Err(CoreError::user(
            "所选文件体积过小（不足 64 KiB 文件头），不是有效的 .basalt 模型包。",
        ));
    }
    let mut header = [0u8; 24];
    file.read_exact(&mut header)
        .map_err(|_| CoreError::user("无法读取 .basalt 文件头，请检查文件权限或完整性。"))?;
    if &header[0..8] != b"BASALTMF" {
        return Err(CoreError::user(
            "该文件不是有效的 .basalt 模型包（文件头魔数不是 BASALTMF）。",
        ));
    }
    let version = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if version == 1 {
        return Err(CoreError::user(
            "该 .basalt 模型包为旧版 v1 格式，当前 Basalt 仅支持 v2；请先使用 Basalt 的 tools/migrations/basalt_v1_to_v2.py 迁移。",
        ));
    }
    if version != 2 {
        return Err(CoreError::user(format!(
            "不支持的 .basalt 文件格式版本（v{version}），当前需要 v2。"
        )));
    }
    // v2 头的第 16..24 字节是打包完成时的总长度。与上游读取器一致，允许尾部附加数据。
    let declared_size = u64::from_le_bytes(header[16..24].try_into().unwrap());
    if declared_size < BASALT_HEADER_BYTES || meta.len() < declared_size {
        return Err(CoreError::user(format!(
            ".basalt 模型包长度异常：文件头声明 {declared_size} 字节，实际 {} 字节，请检查文件是否完整。",
            meta.len()
        )));
    }
    Ok(BasaltFileInfo {
        path: abs.to_string_lossy().to_string(),
        size_bytes: meta.len(),
        version,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BasaltConfigInfo {
    pub path: String,
    pub display_name: String,
    pub primary_model_name: String,
    /// `models[0].model` 原始路径（供关闭思考检测兜底识别被设置自定义 alias 的思考模型）。
    #[serde(default)]
    pub primary_model_path: String,
    pub model_count: usize,
    pub total_size_bytes: u64,
    pub lazy: bool,
}

impl BasaltConfigInfo {
    pub fn should_disable_thinking(&self) -> bool {
        should_disable_thinking_by_name(&self.primary_model_name)
            || should_disable_thinking_by_name(&self.primary_model_path)
    }
}

/// 校验 Basalt v2 配置文件（`basalt_config.json`）：仅做只读解析与安全检查，绝不修改原文件。
pub fn validate_basalt_config(raw_path: &Path) -> CoreResult<BasaltConfigInfo> {
    const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
    let abs = normalize_absolute(raw_path)
        .map_err(|_| CoreError::user("所选 basalt_config.json 路径无效，请重新选择。"))?;
    no_links(&abs)?;
    if !abs.is_file() {
        return Err(CoreError::user("所选 basalt_config.json 不存在。"));
    }
    let meta = fs::metadata(&abs)?;
    if meta.len() == 0 || meta.len() > MAX_CONFIG_BYTES {
        return Err(CoreError::user("所选 Basalt 配置文件体积异常。"));
    }
    let text = fs::read_to_string(&abs)
        .map_err(|_| CoreError::user("无法读取 basalt_config.json（需为 UTF-8 文本）。"))?;
    let clean = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let val: serde_json::Value = serde_json::from_str(clean)
        .map_err(|e| CoreError::user(format!("basalt_config.json 格式错误（第 {} 行）。", e.line())))?;
    let Some(root) = val.as_object() else {
        return Err(CoreError::user("basalt_config.json 顶层必须是 JSON 对象。"));
    };

    if let Some(v) = root.get("version") {
        if v.as_i64() != Some(2) {
            return Err(CoreError::user(
                "Basalt 配置文件需要 version: 2（请先用 Basalt 的 config_v1_to_v2.py 升级旧配置）。",
            ));
        }
    }
    // 允许的顶层键与 Basalt serve/config.py 对齐，防止误把普通 JSON 识别为 basalt_config.json。
    for key in root.keys() {
        if !matches!(key.as_str(), "version" | "server" | "engine" | "models") {
            return Err(CoreError::user(format!(
                "所选 JSON 包含非 Basalt 配置字段「{key}」，不是有效的 basalt_config.json。"
            )));
        }
    }
    let Some(models) = root.get("models").and_then(serde_json::Value::as_array) else {
        return Err(CoreError::user(
            "basalt_config.json 缺少有效的 models 列表。",
        ));
    };
    if models.is_empty() {
        return Err(CoreError::user("basalt_config.json 的 models 列表不能为空。"));
    }

    let config_dir = abs.parent().unwrap_or_else(|| Path::new("."));
    let mut first_api_name = String::new();
    let mut first_model_path = String::new();
    let mut total_size: u64 = 0;

    for (idx, entry) in models.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            return Err(CoreError::user(format!(
                "basalt_config.json 的 models[{idx}] 必须是对象。"
            )));
        };
        let Some(model_raw) = obj.get("model").and_then(serde_json::Value::as_str) else {
            return Err(CoreError::user(format!(
                "basalt_config.json 的 models[{idx}] 缺少 model 路径。"
            )));
        };
        let model_raw = model_raw.trim();
        if model_raw.is_empty() {
            return Err(CoreError::user(format!(
                "basalt_config.json 的 models[{idx}].model 不能为空。"
            )));
        }
        let resolved = if Path::new(model_raw).is_absolute() {
            PathBuf::from(model_raw)
        } else {
            config_dir.join(model_raw)
        };
        if resolved.is_file() && no_links(&resolved).is_ok() {
            total_size = total_size.saturating_add(fs::metadata(&resolved).map(|m| m.len()).unwrap_or(0));
        }
        if idx == 0 {
            first_model_path = model_raw.to_string();
            let alias = obj
                .get("alias")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let file_name = Path::new(model_raw)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(model_raw)
                .to_string();
            first_api_name = alias.unwrap_or(file_name);
        }
    }

    let lazy = root
        .get("server")
        .and_then(serde_json::Value::as_object)
        .and_then(|s| s.get("lazy"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    let cfg_stem = abs
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("basalt_config");
    let display_name = if models.len() > 1 {
        format!("{first_api_name} 等 {} 个模型（{cfg_stem}）", models.len())
    } else if !first_api_name.is_empty() {
        format!("{first_api_name}（{cfg_stem}）")
    } else {
        cfg_stem.to_string()
    };

    Ok(BasaltConfigInfo {
        path: abs.to_string_lossy().to_string(),
        display_name,
        primary_model_name: first_api_name,
        primary_model_path: first_model_path,
        model_count: models.len(),
        total_size_bytes: total_size,
        lazy,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StrataProfileInfo {
    pub path: String,
    pub display_name: String,
    pub model_name: String,
    /// 从 Profile 字段及 args 中提取的模型路径线索（供关闭思考检测使用）。
    #[serde(default)]
    pub model_hint: String,
    pub estimated_size_bytes: u64,
}

impl StrataProfileInfo {
    pub fn should_disable_thinking(&self) -> bool {
        should_disable_thinking_by_name(&self.model_name)
            || should_disable_thinking_by_name(&self.model_hint)
    }
}

/// 校验 Strata 运行配置 Profile（`strata-*.json`）：识别 `model_name`、`exe` / `args` / `pack` 等核心字段。
pub fn validate_strata_profile(raw_path: &Path) -> CoreResult<StrataProfileInfo> {
    read_strata_profile(raw_path).map(|(info, _)| info)
}

// 启动网关时还需读取延迟加载与鉴权配置。原始 Profile 仅留在内存，不进入模型列表或快照。
fn read_strata_profile(raw_path: &Path) -> CoreResult<(StrataProfileInfo, serde_json::Value)> {
    const MAX_PROFILE_BYTES: u64 = 1024 * 1024;
    let abs = normalize_absolute(raw_path)
        .map_err(|_| CoreError::user("所选 Strata Profile 路径无效，请重新选择。"))?;
    no_links(&abs)?;
    if !abs.is_file() {
        return Err(CoreError::user("所选 Strata Profile 文件不存在。"));
    }
    let meta = fs::metadata(&abs)?;
    if meta.len() == 0 || meta.len() > MAX_PROFILE_BYTES {
        return Err(CoreError::user("所选 Strata Profile 文件体积异常。"));
    }
    let text = fs::read_to_string(&abs)
        .map_err(|_| CoreError::user("无法读取 Strata Profile（需为 UTF-8 JSON）。"))?;
    let clean = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let val: serde_json::Value = serde_json::from_str(clean)
        .map_err(|e| CoreError::user(format!("Strata Profile JSON 格式错误（第 {} 行）。", e.line())))?;
    let Some(root) = val.as_object() else {
        return Err(CoreError::user("Strata Profile 顶层必须是 JSON 对象。"));
    };

    // 避免把 basalt_config.json 或普通翻译/API 客户端配置（如 config.default.json）误判为 Strata Profile。
    if root.get("models").is_some_and(serde_json::Value::is_array) && root.get("args").is_none() && root.get("exe").is_none() {
        return Err(CoreError::user(
            "所选文件看起来是 Basalt 配置文件，不是 Strata Profile（strata-*.json）。",
        ));
    }
    if ["base_url", "api_key_encrypted", "target_lang"]
        .iter()
        .any(|k| root.contains_key(*k))
        && root.get("args").is_none()
        && root.get("exe").is_none()
    {
        return Err(CoreError::user(
            "所选 JSON 看起来是普通 API / 翻译配置文件，不是 Strata Profile（strata-*.json）。",
        ));
    }

    let has_args = root.get("args").is_some_and(serde_json::Value::is_array);
    let has_exe = root
        .get("exe")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    // 仅接受 Strata 专有字段，不因孤立的通用 "model" 字段放行普通 JSON。
    let has_strata_field = ["model_name", "pack", "gguf", "profile", "strata_dir", "engine_exe"]
        .iter()
        .any(|k| root.get(*k).and_then(serde_json::Value::as_str).is_some_and(|s| !s.trim().is_empty()));

    if !has_args && !has_exe && !has_strata_field {
        return Err(CoreError::user(
            "所选 JSON 缺少 Strata Profile 必要字段（如 exe / args / model_name / pack）。",
        ));
    }

    let stem = abs
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("strata-profile")
        .to_string();
    let model_name = root
        .get("model_name")
        .or_else(|| root.get("alias"))
        .or_else(|| root.get("name"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| stem.trim_start_matches("strata-").to_string());

    let mut hint_parts = Vec::<String>::new();
    for k in ["model", "pack", "gguf", "profile"] {
        if let Some(s) = root.get(k).and_then(serde_json::Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                hint_parts.push(trimmed.to_string());
            }
        }
    }

    // 尽力估算 Profile 引用到的模型文件总大小（仅用于信息展示，找不到时置 0 不阻断）。
    let profile_dir = abs.parent().unwrap_or_else(|| Path::new("."));
    let mut est_size = 0u64;
    if let Some(args) = root.get("args").and_then(serde_json::Value::as_array) {
        let mut seen = std::collections::HashSet::<String>::new();
        for arg in args.iter().filter_map(serde_json::Value::as_str) {
            let trimmed = arg.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                continue;
            }
            hint_parts.push(trimmed.to_string());
            let p = if Path::new(trimmed).is_absolute() {
                PathBuf::from(trimmed)
            } else {
                profile_dir.join(trimmed)
            };
            if p.is_file() && no_links(&p).is_ok() {
                let key = p.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    est_size = est_size.saturating_add(fs::metadata(&p).map(|m| m.len()).unwrap_or(0));
                }
            }
        }
    }

    let display_name = if model_name.eq_ignore_ascii_case(&stem) {
        model_name.clone()
    } else {
        format!("{model_name}（{stem}）")
    };

    let info = StrataProfileInfo {
        path: abs.to_string_lossy().to_string(),
        display_name,
        model_name,
        model_hint: hint_parts.join(" "),
        estimated_size_bytes: est_size,
    };
    Ok((info, val))
}

/// 根据文件名粗略判断是否为需要关闭思考输出的模型家族（如 Qwen3 / Qwen3.5 / Qwen4 / DeepSeek / GLM / ERNIE / Inkling）。
pub fn should_disable_thinking_by_name(name_or_path: &str) -> bool {
    let lower = name_or_path.to_ascii_lowercase();
    lower.contains("qwen3")
        || lower.contains("qwen-3")
        || lower.contains("qwen4")
        || lower.contains("qwen-4")
        || lower.contains("deepseek-r1")
        || lower.contains("deepseek-v4")
        || lower.contains("deepseek4")
        || lower.contains("glm-5")
        || lower.contains("glm5")
        || lower.contains("ernie-5")
        || lower.contains("ernie5")
        || lower.contains("hy4")
        || lower.contains("gemma-4")
        || lower.contains("gemma4")
        || lower.contains("inkling")
        || lower.contains("thinking")
        || lower.contains("qwq")
}
