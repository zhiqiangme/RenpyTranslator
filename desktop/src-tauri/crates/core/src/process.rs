use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::validate_game_root;
use crate::fs_guard::no_links;
use crate::local_model::job_object::{is_pid_alive_with_time, process_creation_time};
use crate::packs::IGNORED_LAUNCHER_STEMS;
use crate::{CoreError, CoreResult};

#[derive(Clone, Debug)]
pub struct RunningProcess {
    pub pid: u32,
    pub parent_pid: u32,
    pub exe_path: PathBuf,
}

fn normalize_windows_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// 判断可执行文件路径是否属于 Magpie 桌面版（有界面 GUI 客户端）。
pub fn is_magpie_desktop_exe(path: &Path, local_app_data: Option<&Path>) -> bool {
    let Some(lad) = local_app_data else {
        return false;
    };
    let desktop_dir = format!("{}\\programs\\magpie", normalize_windows_path(lad));
    let norm = normalize_windows_path(path);
    norm == format!("{desktop_dir}\\magpie.exe") || norm == format!("{desktop_dir}\\magpie-bun.exe")
}

/// 桌面版的 magpie.com 会转调同目录的 magpie.exe。只有另行启动的客户端
/// 才需要保留这棵网关进程树，不能把 web 子进程或插件运行时当成客户端。
pub fn magpie_gateway_shared_with_desktop(
    running: &[RunningProcess],
    pid: u32,
    local_app_data: Option<&Path>,
) -> bool {
    let Some(gateway) = running.iter().find(|p| p.pid == pid) else {
        return false;
    };
    let path = normalize_windows_path(&gateway.exe_path);
    let desktop = if let Some(dir) = path.strip_suffix("\\magpie.com") {
        format!("{dir}\\magpie.exe")
    } else if path.ends_with("\\magpie.exe")
        && is_magpie_desktop_exe(&gateway.exe_path, local_app_data)
    {
        path
    } else {
        // WinGet 和独立便携 CLI 仍按原有托管策略清理。
        return false;
    };
    running.iter().any(|candidate| {
        if candidate.pid == pid || normalize_windows_path(&candidate.exe_path) != desktop {
            return false;
        }
        let mut parent = candidate.parent_pid;
        // 父 PID 可能已复用，限制回溯次数以防进程快照出现环。
        for _ in 0..running.len() {
            if parent == pid {
                return false;
            }
            let Some(proc) = running.iter().find(|p| p.pid == parent) else {
                break;
            };
            parent = proc.parent_pid;
        }
        true
    })
}

/// 判断可执行文件路径是否属于 Magpie CLI（无界面版），同时避开同名窗口缩放软件与 Magpie 桌面版。
pub fn is_magpie_cli_exe(
    path: &Path,
    local_app_data: Option<&Path>,
    desktop_running: bool,
) -> bool {
    let Some(file_name) = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
    else {
        return false;
    };
    if matches!(
        file_name.as_str(),
        "magpie-cli-windows-amd64.exe" | "magpie-cli-windows-arm64.exe"
    ) {
        return true;
    }
    let Some(lad) = local_app_data else {
        return false;
    };
    let norm = normalize_windows_path(path);
    let lad_norm = normalize_windows_path(lad);
    let winget_prefix = format!("{lad_norm}\\microsoft\\winget\\packages\\yetone.magpie.cli_");
    if norm.starts_with(&winget_prefix)
        && matches!(
            file_name.as_str(),
            "magpie.exe" | "magpie-cli-windows-amd64.exe" | "magpie-cli-windows-arm64.exe"
        )
    {
        return true;
    }
    // 桌面版运行时其自身也会拉起 magpie.com，仅在桌面版未运行时将独立的 magpie.com 视为无界面 CLI。
    if !desktop_running && norm == format!("{lad_norm}\\programs\\magpie\\magpie.com") {
        return true;
    }
    false
}

/// 枚举当前所有可读取镜像路径的运行中进程。
#[cfg(windows)]
pub fn snapshot_running_processes() -> Vec<RunningProcess> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }

    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

    let mut results = Vec::new();
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
    let mut buf = vec![0u16; 32768];

    while ok != 0 {
        let pid = entry.th32ProcessID;
        let parent_pid = entry.th32ParentProcessID;
        if pid > 4 {
            let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if !proc_handle.is_null() {
                let mut len = buf.len() as u32;
                let queried = unsafe {
                    QueryFullProcessImageNameW(proc_handle, 0, buf.as_mut_ptr(), &mut len)
                };
                unsafe {
                    CloseHandle(proc_handle);
                }
                if queried != 0 && len > 0 {
                    let exe_path = PathBuf::from(OsString::from_wide(&buf[..len as usize]));
                    results.push(RunningProcess {
                        pid,
                        parent_pid,
                        exe_path,
                    });
                }
            }
        }
        ok = unsafe { Process32NextW(snapshot, &mut entry) };
    }

    unsafe {
        CloseHandle(snapshot);
    }
    results
}

