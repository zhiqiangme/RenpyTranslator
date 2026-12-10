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
use crate::catalog_http::read_bounded_utf8;
use crate::{CoreError, CoreResult};

use super::catalog::LocalModelPreset;
use super::external::{describe_external_basalt, describe_external_strata};
use super::{
    DownloadSource, LocalEngineKind, LocalModelSettings, PresetModelPaths, RuntimeBackend,
    disk_free_bytes, validate_gguf_file,
};

const LLAMA_CPP_RELEASES_API: &str = "https://api.github.com/repos/ggml-org/llama.cpp/releases";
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
    #[serde(default)]
    pub engine: LocalEngineKind,
    pub backend: RuntimeBackend,
    pub server_path: String,
    pub version: String,
    pub is_custom_path: bool,
    /// Basalt / Strata 探测到的 Python 路径与说明；llama.cpp 留空。
    #[serde(default)]
    pub python_path: String,
    #[serde(default)]
    pub python_ready: bool,
    #[serde(default)]
    pub python_note: String,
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

/// 检查当前所选引擎（llama.cpp / Basalt / Strata）的运行环境是否就绪（不主动下载或安装）。
pub fn inspect_runtime(settings: &LocalModelSettings) -> RuntimeStatus {
    match settings.engine {
        LocalEngineKind::Basalt => inspect_basalt_runtime(settings),
        LocalEngineKind::Strata => inspect_strata_runtime(settings),
        LocalEngineKind::LlamaCpp => inspect_llama_runtime(settings),
    }
}

fn inspect_basalt_runtime(settings: &LocalModelSettings) -> RuntimeStatus {
    let raw = settings.basalt_server_path.trim();
    if raw.is_empty() {
        return RuntimeStatus {
            installed: false,
            engine: LocalEngineKind::Basalt,
            backend: RuntimeBackend::Cuda,
            server_path: String::new(),
            version: String::new(),
            is_custom_path: true,
            python_path: String::new(),
            python_ready: false,
            python_note: String::new(),
        };
    }
    match describe_external_basalt(Path::new(raw), &settings.basalt_python_path, false) {
        Ok(info) => RuntimeStatus {
            installed: true,
            engine: LocalEngineKind::Basalt,
            backend: RuntimeBackend::Cuda,
            server_path: info.server_path,
            version: if settings.basalt_server_version.trim().is_empty() {
                "已有 Basalt".to_string()
            } else {
                settings.basalt_server_version.trim().to_string()
            },
            is_custom_path: true,
            python_path: info.python_path,
            python_ready: info.python_ready,
            python_note: info.python_note,
        },
        Err(_) => RuntimeStatus {
            installed: false,
            engine: LocalEngineKind::Basalt,
            backend: RuntimeBackend::Cuda,
            server_path: raw.to_string(),
            version: String::new(),
            is_custom_path: true,
            python_path: String::new(),
            python_ready: false,
            python_note: String::new(),
        },
    }
}

fn inspect_strata_runtime(settings: &LocalModelSettings) -> RuntimeStatus {
    let raw = settings.strata_server_path.trim();
    if raw.is_empty() {
        return RuntimeStatus {
            installed: false,
            engine: LocalEngineKind::Strata,
            backend: settings.backend,
            server_path: String::new(),
            version: String::new(),
            is_custom_path: true,
            python_path: String::new(),
            python_ready: false,
            python_note: String::new(),
        };
    }
    match describe_external_strata(Path::new(raw), &settings.strata_python_path, false) {
        Ok(info) => RuntimeStatus {
            installed: true,
            engine: LocalEngineKind::Strata,
            backend: info.backend,
            server_path: info.root_dir,
            version: if settings.strata_server_version.trim().is_empty() {
                "已有 Strata".to_string()
            } else {
                settings.strata_server_version.trim().to_string()
            },
            is_custom_path: true,
            python_path: info.python_path,
            python_ready: info.python_ready,
            python_note: info.python_note,
        },
        Err(_) => RuntimeStatus {
            installed: false,
            engine: LocalEngineKind::Strata,
            backend: settings.backend,
            server_path: raw.to_string(),
            version: String::new(),
            is_custom_path: true,
            python_path: String::new(),
            python_ready: false,
            python_note: String::new(),
        },
    }
}

