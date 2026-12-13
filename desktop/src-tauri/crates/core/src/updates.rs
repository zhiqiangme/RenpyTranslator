use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zip::ZipArchive;

use crate::config::{AppPaths, manager_version, read_string};
use crate::fs_guard::{is_inside, no_links, normalize_absolute};
use crate::{CoreError, CoreResult};

const ASSET_NAME: &str = "RenpyTranslator-win-x64.zip";
const RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/zhiqiangme/RenpyTranslator/releases/download/";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub available: bool,
    pub tag: String,
    pub notes: String,
    pub zip_url: String,
    pub hash_url: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgress {
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub message: String,
}

pub type VersionParts = (u64, u64, u64, u64);

/// 解析 3 段或 4 段版本号，缺省修订号按 0 处理（26.9.11 == 26.9.11.0）。
pub fn parse_version(value: &str) -> Option<VersionParts> {
    let parts: Vec<&str> = value.trim().split('.').collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let major = parts[0].parse::<u64>().ok()?;
    let minor = parts[1].parse::<u64>().ok()?;
    let build = parts[2].parse::<u64>().ok()?;
    let rev = if parts.len() == 4 {
        parts[3].parse::<u64>().ok()?
    } else {
        0
    };
    Some((major, minor, build, rev))
}

pub async fn check_update(current_version: &str) -> CoreResult<ReleaseInfo> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .user_agent(format!("RenpyTranslator/{}", manager_version()))
        .build()?;

    let resp = client
        .get("https://api.github.com/repos/zhiqiangme/RenpyTranslator/releases?per_page=20")
        .send()
        .await?;

    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(ReleaseInfo {
            available: false,
            tag: String::new(),
            notes: "仓库尚未发布桌面版本。".to_string(),
            zip_url: String::new(),
            hash_url: String::new(),
            status: "仓库尚未发布桌面版本。".to_string(),
        });
    }
    if matches!(
        status,
        reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::TOO_MANY_REQUESTS
    ) {
        return Err(CoreError::user(
            "GitHub 接口访问次数已达上限，请稍后再检查更新。",
        ));
    }
    let resp = resp.error_for_status()?;
    let releases: Value = resp.json().await?;
    let arr = releases
        .as_array()
        .ok_or_else(|| CoreError::user("GitHub 返回的发行列表格式无效。"))?;
    Ok(select_release(arr, current_version))
}

/// 从 GitHub 发行列表中选出最高稳定版本，跳过预发布和草稿并检查必备附件。
pub fn select_release(releases: &[Value], current_version: &str) -> ReleaseInfo {
    type ReleaseCandidate<'a> = (VersionParts, String, &'a serde_json::Map<String, Value>);
    let mut best: Option<ReleaseCandidate<'_>> = None;

    for item in releases {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.get("prerelease").and_then(Value::as_bool) == Some(true)
            || obj.get("draft").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let Ok(tag) = read_string(obj, "tag_name") else {
            continue;
        };
        let Some(stripped) = tag.strip_prefix('v') else {
            continue;
        };
        let Some(ver) = parse_version(stripped) else {
            continue;
        };
        if best.as_ref().is_none_or(|(b_ver, _, _)| ver > *b_ver) {
            best = Some((ver, tag, obj));
        }
    }

    let Some((latest_ver, tag, obj)) = best else {
        return ReleaseInfo {
            available: false,
            tag: String::new(),
            notes: "仓库尚未发布桌面版本。".to_string(),
            zip_url: String::new(),
            hash_url: String::new(),
            status: "仓库尚未发布桌面版本。".to_string(),
        };
    };

    if let Some(cur_ver) = parse_version(current_version)
        && latest_ver <= cur_ver
    {
        return ReleaseInfo {
            available: false,
            tag: String::new(),
            notes: format!("当前版本 {current_version} 已是最新版本。"),
            zip_url: String::new(),
            hash_url: String::new(),
            status: "已是最新版本。".to_string(),
        };
    }

    let body = read_string(obj, "body").unwrap_or_default();
    let notes = format!("# {tag}\n\n{body}");

    let assets = obj
        .get("assets")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let find_url = |name: &str| -> String {
        assets
            .iter()
            .find(|a| a.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|a| a.get("browser_download_url"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };

    let zip_url = find_url(ASSET_NAME);
    let hash_url = find_url(&format!("{ASSET_NAME}.sha256"));
    if zip_url.is_empty() || hash_url.is_empty() {
        return ReleaseInfo {
            available: false,
            tag,
            notes: format!("{notes}\n\n此发行版没有桌面包及校验文件，不能安装。"),
            zip_url: String::new(),
            hash_url: String::new(),
            status: "新版本缺少桌面包或校验文件。".to_string(),
        };
    }

    ReleaseInfo {
        available: true,
        status: format!("发现新版本 {tag}"),
        tag,
        notes,
        zip_url,
        hash_url,
    }
}

/// 安全解压 ZIP，严格拒绝路径穿越（.. / 盘符冒号）。
pub fn extract_zip_safe(zip_path: &Path, target: &Path) -> CoreResult<()> {
    let file = File::open(zip_path)?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| CoreError::user(format!("更新包解压失败：{e}")))?;
    let target_abs = normalize_absolute(target)?;
    fs::create_dir_all(&target_abs)?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::user(format!("更新包读取失败：{e}")))?;
        let name = entry.name().to_string();
        if name.contains(':') || name.starts_with('/') || name.starts_with('\\') {
            return Err(CoreError::user("更新包包含非法路径。"));
        }
        // 拒绝任何包含 ".." 的路径段，避免逃逸出目标目录
        if name
            .split(['/', '\\'])
            .any(|seg| seg == "..")
        {
            return Err(CoreError::user("更新包包含非法路径。"));
        }
        let dest = normalize_absolute(&target_abs.join(&name))?;
        if !is_inside(&target_abs, &dest) || dest == target_abs {
            return Err(CoreError::user("更新包包含非法路径。"));
        }
        if name.ends_with('/') || entry.is_dir() {
            fs::create_dir_all(&dest)?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = OpenOptions::new().write(true).create_new(true).open(&dest)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

/// 清理超过 2 份且创建时间超过 1 天的旧更新目录；受 active.lock 保护或包含链接的目录跳过。
pub fn prune_updates(root: &Path) {
    if !root.is_dir() || no_links(root).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };

    let mut managed: Vec<(PathBuf, SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_hex_guid_32(name) {
            continue;
        }
        let created = entry
            .metadata()
            .ok()
            .and_then(|m| m.created().or_else(|_| m.modified()).ok())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        managed.push((dir, created));
    }

    managed.sort_by_key(|(_, created)| std::cmp::Reverse(*created));
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(24 * 60 * 60))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    for (dir, created) in managed.into_iter().skip(2) {
        if created > cutoff {
            continue;
        }
        if check_tree_no_links(&dir).is_err() {
            continue;
        }
        // 独占租约探测：若正在被管理器或更新器占用则跳过。
        let lock_path = dir.join("active.lock");
        let Ok(_lease) = acquire_lease(&lock_path, true) else {
            continue;
        };
        let _ = fs::remove_dir_all(&dir);
    }
}

