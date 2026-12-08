use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::{CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use zip::ZipArchive;

use crate::config::manager_version;
use crate::fs_guard::{atomic_write, is_inside, no_links, normalize_absolute};
use crate::{CoreError, CoreResult};

use super::catalog::LocalModelPreset;
use super::{
    DownloadSource, LocalModelSettings, RuntimeBackend, disk_free_bytes, preset_model_path,
    validate_gguf_file,
};

const LLAMA_CPP_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/ggml-org/llama.cpp/releases/latest";
const MIN_FREE_SPACE_BUFFER_BYTES: u64 = 512 * 1024 * 1024;
const PROGRESS_EMIT_INTERVAL_MS: u64 = 180;
/// 下载响应单块读取超时（防止断流后无限挂起且无法触发取消）。
const DOWNLOAD_READ_TIMEOUT_SECS: u64 = 30;
/// 运行时压缩包总解压字节上限（2 GiB），防范恶意 Zip 炸弹。
const MAX_RUNTIME_EXTRACT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_RUNTIME_EXTRACT_FILES: usize = 2048;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeStatus {
    pub installed: bool,
    pub backend: RuntimeBackend,
    pub server_path: String,
    pub version: String,
    pub is_custom_path: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalDownloadProgress {
    /// runtime / model
    pub kind: String,
    pub target_id: String,
    /// fetching / downloading / verifying / extracting / done
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed_bps: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RuntimeMeta {
    tag: String,
    backend: RuntimeBackend,
    server_exe: String,
}

/// 检查当前后端（或用户指定的自定义路径）下的 llama-server.exe 是否就绪。
pub fn inspect_runtime(settings: &LocalModelSettings) -> RuntimeStatus {
    if !settings.custom_server_path.trim().is_empty() {
        let custom = PathBuf::from(settings.custom_server_path.trim());
        let ok = custom.is_file() && no_links(&custom).is_ok();
        return RuntimeStatus {
            installed: ok,
            backend: settings.backend,
            server_path: settings.custom_server_path.clone(),
            version: if ok {
                if settings.custom_server_version.trim().is_empty() {
                    "已有 llama.cpp".to_string()
                } else {
                    settings.custom_server_version.trim().to_string()
                }
            } else {
                String::new()
            },
            is_custom_path: true,
        };
    }

    let backend_dir = settings.runtime_root().join(settings.backend.as_str());
    let meta_path = backend_dir.join("runtime.json");
    if meta_path.is_file()
        && no_links(&meta_path).is_ok()
        && let Ok(text) = fs::read_to_string(&meta_path)
        && let Ok(meta) = serde_json::from_str::<RuntimeMeta>(&text)
    {
        let exe = backend_dir.join(&meta.server_exe);
        if exe.is_file() && no_links(&exe).is_ok() {
            return RuntimeStatus {
                installed: true,
                backend: settings.backend,
                server_path: exe.to_string_lossy().to_string(),
                version: meta.tag,
                is_custom_path: false,
            };
        }
    }

    let direct_exe = find_llama_server_exe(&backend_dir);
    if let Some(exe) = direct_exe {
        return RuntimeStatus {
            installed: true,
            backend: settings.backend,
            server_path: exe.to_string_lossy().to_string(),
            version: "已安装".to_string(),
            is_custom_path: false,
        };
    }

    RuntimeStatus {
        installed: false,
        backend: settings.backend,
        server_path: String::new(),
        version: String::new(),
        is_custom_path: false,
    }
}

fn find_llama_server_exe(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() || no_links(dir).is_err() {
        return None;
    }
    let direct = dir.join("llama-server.exe");
    if direct.is_file() && no_links(&direct).is_ok() {
        return Some(direct);
    }
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() && no_links(&path).is_ok() {
            let nested = path.join("llama-server.exe");
            if nested.is_file() && no_links(&nested).is_ok() {
                return Some(nested);
            }
        }
    }
    None
}

/// 从 ggml-org/llama.cpp GitHub Releases 下载并安全解压对应后端的 Windows x64 推理引擎。
pub async fn download_runtime<F>(
    runtime_root: &Path,
    backend: RuntimeBackend,
    cancel_rx: watch::Receiver<bool>,
    mut on_progress: F,
) -> CoreResult<RuntimeStatus>
where
    F: FnMut(LocalDownloadProgress) + Send,
{
    check_cancelled(&cancel_rx)?;
    on_progress(LocalDownloadProgress {
        kind: "runtime".into(),
        target_id: backend.as_str().into(),
        stage: "fetching".into(),
        downloaded: 0,
        total: None,
        speed_bps: 0,
        message: format!("正在获取 llama.cpp 最新 {} 引擎版本…", backend.display_name()),
    });

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(DOWNLOAD_READ_TIMEOUT_SECS))
        .user_agent(format!("RenpyTranslator/{}", manager_version()))
        .build()?;

    let resp = run_cancellable(&cancel_rx, client.get(LLAMA_CPP_LATEST_RELEASE_API).send())
        .await??;
    let status = resp.status();
    if matches!(
        status,
        reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::TOO_MANY_REQUESTS
    ) {
        return Err(CoreError::user(
            "GitHub 接口访问次数受限，请稍后重试，或手动下载 llama-server.exe 后指定路径。",
        ));
    }
    let resp = resp.error_for_status()?;
    let release: Value = run_cancellable(&cancel_rx, resp.json()).await??;
    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("latest")
        .to_string();
    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::user("无法解析 llama.cpp 发行附件列表。"))?;

    let (main_asset_name, main_url, extra_cuda_asset) = select_llama_assets(assets, backend)?;

    let backend_dir = runtime_root.join(backend.as_str());
    no_links(&backend_dir)?;
    fs::create_dir_all(&backend_dir)?;
    no_links(&backend_dir)?;

    if let Some(free) = disk_free_bytes(&backend_dir)
        && free < 600 * 1024 * 1024
    {
        return Err(CoreError::user(
            "运行引擎所在磁盘剩余空间不足（建议至少保留 600 MB）。",
        ));
    }

    let zip_path = backend_dir.join(format!("{main_asset_name}.part"));
    stream_file_resumable(
        &client,
        &main_url,
        &zip_path,
        "runtime",
        backend.as_str(),
        &format!("正在下载引擎（{tag} · {main_asset_name}）"),
        &cancel_rx,
        &mut on_progress,
    )
    .await?;

    let mut extra_zip_path: Option<PathBuf> = None;
    if let Some((cudart_name, cudart_url)) = extra_cuda_asset {
        let p = backend_dir.join(format!("{cudart_name}.part"));
        stream_file_resumable(
            &client,
            &cudart_url,
            &p,
            "runtime",
            backend.as_str(),
            &format!("正在下载 CUDA 运行库（{cudart_name}）"),
            &cancel_rx,
            &mut on_progress,
        )
        .await?;
        extra_zip_path = Some(p);
    }

    check_cancelled(&cancel_rx)?;
    on_progress(LocalDownloadProgress {
        kind: "runtime".into(),
        target_id: backend.as_str().into(),
        stage: "extracting".into(),
        downloaded: 0,
        total: None,
        speed_bps: 0,
        message: "正在解压推理引擎文件…".into(),
    });

    // 在阻塞线程池完成安全解压、合入 cudart DLL 与替换旧引擎，避免阻塞 Tokio worker，
    // 且只有在临时目录完整校验通过后才清理旧文件并删除 .part 压缩包。
    let install_backend_dir = backend_dir.clone();
    let install_zip_path = zip_path.clone();
    let install_extra_zip = extra_zip_path.clone();
    let install_tag = tag.clone();
    let final_exe = tokio::task::spawn_blocking(move || {
        install_extracted_runtime(
            &install_backend_dir,
            &install_zip_path,
            install_extra_zip.as_deref(),
            backend,
            &install_tag,
        )
    })
    .await
    .map_err(|e| CoreError::Other(format!("解压任务异常中止：{e}")))??;

    on_progress(LocalDownloadProgress {
        kind: "runtime".into(),
        target_id: backend.as_str().into(),
        stage: "done".into(),
        downloaded: 1,
        total: Some(1),
        speed_bps: 0,
        message: format!("引擎下载并就绪（{tag}）。"),
    });

    Ok(RuntimeStatus {
        installed: true,
        backend,
        server_path: final_exe.to_string_lossy().to_string(),
        version: tag,
        is_custom_path: false,
    })
}