#[cfg(not(windows))]
pub fn snapshot_running_processes() -> Vec<RunningProcess> {
    Vec::new()
}

/// 崩溃恢复只能操作上次实际记录的实例。进程名仅用于排除误认，不能证明归属。
pub fn tracked_magpie_cli(
    local_app_data: Option<&Path>,
    tracked_pid: Option<(u32, Option<u64>)>,
) -> Option<(u32, u64)> {
    let (pid, Some(created)) = tracked_pid? else { return None };
    let procs = snapshot_running_processes();
    let desktop_running = magpie_gateway_shared_with_desktop(&procs, pid, local_app_data);
    let candidate = procs.iter().find(|p| p.pid == pid)?;
    if is_magpie_cli_exe(&candidate.exe_path, local_app_data, desktop_running)
        && process_creation_time(pid) == Some(created)
        && is_pid_alive_with_time(pid, Some(created))
    {
        Some((pid, created))
    } else {
        None
    }
}

/// 终止指定 PID 及其子进程树；若提供 expected_creation_time，会校验创建时间防止误杀 PID 复用后的进程。
#[cfg(windows)]
pub fn terminate_process_tree(pid: u32, expected_creation_time: Option<u64>) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
        WaitForSingleObject,
    };

    const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;

    let self_pid = std::process::id();
    if pid <= 4 || pid == self_pid || !is_pid_alive_with_time(pid, expected_creation_time) {
        return false;
    }

    let mut children_by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot != INVALID_HANDLE_VALUE {
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
        while ok != 0 {
            if entry.th32ProcessID > 4 && entry.th32ProcessID != self_pid {
                children_by_parent
                    .entry(entry.th32ParentProcessID)
                    .or_default()
                    .push(entry.th32ProcessID);
            }
            ok = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        unsafe {
            CloseHandle(snapshot);
        }
    }

    let mut descendants = Vec::new();
    let mut visited = HashSet::from([pid]);
    let mut queue = VecDeque::from([pid]);
    while let Some(current) = queue.pop_front() {
        if let Some(children) = children_by_parent.get(&current) {
            for &child in children {
                if visited.insert(child) {
                    descendants.push(child);
                    queue.push_back(child);
                }
            }
        }
    }

    // 先结束子进程，再结束根进程。
    for child_pid in descendants.into_iter().rev() {
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, child_pid) };
        if !handle.is_null() {
            unsafe {
                TerminateProcess(handle, 0);
                CloseHandle(handle);
            }
        }
    }

    if !is_pid_alive_with_time(pid, expected_creation_time) {
        return false;
    }
    let handle = unsafe {
        OpenProcess(
            PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return false;
    }
    let terminated = unsafe { TerminateProcess(handle, 0) != 0 };
    if terminated {
        unsafe {
            WaitForSingleObject(handle, 500);
        }
    }
    unsafe {
        CloseHandle(handle);
    }
    terminated
}

#[cfg(not(windows))]
pub fn terminate_process_tree(_pid: u32, _expected_creation_time: Option<u64>) -> bool {
    false
}

fn has_running_process(game_root: &Path) -> bool {
    snapshot_running_processes()
        .iter()
        .any(|proc_info| crate::fs_guard::is_inside(game_root, &proc_info.exe_path))
}

/// 确认目标游戏目录内没有正在运行的可执行进程，防止改写文件时产生冲突或锁定失败。
pub fn ensure_stopped(game_root: &Path) -> CoreResult<()> {
    if has_running_process(game_root) {
        return Err(CoreError::user("请先关闭该游戏，再修改汉化文件。"));
    }
    Ok(())
}