fn is_hex_guid_32(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn check_tree_no_links(dir: &Path) -> CoreResult<()> {
    no_links(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        no_links(&p)?;
        if p.is_dir() {
            check_tree_no_links(&p)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn acquire_lease(path: &Path, allow_delete: bool) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_DELETE: u32 = 0x0000_0004;
    let share_mode = if allow_delete { FILE_SHARE_DELETE } else { 0 };
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .share_mode(share_mode)
        .open(path)
}

#[cfg(not(windows))]
pub fn acquire_lease(path: &Path, _allow_delete: bool) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(path)
}

/// 下载、校验、解压新版本并启动独立更新器；返回后主程序应立即退出。
pub async fn stage_update<F>(
    paths: &AppPaths,
    release: &ReleaseInfo,
    mut on_progress: F,
) -> CoreResult<()>
where
    F: FnMut(UpdateProgress),
{
    if !release.available {
        return Err(CoreError::user("没有可安装的更新。"));
    }
    for url in [&release.zip_url, &release.hash_url] {
        if !url.starts_with(RELEASE_DOWNLOAD_PREFIX) {
            return Err(CoreError::user("更新资源来源不匹配。"));
        }
    }

    let updates_root = paths.updates_dir();
    prune_updates(&updates_root);
    let root = updates_root.join(Uuid::new_v4().simple().to_string());
    fs::create_dir_all(&root)?;

    let lease = acquire_lease(&root.join("active.lock"), false)?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .user_agent(format!("RenpyTranslator/{}", manager_version()))
        .build()?;

    on_progress(UpdateProgress {
        stage: "downloading".into(),
        downloaded: 0,
        total: None,
        message: "正在下载更新包…".into(),
    });

    let zip_path = root.join("release.zip");
    let resp = client.get(&release.zip_url).send().await?.error_for_status()?;
    let total = resp.content_length();
    let mut stream = resp.bytes_stream();
    let mut out_file = File::create(&zip_path)?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res?;
        out_file.write_all(&chunk)?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        on_progress(UpdateProgress {
            stage: "downloading".into(),
            downloaded,
            total,
            message: "正在下载更新包…".into(),
        });
    }
    out_file.flush()?;
    drop(out_file);

    on_progress(UpdateProgress {
        stage: "verifying".into(),
        downloaded,
        total,
        message: "正在校验更新包 SHA-256…".into(),
    });

    let hash_text = client
        .get(&release.hash_url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = hash_text
        .split_whitespace()
        .next()
        .ok_or_else(|| CoreError::user("更新包校验文件内容无效。"))?;
    let actual = hex::encode_upper(hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(CoreError::user("更新包 SHA-256 不匹配，已停止更新。"));
    }

    on_progress(UpdateProgress {
        stage: "extracting".into(),
        downloaded,
        total,
        message: "正在解压更新包…".into(),
    });

    let stage = root.join("stage");
    fs::create_dir_all(&stage)?;
    extract_zip_safe(&zip_path, &stage)?;

    let version = release.tag.strip_prefix('v')
        .ok_or_else(|| CoreError::user("发行版本标签无效。"))?;
    on_progress(UpdateProgress {
        stage: "verifying".into(),
        downloaded,
        total,
        message: "正在检查程序、内置资源和译文分卷…".into(),
    });
    crate::release::verify(&stage, version)?;

    let helper_src = paths.exe_dir.join("RenpyTranslator.Updater.exe");
    if !helper_src.is_file() {
        return Err(CoreError::user(
            "当前运行目录缺少独立更新程序 RenpyTranslator.Updater.exe，请重新下载完整安装包。",
        ));
    }
    let helper_dst = root.join("RenpyTranslator.Updater.exe");
    fs::copy(&helper_src, &helper_dst)?;

    on_progress(UpdateProgress {
        stage: "launching".into(),
        downloaded,
        total,
        message: "正在启动更新程序并重启管理器…".into(),
    });

    // 在启动独立更新器前释放租约，便于更新器在主进程退出后接管。
    drop(lease);

    let mut cmd = Command::new(&helper_dst);
    cmd.arg(std::process::id().to_string())
        .arg(&paths.exe_dir)
        .arg(&stage)
        .arg(version);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map_err(|_| CoreError::user("无法启动更新程序。"))?;

    Ok(())
}