fn select_llama_assets(
    assets: &[Value],
    backend: RuntimeBackend,
) -> CoreResult<(String, String, Option<(String, String)>)> {
    let items: Vec<(String, String)> = assets
        .iter()
        .filter_map(|a| {
            let name = a.get("name").and_then(Value::as_str)?.to_string();
            let url = a
                .get("browser_download_url")
                .and_then(Value::as_str)?
                .to_string();
            Some((name, url))
        })
        .collect();

    match backend {
        RuntimeBackend::Vulkan => {
            let found = items
                .into_iter()
                .find(|(n, _)| {
                    let l = n.to_ascii_lowercase();
                    l.ends_with("-bin-win-vulkan-x64.zip") && l.starts_with("llama-")
                })
                .ok_or_else(|| {
                    CoreError::user("最新 llama.cpp 发布中未找到 Windows Vulkan x64 压缩包。")
                })?;
            Ok((found.0, found.1, None))
        }
        RuntimeBackend::Cpu => {
            let found = items
                .into_iter()
                .find(|(n, _)| {
                    let l = n.to_ascii_lowercase();
                    l.ends_with("-bin-win-cpu-x64.zip") && l.starts_with("llama-")
                })
                .ok_or_else(|| {
                    CoreError::user("最新 llama.cpp 发布中未找到 Windows CPU x64 压缩包。")
                })?;
            Ok((found.0, found.1, None))
        }
        RuntimeBackend::Cuda => {
            // 优先选 CUDA 12.x（兼容性最好），若无则任选最新 CUDA x64 包，并匹配对应 cudart 运行库。
            let mut cuda_bins: Vec<(String, String)> = items
                .iter()
                .filter(|(n, _)| {
                    let l = n.to_ascii_lowercase();
                    l.starts_with("llama-")
                        && l.contains("-bin-win-cuda-")
                        && l.ends_with("-x64.zip")
                })
                .cloned()
                .collect();
            cuda_bins.sort_by(|a, b| {
                let a_12 = a.0.contains("cuda-12");
                let b_12 = b.0.contains("cuda-12");
                b_12.cmp(&a_12).then_with(|| b.0.cmp(&a.0))
            });
            let main = cuda_bins.into_iter().next().ok_or_else(|| {
                CoreError::user("最新 llama.cpp 发布中未找到 Windows CUDA x64 压缩包。")
            })?;

            // 提取 cuda 版本片段（如 cuda-12.4）以匹配对应的 cudart-llama-*.zip
            let cuda_tag = main
                .0
                .find("cuda-")
                .and_then(|start| {
                    let rest = &main.0[start..];
                    rest.find("-x64.zip").map(|end| rest[..end].to_ascii_lowercase())
                })
                .unwrap_or_default();
            let cudart = items.into_iter().find(|(n, _)| {
                let l = n.to_ascii_lowercase();
                l.starts_with("cudart-llama-")
                    && l.ends_with("-x64.zip")
                    && (cuda_tag.is_empty() || l.contains(&cuda_tag))
            });
            Ok((main.0, main.1, cudart))
        }
    }
}