/// 只启动根目录内与 Ren'Py 启动脚本配套的程序，避免误选卸载器或补丁工具。
pub fn game_launch_command(root: &str) -> CoreResult<Command> {
    let root = validate_game_root(root)?;
    let mut launcher = None;
    for entry in std::fs::read_dir(&root)? {
        let entry = entry?;
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        // 部分发行包同时提供 Foo.exe 和 Foo-32.exe，两者共用 Foo.py。
        let base = match stem.strip_suffix("-32") {
            Some(base) if root.join(format!("{base}.exe")).is_file() => continue,
            Some(base) if !path.with_extension("py").is_file() => base,
            _ => stem,
        };
        if IGNORED_LAUNCHER_STEMS.contains(&base.to_ascii_lowercase().as_str()) {
            continue;
        }
        if !["py", "sh"]
            .iter()
            .any(|ext| root.join(format!("{base}.{ext}")).is_file())
        {
            continue;
        }
        if launcher.replace(path).is_some() {
            return Err(CoreError::user(
                "找到多个游戏启动程序，请打开游戏目录手动选择。",
            ));
        }
    }
    let exe = launcher.ok_or_else(|| {
        CoreError::user("未找到与 .py 或 .sh 启动脚本配套的游戏程序，请打开游戏目录手动启动。")
    })?;
    no_links(&exe)?;
    if has_running_process(&root) {
        return Err(CoreError::user(
            "该游戏目录下已有程序在运行，请先关闭后再启动。",
        ));
    }
    let mut command = Command::new(exe);
    command.current_dir(root);
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orphan_requires_recorded_pid_and_creation_time() {
        assert_eq!(tracked_magpie_cli(None, None), None);
        assert_eq!(tracked_magpie_cli(None, Some((123, None))), None);
        assert_eq!(tracked_magpie_cli(None, Some((std::process::id(), Some(1)))), None);
    }

    #[test]
    fn only_an_independent_client_from_the_same_install_shares_the_gateway() {
        let lad = Path::new("C:/Users/Test/AppData/Local");
        let install = lad.join("Programs/Magpie");
        let process = |pid, parent_pid, exe_path| RunningProcess {
            pid,
            parent_pid,
            exe_path,
        };
        let mut running = vec![
            process(10, 1, install.join("magpie.com")),
            process(11, 10, install.join("magpie.exe")),
            process(12, 11, install.join("magpie-bun.exe")),
            process(13, 1, PathBuf::from("C:/Tools/Magpie/Magpie.exe")),
            process(14, 1, PathBuf::from("C:/Tools/magpie-cli-windows-amd64.exe")),
        ];
        assert!(!magpie_gateway_shared_with_desktop(&running, 10, Some(lad)));
        running.push(process(15, 1, install.join("Magpie.EXE")));
        assert!(magpie_gateway_shared_with_desktop(&running, 10, Some(lad)));
        assert!(!magpie_gateway_shared_with_desktop(&running, 14, Some(lad)));
    }

    #[test]
    fn distinguishes_magpie_cli_from_desktop_and_unrelated_binaries() {
        let lad = Path::new(r"C:\Users\Test\AppData\Local");

        let desktop_gui = Path::new(r"C:\Users\Test\AppData\Local\Programs\magpie\magpie.exe");
        let desktop_bun = Path::new(r"C:\Users\Test\AppData\Local\Programs\magpie\magpie-bun.exe");
        let desktop_com = Path::new(r"C:\Users\Test\AppData\Local\Programs\magpie\magpie.com");
        let winget_cli = Path::new(
            r"C:\Users\Test\AppData\Local\Microsoft\WinGet\Packages\yetone.Magpie.CLI_Microsoft.Winget.Source_8wekyb3d8bbwe\magpie.exe",
        );
        let arch_cli = Path::new(r"D:\Tools\magpie-cli-windows-amd64.exe");
        let window_scaler = Path::new(r"C:\Tools\Magpie\Magpie.exe");

        assert!(is_magpie_desktop_exe(desktop_gui, Some(lad)));
        assert!(is_magpie_desktop_exe(desktop_bun, Some(lad)));
        assert!(!is_magpie_desktop_exe(winget_cli, Some(lad)));

        assert!(is_magpie_cli_exe(winget_cli, Some(lad), false));
        assert!(is_magpie_cli_exe(winget_cli, Some(lad), true));
        assert!(is_magpie_cli_exe(arch_cli, Some(lad), true));

        // 桌面版未运行时允许把独立的 magpie.com 识别为无界面 CLI；桌面版运行时排除。
        assert!(is_magpie_cli_exe(desktop_com, Some(lad), false));
        assert!(!is_magpie_cli_exe(desktop_com, Some(lad), true));

        // 绝不误杀 Magpie 桌面客户端或同名窗口缩放软件。
        assert!(!is_magpie_cli_exe(desktop_gui, Some(lad), false));
        assert!(!is_magpie_cli_exe(window_scaler, Some(lad), false));
    }
}
