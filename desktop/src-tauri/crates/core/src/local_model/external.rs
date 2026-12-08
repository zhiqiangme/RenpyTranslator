//! 接入用户已有的 llama.cpp 安装目录（便携版、自行编译版均可），无需由软件下载引擎。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::fs_guard::{no_links, normalize_absolute};
use crate::{CoreError, CoreResult};

use super::RuntimeBackend;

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

/// 从同目录的 ggml 后端 DLL 推断加速后端：CUDA > Vulkan > CPU。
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
            if lower == "ggml-cuda.dll" {
                has_cuda = true;
                dlls.push(name);
            } else if lower == "ggml-vulkan.dll" {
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
    let mut cmd = Command::new(server);
    cmd.arg("--version")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let Ok(mut child) = cmd.spawn() else {
        return String::new();
    };

    let deadline = Instant::now() + VERSION_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return String::new();
            }
        }
    }

    let mut text = String::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut text);
    }
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut text);
    }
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
