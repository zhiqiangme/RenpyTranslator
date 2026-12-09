//! 接入用户已有的本地推理引擎（llama.cpp / Basalt / Strata），仅探测本机已有安装，不主动下载或修改用户目录。

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::fs_guard::{no_links, normalize_absolute, trim_trailing_sep};
use crate::{CoreError, CoreResult};

use super::{LocalEngineKind, RuntimeBackend};

const SERVER_EXE: &str = "llama-server.exe";
/// 常见的自行编译输出子目录（相对用户选择的 llama.cpp 根目录），按优先级查找。
const NESTED_CANDIDATES: [&str; 6] = [
    "build/bin/Release",
    "build/bin",
    "bin/Release",
    "bin",
    "build/Release",
    "Release",
];
/// `--version` 探测的最长等待时间：只读取版本号，不应拖慢界面。
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(6);
/// 限制单路管道最大读取字节数，防止异常进程输出刷爆内存。
const MAX_PROBE_PIPE_BYTES: u64 = 128 * 1024;
/// Python 探测结果内存缓存有效期（10 分钟）：避免高频快照刷新反复拉起子进程，同时保留真实探测结论。
const PYTHON_PROBE_CACHE_TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone)]
struct CachedPythonProbe {
    ready: bool,
    note: String,
    probed_at: Instant,
}

fn python_probe_cache() -> &'static Mutex<HashMap<(&'static str, String), CachedPythonProbe>> {
    static CACHE: OnceLock<Mutex<HashMap<(&'static str, String), CachedPythonProbe>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn python_probe_key(engine: LocalEngineKind, py_path: &Path) -> (&'static str, String) {
    (engine.as_str(), py_path.to_string_lossy().to_ascii_lowercase())
}

fn cached_python_probe(engine: LocalEngineKind, py_path: &Path) -> Option<(bool, String)> {
    let key = python_probe_key(engine, py_path);
    let guard = python_probe_cache().lock().ok()?;
    let entry = guard.get(&key)?;
    if entry.probed_at.elapsed() > PYTHON_PROBE_CACHE_TTL {
        return None;
    }
    Some((entry.ready, entry.note.clone()))
}

fn store_python_probe(engine: LocalEngineKind, py_path: &Path, ready: bool, note: &str) {
    let key = python_probe_key(engine, py_path);
    if let Ok(mut guard) = python_probe_cache().lock() {
        guard.insert(
            key,
            CachedPythonProbe {
                ready,
                note: note.to_string(),
                probed_at: Instant::now(),
            },
        );
    }
}

/// 清空进程内 Python 探测缓存（切换/清空外部路径或测试时调用）。
pub fn clear_python_probe_cache() {
    if let Ok(mut guard) = python_probe_cache().lock() {
        guard.clear();
    }
}

/// 查询当前进程是否已有该引擎对应 Python 的有效探测缓存。
pub fn has_cached_python_probe(engine: LocalEngineKind, py_path: &Path) -> bool {
    cached_python_probe(engine, py_path).is_some()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalLlamaInfo {
    /// 实际使用的 llama-server.exe 绝对路径。
    pub server_path: String,
    /// llama-server.exe 所在目录（需与其 DLL 同目录运行）。
    pub bin_dir: String,
    /// 依据同目录 ggml-*.dll 推断的加速后端。
    pub backend: RuntimeBackend,
    /// 通过 `--version` 读取的版本说明，读取失败时为空。
    pub version: String,
    /// 同目录中检测到的后端 DLL 名称，仅用于界面展示。
    pub detected_dlls: Vec<String>,
}

fn is_server_file(path: &Path) -> bool {
    path.is_file() && no_links(path).is_ok()
}

fn find_in_dir(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join(SERVER_EXE);
    if is_server_file(&direct) {
        return Some(direct);
    }
    None
}

/// 把用户选择的路径（llama-server.exe 文件，或 llama.cpp 根目录 / bin 目录 / 编译输出目录）解析为 llama-server.exe。
pub fn locate_llama_server(input: &Path) -> CoreResult<PathBuf> {
    let full = normalize_absolute(input)
        .map_err(|_| CoreError::user("所选 llama.cpp 路径无效，请重新选择。"))?;
    no_links(&full)?;

    if full.is_file() {
        let name_ok = full
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().starts_with("llama-server") && n.to_ascii_lowercase().ends_with(".exe"));
        if !name_ok {
            return Err(CoreError::user(
                "请选择 llama-server.exe，或直接选择 llama.cpp 所在文件夹。",
            ));
        }
        return Ok(full);
    }
    if !full.is_dir() {
        return Err(CoreError::user("所选 llama.cpp 路径不存在。"));
    }

    if let Some(found) = find_in_dir(&full) {
        return Ok(found);
    }
    for rel in NESTED_CANDIDATES {
        if let Some(found) = find_in_dir(&full.join(rel)) {
            return Ok(found);
        }
    }
    // 兜底：只向下搜索一层，兼容“根目录/llama-b1234-bin-win-cuda/”这类解压子目录。
    if let Ok(entries) = std::fs::read_dir(&full) {
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && no_links(p).is_ok())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            if let Some(found) = find_in_dir(&sub) {
                return Ok(found);
            }
        }
    }
    Err(CoreError::user(format!(
        "在所选文件夹中没有找到 {SERVER_EXE}，请确认它是 llama.cpp 的 Windows 发行包或编译输出目录。"
    )))
}