/// 检查 llama.cpp（托管或用户指定路径）下的 llama-server.exe 是否就绪。
fn inspect_llama_runtime(settings: &LocalModelSettings) -> RuntimeStatus {
    if !settings.custom_server_path.trim().is_empty() {
        let custom = PathBuf::from(settings.custom_server_path.trim());
        let ok = custom.is_file() && no_links(&custom).is_ok();
        return RuntimeStatus {
            installed: ok,
            engine: LocalEngineKind::LlamaCpp,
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
            python_path: String::new(),
            python_ready: true,
            python_note: String::new(),
        };
    }

    let backend_dir = settings.runtime_root().join(settings.backend.as_str());
    // 如果进程在两次目录重命名之间退出，备份仍是可用的旧版本。
    let backend_dir = if backend_dir.exists() {
        backend_dir
    } else {
        runtime_backup_dir(&backend_dir)
    };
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
                engine: LocalEngineKind::LlamaCpp,
                backend: settings.backend,
                server_path: exe.to_string_lossy().to_string(),
                version: meta.tag,
                is_custom_path: false,
                python_path: String::new(),
                python_ready: true,
                python_note: String::new(),
            };
        }
    }

    let direct_exe = find_llama_server_exe(&backend_dir);
    if let Some(exe) = direct_exe {
        return RuntimeStatus {
            installed: true,
            engine: LocalEngineKind::LlamaCpp,
            backend: settings.backend,
            server_path: exe.to_string_lossy().to_string(),
            version: "已安装".to_string(),
            is_custom_path: false,
            python_path: String::new(),
            python_ready: true,
            python_note: String::new(),
        };
    }

    RuntimeStatus {
        installed: false,
        engine: LocalEngineKind::LlamaCpp,
        backend: settings.backend,
        server_path: String::new(),
        version: String::new(),
        is_custom_path: false,
        python_path: String::new(),
        python_ready: true,
        python_note: String::new(),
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

    let (tag, (main_asset_name, main_url, extra_cuda_asset)) =
        resolve_llama_release(&client, LLAMA_CPP_RELEASES_API, backend, &cancel_rx).await?;

    let backend_dir = runtime_root.join(backend.as_str());
    let backup_dir = runtime_backup_dir(&backend_dir);
    no_links(&backend_dir)?;
    no_links(&backup_dir)?;
    if !backend_dir.exists() && backup_dir.is_dir() {
        fs::rename(&backup_dir, &backend_dir)?;
    }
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

    let install_tag = tag.clone();
    let final_exe = tokio::task::spawn_blocking(move || {
        install_extracted_runtime(
            &backend_dir,
            &zip_path,
            extra_zip_path.as_deref(),
            backend,
            &install_tag,
            &cancel_rx,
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
        engine: LocalEngineKind::LlamaCpp,
        backend,
        server_path: final_exe.to_string_lossy().to_string(),
        version: tag,
        is_custom_path: false,
        python_path: String::new(),
        python_ready: true,
        python_note: String::new(),
    })
}

type RuntimeAssets = (String, String, Option<(String, String)>);

async fn resolve_llama_release(
    client: &reqwest::Client,
    releases_api: &str,
    backend: RuntimeBackend,
    cancel_rx: &watch::Receiver<bool>,
) -> CoreResult<(String, RuntimeAssets)> {
    let release = fetch_release(client, &format!("{releases_api}/latest"), cancel_rx).await?;
    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| CoreError::user("无法识别 llama.cpp 的发行标签。"))?;
    let assets = release_assets(&release)?;
    let missing_assets = match select_llama_assets(assets, backend) {
        Ok(selected) => return Ok((tag.to_string(), selected)),
        Err(err) => err,
    };

    // 新版正式发行只携带 nightly-tag.txt；旧版直接发布平台 ZIP。
    let Some(pointer_url) = assets
        .iter()
        .find(|a| a["name"] == "nightly-tag.txt")
        .and_then(|a| a["browser_download_url"].as_str())
    else {
        return Err(missing_assets);
    };
    let response = run_cancellable(cancel_rx, client.get(pointer_url).send())
        .await??
        .error_for_status()?;
    let pointer = run_cancellable(
        cancel_rx,
        read_bounded_utf8(response, 64, "llama.cpp 构建标签体积异常。"),
    )
    .await??;
    let build = pointer.trim();
    if !build
        .strip_prefix('b')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(CoreError::user("llama.cpp 正式版引用了无效的构建标签。"));
    }
    let build_release =
        fetch_release(client, &format!("{releases_api}/tags/{build}"), cancel_rx).await?;
    let selected = select_llama_assets(release_assets(&build_release)?, backend)?;
    Ok((format!("{tag} ({build})"), selected))
}

