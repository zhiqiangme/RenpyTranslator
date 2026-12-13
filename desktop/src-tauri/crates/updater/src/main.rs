#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::SystemTime;

use uuid::Uuid;
use renpy_translator_core::release;

const TEST_RETENTION: usize = 4;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == "--self-test" {
        return if run_self_test() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    match run_update(&args, false) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn run_update(args: &[String], testing: bool) -> Result<(), String> {
    run_update_with_launcher(args, testing, |exe| {
        if testing { Ok(()) } else { Command::new(exe).spawn().map(|_| ()) }
    })
}

fn run_update_with_launcher(
    args: &[String],
    testing: bool,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), String> {
    let mut originals: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    let mut _lease: Option<File> = None;

    let result: io::Result<(PathBuf, PathBuf)> = (|| {
        if args.len() != 4 {
            return Err(io::Error::other("更新参数不完整。"));
        }
        let pid: u32 = args[0]
            .parse()
            .map_err(|_| io::Error::other("更新参数无效。"))?;
        let target = normalize_absolute(Path::new(&args[1]))?;
        let stage = normalize_absolute(Path::new(&args[2]))?;
        no_links(&target)?;
        no_links(&stage)?;

        if !target.join("RenpyTranslator.exe").is_file() {
            return Err(io::Error::other("目标不是桌面程序目录。"));
        }

        // 最多等待两分钟，避免因父进程退出失败而永久驻留。
        wait_for_parent_exit(pid, 120_000)?;

        let stage_parent = stage
            .parent()
            .ok_or_else(|| io::Error::other("更新目录无效。"))?;

        // 接管管理器释放的租约，替换和回滚期间禁止新进程回收此更新目录。
        _lease = Some(acquire_exclusive_lock(&stage_parent.join("active.lock"))?);

        // 管理器校验后还要等待退出，接管租约时再次检查，失败不得改动旧版。
        release::verify(&stage, &args[3]).map_err(|e| io::Error::other(e.explain()))?;
        let backup = stage_parent.join("previous");
        no_links(&backup)?;
        fs::create_dir_all(&backup)?;

        // 先移走新版本不再包含的内置资源，避免旧译文残留导致重复或错误匹配。
        let resource_root = target.join("Resources");
        if resource_root.is_dir() {
            let mut old_files = Vec::new();
            collect_files(&resource_root, &mut old_files)?;
            for old in old_files {
                no_links(&old)?;
                let relative = old
                    .strip_prefix(&target)
                    .map_err(|_| io::Error::other("非法更新路径。"))?;
                if stage.join(relative).is_file() {
                    continue;
                }
                let saved = backup.join(relative);
                if let Some(parent) = saved.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&old, &saved)?;
                originals.insert(old.clone(), Some(saved));
                fs::remove_file(&old)?;
            }
        }

        let mut staged_files = Vec::new();
        collect_files(&stage, &mut staged_files)?;
        for source in staged_files {
            no_links(&source)?;
            let relative = source
                .strip_prefix(&stage)
                .map_err(|_| io::Error::other("非法更新路径。"))?;
            let rel_str = relative.to_string_lossy().replace('/', "\\");
            // 发行包仅允许程序和内置资源，不接受用户配置或游戏目录。
            let allowed = rel_str
                .to_ascii_lowercase()
                .starts_with("resources\\")
                || rel_str.eq_ignore_ascii_case("RenpyTranslator.exe")
                || rel_str.eq_ignore_ascii_case("RenpyTranslator.Updater.exe");
            if !allowed {
                return Err(io::Error::other(format!("更新包包含非发行文件：{rel_str}")));
            }

            let destination = normalize_absolute(&target.join(relative))?;
            if !is_inside(&target, &destination) || destination == target {
                return Err(io::Error::other("非法更新路径。"));
            }
            no_links(&destination)?;

            let saved = if destination.is_file() {
                let s = backup.join(relative);
                if let Some(parent) = s.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&destination, &s)?;
                Some(s)
            } else {
                None
            };
            originals.insert(destination.clone(), saved);

            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&source, &destination)?;
        }

        Ok((target.join("RenpyTranslator.exe"), backup))
    })();

    // 替换已经完成。重启失败时保留新版本和备份，不能走文件替换失败的回滚分支。
    let err = match result {
        Ok((exe, backup)) => {
            return launch(&exe).map_err(|err| {
                let summary = format!(
                    "更新文件已安装，但自动重启失败。{}\n请手动启动 {}。\n旧版备份位于 {}。",
                    explain_io(&err), exe.display(), backup.display()
                );
                if !testing { show_error_dialog("Ren'Py 汉化管理器", &summary); }
                summary
            });
        }
        Err(err) => err,
    };
    let mut recovery_failed = Vec::new();
    for (path, saved) in originals {
        let res = match saved {
            None => {
                if path.exists() {
                    fs::remove_file(&path)
                } else {
                    Ok(())
                }
            }
            Some(backup_file) => {
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::copy(&backup_file, &path).map(|_| ())
            }
        };
        if res.is_err() {
            recovery_failed.push(path.display().to_string());
        }
    }

    let summary = format!(
        "更新失败：{}{}",
        explain_io(&err),
        if recovery_failed.is_empty() {
            "\n已恢复被修改文件。".to_string()
        } else {
            format!(
                "\n部分文件未能恢复，请使用更新目录中的 previous 备份：\n{}",
                recovery_failed.join("\n")
            )
        }
    );
    if !testing {
        show_error_dialog("Ren'Py 汉化管理器", &summary);
    }
    Err(summary)
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    no_links(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_dir() {
            collect_files(&p, out)?;
        } else {
            out.push(p);
        }
    }
    Ok(())
}

