use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Map, Value};
use uuid::Uuid;

use crate::config::validate_game_root;
use crate::process::ensure_stopped;
use crate::{CoreError, CoreResult};

/// 备份保留份数：单次事务会把待覆盖文件整份备份，译文可达 20MB 量级；
/// 按每个游戏只保留最近 10 份，另始终保留最早一份（最接近安装前原始状态）。
pub const BACKUP_RETENTION: usize = 10;
pub(crate) const BACKUP_ABSENT_FILE: &str = "absent-files.json";

/// 纯词法绝对路径规范化（不跟随符号链接或目录联接，等价于 .NET Path.GetFullPath）。
pub fn normalize_absolute(path: &Path) -> CoreResult<PathBuf> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(CoreError::user("游戏目录路径无效，请重新选择。"));
    }

    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };

    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                // 不越过盘符根部
                let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    out.pop();
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    Ok(out)
}

/// 去掉非根目录末尾的路径分隔符。
pub fn trim_trailing_sep(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s.len() <= 3 && s.ends_with('\\') && s.as_bytes().get(1) == Some(&b':') {
        return path.to_path_buf();
    }
    let trimmed = s.trim_end_matches(['\\', '/']);
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return PathBuf::from(format!("{trimmed}\\"));
    }
    PathBuf::from(trimmed)
}

/// 判断路径是否为真正的符号链接或 NTFS 目录联接。
/// OneDrive 等云同步占位符虽带 FILE_ATTRIBUTE_REPARSE_POINT，但不属于 SYMLINK / MOUNT_POINT，不会被误拒。
#[cfg(windows)]
pub fn is_link(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FindClose, FindFirstFileW, GetFileAttributesW,
        INVALID_FILE_ATTRIBUTES, WIN32_FIND_DATAW,
    };

    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

    // FindFirstFileW 对盘符根目录或带尾部反斜杠的目录会失败，先去尾部斜杠。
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
    let tag = find_data.dwReserved0;
    tag == IO_REPARSE_TAG_SYMLINK || tag == IO_REPARSE_TAG_MOUNT_POINT
}

#[cfg(not(windows))]
pub fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// 沿完整路径逐级检查，拒绝任何符号链接或目录联接，确保文件操作始终落在预期目录内。
pub fn no_links(path: &Path) -> CoreResult<()> {
    let abs = normalize_absolute(path)?;
    let mut cur: Option<&Path> = Some(abs.as_path());
    while let Some(p) = cur {
        if is_link(p) {
            return Err(CoreError::user(format!(
                "不支持符号链接或目录联接：{}",
                p.display()
            )));
        }
        cur = p.parent();
    }
    Ok(())
}

/// 判断 file 是否位于 root 目录内部；兼容盘符根目录、尾随分隔符并排除同名前缀相邻目录。
pub fn is_inside(root: &Path, file: &Path) -> bool {
    let Ok(r) = normalize_absolute(root) else {
        return false;
    };
    let Ok(f) = normalize_absolute(file) else {
        return false;
    };
    let r_str = trim_trailing_sep(&r).to_string_lossy().to_lowercase();
    let f_str = trim_trailing_sep(&f).to_string_lossy().to_lowercase();

    if r_str == f_str {
        return true;
    }
    if r_str.ends_with('\\') || r_str.ends_with('/') {
        f_str.starts_with(&r_str)
    } else {
        f_str
            .strip_prefix(&r_str)
            .map(|rest| rest.starts_with('\\') || rest.starts_with('/'))
            .unwrap_or(false)
    }
}

/// 原子写入 UTF-8（无 BOM）文本：先落同目录临时文件再覆盖替换，失败时自动清理临时文件。
pub fn atomic_write(path: &Path, text: &str) -> CoreResult<()> {
    atomic_write_bytes(path, text.as_bytes())
}

pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> CoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let temp = path.with_file_name(format!("{file_name}.{}.tmp", Uuid::new_v4().simple()));

    let write_res = fs::write(&temp, bytes);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp);
        return Err(err.into());
    }

    if let Err(err) = replace_file(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> CoreResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let from_w: Vec<u16> = from
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to_w: Vec<u16> = to
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let ok = unsafe {
        MoveFileExW(
            from_w.as_ptr(),
            to_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> CoreResult<()> {
    fs::rename(from, to)?;
    Ok(())
}

pub fn read_json_object(path: &Path) -> CoreResult<Map<String, Value>> {
    let text = fs::read_to_string(path)?;
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    parse_json_object(&text, &name)
}

pub fn parse_json_object(text: &str, display_name: &str) -> CoreResult<Map<String, Value>> {
    // 兼容可能存在的 UTF-8 BOM
    let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = serde_json::from_str(clean).map_err(|err| {
        CoreError::user(format!(
            "配置 JSON 错误：{display_name}，第 {} 行。",
            err.line()
        ))
    })?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(CoreError::user(format!(
            "配置文件必须是 JSON 对象：{display_name}"
        ))),
    }
}

pub fn write_json_object(path: &Path, obj: &Map<String, Value>) -> CoreResult<()> {
    let text = serde_json::to_string_pretty(&Value::Object(obj.clone()))
        .map_err(|e| CoreError::Other(e.to_string()))?;
    atomic_write(path, &text)
}

/// 按游戏分别清理超出保留份数的旧备份，每个游戏始终保留最近 10 份 + 最早 1 份；清理失败忽略。
pub fn prune_backups(backups_root: &Path) {
    if !backups_root.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(backups_root) else {
        return;
    };

    let mut groups: HashMap<String, Vec<(PathBuf, SystemTime)>> = HashMap::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let target = fs::read_to_string(dir.join("target.txt"))
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_default();
        let created = entry
            .metadata()
            .ok()
            .and_then(|m| m.created().or_else(|_| m.modified()).ok())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        groups.entry(target).or_default().push((dir, created));
    }

    for (_, mut list) in groups {
        // 按创建时间从新到旧排序
        list.sort_by_key(|(_, created)| std::cmp::Reverse(*created));
        if list.len() <= BACKUP_RETENTION + 1 {
            continue;
        }
        // 保留前 BACKUP_RETENTION 个（最新）以及最后 1 个（最早）
        let last_idx = list.len() - 1;
        for (dir, _) in &list[BACKUP_RETENTION..last_idx] {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// 游戏文件事务修改：写入前完整备份待改文件原字节；失败自动回滚，结束时清理过期备份。
pub fn transaction<F, T>(
    backups_root: &Path,
    root: &Path,
    relative_files: &[String],
    action: F,
) -> CoreResult<T>
where
    F: FnOnce() -> CoreResult<T>,
{
    let game_root = validate_game_root(&root.to_string_lossy())?;
    ensure_stopped(&game_root)?;

    let game_dir = game_root.join("game");
    let backup_dir = backups_root.join(Uuid::new_v4().simple().to_string());
    fs::create_dir_all(&backup_dir)?;

    let mut originals: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::with_capacity(relative_files.len());
    let mut absent_files = Vec::new();
    for item in relative_files {
        let target_path = normalize_absolute(&game_dir.join(item))?;
        if !is_inside(&game_dir, &target_path) || target_path == game_dir {
            return Err(CoreError::user("非法目标路径。"));
        }
        no_links(&target_path)?;
        let orig = if target_path.is_file() {
            let bytes = fs::read(&target_path)?;
            let dest = backup_dir.join(item);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&dest, &bytes)?;
            Some(bytes)
        } else {
            if !target_path.try_exists()? {
                absent_files.push(item.replace('\\', "/"));
            }
            None
        };
        originals.push((target_path, orig));
    }
    // target.txt 标记备份已写完，先记录原本不存在的文件，恢复时才能撤销新建的文件。
    if !relative_files.is_empty() {
        let absent_json = serde_json::to_string_pretty(&absent_files)
            .map_err(|err| CoreError::Other(err.to_string()))?;
        atomic_write(&backup_dir.join(BACKUP_ABSENT_FILE), &absent_json)?;
    }
    atomic_write(&backup_dir.join("target.txt"), &game_root.to_string_lossy())?;

    let result = action();
    let final_res = match result {
        Ok(val) => Ok(val),
        Err(err) => {
            let mut failed = Vec::new();
            for (path, bytes) in originals {
                let restore = match bytes {
                    None => {
                        if path.exists() {
                            fs::remove_file(&path)
                        } else {
                            Ok(())
                        }
                    }
                    Some(data) => {
                        if let Some(parent) = path.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        fs::write(&path, data)
                    }
                };
                if restore.is_err() {
                    failed.push(path.display().to_string());
                }
            }
            if !failed.is_empty() {
                Err(CoreError::user(format!(
                    "操作失败，部分文件未能自动恢复。请从此目录恢复备份：{}",
                    backup_dir.display()
                )))
            } else {
                Err(err)
            }
        }
    };

    prune_backups(backups_root);
    final_res
}