/// 从同目录的 ggml / GPU 后端 DLL 推断加速后端：CUDA > Vulkan/ROCm/SYCL > CPU。
pub fn detect_backend(bin_dir: &Path) -> (RuntimeBackend, Vec<String>) {
    let mut dlls = Vec::new();
    let mut has_cuda = false;
    let mut has_vulkan = false;
    if let Ok(entries) = std::fs::read_dir(bin_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            if !lower.ends_with(".dll") {
                continue;
            }
            if lower == "ggml-cuda.dll"
                || lower.starts_with("cublas64_")
                || lower.starts_with("cudart64_")
            {
                has_cuda = true;
                dlls.push(name);
            } else if matches!(
                lower.as_str(),
                "ggml-vulkan.dll" | "ggml-hip.dll" | "ggml-rocm.dll" | "ggml-sycl.dll" | "ggml-opencl.dll"
            ) {
                has_vulkan = true;
                dlls.push(name);
            }
        }
    }
    dlls.sort();
    let backend = if has_cuda {
        RuntimeBackend::Cuda
    } else if has_vulkan {
        RuntimeBackend::Vulkan
    } else {
        RuntimeBackend::Cpu
    };
    (backend, dlls)
}

/// 尝试运行 `llama-server --version` 读取版本；超时或失败返回空串，不影响接入。
pub fn probe_version(server: &Path) -> String {
    let Some(dir) = server.parent() else {
        return String::new();
    };
    let Some(output) = run_short_probe(server, &["--version"], Some(dir)) else {
        return String::new();
    };
    let text = format!("{}\n{}", output.stderr, output.stdout);
    text.lines()
        .map(str::trim)
        .find(|l| l.to_ascii_lowercase().starts_with("version:"))
        .map(|l| l.trim_start_matches(|c: char| !c.is_ascii_digit()).to_string())
        .unwrap_or_default()
}

/// 解析并描述一个已有的 llama.cpp 安装；`with_version` 为 false 时跳过启动进程读取版本（供测试和轻量检查使用）。
pub fn describe_external_llama(input: &Path, with_version: bool) -> CoreResult<ExternalLlamaInfo> {
    let server = locate_llama_server(input)?;
    let bin_dir = server
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| CoreError::user("无法确定 llama-server.exe 所在目录。"))?;
    let (backend, detected_dlls) = detect_backend(&bin_dir);
    let version = if with_version {
        probe_version(&server)
    } else {
        String::new()
    };
    Ok(ExternalLlamaInfo {
        server_path: server.to_string_lossy().to_string(),
        bin_dir: bin_dir.to_string_lossy().to_string(),
        backend,
        version,
        detected_dlls,
    })
}

// ─── Basalt（jesdga95/basalt）探测与环境检查 ─────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasaltLayout {
    pub root_dir: PathBuf,
    pub exe_path: PathBuf,
    pub serve_dir: PathBuf,
    pub venv_python: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalBasaltInfo {
    pub root_dir: String,
    pub server_path: String,
    pub version: String,
    pub python_path: String,
    pub python_ready: bool,
    pub python_note: String,
    pub has_local_cuda13_dlls: bool,
}

fn find_basalt_in_root(root: &Path) -> Option<BasaltLayout> {
    if !root.is_dir() || no_links(root).is_err() {
        return None;
    }
    let serve_dir = root.join("serve");
    if !is_server_file(&serve_dir.join("server.py")) {
        return None;
    }
    let exe_candidates = [
        root.join("bin").join("basalt.exe"),
        root.join("basalt.exe"),
        root.join("build").join("bin").join("Release").join("basalt.exe"),
        root.join("build").join("bin").join("basalt.exe"),
        root.join("bin").join("Release").join("basalt.exe"),
    ];
    let exe_path = exe_candidates.into_iter().find(|p| is_server_file(p))?;
    let venv_python = find_venv_python(root, &[".venv", "venv"]);
    Some(BasaltLayout {
        root_dir: trim_trailing_sep(root),
        exe_path,
        serve_dir,
        venv_python,
    })
}