fn normalize_absolute(path: &Path) -> io::Result<PathBuf> {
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
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    Ok(out)
}

fn is_inside(root: &Path, file: &Path) -> bool {
    let r = root
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_lowercase();
    let f = file
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_lowercase();
    if r == f {
        return true;
    }
    f.strip_prefix(&r)
        .is_some_and(|rest| rest.starts_with('\\') || rest.starts_with('/'))
}

#[cfg(windows)]
fn is_link(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FindClose, FindFirstFileW, GetFileAttributesW,
        INVALID_FILE_ATTRIBUTES, WIN32_FIND_DATAW,
    };

    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

    let s = path.to_string_lossy();
    let trimmed = s.trim_end_matches(['\\', '/']);
    if trimmed.len() <= 2 && trimmed.ends_with(':') {
        return false;
    }
    let wide: Vec<u16> = Path::new(trimmed)
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
        return false;
    }
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE {
        return false;
    }
    unsafe {
        FindClose(handle);
    }
    data.dwReserved0 == IO_REPARSE_TAG_SYMLINK || data.dwReserved0 == IO_REPARSE_TAG_MOUNT_POINT
}

#[cfg(not(windows))]
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn no_links(path: &Path) -> io::Result<()> {
    let abs = normalize_absolute(path)?;
    let mut cur = Some(abs.as_path());
    while let Some(p) = cur {
        if is_link(p) {
            return Err(io::Error::other("更新目标包含目录联接或符号链接。"));
        }
        cur = p.parent();
    }
    Ok(())
}

#[cfg(windows)]
fn wait_for_parent_exit(pid: u32, timeout_ms: u32) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

    const SYNCHRONIZE: u32 = 0x0010_0000;

    let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        // 进程已退出
        return Ok(());
    }
    let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
    unsafe {
        CloseHandle(handle);
    }
    if wait == WAIT_TIMEOUT {
        return Err(io::Error::other("管理器未退出，更新已取消。"));
    }
    if wait != WAIT_OBJECT_0 {
        return Ok(());
    }
    Ok(())
}

#[cfg(not(windows))]
fn wait_for_parent_exit(_pid: u32, _timeout_ms: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn acquire_exclusive_lock(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
}

#[cfg(not(windows))]
fn acquire_exclusive_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(path)
}

#[cfg(windows)]
fn show_error_dialog(title: &str, message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let title_w: Vec<u16> = OsStr::new(title)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let msg_w: Vec<u16> = OsStr::new(message)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            msg_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_error_dialog(_title: &str, _message: &str) {}

fn starts_with_chinese(text: &str) -> bool {
    text.chars()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

fn explain_io(err: &io::Error) -> String {
    let message = err.to_string();
    let trimmed = message.trim();
    if starts_with_chinese(trimmed) {
        return trimmed.to_string();
    }
    let hint = match err.kind() {
        io::ErrorKind::PermissionDenied => "没有访问权限，请确认程序目录可写、文件未被占用。",
        io::ErrorKind::NotFound => "文件或目录不存在，可能已被移动或删除。",
        io::ErrorKind::InvalidInput => "更新参数无效。",
        _ => "文件读写失败，请确认管理器已关闭且目录可写。",
    };
    if trimmed.is_empty() {
        hint.to_string()
    } else {
        format!("{hint}（技术信息：{trimmed}）")
    }
}

fn default_home_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        return PathBuf::from(local).join("RenpyTranslator");
    }
    std::env::temp_dir().join("RenpyTranslator")
}

fn prune_tests(home: &Path) {
    let root = home.join("tests");
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let mut dirs: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let t = e
                .metadata()
                .ok()
                .and_then(|m| m.created().or_else(|_| m.modified()).ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (e.path(), t)
        })
        .collect();
    dirs.sort_by_key(|(_, created)| std::cmp::Reverse(*created));
    for (dir, _) in dirs.into_iter().skip(TEST_RETENTION) {
        let _ = fs::remove_dir_all(dir);
    }
}

