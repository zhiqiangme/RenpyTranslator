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
    /// 来源标签：manual / ollama / lmstudio / folder
    pub source: String,
    #[serde(default = "default_true")]
    pub disable_thinking: bool,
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
            backend: RuntimeBackend::Vulkan,
            port: DEFAULT_LOCAL_PORT,
            models_dir: paths.default_local_models_dir().to_string_lossy().to_string(),
            runtime_dir: paths
                .default_local_runtime_dir()
                .to_string_lossy()
                .to_string(),
            custom_server_path: String::new(),
            custom_server_version: String::new(),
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

        // 清理并去重自定义模型记录，拦截符号链接路径。
        let mut seen_custom = std::collections::HashSet::<String>::new();
        let mut cleaned_custom = Vec::with_capacity(self.custom_models.len());
        for mut item in std::mem::take(&mut self.custom_models) {
            item.id = item.id.trim().to_string();
            item.name = item.name.trim().to_string();
            item.path = item.path.trim().trim_matches('"').to_string();
            item.source = item.source.trim().to_ascii_lowercase();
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
                "manual" | "folder" | "ollama" | "lmstudio" | "llamacpp"
            ) {
                item.source = "manual".to_string();
            }
            if seen_custom.insert(item.path.to_ascii_lowercase()) {
                cleaned_custom.push(item);
            }
        }
        self.custom_models = cleaned_custom;

        self.unload_after_game_exit_secs = self.unload_after_game_exit_secs.clamp(10, 3600);
        self.idle_unload_minutes = self.idle_unload_minutes.clamp(1, 720);
        self.ctx_size = self.ctx_size.clamp(1024, 32768);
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
    loaded.ctx_size = loaded.ctx_size.clamp(1024, 32768);
    loaded.gpu_layers = loaded.gpu_layers.clamp(-1, 200);
    defaults = loaded;
    defaults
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

/// 根据文件名粗略判断是否为需要关闭思考输出的模型家族（如 Qwen3 / Qwen3.5 / DeepSeek-R1）。
pub fn should_disable_thinking_by_name(name_or_path: &str) -> bool {
    let lower = name_or_path.to_ascii_lowercase();
    lower.contains("qwen3")
        || lower.contains("qwen-3")
        || lower.contains("qwen4")
        || lower.contains("deepseek-r1")
        || lower.contains("qwq")
}