/// 定位用户已有的 Basalt 安装目录：支持传入 Basalt 根目录、`bin/`、`basalt.exe` 或 `basalt_config.json`。
pub fn locate_basalt_installation(input: &Path) -> CoreResult<BasaltLayout> {
    let full = normalize_absolute(input)
        .map_err(|_| CoreError::user("所选 Basalt 路径无效，请重新选择。"))?;
    no_links(&full)?;

    if full.is_file() {
        let lower_name = full
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if lower_name == "basalt.exe" {
            // 覆盖根目录、bin/、build/bin/、bin/Release/、build/bin/Release/ 等最多 4 级向上回溯。
            for ancestor in full.ancestors().skip(1).take(4) {
                if let Some(layout) = find_basalt_in_root(ancestor) {
                    return Ok(BasaltLayout {
                        exe_path: full,
                        ..layout
                    });
                }
            }
            return Err(CoreError::user(
                "找到了 basalt.exe，但同级或上级目录缺少 serve/server.py（Basalt 服务组件不完整）。",
            ));
        }
        if lower_name.ends_with(".json") {
            let parent = full
                .parent()
                .ok_or_else(|| CoreError::user("无法确定配置文件所在目录。"))?;
            if let Some(layout) = find_basalt_in_root(parent) {
                return Ok(layout);
            }
            if let Some(grand) = parent.parent()
                && let Some(layout) = find_basalt_in_root(grand)
            {
                return Ok(layout);
            }
        }
        return Err(CoreError::user(
            "请选择 Basalt 所在文件夹，或直接选择其中的 bin\\basalt.exe。",
        ));
    }

    if !full.is_dir() {
        return Err(CoreError::user("所选 Basalt 路径不存在。"));
    }

    if let Some(layout) = find_basalt_in_root(&full) {
        return Ok(layout);
    }
    // 仅对已知运行/构建子目录向上回溯，避免把 basalt\models、basalt\docs 等无关子目录误判为引擎目录。
    let dir_name = full
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let max_up = match dir_name.as_str() {
        "bin" | "serve" | "build" => 2,
        "release" => 3,
        _ => 0,
    };
    if max_up > 0 {
        for ancestor in full.ancestors().skip(1).take(max_up) {
            if let Some(layout) = find_basalt_in_root(ancestor) {
                return Ok(layout);
            }
        }
    }
    // 兜底向下搜索一层（兼容解压后多套一层 basalt-vX.Y.Z-windows-x64/ 的目录）
    if let Ok(entries) = std::fs::read_dir(&full) {
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && no_links(p).is_ok())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            if let Some(layout) = find_basalt_in_root(&sub) {
                return Ok(layout);
            }
        }
    }

    Err(CoreError::user(
        "在所选文件夹中没有找到有效的 Basalt 安装（需要 bin\\basalt.exe 与 serve\\server.py）。",
    ))
}

pub fn describe_external_basalt(
    input: &Path,
    python_override: &str,
    with_probe: bool,
) -> CoreResult<ExternalBasaltInfo> {
    let layout = locate_basalt_installation(input)?;
    let bin_dir = layout.exe_path.parent().unwrap_or(&layout.root_dir);
    let has_local_cuda13_dlls = bin_dir.join("cudart64_13.dll").is_file()
        || bin_dir.join("cublas64_13.dll").is_file();

    let resolved_py = resolve_python_executable(
        python_override,
        layout.venv_python.as_deref(),
    );

    let (python_path, python_ready, python_note) = match resolved_py {
        ResolvedPython::Found { path, source } => {
            let (ready, note) = if with_probe {
                let (r, n) = probe_python_env(&path, (3, 12), &["numpy", "jinja2"], source);
                store_python_probe(LocalEngineKind::Basalt, &path, r, &n);
                (r, n)
            } else if let Some(cached) = cached_python_probe(LocalEngineKind::Basalt, &path) {
                cached
            } else {
                (true, format!("已定位 Python（{source}）"))
            };
            (Some(path), ready, note)
        }
        ResolvedPython::InvalidOverride(reason) => (None, false, reason),
        ResolvedPython::Missing => (
            None,
            false,
            "未检测到 Python 3.12+（请在 Basalt 目录创建 .venv 并安装 requirements.txt，或在下方指定 python.exe）".to_string(),
        ),
    };

    let version = if with_probe {
        probe_generic_version(&layout.exe_path, bin_dir)
    } else {
        String::new()
    };

    Ok(ExternalBasaltInfo {
        root_dir: layout.root_dir.to_string_lossy().to_string(),
        server_path: layout.exe_path.to_string_lossy().to_string(),
        version,
        python_path: python_path
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        python_ready,
        python_note,
        has_local_cuda13_dlls,
    })
}

// ─── Strata（Niko1221/Strata）探测与环境检查 ─────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrataLayout {
    pub root_dir: PathBuf,
    pub server_script: PathBuf,
    /// true 表示通过 `strata.py serve --profile ...` 启动；false 表示通过 `server.py --config ...` 启动。
    pub uses_strata_cli: bool,
    pub engine_exe: Option<PathBuf>,
    pub venv_python: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalStrataInfo {
    pub root_dir: String,
    pub server_script: String,
    pub engine_exe: String,
    pub backend: RuntimeBackend,
    pub version: String,
    pub python_path: String,
    pub python_ready: bool,
    pub python_note: String,
}

fn find_strata_engine_exe(root: &Path) -> Option<PathBuf> {
    let direct_candidates = [
        root.join("engine").join("strata.exe"),
        root.join("bin").join("strata.exe"),
        root.join("strata.exe"),
        root.join("engine").join("build").join("Release").join("strata.exe"),
    ];
    for cand in direct_candidates {
        if is_server_file(&cand) {
            return Some(cand);
        }
    }
    // 兼容桌面端组件目录（如 %LOCALAPPDATA%\Strata\components\<ver>\strata.exe）
    let components = root.join("components");
    if components.is_dir() && no_links(&components).is_ok() {
        if let Ok(entries) = std::fs::read_dir(&components) {
            let mut subdirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir() && no_links(p).is_ok())
                .collect();
            subdirs.sort();
            subdirs.reverse();
            for sub in subdirs {
                for cand in [sub.join("strata.exe"), sub.join("engine").join("strata.exe")] {
                    if is_server_file(&cand) {
                        return Some(cand);
                    }
                }
            }
        }
    }
    None
}

