use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::RANGE;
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
        .user_agent(format!("RenpyTranslator/{}", manager_version()))
        .build()?;

    let resp = client.get(LLAMA_CPP_LATEST_RELEASE_API).send().await?;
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
    let release: Value = resp.json().await?;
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

    // 清理旧版二进制（保留 .part 以外的文件），确保 DLL 版本一致。
    let extract_stage = backend_dir.join("_extract_stage");
    let _ = fs::remove_dir_all(&extract_stage);
    fs::create_dir_all(&extract_stage)?;
    extract_zip_safe(&zip_path, &extract_stage)?;
    if let Some(ref extra_zip) = extra_zip_path {
        extract_zip_safe(extra_zip, &extract_stage)?;
    }

    let _ = fs::remove_file(&zip_path);
    if let Some(ref extra_zip) = extra_zip_path {
        let _ = fs::remove_file(extra_zip);
    }

    // 把解压出的文件移到 backend_dir 根目录，扁平化避免多层目录嵌套。
    let server_exe = find_llama_server_exe(&extract_stage)
        .ok_or_else(|| CoreError::user("压缩包内未找到 llama-server.exe。"))?;
    let source_bin_dir = server_exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| extract_stage.clone());

    for entry in fs::read_dir(&backend_dir)?.flatten() {
        let p = entry.path();
        if p == extract_stage {
            continue;
        }
        if p.is_dir() {
            let _ = fs::remove_dir_all(&p);
        } else {
            let _ = fs::remove_file(&p);
        }
    }

    for entry in fs::read_dir(&source_bin_dir)?.flatten() {
        let src = entry.path();
        let Some(name) = src.file_name() else {
            continue;
        };
        let dst = backend_dir.join(name);
        if src.is_file() {
            fs::rename(&src, &dst).or_else(|_| {
                fs::copy(&src, &dst)?;
                fs::remove_file(&src)
            })?;
        }
    }
    let _ = fs::remove_dir_all(&extract_stage);

    let final_exe = backend_dir.join("llama-server.exe");
    if !final_exe.is_file() {
        return Err(CoreError::user("解压后未找到 llama-server.exe。"));
    }

    let meta = RuntimeMeta {
        tag: tag.clone(),
        backend,
        server_exe: "llama-server.exe".to_string(),
    };
    let meta_json =
        serde_json::to_string_pretty(&meta).map_err(|e| CoreError::Other(e.to_string()))?;
    atomic_write(&backend_dir.join("runtime.json"), &meta_json)?;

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
    fs::create_dir_all(models_dir)?;
    no_links(models_dir)?;

    let final_path = preset_model_path(models_dir, &preset.filename);
    let part_path = models_dir.join(format!("{}.part", preset.filename));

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

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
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
    on_progress(LocalDownloadProgress {
        kind: "model".into(),
        target_id: preset.id.clone(),
        stage: "verifying".into(),
        downloaded: preset.size_bytes,
        total: Some(preset.size_bytes),
        speed_bps: 0,
        message: "正在校验 GGUF 模型完整性…".into(),
    });

    validate_gguf_file(&part_path)?;
    if !preset.sha256.trim().is_empty() {
        let actual = sha256_file(&part_path)?;
        if !actual.eq_ignore_ascii_case(preset.sha256.trim()) {
            let _ = fs::remove_file(&part_path);
            return Err(CoreError::user("模型文件 SHA-256 校验未通过，已清理损坏文件。"));
        }
    }

    fs::rename(&part_path, &final_path).or_else(|_| {
        fs::copy(&part_path, &final_path)?;
        fs::remove_file(&part_path)
    })?;

    on_progress(LocalDownloadProgress {
        kind: "model".into(),
        target_id: preset.id.clone(),
        stage: "done".into(),
        downloaded: preset.size_bytes,
        total: Some(preset.size_bytes),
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
    let existing_len = fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
    let mut req = client.get(url);
    if existing_len > 0 {
        req = req.header(RANGE, format!("bytes={existing_len}-"));
    }

    let resp = req.send().await?;
    let status = resp.status();

    // 若服务端返回 416（本地 .part 长度越界），说明旧临时文件无效，删除重下。
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && existing_len > 0 {
        let _ = fs::remove_file(part_path);
        return Box::pin(stream_file_resumable(
            client,
            url,
            part_path,
            kind,
            target_id,
            label,
            cancel_rx,
            on_progress,
        ))
        .await;
    }

    if !status.is_success() {
        return Err(CoreError::user(format!(
            "下载失败（HTTP {}），可切换下载源后重试。",
            status.as_u16()
        )));
    }

    let resuming = status == reqwest::StatusCode::PARTIAL_CONTENT && existing_len > 0;
    let total = resp
        .content_length()
        .map(|len| if resuming { existing_len + len } else { len });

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
    while let Some(chunk_res) = stream.next().await {
        check_cancelled(cancel_rx)?;
        let chunk = chunk_res?;
        file.write_all(&chunk)?;
        downloaded += chunk.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(PROGRESS_EMIT_INTERVAL_MS) {
            let elapsed = started_at.elapsed().as_secs_f64().max(0.05);
            let speed_bps = ((downloaded - started_downloaded) as f64 / elapsed) as u64;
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
    Ok(())
}

fn check_cancelled(cancel_rx: &watch::Receiver<bool>) -> CoreResult<()> {
    if *cancel_rx.borrow() {
        return Err(CoreError::user("已取消下载（已下载的临时数据保留，下次可断点续传）。"));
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

fn extract_zip_safe(zip_path: &Path, destination: &Path) -> CoreResult<()> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| CoreError::user("下载的引擎压缩包损坏，无法解压。"))?;
    let dest_root = normalize_absolute(destination)?;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|_| CoreError::user("读取引擎压缩包条目失败。"))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(CoreError::user("引擎压缩包包含非法路径，已中止解压。"));
        };
        let target = normalize_absolute(&dest_root.join(rel))?;
        if !is_inside(&dest_root, &target) {
            return Err(CoreError::user("引擎压缩包路径越界，已中止解压。"));
        }
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}