/// 下载预设 GGUF 模型（支持断点续传、磁盘空间检查、镜像切换、取消、GGUF 魔数与可选 SHA-256 校验）。
pub async fn download_model_file<F>(
    models_dir: &Path,
    preset: &LocalModelPreset,
    source: DownloadSource,
    cancel_rx: watch::Receiver<bool>,
    mut on_progress: F,
) -> CoreResult<PathBuf>
where
    F: FnMut(LocalDownloadProgress) + Send,
{
    check_cancelled(&cancel_rx)?;
    no_links(models_dir)?;
    fs::create_dir_all(models_dir)?;
    no_links(models_dir)?;

    let final_path = preset_model_path(models_dir, &preset.filename);
    let part_path = models_dir.join(format!("{}.part", preset.filename));
    no_links(&final_path)?;
    no_links(&part_path)?;

    if final_path.is_file() && validate_gguf_file(&final_path).is_ok() {
        return Ok(final_path);
    }

    let existing_part = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    let remaining_est = preset.size_bytes.saturating_sub(existing_part);
    if let Some(free) = disk_free_bytes(models_dir)
        && free < remaining_est.saturating_add(MIN_FREE_SPACE_BUFFER_BYTES)
    {
        return Err(CoreError::user(format!(
            "目标目录剩余磁盘空间不足（需要约 {:.1} GB，当前仅剩 {:.1} GB），请更换模型存放目录。",
            (remaining_est + MIN_FREE_SPACE_BUFFER_BYTES) as f64 / (1024.0 * 1024.0 * 1024.0),
            free as f64 / (1024.0 * 1024.0 * 1024.0)
        )));
    }

    // 在建立连接前即刻发射初始进度，确保长达 20 秒的握手期前端就能展示进度与取消按钮。
    on_progress(LocalDownloadProgress {
        kind: "model".into(),
        target_id: preset.id.clone(),
        stage: "fetching".into(),
        downloaded: existing_part,
        total: Some(preset.size_bytes),
        speed_bps: 0,
        message: format!("正在连接下载源（{}）…", preset.name),
    });

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(DOWNLOAD_READ_TIMEOUT_SECS))
        .user_agent(format!("RenpyTranslator/{}", manager_version()))
        .build()?;

    let url = preset.download_url(source);
    stream_file_resumable(
        &client,
        &url,
        &part_path,
        "model",
        &preset.id,
        &format!("正在下载 {}", preset.name),
        &cancel_rx,
        &mut on_progress,
    )
    .await?;

    check_cancelled(&cancel_rx)?;
    let actual_size = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(preset.size_bytes);
    on_progress(LocalDownloadProgress {
        kind: "model".into(),
        target_id: preset.id.clone(),
        stage: "verifying".into(),
        downloaded: actual_size,
        total: Some(actual_size),
        speed_bps: 0,
        message: "正在校验 GGUF 模型完整性…".into(),
    });

    let verify_part = part_path.clone();
    let expected_sha = preset.sha256.trim().to_string();
    tokio::task::spawn_blocking(move || -> CoreResult<()> {
        validate_gguf_file(&verify_part)?;
        if !expected_sha.is_empty() {
            let actual = sha256_file(&verify_part)?;
            if !actual.eq_ignore_ascii_case(&expected_sha) {
                let _ = fs::remove_file(&verify_part);
                return Err(CoreError::user("模型文件 SHA-256 校验未通过，已清理损坏文件。"));
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| CoreError::Other(format!("校验任务异常中止：{e}")))??;

    no_links(&final_path)?;
    fs::rename(&part_path, &final_path).or_else(|_| {
        fs::copy(&part_path, &final_path)?;
        fs::remove_file(&part_path)
    })?;
    let _ = fs::remove_file(part_meta_path(&part_path));

    on_progress(LocalDownloadProgress {
        kind: "model".into(),
        target_id: preset.id.clone(),
        stage: "done".into(),
        downloaded: actual_size,
        total: Some(actual_size),
        speed_bps: 0,
        message: format!("{} 下载完成。", preset.name),
    });

    Ok(final_path)
}

#[allow(clippy::too_many_arguments)]
async fn stream_file_resumable<F>(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    kind: &str,
    target_id: &str,
    label: &str,
    cancel_rx: &watch::Receiver<bool>,
    on_progress: &mut F,
) -> CoreResult<()>
where
    F: FnMut(LocalDownloadProgress),
{
    no_links(part_path)?;
    let meta_path = part_meta_path(part_path);

    // 最多允许在 416/Content-Range 异常时重置 .part 重试一次，杜绝无限递归。
    for attempt in 0..2 {
        check_cancelled(cancel_rx)?;
        let existing_len = fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
        let saved_validator = if existing_len > 0 {
            read_part_validator(&meta_path)
        } else {
            None
        };

        let mut req = client.get(url);
        if existing_len > 0 {
            req = req.header(RANGE, format!("bytes={existing_len}-"));
            if let Some(ref validator) = saved_validator {
                req = req.header(IF_RANGE, validator.as_str());
            }
        }

        let resp = run_cancellable(cancel_rx, req.send()).await??;
        let status = resp.status();

        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && existing_len > 0 {
            // 若 Content-Range 表明本地 .part 已与远端总字节一致，说明上次已完成下载，直接复用。
            let total_from_416 = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_unsatisfied_total);
            if total_from_416 == Some(existing_len) {
                return Ok(());
            }
            if attempt == 0 {
                fs::remove_file(part_path).map_err(|e| {
                    CoreError::user(format!("清理过期临时文件失败（可能被其他程序占用）：{e}"))
                })?;
                let _ = fs::remove_file(&meta_path);
                continue;
            }
            return Err(CoreError::user("断点续传位置与远端文件不一致，请重试下载。"));
        }

        if !status.is_success() {
            return Err(CoreError::user(format!(
                "下载失败（HTTP {}），可切换下载源后重试。",
                status.as_u16()
            )));
        }

        let resuming = status == reqwest::StatusCode::PARTIAL_CONTENT && existing_len > 0;
        let total = if resuming {
            let parsed_range = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range);
            match parsed_range {
                Some((start, _end, total_len)) if start == existing_len => total_len,
                _ => {
                    if attempt == 0 {
                        fs::remove_file(part_path).map_err(|e| {
                            CoreError::user(format!("清理异常临时文件失败：{e}"))
                        })?;
                        let _ = fs::remove_file(&meta_path);
                        continue;
                    }
                    return Err(CoreError::user(
                        "服务端返回的断点续传范围（Content-Range）异常，已中止下载。",
                    ));
                }
            }
        } else {
            resp.content_length()
        };

        let validator = resp
            .headers()
            .get(ETAG)
            .or_else(|| resp.headers().get(LAST_MODIFIED))
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        if let Some(ref v) = validator {
            let _ = write_part_validator(&meta_path, v);
        } else if !resuming {
            let _ = fs::remove_file(&meta_path);
        }

        no_links(part_path)?;
        let mut file = if resuming {
            OpenOptions::new().append(true).open(part_path)?
        } else {
            File::create(part_path)?
        };
        let mut downloaded = if resuming { existing_len } else { 0 };
        let started_downloaded = downloaded;
        let started_at = Instant::now();
        let mut last_emit = Instant::now() - Duration::from_millis(PROGRESS_EMIT_INTERVAL_MS);

        let mut stream = resp.bytes_stream();
        loop {
            let next_item = run_cancellable(cancel_rx, stream.next()).await?;
            let Some(chunk_res) = next_item else {
                break;
            };
            check_cancelled(cancel_rx)?;
            let chunk = chunk_res?;
            file.write_all(&chunk)?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);

            if last_emit.elapsed() >= Duration::from_millis(PROGRESS_EMIT_INTERVAL_MS) {
                let elapsed = started_at.elapsed().as_secs_f64().max(0.05);
                let speed_bps = ((downloaded.saturating_sub(started_downloaded)) as f64 / elapsed) as u64;
                on_progress(LocalDownloadProgress {
                    kind: kind.to_string(),
                    target_id: target_id.to_string(),
                    stage: "downloading".to_string(),
                    downloaded,
                    total,
                    speed_bps,
                    message: label.to_string(),
                });
                last_emit = Instant::now();
            }
        }
        file.flush()?;

        if let Some(expected_total) = total
            && downloaded != expected_total
        {
            return Err(CoreError::user(format!(
                "下载中断（已收到 {downloaded} / {expected_total} 字节），已保留进度，可点击继续下载。"
            )));
        }
        return Ok(());
    }

    Err(CoreError::user("下载重试次数已达上限，请稍后重试。"))
}

