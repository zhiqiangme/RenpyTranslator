use serde::{Deserialize, Serialize};

use super::catalog::LocalModelPreset;
use super::{ModelFit, RuntimeBackend};

/// 给 Ren'Py 游戏画面与 Windows 桌面合成预留的显存安全余量（约 2 GB）。
pub const GAME_VRAM_HEADROOM_MB: u64 = 2048;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: String,
    pub vram_mb: u64,
    pub shared_mem_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HardwareInfo {
    pub cpu_name: String,
    pub cpu_threads: usize,
    pub total_ram_mb: u64,
    pub avail_ram_mb: u64,
    pub gpus: Vec<GpuInfo>,
    pub primary_gpu: Option<GpuInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HardwareRecommendation {
    pub recommended_backend: RuntimeBackend,
    pub recommended_model_id: String,
    pub usable_vram_mb: u64,
    pub summary: String,
}

pub fn detect_hardware() -> HardwareInfo {
    let cpu_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let cpu_name = detect_cpu_name();
    let (total_ram_mb, avail_ram_mb) = detect_memory_mb();
    let mut gpus = detect_gpus();

    // 按独立显存从大到小排序，双显卡笔记本优先选中独显。
    gpus.sort_by(|a, b| {
        b.vram_mb
            .cmp(&a.vram_mb)
            .then_with(|| b.shared_mem_mb.cmp(&a.shared_mem_mb))
    });
    let primary_gpu = gpus.first().cloned();

    HardwareInfo {
        cpu_name,
        cpu_threads,
        total_ram_mb,
        avail_ram_mb,
        gpus,
        primary_gpu,
    }
}

/// 根据本机显卡显存（扣除游戏余量）与内存容量，推荐最佳后端与英译中无审查模型档位。
pub fn recommend_for_hardware(
    hw: &HardwareInfo,
    models: &[LocalModelPreset],
) -> HardwareRecommendation {
    let primary_vram = hw.primary_gpu.as_ref().map(|g| g.vram_mb).unwrap_or(0);
    let usable_vram_mb = primary_vram.saturating_sub(GAME_VRAM_HEADROOM_MB);

    // 默认优先 Vulkan（体积极小且通吃 NVIDIA / AMD / Intel）；无独显或显存不足 3.5GB 回退 CPU。
    let recommended_backend = if primary_vram >= 3500 {
        RuntimeBackend::Vulkan
    } else {
        RuntimeBackend::Cpu
    };

    // 优先匹配清单中人工标定的显存推荐区间（兼容 8GB 卡 DXGI 实报 ~7950 MB 场景）；
    // 若未命中任何预设区间，再回退到“扣除 2GB 游戏显存余量后按体积挑选最高档”的估算逻辑。
    let ram_ok_fn = |m: &LocalModelPreset| hw.total_ram_mb == 0 || hw.total_ram_mb + 1024 >= m.min_ram_mb;
    let mut chosen = models
        .iter()
        .filter(|m| {
            let vram_band_ok = if primary_vram >= 3500 {
                primary_vram >= m.min_vram_mb
                    && primary_vram >= m.recommended_vram_min_mb
                    && primary_vram < m.recommended_vram_max_mb
            } else {
                m.min_vram_mb == 0
                    && primary_vram >= m.recommended_vram_min_mb
                    && primary_vram <= m.recommended_vram_max_mb
            };
            vram_band_ok && ram_ok_fn(m)
        })
        .max_by_key(|m| (m.recommended_vram_min_mb, m.size_bytes));

    if chosen.is_none() {
        chosen = models
            .iter()
            .filter(|m| {
                let vram_ok = if primary_vram >= 3500 {
                    let est_vram = estimate_runtime_vram_mb(m.size_bytes);
                    est_vram <= usable_vram_mb && primary_vram >= m.min_vram_mb
                } else {
                    m.min_vram_mb == 0
                };
                vram_ok && ram_ok_fn(m)
            })
            .max_by_key(|m| (m.size_bytes, m.min_vram_mb));
    }

    if chosen.is_none() {
        chosen = models.iter().min_by_key(|m| m.size_bytes);
    }

    let recommended_model_id = chosen.map(|m| m.id.clone()).unwrap_or_default();
    let model_name = chosen.map(|m| m.name.as_str()).unwrap_or("4B 轻量无审查模型");

    let summary = match &hw.primary_gpu {
        Some(gpu) if gpu.vram_mb >= 3500 => {
            let cuda_note = if gpu.vendor.eq_ignore_ascii_case("NVIDIA") {
                "（默认推荐轻量的 Vulkan 后端，也可按需切换 CUDA）"
            } else {
                "（推荐使用 Vulkan 通用 GPU 加速）"
            };
            format!(
                "检测到 {}（{:.1} GB 显存）与 {:.0} GB 内存，为游戏预留约 2 GB 显存后推荐「{}」{}。",
                gpu.name,
                gpu.vram_mb as f64 / 1024.0,
                hw.total_ram_mb as f64 / 1024.0,
                model_name,
                cuda_note
            )
        }
        Some(gpu) => format!(
            "检测到 {}（独立显存 {:.1} GB 偏小）与 {:.0} GB 内存，推荐以 CPU 模式运行轻量档「{}」。",
            gpu.name,
            gpu.vram_mb as f64 / 1024.0,
            hw.total_ram_mb as f64 / 1024.0,
            model_name
        ),
        None => format!(
            "未检测到独立显卡，系统内存约 {:.0} GB，推荐以 CPU 模式运行轻量档「{}」。",
            hw.total_ram_mb as f64 / 1024.0,
            model_name
        ),
    };

    HardwareRecommendation {
        recommended_backend,
        recommended_model_id,
        usable_vram_mb,
        summary,
    }
}

/// 估算 4K 上下文翻译时模型的显存占用（模型文件体积 + KV Cache 与运行开销约 700MB）。
pub fn estimate_runtime_vram_mb(size_bytes: u64) -> u64 {
    let model_mb = size_bytes / (1024 * 1024);
    model_mb.saturating_add(700)
}

/// 粗略判断本机是否具备 NVIDIA Blackwell（RTX 50 系列 / RTX PRO Blackwell / GB10 等）显卡，
/// 仅用于在 Basalt 界面展示温和提示，不用于强行阻断运行。
pub fn has_likely_blackwell_gpu(hw: &HardwareInfo) -> bool {
    hw.gpus.iter().any(|gpu| {
        if !gpu.vendor.eq_ignore_ascii_case("NVIDIA") {
            return false;
        }
        let lower = gpu.name.to_ascii_lowercase();
        lower.contains("blackwell")
            || lower.contains("rtx 50")
            || lower.contains("gb10")
            || lower.contains("b100")
            || lower.contains("b200")
            || lower.contains("rtx pro 6000")
            || lower.contains("rtx pro 5000")
            || lower.contains("rtx pro 4500")
            || lower.contains("rtx pro 4000")
    })
}

pub fn evaluate_model_fit(
    hw: &HardwareInfo,
    size_bytes: u64,
    is_recommended: bool,
) -> ModelFit {
    if is_recommended {
        return ModelFit::Recommended;
    }
    let primary_vram = hw.primary_gpu.as_ref().map(|g| g.vram_mb).unwrap_or(0);
    let est_mb = estimate_runtime_vram_mb(size_bytes);
    if primary_vram >= 3500 {
        let comfortable = primary_vram.saturating_sub(GAME_VRAM_HEADROOM_MB);
        if est_mb <= comfortable {
            ModelFit::FitsVram
        } else if est_mb <= primary_vram.saturating_add(2048)
            && hw.total_ram_mb >= est_mb.saturating_add(4096)
        {
            ModelFit::TightOffload
        } else {
            ModelFit::TooLarge
        }
    } else if hw.total_ram_mb >= est_mb.saturating_add(4096) {
        ModelFit::TightOffload
    } else {
        ModelFit::TooLarge
    }
}

#[cfg(windows)]
fn detect_cpu_name() -> String {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    let subkey: Vec<u16> = OsStr::new("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let value_name: Vec<u16> = OsStr::new("ProcessorNameString")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut hkey: HKEY = std::ptr::null_mut();
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if open_status != 0 {
        return "未知处理器".to_string();
    }

    let mut buf = [0u16; 256];
    let mut size_bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
    let mut reg_type: u32 = 0;
    let query_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            buf.as_mut_ptr().cast::<u8>(),
            &mut size_bytes,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }

    if query_status == 0 && reg_type == REG_SZ && size_bytes >= 2 {
        let len = (size_bytes as usize / 2).min(buf.len());
        let end = buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
        let text = String::from_utf16_lossy(&buf[..end]).trim().to_string();
        if !text.is_empty() {
            return text;
        }
    }
    "未知处理器".to_string()
}

#[cfg(not(windows))]
fn detect_cpu_name() -> String {
    "Unknown CPU".to_string()
}

#[cfg(windows)]
fn detect_memory_mb() -> (u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return (0, 0);
    }
    (
        status.ullTotalPhys / (1024 * 1024),
        status.ullAvailPhys / (1024 * 1024),
    )
}

