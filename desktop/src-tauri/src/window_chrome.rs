use tauri::WebviewWindow;

/// 持有单实例命名互斥体句柄，进程存活期间不释放。
#[cfg(windows)]
pub struct SingleInstanceGuard(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(not(windows))]
pub struct SingleInstanceGuard;

/// 获取与 Inno Setup AppMutex 一致的单实例互斥体 Local\RenpyTranslator.Desktop。
#[cfg(windows)]
pub fn acquire_single_instance_mutex() -> Option<SingleInstanceGuard> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = OsStr::new("Local\\RenpyTranslator.Desktop")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if handle.is_null() {
        return None;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(handle);
        }
        return None;
    }
    Some(SingleInstanceGuard(handle))
}

#[cfg(not(windows))]
pub fn acquire_single_instance_mutex() -> Option<SingleInstanceGuard> {
    Some(SingleInstanceGuard)
}

/// 二次启动时尝试把已有主窗口置前；排除对话框/资源管理器同名窗口，UIPI 拦截或找不到窗口时弹出中文提示。
#[cfg(windows)]
pub fn focus_existing_window() {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowTextW, IsIconic, MB_ICONINFORMATION, MB_OK,
        MessageBoxW, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };

    struct SearchCtx {
        target_title: String,
        found: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam as *mut SearchCtx) };
        let mut title_buf = [0u16; 256];
        let title_len = unsafe { GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32) };
        if title_len <= 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&title_buf[..title_len as usize]);
        if title != ctx.target_title {
            return 1;
        }
        let mut class_buf = [0u16; 128];
        let class_len = unsafe { GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32) };
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };
        // 跳过系统对话框（如 MessageBoxW `#32770`）与资源管理器文件夹窗口，避免误操作同名窗口。
        if matches!(
            class_name.as_str(),
            "#32770" | "CabinetWClass" | "ExplorerWClass"
        ) {
            return 1;
        }
        ctx.found = hwnd;
        0
    }

    let mut ctx = SearchCtx {
        target_title: "Ren'Py 汉化管理器".to_string(),
        found: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_proc), (&mut ctx as *mut SearchCtx) as LPARAM);
    }

    if !ctx.found.is_null() {
        let fg_ok = unsafe {
            // 窗口开启本地模型进入托盘后处于隐藏态（WS_VISIBLE == 0），必须先 SW_SHOW 再置前。
            let _ = ShowWindow(ctx.found, SW_SHOW);
            if IsIconic(ctx.found) != 0 {
                let _ = ShowWindow(ctx.found, SW_RESTORE);
            }
            SetForegroundWindow(ctx.found) != 0
        };
        if fg_ok {
            return;
        }
    }

    let title: Vec<u16> = OsStr::new("Ren'Py 汉化管理器")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let msg: Vec<u16> = OsStr::new("汉化管理器已经运行，请使用已有窗口（或点击右下角系统托盘图标）。")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            msg.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

#[cfg(not(windows))]
pub fn focus_existing_window() {}

#[cfg(windows)]
pub fn show_fatal_dialog(title: &str, message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK};
    message_box(title, message, MB_OK | MB_ICONERROR);
}

#[cfg(windows)]
pub fn offer_webview2_download() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONWARNING, MB_YESNO};
    const URL: &str = "https://developer.microsoft.com/microsoft-edge/webview2/#download";
    let answer = message_box(
        "Ren'Py 汉化管理器",
        "未检测到可用的 Microsoft Edge WebView2 运行时。是否前往微软官网下载？\n\n安装 Evergreen 运行时后，请重新启动管理器或重试安装。",
        MB_YESNO | MB_ICONWARNING,
    );
    if answer == IDYES && tauri_plugin_opener::open_url(URL, None::<&str>).is_err() {
        show_fatal_dialog("WebView2 运行时", &format!("请在浏览器中打开微软官方下载页：\n{URL}"));
    }
}

#[cfg(windows)]
fn message_box(title: &str, message: &str, flags: u32) -> i32 {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW;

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
            flags,
        )
    }
}

#[cfg(not(windows))]
pub fn show_fatal_dialog(_title: &str, _message: &str) {}

/// 应用 Windows 10/11 原生 DWM 深浅色、圆角与 1px 外框描边，保持无边框窗口的原生系统质感。
#[cfg(windows)]
pub fn apply_dwm_chrome(window: &WebviewWindow, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;

    const DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1: u32 = 19;
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: i32 = 2;

    // 与前端 CSS 外框描边令牌一致（COLORREF 格式为 0x00BBGGRR）
    const DARK_BORDER_COLORREF: u32 = 0x0035_2C29; // #292C35 (--border)
    const LIGHT_BORDER_COLORREF: u32 = 0x00DD_D3CD; // #CDD3DD (--border-strong)

    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let hwnd_raw = hwnd.0;
    let use_dark: i32 = if dark { 1 } else { 0 };
    unsafe {
        if DwmSetWindowAttribute(
            hwnd_raw,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&use_dark as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        ) != 0
        {
            let _ = DwmSetWindowAttribute(
                hwnd_raw,
                DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1,
                (&use_dark as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
        }

        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd_raw,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );

        let border = if dark {
            DARK_BORDER_COLORREF
        } else {
            LIGHT_BORDER_COLORREF
        };
        let _ = DwmSetWindowAttribute(
            hwnd_raw,
            DWMWA_BORDER_COLOR,
            (&border as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(windows))]
pub fn apply_dwm_chrome(_window: &WebviewWindow, _dark: bool) {}
