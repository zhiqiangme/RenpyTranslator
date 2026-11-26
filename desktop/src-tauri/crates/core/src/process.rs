use std::path::Path;

use crate::{CoreError, CoreResult};

/// 确认目标游戏目录内没有正在运行的可执行进程，防止改写文件时产生冲突或锁定失败。
#[cfg(windows)]
pub fn ensure_stopped(game_root: &Path) -> CoreResult<()> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    use crate::fs_guard::is_inside;

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Ok(());
    }

    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

    let mut found_running = false;
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
    let mut buf = vec![0u16; 32768];

    while ok != 0 {
        let pid = entry.th32ProcessID;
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
                    if is_inside(game_root, &exe_path) {
                        found_running = true;
                        break;
                    }
                }
            }
        }
        ok = unsafe { Process32NextW(snapshot, &mut entry) };
    }

    unsafe {
        CloseHandle(snapshot);
    }

    if found_running {
        return Err(CoreError::user("请先关闭该游戏，再修改汉化文件。"));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn ensure_stopped(_game_root: &Path) -> CoreResult<()> {
    Ok(())
}