fn find_strata_in_root(root: &Path) -> Option<StrataLayout> {
    if !root.is_dir() || no_links(root).is_err() {
        return None;
    }
    let script_candidates: [(PathBuf, bool); 4] = [
        (root.join("terminal").join("serve").join("server.py"), false),
        (root.join("serve").join("server.py"), false),
        (root.join("resources").join("terminal").join("serve").join("server.py"), false),
        (root.join("terminal").join("strata.py"), true),
    ];
    let (server_script, uses_strata_cli) = script_candidates
        .into_iter()
        .find(|(p, _)| is_server_file(p))?;

    let engine_exe = find_strata_engine_exe(root);
    let venv_python = find_venv_python(root, &["terminal/.venv", ".venv", "venv", "python"]);

    Some(StrataLayout {
        root_dir: trim_trailing_sep(root),
        server_script,
        uses_strata_cli,
        engine_exe,
        venv_python,
    })
}

/// 定位用户已有的 Strata 安装目录：支持 Strata 根目录、`engine\strata.exe`、`bin\strata.cmd`、`terminal\serve\server.py`。
pub fn locate_strata_installation(input: &Path) -> CoreResult<StrataLayout> {
    let full = normalize_absolute(input)
        .map_err(|_| CoreError::user("所选 Strata 路径无效，请重新选择。"))?;
    no_links(&full)?;

    if full.is_file() {
        // 允许从 strata.exe / strata.cmd / strata.py / server.py 向上最多 3 级找到 Strata 根目录
        let mut cursor = full.parent();
        for _ in 0..4 {
            let Some(dir) = cursor else {
                break;
            };
            if let Some(layout) = find_strata_in_root(dir) {
                return Ok(layout);
            }
            cursor = dir.parent();
        }
        return Err(CoreError::user(
            "所选文件附近未找到完整的 Strata 服务脚本（terminal\\serve\\server.py 或 serve\\server.py）。",
        ));
    }

    if !full.is_dir() {
        return Err(CoreError::user("所选 Strata 路径不存在。"));
    }

    if let Some(layout) = find_strata_in_root(&full) {
        return Ok(layout);
    }
    // 仅对已知引擎/服务子目录向上回溯，避免把 strata\models、strata\profiles、strata\docs 等误判为引擎目录。
    let dir_name = full
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let max_up = match dir_name.as_str() {
        "engine" | "terminal" | "bin" | "resources" => 1,
        "serve" => 2,
        "release" => 3,
        _ => 0,
    };
    if max_up > 0 {
        for ancestor in full.ancestors().skip(1).take(max_up) {
            if let Some(layout) = find_strata_in_root(ancestor) {
                return Ok(layout);
            }
        }
    }
    // 兜底向下搜索一层（兼容解压根目录或 %LOCALAPPDATA%\Strata\install）
    if let Ok(entries) = std::fs::read_dir(&full) {
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && no_links(p).is_ok())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            if let Some(layout) = find_strata_in_root(&sub) {
                return Ok(layout);
            }
        }
    }

    Err(CoreError::user(
        "在所选文件夹中没有找到有效的 Strata 安装（需要 terminal\\serve\\server.py 或 serve\\server.py）。",
    ))
}

pub fn describe_external_strata(
    input: &Path,
    python_override: &str,
    with_probe: bool,
) -> CoreResult<ExternalStrataInfo> {
    let layout = locate_strata_installation(input)?;
    let (backend, _) = layout
        .engine_exe
        .as_deref()
        .and_then(Path::parent)
        .map(detect_backend)
        .unwrap_or((RuntimeBackend::Vulkan, Vec::new()));

    let resolved_py = resolve_python_executable(
        python_override,
        layout.venv_python.as_deref(),
    );

    let (python_path, python_ready, python_note) = match resolved_py {
        ResolvedPython::Found { path, source } => {
            let (ready, note) = if with_probe {
                // 与 Strata 入口 strata.py 的 SERVER_PACKAGES 保持一致，使用可导入的模块名。
                let modules = ["jinja2", "yaml", "regex", "psutil", "requests", "numpy", "PIL"];
                let (r, n) = probe_python_env(&path, (3, 10), &modules, source);
                store_python_probe(LocalEngineKind::Strata, &path, r, &n);
                (r, n)
            } else if let Some(cached) = cached_python_probe(LocalEngineKind::Strata, &path) {
                cached
            } else {
                (false, format!("已定位 Python（{source}），启动时检查依赖"))
            };
            (Some(path), ready, note)
        }
        ResolvedPython::InvalidOverride(reason) => (None, false, reason),
        ResolvedPython::Missing => (
            None,
            false,
            "未检测到 Python 环境（请运行 Strata 的 START-HERE.bat 完成初始化，或在下方指定 python.exe）".to_string(),
        ),
    };

    let version = if with_probe {
        layout
            .engine_exe
            .as_deref()
            .map(|exe| probe_generic_version(exe, exe.parent().unwrap_or(&layout.root_dir)))
            .unwrap_or_default()
    } else {
        String::new()
    };

    Ok(ExternalStrataInfo {
        root_dir: layout.root_dir.to_string_lossy().to_string(),
        server_script: layout.server_script.to_string_lossy().to_string(),
        engine_exe: layout
            .engine_exe
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        backend,
        version,
        python_path: python_path
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        python_ready,
        python_note,
    })
}

