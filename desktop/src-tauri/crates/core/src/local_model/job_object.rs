/// Windows Job Object 封装：将托管的 llama-server.exe 绑定到管理器进程生命周期，
/// 即使管理器崩溃或被任务管理器强杀，Windows 内核也会自动结束子进程、立即释放显存。
#[cfg(windows)]
pub struct ChildJobObject {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
unsafe impl Send for ChildJobObject {}
#[cfg(windows)]
unsafe impl Sync for ChildJobObject {}

#[cfg(windows)]
impl ChildJobObject {
    pub fn new() -> Option<Self> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        Some(Self { handle })
    }

    pub fn assign_pid(&self, pid: u32) -> bool {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };

        let proc_handle =
            unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if proc_handle.is_null() {
            return false;
        }
        let ok = unsafe { AssignProcessToJobObject(self.handle, proc_handle) };
        unsafe {
            CloseHandle(proc_handle);
        }
        ok != 0
    }

    /// 显式终结作业对象内的整棵进程树（包含 Basalt/Strata 的 Python 封装层与其拉起的原生推理子进程），
    /// 避免只杀直接子进程导致深层子进程残留占用显存。
    pub fn terminate(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        unsafe {
            TerminateJobObject(self.handle, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for ChildJobObject {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

#[cfg(not(windows))]
pub struct ChildJobObject;

#[cfg(not(windows))]
impl ChildJobObject {
    pub fn new() -> Option<Self> {
        Some(Self)
    }

    pub fn assign_pid(&self, _pid: u32) -> bool {
        true
    }

    pub fn terminate(&self) {}
}

/// 获取指定 PID 进程的创建时间（用于防止 PID 复用导致把新进程误认为旧游戏进程）。
#[cfg(windows)]
pub fn process_creation_time(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid <= 4 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut create = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = create;
    let mut kernel = create;
    let mut user = create;
    let ok = unsafe { GetProcessTimes(handle, &mut create, &mut exit, &mut kernel, &mut user) };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        return None;
    }
    Some(((create.dwHighDateTime as u64) << 32) | (create.dwLowDateTime as u64))
}

#[cfg(not(windows))]
pub fn process_creation_time(_pid: u32) -> Option<u64> {
    None
}

/// 检测指定 PID 的游戏进程是否仍然存活；若提供了 expected_creation_time，还会校验进程创建时间防 PID 复用。
#[cfg(windows)]
pub fn is_pid_alive_with_time(pid: u32, expected_creation_time: Option<u64>) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        WaitForSingleObject,
    };

    const STILL_ACTIVE: u32 = 259;
    const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;

    if pid <= 4 {
        return false;
    }
    // 优先申请 SYNCHRONIZE，用 WaitForSingleObject(0) 避免退出码恰好为 259 时被误判为存活。
    let mut has_sync = true;
    let mut handle =
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        has_sync = false;
        handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return false;
        }
    }

    if let Some(expected_ct) = expected_creation_time {
        let mut create = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = create;
        let mut kernel = create;
        let mut user = create;
        let ok =
            unsafe { GetProcessTimes(handle, &mut create, &mut exit, &mut kernel, &mut user) };
        if ok != 0 {
            let actual = ((create.dwHighDateTime as u64) << 32) | (create.dwLowDateTime as u64);
            if actual != expected_ct {
                unsafe {
                    CloseHandle(handle);
                }
                return false;
            }
        }
    }

    let alive = if has_sync {
        unsafe { WaitForSingleObject(handle, 0) == WAIT_TIMEOUT }
    } else {
        let mut exit_code: u32 = 0;
        let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
        ok != 0 && exit_code == STILL_ACTIVE
    };
    unsafe {
        CloseHandle(handle);
    }
    alive
}

#[cfg(not(windows))]
pub fn is_pid_alive_with_time(_pid: u32, _expected_creation_time: Option<u64>) -> bool {
    false
}

/// 检测指定 PID 的游戏进程是否仍然存活。
pub fn is_pid_alive(pid: u32) -> bool {
    is_pid_alive_with_time(pid, None)
}