const TEST_VERSION: &str = "1.2.3";

fn fixture_stage(stage: &Path) -> io::Result<()> {
    for (name, text) in [
        ("RenpyTranslator.exe", "new"),
        ("RenpyTranslator.Updater.exe", "new updater"),
        ("Resources/version.txt", TEST_VERSION),
        ("Resources/LICENSE", "test license"),
        ("Resources/config.default.json", r#"{"use_magpie":true,"base_url":"http://127.0.0.1:3425/v1"}"#),
        ("Resources/local-models.json", include_str!("../../../../../local-models.json")),
        ("Resources/skills/renpy-pretranslate/SKILL.md", "test skill"),
        ("Resources/game/zz_live_translator.rpy", "# translator"),
        ("Resources/game/zz_live_translator_demo.rpy", "# extra"),
        ("Resources/translations/packs.json", r#"{"schema_version":1,"packs":[{"name":"Demo","id":"demo","extra_scripts":["zz_live_translator_demo.rpy"]}]}"#),
        ("Resources/translations/demo/protected-names.json", "[]"),
        ("Resources/translations/demo/one.jsonl", r#"{"source":"Hello","translation":"你好"}"#),
        ("Resources/translations/demo/two.jsonl", r#"{"source":"World","translation":"世界"}"#),
    ] {
        let file = stage.join(name);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, text)?;
    }
    fixture_index(stage)
}

fn fixture_index(stage: &Path) -> io::Result<()> {
    let mut paths = Vec::new();
    collect_files(stage, &mut paths)?;
    let mut files = release::FileList::new();
    for path in paths {
        let name = path.strip_prefix(stage).unwrap().to_string_lossy().replace('\\', "/");
        if name != release::INDEX {
            files.insert(name, renpy_translator_core::install::sha256_hex_file(&path).map_err(io::Error::other)?);
        }
    }
    fs::write(stage.join(release::INDEX), serde_json::to_vec(&files)?)
}

fn run_self_test() -> bool {
    let home = default_home_dir();
    let root = home
        .join("tests")
        .join(format!("updater-{}", Uuid::new_v4().simple()));
    let mut log = Vec::<String>::new();

    let res: Result<(), String> = (|| {
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        prune_tests(&home);

        for (sub, broken) in [("success", false), ("failure", true)] {
            let dir = root.join(sub);
            let target = dir.join("target");
            let stage = dir.join("stage");
            fs::create_dir_all(target.join("Resources")).map_err(|e| e.to_string())?;
            fs::create_dir_all(stage.join("Resources")).map_err(|e| e.to_string())?;
            fs::write(target.join("RenpyTranslator.exe"), "old").map_err(|e| e.to_string())?;
            fs::write(target.join("Resources").join("obsolete.jsonl"), "old resource")
                .map_err(|e| e.to_string())?;
            fs::write(target.join("user-settings.txt"), "private").map_err(|e| e.to_string())?;
            fixture_stage(&stage).map_err(|e| e.to_string())?;
            if broken {
                fs::write(stage.join("unexpected.txt"), "reject").map_err(|e| e.to_string())?;
            }

            let args = vec![
                u32::MAX.to_string(),
                target.to_string_lossy().to_string(),
                stage.to_string_lossy().to_string(),
                TEST_VERSION.into(),
            ];
            let outcome = run_update(&args, true);
            if broken {
                if outcome.is_ok()
                    || fs::read_to_string(target.join("RenpyTranslator.exe")).unwrap_or_default()
                        != "old"
                    || !target.join("Resources").join("obsolete.jsonl").is_file()
                    || target.join(release::INDEX).is_file()
                {
                    return Err("Rollback failed".to_string());
                }
                log.push("PASS Update failure rolls back changed and deleted files".to_string());
            } else {
                if outcome.is_err()
                    || fs::read_to_string(target.join("RenpyTranslator.exe")).unwrap_or_default()
                        != "new"
                    || target.join("Resources").join("obsolete.jsonl").is_file()
                    || !target.join(release::INDEX).is_file()
                {
                    return Err("Replacement failed".to_string());
                }
                log.push(
                    "PASS Update replaces executable and removes obsolete bundled resources"
                        .to_string(),
                );
            }

            if fs::read_to_string(target.join("user-settings.txt")).unwrap_or_default() != "private"
            {
                return Err("Private data changed".to_string());
            }
            log.push("PASS Update preserves unrelated files".to_string());
        }
        Ok(())
    })();

    let _ = fs::create_dir_all(&home);
    match res {
        Ok(()) => {
            let _ = fs::write(home.join("updater-test.log"), log.join("\n") + "\n");
            true
        }
        Err(err) => {
            log.push(format!("FAIL {err}"));
            let _ = fs::write(home.join("updater-test.log"), log.join("\n") + "\n");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_or_mismatched_release_never_touches_target() {
        let root = std::env::temp_dir().join(format!("renpy-stage-test-{}", Uuid::new_v4().simple()));
        let stage = root.join("stage");
        let target = root.join("target");
        fs::create_dir_all(target.join("Resources")).unwrap();
        fs::write(target.join("RenpyTranslator.exe"), "old").unwrap();
        fs::write(target.join("Resources/config.default.json"), "keep").unwrap();
        fixture_stage(&stage).unwrap();
        let args = vec![u32::MAX.to_string(), target.display().to_string(), stage.display().to_string(), TEST_VERSION.into()];
        let reject = || {
            assert!(run_update(&args, true).is_err());
            assert_eq!(fs::read_to_string(target.join("RenpyTranslator.exe")).unwrap(), "old");
            assert_eq!(fs::read_to_string(target.join("Resources/config.default.json")).unwrap(), "keep");
            assert!(!root.join("previous").exists());
        };
        release::verify(&stage, TEST_VERSION).unwrap();
        assert!(release::verify(&stage, "1.2.4").is_err());
        for name in [
            release::INDEX, "RenpyTranslator.Updater.exe", "Resources/local-models.json",
            "Resources/config.default.json", "Resources/translations/packs.json",
            "Resources/game/zz_live_translator_demo.rpy", "Resources/translations/demo/protected-names.json",
            "Resources/translations/demo/two.jsonl",
        ] {
            let file = stage.join(name);
            let saved = fs::read(&file).unwrap();
            fs::remove_file(&file).unwrap();
            reject();
            // 即使错误打包时同步漏列，仍要检查必需文件和清单引用。
            if name != release::INDEX && !name.ends_with(".jsonl") {
                fixture_index(&stage).unwrap();
                reject();
            }
            fs::write(file, saved).unwrap();
            fixture_index(&stage).unwrap();
        }
        fs::write(stage.join("Resources/translations/demo/one.jsonl"), "bad").unwrap();
        reject();
        fixture_index(&stage).unwrap();
        reject();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restart_failure_reports_path_without_rolling_back() {
        let root = std::env::temp_dir().join(format!("renpy-restart-test-{}", Uuid::new_v4().simple()));
        let target = root.join("target");
        let stage = root.join("stage");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        let exe = "RenpyTranslator.exe";
        fs::write(target.join(exe), "old").unwrap();
        fixture_stage(&stage).unwrap();
        let args = vec![u32::MAX.to_string(), target.display().to_string(), stage.display().to_string(), TEST_VERSION.into()];
        let err = run_update_with_launcher(&args, true, |_| Err(io::Error::other("fixture"))).unwrap_err();
        assert!(err.contains("自动重启失败") && err.contains("previous"));
        assert_eq!(fs::read_to_string(target.join(exe)).unwrap(), "new");
        assert_eq!(fs::read_to_string(root.join("previous").join(exe)).unwrap(), "old");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn updater_replace_and_rollback_fixtures() {
        let root = std::env::temp_dir().join(format!("renpy-updater-test-{}", Uuid::new_v4().simple()));
        for (sub, broken) in [("success", false), ("failure", true)] {
            let dir = root.join(sub);
            let target = dir.join("target");
            let stage = dir.join("stage");
            fs::create_dir_all(target.join("Resources")).unwrap();
            fs::create_dir_all(stage.join("Resources")).unwrap();
            fs::write(target.join("RenpyTranslator.exe"), "old").unwrap();
            fs::write(target.join("Resources").join("obsolete.jsonl"), "old resource").unwrap();
            fs::write(target.join("user-settings.txt"), "private").unwrap();
            fixture_stage(&stage).unwrap();
            if broken {
                fs::write(stage.join("unexpected.txt"), "reject").unwrap();
            }
            let args = vec![
                u32::MAX.to_string(),
                target.to_string_lossy().to_string(),
                stage.to_string_lossy().to_string(),
                TEST_VERSION.into(),
            ];
            let res = run_update(&args, true);
            if broken {
                assert!(res.is_err());
                assert_eq!(fs::read_to_string(target.join("RenpyTranslator.exe")).unwrap(), "old");
                assert!(target.join("Resources").join("obsolete.jsonl").is_file());
                assert!(!target.join(release::INDEX).is_file());
            } else {
                assert!(res.is_ok(), "unexpected error: {:?}", res);
                assert_eq!(fs::read_to_string(target.join("RenpyTranslator.exe")).unwrap(), "new");
                assert!(!target.join("Resources").join("obsolete.jsonl").is_file());
                assert!(target.join(release::INDEX).is_file());
            }
            assert_eq!(fs::read_to_string(target.join("user-settings.txt")).unwrap(), "private");
        }
        let _ = fs::remove_dir_all(&root);
    }
}