/// 仅探测常见目录、PATH 与已知引擎同级目录，绝不做全盘扫描；找到即返回路径，找不到返回 None。
pub fn auto_detect_external_engine(kind: LocalEngineKind, hint_dirs: &[PathBuf]) -> Option<PathBuf> {
    let mut candidates = Vec::<PathBuf>::new();

    // 1. 优先检查已有其他引擎的同级目录（如 D:\Portable\LLM\llama.cpp 旁的 basalt / strata）
    for hint in hint_dirs {
        match kind {
            LocalEngineKind::LlamaCpp => {
                candidates.push(hint.join("llama.cpp"));
                candidates.push(hint.join("llama-cpp"));
            }
            LocalEngineKind::Basalt => {
                candidates.push(hint.join("basalt"));
                candidates.push(hint.join("Basalt"));
            }
            LocalEngineKind::Strata => {
                candidates.push(hint.join("strata"));
                candidates.push(hint.join("Strata"));
            }
        }
    }

    // 2. 常见用户目录与标准安装目录
    if let Ok(local_app) = std::env::var("LOCALAPPDATA")
        && !local_app.trim().is_empty()
    {
        let base = PathBuf::from(local_app.trim());
        match kind {
            LocalEngineKind::LlamaCpp => {
                candidates.push(base.join("llama.cpp"));
                candidates.push(base.join("Programs").join("llama.cpp"));
            }
            LocalEngineKind::Basalt => {
                candidates.push(base.join("Basalt"));
                candidates.push(base.join("Programs").join("Basalt"));
            }
            LocalEngineKind::Strata => {
                candidates.push(base.join("Strata"));
                candidates.push(base.join("Strata").join("install"));
                candidates.push(base.join("Programs").join("Strata"));
            }
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME"))
        && !home.trim().is_empty()
    {
        let base = PathBuf::from(home.trim());
        match kind {
            LocalEngineKind::LlamaCpp => candidates.push(base.join("llama.cpp")),
            LocalEngineKind::Basalt => candidates.push(base.join("basalt")),
            LocalEngineKind::Strata => {
                candidates.push(base.join("Strata"));
                candidates.push(base.join(".local").join("share").join("strata"));
            }
        }
    }

    // 3. PATH 环境变量中的可执行文件
    let exe_names: &[&str] = match kind {
        LocalEngineKind::LlamaCpp => &["llama-server.exe"],
        LocalEngineKind::Basalt => &["basalt.exe"],
        LocalEngineKind::Strata => &["strata.cmd", "strata.exe"],
    };
    for name in exe_names {
        if let Some(found) = find_on_path(name) {
            candidates.push(found);
        }
    }

    for cand in candidates {
        if !cand.exists() || no_links(&cand).is_err() {
            continue;
        }
        let matched = match kind {
            LocalEngineKind::LlamaCpp => locate_llama_server(&cand).ok(),
            LocalEngineKind::Basalt => locate_basalt_installation(&cand).ok().map(|l| l.exe_path),
            LocalEngineKind::Strata => locate_strata_installation(&cand).ok().map(|l| l.root_dir),
        };
        if let Some(path) = matched {
            return Some(path);
        }
    }
    None
}

fn find_venv_python(root: &Path, rel_dirs: &[&str]) -> Option<PathBuf> {
    for rel in rel_dirs {
        let base = root.join(rel);
        for cand in [
            base.join("Scripts").join("python.exe"),
            base.join("python.exe"),
            base.join("bin").join("python3"),
        ] {
            if is_server_file(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

enum ResolvedPython {
    Found { path: PathBuf, source: &'static str },
    Missing,
    InvalidOverride(String),
}

/// 判断用户配置过的自定义 Python 覆盖路径当前是否仍指向可用的 python.exe（供自动探测决定是否沿用）。
pub fn is_python_override_usable(override_raw: &str) -> bool {
    let trimmed = override_raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return false;
    }
    matches!(
        resolve_python_executable(trimmed, None),
        ResolvedPython::Found { .. }
    )
}

fn resolve_python_executable(
    override_raw: &str,
    venv_python: Option<&Path>,
) -> ResolvedPython {
    let trimmed = override_raw.trim().trim_matches('"');
    if !trimmed.is_empty() {
        let Ok(norm) = normalize_absolute(Path::new(trimmed)) else {
            return ResolvedPython::InvalidOverride(
                "指定的 Python 路径无效（请重新选择 python.exe，或留空以自动使用目录内 .venv）".to_string(),
            );
        };
        if no_links(&norm).is_err() {
            return ResolvedPython::InvalidOverride(
                "指定的 Python 路径包含符号链接或联接点，已拒绝使用".to_string(),
            );
        }
        if norm.is_dir() {
            for cand in [
                norm.join("Scripts").join("python.exe"),
                norm.join("python.exe"),
            ] {
                if is_server_file(&cand) {
                    return ResolvedPython::Found {
                        path: cand,
                        source: "手动指定",
                    };
                }
            }
            return ResolvedPython::InvalidOverride(
                "指定的 Python 目录中未找到 python.exe（可选择虚拟环境根目录或 python.exe，或留空自动使用 .venv）"
                    .to_string(),
            );
        }
        if !norm.is_file() {
            return ResolvedPython::InvalidOverride(
                "指定的 Python 可执行文件不存在（请重新选择 python.exe，或留空自动使用 .venv）"
                    .to_string(),
            );
        }
        return ResolvedPython::Found {
            path: norm,
            source: "手动指定",
        };
    }

    if let Some(venv) = venv_python
        && is_server_file(venv)
    {
        return ResolvedPython::Found {
            path: venv.to_path_buf(),
            source: "目录内 .venv",
        };
    }

    for name in ["python.exe", "python3.exe"] {
        if let Some(sys_py) = find_on_path(name) {
            return ResolvedPython::Found {
                path: sys_py,
                source: "系统 PATH",
            };
        }
    }

    ResolvedPython::Missing
}

fn find_on_path(file_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(file_name);
        if is_server_file(&cand) {
            // 跳过 Windows Store 占位别名（%LOCALAPPDATA%\Microsoft\WindowsApps\python.exe，体积通常为 0 字节）。
            if let Ok(meta) = std::fs::metadata(&cand)
                && meta.len() == 0
                && cand
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("windowsapps")
            {
                continue;
            }
            return Some(cand);
        }
    }
    None
}

fn probe_python_env(
    python_exe: &Path,
    min_ver: (u32, u32),
    required_modules: &[&str],
    source_label: &str,
) -> (bool, String) {
    let modules_py = required_modules
        .iter()
        .map(|m| format!("\"{m}\""))
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        "import importlib.util,sys;v=f'{{sys.version_info[0]}}.{{sys.version_info[1]}}';m=[x for x in [{modules_py}] if x and importlib.util.find_spec(x) is None];print(v+'|'+','.join(m))"
    );
    let Some(output) = run_short_probe(python_exe, &["-c", &script], python_exe.parent()) else {
        return (
            false,
            format!("无法执行 Python（{source_label}）：请检查路径或权限"),
        );
    };
    if !output.success {
        return (
            false,
            format!("Python（{source_label}）执行失败：请检查该环境是否完整"),
        );
    }
    let line = output
        .stdout
        .lines()
        .map(str::trim)
        .find(|l| l.contains('|'))
        .unwrap_or_default();
    let Some((ver_str, missing_str)) = line.split_once('|') else {
        return (
            false,
            format!("未能识别 Python 环境版本（{source_label}）"),
        );
    };

    let mut parts = ver_str.split('.');
    let major = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    if (major, minor) < min_ver {
        return (
            false,
            format!(
                "检测到 Python {ver_str}（{source_label}），需要 Python {}.{} 及以上",
                min_ver.0, min_ver.1
            ),
        );
    }

    let missing: Vec<&str> = missing_str
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if !missing.is_empty() {
        return (
            false,
            format!(
                "Python {ver_str}（{source_label}）缺少依赖：{}（请先在该环境中安装 requirements.txt）",
                missing.join(", ")
            ),
        );
    }

    (true, format!("Python {ver_str}（{source_label}，依赖完整）"))
}

fn probe_generic_version(exe: &Path, work_dir: &Path) -> String {
    let Some(output) = run_short_probe(exe, &["--version"], Some(work_dir)) else {
        return String::new();
    };
    // 必须校验退出码为 0，避免把缺少 DLL / 不支持参数时的崩溃或报错文本当成版本号展示。
    if !output.success {
        return String::new();
    }
    let first = output
        .stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .or_else(|| {
            output
                .stderr
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
        })
        .unwrap_or_default();
    if first.chars().count() > 80 {
        let s: String = first.chars().take(80).collect();
        format!("{s}…")
    } else {
        first.to_string()
    }
}

struct ProbeOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

#[cfg(windows)]
fn is_app_exec_link(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FindClose, FindFirstFileW, GetFileAttributesW,
        INVALID_FILE_ATTRIBUTES, WIN32_FIND_DATAW,
    };

    // Microsoft Store 应用执行别名（%LOCALAPPDATA%\Microsoft\WindowsApps\*.exe）的重解析标签。
    const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000_001B;

    let cleaned = trim_trailing_sep(path);
    let raw = cleaned.to_string_lossy();
    if raw.len() <= 3 && raw.ends_with('\\') {
        return false;
    }

    let wide: Vec<u16> = cleaned
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
        return false;
    }

    let mut find_data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut find_data) };
    if handle == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return false;
    }
    unsafe {
        FindClose(handle);
    }
    find_data.dwReserved0 == IO_REPARSE_TAG_APPEXECLINK
}