fn part_meta_path(part_path: &Path) -> PathBuf {
    let mut name = part_path.as_os_str().to_os_string();
    name.push(".meta");
    PathBuf::from(name)
}

fn read_part_validator(meta_path: &Path) -> Option<String> {
    if !meta_path.is_file() || no_links(meta_path).is_err() {
        return None;
    }
    fs::read_to_string(meta_path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.len() <= 512)
}

fn write_part_validator(meta_path: &Path, validator: &str) -> CoreResult<()> {
    no_links(meta_path)?;
    atomic_write(meta_path, validator)
}

/// 解析 `Content-Range: bytes <start>-<end>/<total|*>`。
fn parse_content_range(header: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = header.trim().strip_prefix("bytes ")?.trim();
    let (range_part, total_part) = rest.split_once('/')?;
    let (start_s, end_s) = range_part.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    let total = if total_part.trim() == "*" {
        None
    } else {
        let t = total_part.trim().parse::<u64>().ok()?;
        if end >= t {
            return None;
        }
        Some(t)
    };
    Some((start, end, total))
}

/// 解析 416 响应中的 `Content-Range: bytes */<total>`。
fn parse_content_range_unsatisfied_total(header: &str) -> Option<u64> {
    let rest = header.trim().strip_prefix("bytes ")?.trim();
    let (range_part, total_part) = rest.split_once('/')?;
    if range_part.trim() != "*" {
        return None;
    }
    total_part.trim().parse::<u64>().ok()
}