#[cfg(not(windows))]
fn detect_memory_mb() -> (u64, u64) {
    (0, 0)
}

/// 通过 dxgi.dll 动态枚举物理显卡，获取准确 64 位独立显存（规避 WMI 4GB 截断问题）。
#[cfg(windows)]
fn detect_gpus() -> Vec<GpuInfo> {
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct DxgiAdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        adapter_luid: [u32; 2],
        flags: u32,
    }

    // IID_IDXGIFactory1: {770aae78-f26f-4dba-a829-253c83d1b387}
    const IID_IDXGIFACTORY1: Guid = Guid {
        data1: 0x770a_ae78,
        data2: 0xf26f,
        data3: 0x4dba,
        data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };
    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
    const MICROSOFT_VENDOR_ID: u32 = 0x1414;

    type CreateDxgiFactory1Fn =
        unsafe extern "system" fn(riid: *const Guid, pp_factory: *mut *mut c_void) -> i32;
    type ReleaseFn = unsafe extern "system" fn(this: *mut c_void) -> u32;
    type EnumAdapters1Fn = unsafe extern "system" fn(
        this: *mut c_void,
        adapter: u32,
        pp_adapter: *mut *mut c_void,
    ) -> i32;
    type GetDesc1Fn =
        unsafe extern "system" fn(this: *mut c_void, p_desc: *mut DxgiAdapterDesc1) -> i32;

    let dll_name: Vec<u16> = OsStr::new("dxgi.dll")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // 仅从 System32 加载系统 dxgi.dll，规避工作目录/ReShade/DXVK 代理 DLL 搜索顺序劫持。
    let module = unsafe {
        LoadLibraryExW(
            dll_name.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return Vec::new();
    }

    let mut result = Vec::new();
    let proc = unsafe { GetProcAddress(module, c"CreateDXGIFactory1".as_ptr().cast()) };
    if let Some(proc_fn) = proc {
        let create_factory: CreateDxgiFactory1Fn = unsafe { std::mem::transmute(proc_fn) };
        let mut factory: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { create_factory(&IID_IDXGIFACTORY1, &mut factory) };
        if hr >= 0 && !factory.is_null() {
            unsafe {
                let factory_vtable = *(factory as *const *const *const c_void);
                // IDXGIFactory1::EnumAdapters1 位于 vtable 索引 12（IUnknown 3 + IDXGIObject 4 + IDXGIFactory 5）。
                let enum_adapters1: EnumAdapters1Fn = std::mem::transmute(*factory_vtable.add(12));
                let factory_release: ReleaseFn = std::mem::transmute(*factory_vtable.add(2));

                let mut index: u32 = 0;
                loop {
                    let mut adapter: *mut c_void = std::ptr::null_mut();
                    let enum_hr = enum_adapters1(factory, index, &mut adapter);
                    if enum_hr < 0 || adapter.is_null() {
                        break;
                    }
                    index += 1;

                    let adapter_vtable = *(adapter as *const *const *const c_void);
                    // IDXGIAdapter1::GetDesc1 位于 vtable 索引 10（IUnknown 3 + IDXGIObject 4 + IDXGIAdapter 3）。
                    let get_desc1: GetDesc1Fn = std::mem::transmute(*adapter_vtable.add(10));
                    let adapter_release: ReleaseFn = std::mem::transmute(*adapter_vtable.add(2));

                    let mut desc: DxgiAdapterDesc1 = std::mem::zeroed();
                    if get_desc1(adapter, &mut desc) >= 0 {
                        let is_software = (desc.flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0
                            || desc.vendor_id == MICROSOFT_VENDOR_ID;
                        if !is_software {
                            let end = desc
                                .description
                                .iter()
                                .position(|&c| c == 0)
                                .unwrap_or(desc.description.len());
                            let name = String::from_utf16_lossy(&desc.description[..end])
                                .trim()
                                .to_string();
                            let vendor = match desc.vendor_id {
                                0x10DE => "NVIDIA",
                                0x1002 | 0x1022 => "AMD",
                                0x8086 => "Intel",
                                _ => "Other",
                            }
                            .to_string();
                            result.push(GpuInfo {
                                name,
                                vendor,
                                vram_mb: (desc.dedicated_video_memory as u64) / (1024 * 1024),
                                shared_mem_mb: (desc.shared_system_memory as u64) / (1024 * 1024),
                            });
                        }
                    }
                    adapter_release(adapter);
                }

                factory_release(factory);
            }
        }
    }

    unsafe {
        FreeLibrary(module);
    }
    result
}

#[cfg(not(windows))]
fn detect_gpus() -> Vec<GpuInfo> {
    Vec::new()
}