/// 在 Windows 上调用 CreateProcess 前预检目标文件是否为当前架构可执行的 PE32/PE32+ 可执行镜像。
/// 64 位 Windows 对非合法 PE（如 0 字节、纯文本、截断文件或 16 位 NE/DOS 镜像）的 .exe 调用
/// CreateProcess 时，会回退到 16 位兼容路径并弹出阻塞式对话框“不支持的 16 位应用程序”。
#[cfg(windows)]
pub(crate) fn validate_windows_executable(exe: &Path) -> Result<(), &'static str> {
    use std::io::{Seek, SeekFrom};

    // 显式指定的 .bat / .cmd 包装脚本由命令解释器执行，不按二进制 PE 头校验。
    if exe
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"))
    {
        return if exe.is_file() {
            Ok(())
        } else {
            Err("可执行脚本不存在")
        };
    }

    // Store 应用执行别名由内核重解析加载，直接 File::open 会报 ERROR_CANT_ACCESS_FILE，此处放行。
    if is_app_exec_link(exe) {
        return Ok(());
    }

    let mut file = std::fs::File::open(exe).map_err(|_| "无法读取可执行文件")?;
    let file_len = file
        .metadata()
        .map(|m| m.len())
        .map_err(|_| "无法读取可执行文件信息")?;
    // IMAGE_DOS_HEADER 固定 64 字节，其中 e_lfanew 位于偏移 0x3C..0x40。
    if file_len < 64 {
        return Err("不是有效的 Windows 可执行文件（PE 头不完整）");
    }

    let mut dos = [0u8; 64];
    file.read_exact(&mut dos)
        .map_err(|_| "无法读取可执行文件头")?;
    if &dos[0..2] != b"MZ" {
        return Err("不是有效的 Windows 可执行文件");
    }

    let e_lfanew = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]) as u64;
    // NT 头最少包含：4 字节 "PE\0\0" + 20 字节 IMAGE_FILE_HEADER + 2 字节 OptionalHeader.Magic。
    if e_lfanew < 4 || e_lfanew.checked_add(26).is_none_or(|end| end > file_len) {
        return Err("不是有效的 Windows 可执行文件（缺少 PE 头）");
    }

    file.seek(SeekFrom::Start(e_lfanew))
        .map_err(|_| "无法定位可执行文件 PE 头")?;
    let mut nt = [0u8; 26];
    file.read_exact(&mut nt)
        .map_err(|_| "无法读取可执行文件 PE 头")?;
    if &nt[0..4] != b"PE\0\0" {
        return Err("不是有效的 Windows PE 可执行文件（可能是 16 位或已损坏文件）");
    }

    let machine = u16::from_le_bytes([nt[4], nt[5]]);
    let size_of_optional_header = u16::from_le_bytes([nt[20], nt[21]]) as u64;
    let characteristics = u16::from_le_bytes([nt[22], nt[23]]);
    let optional_magic = u16::from_le_bytes([nt[24], nt[25]]);

    // COFF 特征位：必须具备 EXECUTABLE_IMAGE（0x0002）且不得为 DLL（0x2000）。
    const IMAGE_FILE_EXECUTABLE_IMAGE: u16 = 0x0002;
    const IMAGE_FILE_DLL: u16 = 0x2000;
    if (characteristics & IMAGE_FILE_EXECUTABLE_IMAGE) == 0
        || (characteristics & IMAGE_FILE_DLL) != 0
    {
        return Err("目标文件不是可执行程序（可能是 DLL 或损坏镜像）");
    }

    if size_of_optional_header < 2
        || e_lfanew
            .checked_add(24)
            .and_then(|v| v.checked_add(size_of_optional_header))
            .is_none_or(|end| end > file_len)
    {
        return Err("可执行文件 PE 可选头不完整");
    }

    // 仅允许当前 Windows 架构可原生/兼容运行的 PE32（0x010B）/ PE32+（0x020B）组合。
    const IMAGE_FILE_MACHINE_I386: u16 = 0x014C;
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
    #[cfg(target_arch = "aarch64")]
    const IMAGE_FILE_MACHINE_ARM64: u16 = 0xAA64;
    const PE32_MAGIC: u16 = 0x010B;
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    const PE32_PLUS_MAGIC: u16 = 0x020B;

    let arch_and_magic_ok = match (machine, optional_magic) {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "x86"))]
        (IMAGE_FILE_MACHINE_I386, PE32_MAGIC) => true,
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        (IMAGE_FILE_MACHINE_AMD64, PE32_PLUS_MAGIC) => true,
        #[cfg(target_arch = "aarch64")]
        (IMAGE_FILE_MACHINE_ARM64, PE32_PLUS_MAGIC) => true,
        _ => false,
    };
    if !arch_and_magic_ok {
        return Err("可执行文件架构与当前 Windows 系统不兼容");
    }

    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn validate_windows_executable(exe: &Path) -> Result<(), &'static str> {
    if exe.is_file() {
        Ok(())
    } else {
        Err("可执行文件不存在")
    }
}