async fn fetch_release(
    client: &reqwest::Client,
    url: &str,
    cancel_rx: &watch::Receiver<bool>,
) -> CoreResult<Value> {
    let resp = run_cancellable(cancel_rx, client.get(url).send()).await??;
    if matches!(
        resp.status(),
        reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::TOO_MANY_REQUESTS
    ) {
        return Err(CoreError::user(
            "GitHub 接口访问次数受限，请稍后重试，或手动下载 llama-server.exe 后指定路径。",
        ));
    }
    let resp = resp.error_for_status()?;
    let text = run_cancellable(
        cancel_rx,
        read_bounded_utf8(resp, 1024 * 1024, "llama.cpp 发行元数据体积异常。"),
    )
    .await??;
    serde_json::from_str(&text).map_err(|_| CoreError::user("无法解析 llama.cpp 发行信息。"))
}

fn release_assets(release: &Value) -> CoreResult<&[Value]> {
    release["assets"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| CoreError::user("无法解析 llama.cpp 发行附件列表。"))
}

fn select_llama_assets(assets: &[Value], backend: RuntimeBackend) -> CoreResult<RuntimeAssets> {
    let items: Vec<(String, String)> = assets
        .iter()
        .filter_map(|a| {
            let name = a.get("name").and_then(Value::as_str)?.to_string();
            if !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return None;
            }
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
                l.starts_with("cudart-llama-") && l.ends_with(&format!("-win-{cuda_tag}-x64.zip"))
            });
            Ok((main.0, main.1, cudart))
        }
    }
}

pub fn validate_preset_model(path: &Path, preset: &LocalModelPreset) -> CoreResult<()> {
    let info = validate_gguf_file(path)?;
    if info.size_bytes != preset.size_bytes {
        return Err(CoreError::user(format!(
            "模型文件大小不匹配（实际 {} 字节，应为 {} 字节），请重新下载。",
            info.size_bytes, preset.size_bytes
        )));
    }
    Ok(())
}

pub fn resumable_preset_part(paths: &PresetModelPaths, preset: &LocalModelPreset) -> PathBuf {
    let part_name = format!("{}.part", preset.filename);
    let managed = paths.managed_dir.join(&part_name);
    let legacy = paths.existing.with_file_name(part_name);
    // 旧版自选目录的断点只读复用，最终必须按清单 SHA 校验。
    if legacy != managed && !managed.exists() && !preset.sha256.is_empty()
        && no_links(&legacy).is_ok() && legacy.is_file()
        && read_part_validator(&part_meta_path(&legacy)).is_some()
        && fs::metadata(&legacy).is_ok_and(|m| m.len() <= preset.size_bytes)
    {
        return legacy;
    }
    managed
}

