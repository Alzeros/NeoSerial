//! Windows 宿主环境探针（OS 版本、DXGI 显卡/WARP、PerMonitorV2 DPI、内嵌图标校验与异常捕获）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use neoserial_core::diagnostics::{DisplayDiagInfo, GpuAdapterDiagInfo, HostEnvironmentInfo};

/// 采集当前 Windows 宿主的脱敏运行环境快照（不含用户名、主机名或路径）。
pub fn collect_environment_info(
    channel: &str,
    single_instance_id: &str,
    tray_active: bool,
    displays: Vec<DisplayDiagInfo>,
) -> HostEnvironmentInfo {
    HostEnvironmentInfo {
        channel: channel.to_string(),
        windows_version: windows_version_string(),
        dpi_awareness: dpi_awareness_string(),
        displays,
        gpu_adapters: enumerate_gpu_adapters(),
        single_instance_id: single_instance_id.to_string(),
        tray_active,
    }
}

/// 读取精确 Windows 版本号（动态调用 `ntdll!RtlGetVersion`，不受清单版本伪装影响）。
#[cfg(windows)]
pub fn windows_version_string() -> String {
    use windows::core::w;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    #[repr(C)]
    struct RtlOsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }

    type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;

    unsafe {
        if let Ok(ntdll) = GetModuleHandleW(w!("ntdll.dll")) {
            if let Some(proc) = GetProcAddress(ntdll, windows::core::s!("RtlGetVersion")) {
                let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc);
                let mut info = RtlOsVersionInfoW {
                    dw_os_version_info_size: std::mem::size_of::<RtlOsVersionInfoW>() as u32,
                    dw_major_version: 0,
                    dw_minor_version: 0,
                    dw_build_number: 0,
                    dw_platform_id: 0,
                    sz_csd_version: [0; 128],
                };
                if rtl_get_version(&mut info) == 0 {
                    let family = if info.dw_major_version == 10 && info.dw_build_number >= 22000 {
                        "Windows 11"
                    } else if info.dw_major_version == 10 {
                        "Windows 10"
                    } else {
                        "Windows"
                    };
                    return format!(
                        "{family} ({}.{}.{})",
                        info.dw_major_version, info.dw_minor_version, info.dw_build_number
                    );
                }
            }
        }
    }
    "Windows (unknown)".into()
}

#[cfg(not(windows))]
pub fn windows_version_string() -> String {
    std::env::consts::OS.into()
}

/// 检测当前进程 DPI 感知模式（确认 `gpui 0.3.0` 内嵌清单提供的 PerMonitorV2 是否生效）。
#[cfg(windows)]
pub fn dpi_awareness_string() -> String {
    use windows::Win32::UI::HiDpi::{
        AreDpiAwarenessContextsEqual, GetThreadDpiAwarenessContext,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, DPI_AWARENESS_CONTEXT_UNAWARE,
    };

    unsafe {
        let ctx = GetThreadDpiAwarenessContext();
        if AreDpiAwarenessContextsEqual(ctx, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).as_bool() {
            "PerMonitorV2".into()
        } else if AreDpiAwarenessContextsEqual(ctx, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE)
            .as_bool()
        {
            "PerMonitor".into()
        } else if AreDpiAwarenessContextsEqual(ctx, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE).as_bool() {
            "System".into()
        } else if AreDpiAwarenessContextsEqual(ctx, DPI_AWARENESS_CONTEXT_UNAWARE).as_bool() {
            "Unaware".into()
        } else {
            "Other".into()
        }
    }
}

#[cfg(not(windows))]
pub fn dpi_awareness_string() -> String {
    "N/A".into()
}

/// 枚举 DXGI 显卡适配器（区分硬件显卡与 WARP 软件回退，用于 R01/R02 支持矩阵与诊断导出）。
#[cfg(windows)]
pub fn enumerate_gpu_adapters() -> Vec<GpuAdapterDiagInfo> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };

    let mut out = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return out;
    };
    let mut index = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
        index += 1;
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..end]);
            let software = (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0;
            let dedicated_video_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
            out.push(GpuAdapterDiagInfo {
                name,
                software,
                dedicated_video_mb,
            });
        }
    }
    out
}

#[cfg(not(windows))]
pub fn enumerate_gpu_adapters() -> Vec<GpuAdapterDiagInfo> {
    Vec::new()
}

/// 检查当前可执行文件是否包含资源 ID=1 的 Windows 图标（与 GPUI `load_icon()` 对齐）。
#[cfg(windows)]
pub fn has_embedded_app_icon() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        LoadImageW, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED,
    };

    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return false;
        };
        LoadImageW(
            Some(module.into()),
            PCWSTR(1 as _),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
        .is_ok_and(|h| !h.0.is_null())
    }
}

#[cfg(not(windows))]
pub fn has_embedded_app_icon() -> bool {
    false
}

/// 切换指定 GPUI 窗口的 Windows 置顶状态（Always-on-Top）。
#[cfg(windows)]
pub fn set_window_always_on_top(window: &gpui_kit::gpui::Window, topmost: bool) -> bool {
    use raw_window_handle::RawWindowHandle;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };

    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return false;
    };
    let hwnd = HWND(win32.hwnd.get() as *mut _);
    let insert_after = if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .is_ok()
    }
}

#[cfg(not(windows))]
pub fn set_window_always_on_top(_window: &gpui_kit::gpui::Window, _topmost: bool) -> bool {
    false
}