async fn run_cancellable<T, Fut>(
    cancel_rx: &watch::Receiver<bool>,
    fut: Fut,
) -> CoreResult<T>
where
    Fut: std::future::Future<Output = T>,
{
    check_cancelled(cancel_rx)?;
    let mut watch = cancel_rx.clone();
    tokio::select! {
        res = fut => Ok(res),
        _ = async {
            while !*watch.borrow() {
                if watch.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        } => Err(CoreError::user(CANCELLED_DOWNLOAD_MSG)),
    }
}

pub const CANCELLED_DOWNLOAD_MSG: &str = "已取消下载（已下载的临时数据保留，下次可断点续传）。";

fn check_cancelled(cancel_rx: &watch::Receiver<bool>) -> CoreResult<()> {
    if *cancel_rx.borrow() {
        return Err(CoreError::user(CANCELLED_DOWNLOAD_MSG));
    }
    Ok(())
}

fn sha256_file(path: &Path) -> CoreResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn install_extracted_runtime(
    backend_dir: &Path,
    zip_path: &Path,
    extra_zip_path: Option<&Path>,
    backend: RuntimeBackend,
    tag: &str,
) -> CoreResult<PathBuf> {
    let extract_stage = backend_dir.join("_extract_stage");
    let main_stage = extract_stage.join("main");
    let cudart_stage = extract_stage.join("cudart");
    let ready_stage = extract_stage.join("ready");
    let _ = fs::remove_dir_all(&extract_stage);
    fs::create_dir_all(&main_stage)?;
    fs::create_dir_all(&ready_stage)?;

    extract_zip_safe(zip_path, &main_stage)?;
    if let Some(extra_zip) = extra_zip_path {
        fs::create_dir_all(&cudart_stage)?;
        extract_zip_safe(extra_zip, &cudart_stage)?;
    }

    let server_exe = find_llama_server_exe(&main_stage)
        .ok_or_else(|| CoreError::user("压缩包内未找到 llama-server.exe。"))?;
    let source_bin_dir = server_exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| main_stage.clone());

    // 先把主包同级运行文件和 cudart 内的全部 DLL 汇总到 ready_stage，避免嵌套目录丢弃 cudart DLL。
    for entry in fs::read_dir(&source_bin_dir)?.flatten() {
        let src = entry.path();
        let Some(name) = src.file_name() else {
            continue;
        };
        if src.is_file() && no_links(&src).is_ok() {
            move_or_copy_file(&src, &ready_stage.join(name))?;
        }
    }
    if cudart_stage.is_dir() {
        collect_dlls_into(&cudart_stage, &ready_stage, 4)?;
    }
    if !ready_stage.join("llama-server.exe").is_file() {
        let _ = fs::remove_dir_all(&extract_stage);
        return Err(CoreError::user("解压后未找到 llama-server.exe。"));
    }

    // 清理旧二进制（保留 .part 压缩包和 _extract_stage）；若旧进程仍占用文件则立即报错，避免新旧 DLL 混杂。
    for entry in fs::read_dir(backend_dir)?.flatten() {
        let p = entry.path();
        if p == extract_stage || p == zip_path || extra_zip_path.is_some_and(|e| e == p) {
            continue;
        }
        let is_meta_sidecar = p
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".part.meta"));
        if is_meta_sidecar {
            continue;
        }
        let res = if p.is_dir() {
            fs::remove_dir_all(&p)
        } else {
            fs::remove_file(&p)
        };
        if let Err(err) = res {
            let _ = fs::remove_dir_all(&extract_stage);
            return Err(CoreError::user(format!(
                "无法替换旧版引擎文件 {}（可能仍有 llama-server.exe 正在运行，请先停止本地模型后再重试）：{err}",
                p.file_name().and_then(|n| n.to_str()).unwrap_or_default()
            )));
        }
    }

    for entry in fs::read_dir(&ready_stage)?.flatten() {
        let src = entry.path();
        let Some(name) = src.file_name() else {
            continue;
        };
        if src.is_file() {
            move_or_copy_file(&src, &backend_dir.join(name))?;
        }
    }

    let final_exe = backend_dir.join("llama-server.exe");
    if !final_exe.is_file() {
        return Err(CoreError::user("解压后未找到 llama-server.exe。"));
    }

    let meta = RuntimeMeta {
        tag: tag.to_string(),
        backend,
        server_exe: "llama-server.exe".to_string(),
    };
    let meta_json =
        serde_json::to_string_pretty(&meta).map_err(|e| CoreError::Other(e.to_string()))?;
    atomic_write(&backend_dir.join("runtime.json"), &meta_json)?;

    // 全部替换并写入元数据成功后再删除 .part 压缩包与临时目录。
    let _ = fs::remove_file(zip_path);
    let _ = fs::remove_file(part_meta_path(zip_path));
    if let Some(extra_zip) = extra_zip_path {
        let _ = fs::remove_file(extra_zip);
        let _ = fs::remove_file(part_meta_path(extra_zip));
    }
    let _ = fs::remove_dir_all(&extract_stage);

    Ok(final_exe)
}