/// 在屏蔽 Windows 关键错误/缺失 DLL/崩溃弹窗的保护下启动子进程，避免异常二进制导致系统弹窗挂起。
#[cfg(windows)]
pub(crate) fn spawn_without_error_dialogs(
    cmd: &mut Command,
) -> std::io::Result<std::process::Child> {
    use std::sync::Once;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX, SetErrorMode,
        SetThreadErrorMode,
    };

    const SUPPRESS_FLAGS: u32 =
        SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX;

    // 子进程默认继承父进程的进程级错误模式：仅单调补充一次，无多线程竞态，
    // 确保外部探测或推理进程缺少依赖 DLL（如 cudart64_13.dll）时直接返回错误码而不弹出系统对话框。
    static PROCESS_ERROR_MODE_INIT: Once = Once::new();
    PROCESS_ERROR_MODE_INIT.call_once(|| unsafe {
        let prev = SetErrorMode(SUPPRESS_FLAGS);
        let desired = prev | SUPPRESS_FLAGS;
        if desired != SUPPRESS_FLAGS {
            SetErrorMode(desired);
        }
    });

    // 同步为当前线程叠加线程级错误模式，在 spawn 返回后恢复，避免影响外部调用方的线程配置。
    struct ThreadErrorModeGuard {
        previous: u32,
        active: bool,
    }
    impl Drop for ThreadErrorModeGuard {
        fn drop(&mut self) {
            if self.active {
                unsafe {
                    let _ = SetThreadErrorMode(self.previous, std::ptr::null_mut());
                }
            }
        }
    }

    let mut prev_thread_mode: u32 = 0;
    let active = unsafe { SetThreadErrorMode(SUPPRESS_FLAGS, &mut prev_thread_mode) != 0 };
    let _guard = ThreadErrorModeGuard {
        previous: prev_thread_mode,
        active,
    };

    cmd.spawn()
}