/// 安装 best-effort Windows 未处理异常过滤器：
/// - 发生未捕获 SEH 崩溃时落盘脱敏 `crash-<ts>-<pid>.json`（异常码、指令地址、进程与线程 ID）；
/// - 若显式设置 `NEOSERIAL_GPUI_ENABLE_MINIDUMP=1`，再尽力动态加载 `dbghelp.dll` 写 `.dmp`，
///   绝不以进程内 minidump 失败影响崩溃记录。
#[cfg(windows)]
pub fn install_unhandled_exception_filter(panics_dir: PathBuf) {
    use windows::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter;

    static CRASH_DIR: OnceLock<PathBuf> = OnceLock::new();
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static IN_CRASH: AtomicBool = AtomicBool::new(false);

    let _ = CRASH_DIR.set(panics_dir);
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }

    unsafe extern "system" fn exception_filter(
        info: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
    ) -> i32 {
        use windows::Win32::System::Diagnostics::Debug::EXCEPTION_CONTINUE_SEARCH;
        use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};

        if IN_CRASH.swap(true, Ordering::SeqCst) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        if let Some(dir) = CRASH_DIR.get() {
            let _ = std::fs::create_dir_all(dir);
            let pid = unsafe { GetCurrentProcessId() };
            let tid = unsafe { GetCurrentThreadId() };
            let (code, addr) = if !info.is_null() {
                let rec = unsafe { (*info).ExceptionRecord };
                if !rec.is_null() {
                    unsafe {
                        (
                            (*rec).ExceptionCode.0 as u32,
                            (*rec).ExceptionAddress as usize,
                        )
                    }
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            };
            let ts = chrono::Local::now().to_rfc3339();
            let stamp = neoserial_core::util::time_fmt::now_local_compact();
            let json_path = dir.join(format!("crash-{stamp}-{pid}.json"));
            let payload = serde_json::json!({
                "kind": "unhandled_exception",
                "ts": ts,
                "app_version": env!("CARGO_PKG_VERSION"),
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "pid": pid,
                "tid": tid,
                "exception_code": format!("0x{code:08X}"),
                "exception_address": format!("0x{addr:016X}"),
            });
            if let Ok(text) = serde_json::to_string_pretty(&payload) {
                if std::fs::write(&json_path, text).is_ok() {
                    neoserial_core::diagnostics::prune_crash_records(dir);
                }
            }
            if std::env::var("NEOSERIAL_GPUI_ENABLE_MINIDUMP").as_deref() == Ok("1") {
                let dump_path = dir.join(format!("crash-{stamp}-{pid}.dmp"));
                try_write_minidump(&dump_path, pid, tid, info);
            }
        }
        EXCEPTION_CONTINUE_SEARCH
    }

    unsafe {
        let _ = SetUnhandledExceptionFilter(Some(exception_filter));
    }
}

#[cfg(windows)]
fn try_write_minidump(
    dump_path: &std::path::Path,
    pid: u32,
    tid: u32,
    exception_pointers: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) {
    use std::os::windows::io::AsRawHandle;
    use windows::core::{s, w};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Threading::GetCurrentProcess;

    #[repr(C)]
    struct MiniDumpExceptionInformation {
        thread_id: u32,
        exception_pointers: *const std::ffi::c_void,
        client_pointers: i32,
    }

    type MiniDumpWriteDumpFn = unsafe extern "system" fn(
        hprocess: HANDLE,
        process_id: u32,
        hfile: HANDLE,
        dump_type: u32,
        exception_param: *const MiniDumpExceptionInformation,
        user_stream_param: *const std::ffi::c_void,
        callback_param: *const std::ffi::c_void,
    ) -> i32;

    let Ok(file) = std::fs::File::create(dump_path) else {
        return;
    };
    unsafe {
        let Ok(dbghelp) = LoadLibraryW(w!("dbghelp.dll")) else {
            return;
        };
        let Some(proc) = GetProcAddress(dbghelp, s!("MiniDumpWriteDump")) else {
            return;
        };
        let write_dump: MiniDumpWriteDumpFn = std::mem::transmute(proc);
        let exc_info = MiniDumpExceptionInformation {
            thread_id: tid,
            exception_pointers: exception_pointers as *const std::ffi::c_void,
            client_pointers: 0,
        };
        // MiniDumpNormal = 0x00000000
        let ok = write_dump(
            GetCurrentProcess(),
            pid,
            HANDLE(file.as_raw_handle()),
            0,
            if exception_pointers.is_null() {
                std::ptr::null()
            } else {
                &exc_info
            },
            std::ptr::null(),
            std::ptr::null(),
        );
        drop(file);
        if ok == 0 {
            let _ = std::fs::remove_file(dump_path);
        }
    }
}

#[cfg(not(windows))]
pub fn install_unhandled_exception_filter(_panics_dir: PathBuf) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_windows_version_dpi_and_gpu_info() {
        let ver = windows_version_string();
        assert!(!ver.is_empty());
        let dpi = dpi_awareness_string();
        assert!(!dpi.is_empty());
        #[cfg(windows)]
        {
            assert!(ver.starts_with("Windows"), "实际版本: {ver}");
            let gpus = enumerate_gpu_adapters();
            assert!(!gpus.is_empty(), "应至少检测到一个 DXGI 适配器或 WARP");
        }
    }
}