/// 下载预设 GGUF 模型（支持断点续传、磁盘空间检查、镜像切换、取消、GGUF 魔数与可选 SHA-256 校验）。
pub async fn download_model_file<F>(
    paths: &PresetModelPaths,
    preset: &LocalModelPreset,
    source: DownloadSource,
    cancel_rx: watch::Receiver<bool>,
    mut on_progress: F,
) -> CoreResult<PathBuf>
where
    F: FnMut(LocalDownloadProgress) + Send,
{
    check_cancelled(&cancel_rx)?;
    let available = paths.model_path();
    if validate_preset_model(available, preset).is_ok() {
        return Ok(available.to_path_buf());
    }
    let models_dir = &paths.managed_dir;
    no_links(models_dir)?;
    fs::create_dir_all(models_dir)?;
    no_links(models_dir)?;

    let final_path = paths.managed.clone();
    let part_path = models_dir.join(format!("{}.part", preset.filename));
    no_links(&final_path)?;
    no_links(&part_path)?;

    let resume_from = resumable_preset_part(paths, preset);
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

    if resume_from != part_path {
        let mut src = tokio::fs::File::open(&resume_from).await?;
        let mut dst = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&part_path).await?;
        if let Some(validator) = read_part_validator(&part_meta_path(&resume_from)) {
            write_part_validator(&part_meta_path(&part_path), &validator)?;
        }
        run_cancellable(&cancel_rx, tokio::io::copy(&mut src, &mut dst)).await??;
        tokio::io::AsyncWriteExt::flush(&mut dst).await?;
    }

    // 在建立连接前即刻发射初始进度，确保长达 20 秒的握手期前端就能展示进度与取消按钮。
    on_progress(LocalDownloadProgress {
        kind: "model".into(),
        target_id: preset.id.clone(),
        stage: "fetching".into(),
        downloaded: fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0),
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
    let verify_preset = preset.clone();
    tokio::task::spawn_blocking(move || -> CoreResult<()> {
        // 保留空断点，下次从零下载，避免再次复制同一份损坏的旧目录断点。
        let discard_part = || -> CoreResult<()> {
            no_links(&verify_part)?;
            OpenOptions::new().write(true).truncate(true).open(&verify_part)?;
            let _ = fs::remove_file(part_meta_path(&verify_part));
            Ok(())
        };
        if let Err(err) = validate_preset_model(&verify_part, &verify_preset) {
            discard_part()?;
            return Err(err);
        }
        let expected_sha = verify_preset.sha256.trim();
        if !expected_sha.is_empty() {
            let actual = sha256_file(&verify_part)?;
            if !actual.eq_ignore_ascii_case(expected_sha) {
                discard_part()?;
                return Err(CoreError::user(
                    "模型文件 SHA-256 校验未通过，已清理损坏文件。",
                ));
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| CoreError::Other(format!("校验任务异常中止：{e}")))??;

    check_cancelled(&cancel_rx)?;
    no_links(&final_path)?;
    fs::rename(&part_path, &final_path)?;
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
    let mut value = String::new();
    File::open(meta_path).ok()?.take(513).read_to_string(&mut value).ok()?;
    if value.len() > 512 || value.trim().is_empty() {
        return None;
    }
    Some(value.trim().to_owned())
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
    cancel_rx: &watch::Receiver<bool>,
) -> CoreResult<PathBuf> {
    let extract_stage = backend_dir.with_extension("staging");
    no_links(&extract_stage)?;
    let main_stage = extract_stage.join("main");
    let cudart_stage = extract_stage.join("cudart");
    let ready_stage = extract_stage.join("ready");
    if extract_stage.exists() {
        fs::remove_dir_all(&extract_stage)?;
    }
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

    let meta = RuntimeMeta {
        tag: tag.to_string(),
        backend,
        server_exe: "llama-server.exe".to_string(),
    };
    let meta_json =
        serde_json::to_string_pretty(&meta).map_err(|e| CoreError::Other(e.to_string()))?;
    atomic_write(&ready_stage.join("runtime.json"), &meta_json)?;

    check_cancelled(cancel_rx)?;
    replace_runtime_dir(backend_dir, &ready_stage)?;
    let _ = fs::remove_dir_all(&extract_stage);
    Ok(backend_dir.join(meta.server_exe))
}

fn runtime_backup_dir(backend_dir: &Path) -> PathBuf {
    backend_dir.with_extension("previous")
}

fn replace_runtime_dir(backend_dir: &Path, ready_dir: &Path) -> CoreResult<()> {
    let backup = runtime_backup_dir(backend_dir);
    no_links(backend_dir)?;
    no_links(&backup)?;
    if backup.exists() {
        fs::remove_dir_all(&backup)?;
    }
    // 保留旧目录（含断点文件），直到新目录整体就位。
    fs::rename(backend_dir, &backup).map_err(|err| {
        CoreError::user(format!("无法移动旧版引擎目录，请停止本地模型后重试：{err}"))
    })?;
    if let Err(err) = fs::rename(ready_dir, backend_dir) {
        if let Err(restore_err) = fs::rename(&backup, backend_dir) {
            return Err(CoreError::user(format!(
                "无法切换引擎目录：{err}。旧版保留在 {}，恢复目录失败：{restore_err}",
                backup.display()
            )));
        }
        return Err(CoreError::user(format!(
            "无法切换引擎目录，已恢复旧版：{err}"
        )));
    }
    let _ = fs::remove_dir_all(&backup);
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn existing_shared_preset_is_reused_and_its_files_are_protected() {
        let root = std::env::temp_dir().join(format!("renpy-preset-{}", uuid::Uuid::new_v4()));
        let default_dir = root.join("app").join("models");
        let shared_dir = root.join(".lmstudio").join("models").join("repo");
        fs::create_dir_all(&shared_dir).unwrap();
        let mut preset = crate::local_model::catalog::fallback_local_catalog().models.remove(0);
        let mut bytes = vec![0; 16 * 1024];
        bytes[..8].copy_from_slice(b"GGUF\x03\0\0\0");
        preset.size_bytes = bytes.len() as u64;
        let shared = shared_dir.join(&preset.filename);
        fs::write(&shared, &bytes).unwrap();
        let files = PresetModelPaths::new(&shared_dir, &default_dir, &preset.filename);
        let (_tx, rx) = watch::channel(false);
        let reused = download_model_file(&files, &preset, DownloadSource::default(), rx, |_| {
            panic!("已有模型不应触发下载")
        }).await.unwrap();
        assert_eq!(reused, shared);
        assert!(files.ensure_can_delete().is_err());
        assert!(!files.managed_dir.exists());

        // 共享文件损坏时，修复下载的目标和断点文件也不能覆盖共享目录中的同名文件。
        fs::write(&shared, b"truncated").unwrap();
        assert!(validate_preset_model(files.model_path(), &preset).is_err());
        let part_name = format!("{}.part", preset.filename);
        let old_part = shared_dir.join(&part_name);
        fs::write(&old_part, &bytes[..1024]).unwrap();
        write_part_validator(&part_meta_path(&old_part), "previous-etag").unwrap();
        let (stop, rx) = watch::channel(false);
        let error = download_model_file(&files, &preset, DownloadSource::default(), rx, |p| {
            assert_eq!(p.downloaded, 1024);
            stop.send(true).unwrap();
        }).await.unwrap_err();
        assert_eq!(error.explain(), CANCELLED_DOWNLOAD_MSG);
        let new_part = files.managed_dir.join(&part_name);
        assert_eq!(fs::read(&new_part).unwrap(), bytes[..1024]);
        fs::write(new_part, b"resumed").unwrap();
        assert_eq!(fs::read(old_part).unwrap(), bytes[..1024]);
        fs::write(&files.managed, bytes).unwrap();
        assert_eq!(files.model_path(), files.managed);
        files.ensure_can_delete().unwrap();
        fs::remove_file(&files.managed).unwrap();
        assert!(files.ensure_can_delete().is_err());
        assert_eq!(fs::read(shared).unwrap(), b"truncated");

        let legacy = PresetModelPaths::new(&default_dir, &default_dir, &preset.filename);
        assert_eq!(legacy.managed_dir, default_dir);
        assert_eq!(legacy.model_path(), default_dir.join(&preset.filename));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn stable_release_resolves_all_windows_backends() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let (_tx, rx) = watch::channel(false);
        let assets = [
            "llama-b12977-bin-win-cpu-x64.zip",
            "llama-b12977-bin-win-vulkan-x64.zip",
            "llama-b12977-bin-win-cuda-12.4-x64.zip",
            "llama-b12977-bin-win-cuda-13.5-x64.zip",
            "cudart-llama-bin-win-cuda-12.4-x64.zip",
        ];
        let stable = json!({"tag_name":"v1.1.1","assets":[
            {"name":"nightly-tag.txt","browser_download_url":format!("{origin}/nightly-tag.txt")}
        ]})
        .to_string();
        let build = json!({"tag_name":"b12977","assets":assets.map(|name|
            json!({"name":name,"browser_download_url":format!("{origin}/{name}")})
        )})
        .to_string();
        let server = tokio::spawn(async move {
            for _ in 0..9 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(&mut stream);
                reader.read_line(&mut request).await.unwrap();
                let body = match request.split_whitespace().nth(1).unwrap() {
                    "/latest" => stable.as_str(),
                    "/nightly-tag.txt" => "b12977\n",
                    "/tags/b12977" => build.as_str(),
                    path => panic!("unexpected path {path}"),
                };
                let mut header = String::new();
                loop {
                    reader.read_line(&mut header).await.unwrap();
                    if header == "\r\n" {
                        break;
                    }
                    assert!(!header.is_empty());
                    header.clear();
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });

        for (backend, expected) in [
            RuntimeBackend::Cpu,
            RuntimeBackend::Vulkan,
            RuntimeBackend::Cuda,
        ]
        .into_iter()
        .zip(assets)
        {
            let (tag, (name, _, extra)) = resolve_llama_release(&client, &origin, backend, &rx)
                .await
                .unwrap();
            assert_eq!(tag, "v1.1.1 (b12977)");
            assert_eq!(name, expected);
            assert_eq!(
                extra.map(|(name, _)| name),
                (backend == RuntimeBackend::Cuda).then(|| assets[4].to_string())
            );
        }
        server.await.unwrap();
    }

    #[test]
    fn failed_runtime_switch_restores_old_directory() {
        let root = std::env::temp_dir().join(format!("renpy-runtime-{}", uuid::Uuid::new_v4()));
        let backend = root.join("cpu");
        let ready = root.join("ready");
        fs::create_dir_all(&backend).unwrap();
        fs::write(backend.join("llama-server.exe"), b"old").unwrap();
        fs::write(backend.join("old.dll"), b"old DLL").unwrap();
        fs::write(backend.join("engine.zip.part"), b"download").unwrap();

        let error = replace_runtime_dir(&backend, &ready).unwrap_err();
        assert!(error.explain().contains("已恢复旧版"));
        assert_eq!(fs::read(backend.join("llama-server.exe")).unwrap(), b"old");
        assert!(backend.join("old.dll").is_file());
        assert!(backend.join("engine.zip.part").is_file());

        fs::create_dir(&ready).unwrap();
        fs::write(ready.join("llama-server.exe"), b"new").unwrap();
        fs::write(ready.join("runtime.json"), b"{}").unwrap();
        replace_runtime_dir(&backend, &ready).unwrap();
        assert_eq!(fs::read(backend.join("llama-server.exe")).unwrap(), b"new");
        assert!(!backend.join("old.dll").exists());
        assert!(backend.join("runtime.json").is_file());
        assert!(!runtime_backup_dir(&backend).exists());
        fs::remove_dir_all(root).unwrap();
    }
}