#[cfg(not(windows))]
pub(crate) fn spawn_without_error_dialogs(
    cmd: &mut Command,
) -> std::io::Result<std::process::Child> {
    cmd.spawn()
}

fn run_short_probe(exe: &Path, args: &[&str], work_dir: Option<&Path>) -> Option<ProbeOutput> {
    if validate_windows_executable(exe).is_err() {
        return None;
    }
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = work_dir {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = spawn_without_error_dialogs(&mut cmd).ok()?;
    let stderr_handle = child.stderr.take().map(|err| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.take(MAX_PROBE_PIPE_BYTES).read_to_end(&mut buf);
            buf
        })
    });
    let stdout_handle = child.stdout.take().map(|out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(MAX_PROBE_PIPE_BYTES).read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + VERSION_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let err_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let status = status?;
    Some(ProbeOutput {
        success: status.success(),
        stdout: String::from_utf8_lossy(&out_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&err_bytes).into_owned(),
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    fn make_minimal_pe(machine: u16, characteristics: u16, optional_magic: u16) -> Vec<u8> {
        let mut buf = vec![0u8; 0x100];
        buf[0..2].copy_from_slice(b"MZ");
        buf[60..64].copy_from_slice(&0x40u32.to_le_bytes());
        buf[0x40..0x44].copy_from_slice(b"PE\0\0");
        buf[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
        // SizeOfOptionalHeader = 0x20（落在文件范围内）
        buf[0x54..0x56].copy_from_slice(&0x20u16.to_le_bytes());
        buf[0x56..0x58].copy_from_slice(&characteristics.to_le_bytes());
        buf[0x58..0x5A].copy_from_slice(&optional_magic.to_le_bytes());
        buf
    }

    #[test]
    fn windows_pe_precheck_rejects_broken_or_16bit_images_and_accepts_valid_pe() {
        let dir = std::env::temp_dir().join(format!(
            "renpy-core-pe-precheck-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();

        // 1. 当前测试进程自身必然是合法的本机 PE 可执行文件
        let self_exe = std::env::current_exe().unwrap();
        assert!(validate_windows_executable(&self_exe).is_ok());

        // 2. 纯文本假 exe / 截断 MZ / 0 字节文件必须被拒绝（不进入 CreateProcess 触发 16 位弹窗）
        let text_exe = dir.join("text.exe");
        fs::write(&text_exe, b"not-a-valid-pe-binary").unwrap();
        assert!(validate_windows_executable(&text_exe).is_err());
        assert!(probe_version(&text_exe).is_empty());

        let tiny_mz = dir.join("tiny_mz.exe");
        fs::write(&tiny_mz, b"MZ").unwrap();
        assert!(validate_windows_executable(&tiny_mz).is_err());

        let empty_exe = dir.join("empty.exe");
        fs::write(&empty_exe, b"").unwrap();
        assert!(validate_windows_executable(&empty_exe).is_err());

        // 3. 16 位 NE 签名（MZ + "NE\0\0"）必须被拒绝
        let mut ne_bytes = vec![0u8; 0x80];
        ne_bytes[0..2].copy_from_slice(b"MZ");
        ne_bytes[60..64].copy_from_slice(&0x40u32.to_le_bytes());
        ne_bytes[0x40..0x44].copy_from_slice(b"NE\0\0");
        let ne_exe = dir.join("legacy16.exe");
        fs::write(&ne_exe, &ne_bytes).unwrap();
        assert!(validate_windows_executable(&ne_exe).is_err());

        // 4. 带 IMAGE_FILE_DLL 标志的 PE 镜像必须被拒绝
        let dll_as_exe = dir.join("fake_dll.exe");
        fs::write(&dll_as_exe, make_minimal_pe(0x8664, 0x2002, 0x020B)).unwrap();
        assert!(validate_windows_executable(&dll_as_exe).is_err());

        // 5. 合法 PE32（x86）与 PE32+（x64）头可通过预检
        let pe32 = dir.join("valid32.exe");
        fs::write(&pe32, make_minimal_pe(0x014C, 0x0002, 0x010B)).unwrap();
        assert!(validate_windows_executable(&pe32).is_ok());

        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            let pe64 = dir.join("valid64.exe");
            fs::write(&pe64, make_minimal_pe(0x8664, 0x0002, 0x020B)).unwrap();
            assert!(validate_windows_executable(&pe64).is_ok());
        }

        // 6. 与当前架构不兼容的镜像（如 x64 上放 ARM64）应被拒绝
        #[cfg(target_arch = "x86_64")]
        {
            let arm64 = dir.join("arm64.exe");
            fs::write(&arm64, make_minimal_pe(0xAA64, 0x0002, 0x020B)).unwrap();
            assert!(validate_windows_executable(&arm64).is_err());
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