fn collect_dlls_into(src_dir: &Path, dst_dir: &Path, depth: usize) -> CoreResult<()> {
    if depth == 0 || !src_dir.is_dir() || no_links(src_dir).is_err() {
        return Ok(());
    }
    for entry in fs::read_dir(src_dir)?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_dlls_into(&p, dst_dir, depth - 1)?;
        } else if p.is_file()
            && no_links(&p).is_ok()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
            && let Some(name) = p.file_name()
        {
            move_or_copy_file(&p, &dst_dir.join(name))?;
        }
    }
    Ok(())
}

fn move_or_copy_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::rename(src, dst).or_else(|_| {
        fs::copy(src, dst)?;
        fs::remove_file(src)
    })
}

fn extract_zip_safe(zip_path: &Path, destination: &Path) -> CoreResult<()> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| CoreError::user("下载的引擎压缩包损坏，无法解压。"))?;
    if archive.len() > MAX_RUNTIME_EXTRACT_FILES {
        return Err(CoreError::user("引擎压缩包内文件数量异常，已中止解压。"));
    }
    let dest_root = normalize_absolute(destination)?;
    no_links(&dest_root)?;

    let mut total_extracted: u64 = 0;
    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|_| CoreError::user("读取引擎压缩包条目失败。"))?;
        // 拒绝压缩包内的符号链接条目（POSIX mode S_IFLNK = 0o120000）。
        if entry
            .unix_mode()
            .is_some_and(|m| (m & 0o170000) == 0o120000)
        {
            return Err(CoreError::user("引擎压缩包包含不支持的符号链接，已中止解压。"));
        }
        let Some(rel) = entry.enclosed_name() else {
            return Err(CoreError::user("引擎压缩包包含非法路径，已中止解压。"));
        };
        let target = normalize_absolute(&dest_root.join(rel))?;
        if !is_inside(&dest_root, &target) {
            return Err(CoreError::user("引擎压缩包路径越界，已中止解压。"));
        }
        no_links(&target)?;
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let remaining = MAX_RUNTIME_EXTRACT_BYTES.saturating_sub(total_extracted);
            let mut out = File::create(&target)?;
            let mut limited = (&mut entry).take(remaining.saturating_add(1));
            let copied = std::io::copy(&mut limited, &mut out)?;
            total_extracted = total_extracted.saturating_add(copied);
            if total_extracted > MAX_RUNTIME_EXTRACT_BYTES {
                return Err(CoreError::user("引擎压缩包解压体积超过安全上限，已中止解压。"));
            }
        }
    }
    Ok(())
}
