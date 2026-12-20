//! Windows 原生系统托盘（独立消息线程 `Shell_NotifyIconW` + 动态右键菜单 + `WM_TASKBARCREATED` 恢复）。
//!
//! 关键工程设计：
//! - 独立 `"neoserial-tray"` 线程拥有隐藏顶层窗口（`WS_EX_TOOLWINDOW`），运行自己的 Win32 消息循环：
//!   右键弹出模态 `TrackPopupMenuEx` 时完全不阻塞 GPUI 主线程与 D3D11 渲染，也不影响串口收发。
//! - 监听 `RegisterWindowMessageW("TaskbarCreated")`：`explorer.exe` 重启后自动重挂托盘图标。
//! - 懒创建：轻量模式不创建托盘图标；开启后台模式立即显示，关闭或退出时调用 `NIM_DELETE` 干净移除。
//! - 图标直接加载可执行文件资源 `#1`（与 `build.rs` 和 GPUI 窗口图标共用），无资源时回退系统默认图标。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use neoserial_core::policy::tray::{format_tray_tooltip, port_from_menu_id, MenuEntry};

use super::HostEvent;

#[derive(Clone, Debug)]
struct TraySnapshot {
    visible: bool,
    tooltip: String,
    entries: Vec<MenuEntry>,
    pending_balloon: Option<(String, String)>,
}

/// 进程级托盘控制器（线程安全，可从 GPUI 主线程或后台安全调用）。
pub struct TrayController {
    state: Arc<Mutex<TraySnapshot>>,
    visible_flag: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    #[cfg(windows)]
    hwnd_raw: isize,
    thread: Option<JoinHandle<()>>,
}

impl TrayController {
    /// 启动托盘消息线程（`initial_visible = false` 时仅初始化隐藏消息窗，不显示托盘图标）。
    pub fn start(
        event_tx: async_channel::Sender<HostEvent>,
        initial_visible: bool,
    ) -> Result<Self, String> {
        let state = Arc::new(Mutex::new(TraySnapshot {
            visible: initial_visible,
            tooltip: format_tray_tooltip(&[]),
            entries: Vec::new(),
            pending_balloon: None,
        }));
        let visible_flag = Arc::new(AtomicBool::new(initial_visible));
        let stopped = Arc::new(AtomicBool::new(false));

        #[cfg(windows)]
        {
            start_windows(state, visible_flag, stopped, event_tx)
        }
        #[cfg(not(windows))]
        {
            let _ = event_tx;
            Ok(Self {
                state,
                visible_flag,
                stopped,
                thread: None,
            })
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible_flag.load(Ordering::SeqCst)
    }

    /// 切换托盘显隐（后台模式开/关时实时生效）。
    pub fn set_visible(&self, visible: bool) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        self.visible_flag.store(visible, Ordering::SeqCst);
        if let Ok(mut s) = self.state.lock() {
            s.visible = visible;
        }
        #[cfg(windows)]
        self.post_sync();
    }

    /// 刷新悬停文案与动态端口菜单项。
    pub fn update(&self, tooltip: String, entries: Vec<MenuEntry>) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(mut s) = self.state.lock() {
            s.tooltip = tooltip;
            s.entries = entries;
        }
        #[cfg(windows)]
        self.post_sync();
    }

    /// 通过托盘气球/通知中心展示系统提示（作为 Windows Toast 失败或零窗状态下的可靠兜底）。
    pub fn show_balloon(&self, title: String, body: String) {
        if self.stopped.load(Ordering::SeqCst) || !self.is_visible() {
            return;
        }
        if let Ok(mut s) = self.state.lock() {
            s.pending_balloon = Some((title, body));
        }
        #[cfg(windows)]
        self.post_balloon();
    }

    /// 优雅移除托盘图标并退出托盘线程（幂等）。
    pub fn shutdown(&mut self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        self.visible_flag.store(false, Ordering::SeqCst);
        #[cfg(windows)]
        if self.hwnd_raw != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(windows::Win32::Foundation::HWND(self.hwnd_raw as *mut _)),
                    WM_TRAY_QUIT,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
            self.hwnd_raw = 0;
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }

    #[cfg(windows)]
    fn post_sync(&self) {
        if self.hwnd_raw != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(windows::Win32::Foundation::HWND(self.hwnd_raw as *mut _)),
                    WM_TRAY_SYNC,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
    }

    #[cfg(windows)]
    fn post_balloon(&self) {
        if self.hwnd_raw != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(windows::Win32::Foundation::HWND(self.hwnd_raw as *mut _)),
                    WM_TRAY_BALLOON,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(windows)]
const WM_TRAY_CALLBACK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;
#[cfg(windows)]
const WM_TRAY_SYNC: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;
#[cfg(windows)]
const WM_TRAY_BALLOON: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 3;
#[cfg(windows)]
const WM_TRAY_QUIT: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 4;

#[cfg(windows)]
const CMD_NEW_WINDOW: u32 = 1001;
#[cfg(windows)]
const CMD_DIAGNOSTICS: u32 = 1002;
#[cfg(windows)]
const CMD_QUIT: u32 = 1003;
#[cfg(windows)]
const CMD_PORT_BASE: u32 = 2000;
#[cfg(windows)]
const TRAY_UID: u32 = 1;

#[cfg(windows)]
struct TrayWindowContext {
    state: Arc<Mutex<TraySnapshot>>,
    event_tx: async_channel::Sender<HostEvent>,
    taskbar_created_msg: u32,
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    owns_icon: bool,
    added: bool,
}

#[cfg(windows)]
fn start_windows(
    state: Arc<Mutex<TraySnapshot>>,
    visible_flag: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    event_tx: async_channel::Sender<HostEvent>,
) -> Result<TrayController, String> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<isize, String>>();
    let state_bg = Arc::clone(&state);

    let thread = std::thread::Builder::new()
        .name("neoserial-tray".into())
        .spawn(move || {
            run_tray_thread(state_bg, event_tx, ready_tx);
        })
        .map_err(|e| format!("创建托盘消息线程失败: {e}"))?;

    let hwnd_raw = ready_rx
        .recv()
        .map_err(|_| "托盘线程异常提前退出".to_string())??;

    Ok(TrayController {
        state,
        visible_flag,
        stopped,
        hwnd_raw,
        thread: Some(thread),
    })
}

#[cfg(windows)]
fn run_tray_thread(
    state: Arc<Mutex<TraySnapshot>>,
    event_tx: async_channel::Sender<HostEvent>,
    ready_tx: std::sync::mpsc::Sender<Result<isize, String>>,
) {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HINSTANCE, HWND};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetMessageW, RegisterClassW, RegisterWindowMessageW,
        TranslateMessage, MSG, WINDOW_STYLE, WNDCLASSW, WS_EX_TOOLWINDOW,
    };

    let hinstance = unsafe { GetModuleHandleW(None) }
        .map(HINSTANCE::from)
        .unwrap_or_default();
    let class_name = w!("NeoSerialGpuiTrayHost");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinstance,
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let (icon, owns_icon) = load_tray_icon(hinstance);
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let ctx = Box::new(TrayWindowContext {
        state,
        event_tx,
        taskbar_created_msg,
        icon,
        owns_icon,
        added: false,
    });
    let ctx_ptr = Box::into_raw(ctx);

    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            Some(ctx_ptr as *const _),
        )
    } {
        Ok(h) if !h.0.is_null() => h,
        Ok(_) => {
            unsafe { drop(Box::from_raw(ctx_ptr)) };
            let _ = ready_tx.send(Err("CreateWindowExW 返回空托盘句柄".into()));
            return;
        }
        Err(e) => {
            unsafe { drop(Box::from_raw(ctx_ptr)) };
            let _ = ready_tx.send(Err(format!("创建托盘宿主窗口失败: {e}")));
            return;
        }
    };

    // 初始同步显隐
    sync_tray_icon(hwnd, unsafe { &mut *ctx_ptr }, false);
    let _ = ready_tx.send(Ok(hwnd.0 as isize));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, Some(HWND::default()), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(windows)]
fn load_tray_icon(
    hinstance: windows::Win32::Foundation::HINSTANCE,
) -> (windows::Win32::UI::WindowsAndMessaging::HICON, bool) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, LoadIconW, LoadImageW, HICON, IDI_APPLICATION, IMAGE_ICON,
        LR_DEFAULTCOLOR, SM_CXSMICON, SM_CYSMICON,
    };

    let cx = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let cy = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
    if let Ok(handle) = unsafe {
        LoadImageW(
            Some(hinstance),
            PCWSTR(1 as _),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        )
    } {
        if !handle.0.is_null() {
            return (HICON(handle.0), true);
        }
    }
    let fallback = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
    (fallback, false)
}

#[cfg(windows)]
unsafe extern "system" fn tray_wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::Shell::{NIN_BALLOONUSERCLICK, Shell_NotifyIconW, NIM_DELETE};
    use windows::Win32::UI::WindowsAndMessaging::{
        CREATESTRUCTW, DefWindowProcW, DestroyIcon, DestroyWindow, GetWindowLongPtrW,
        PostQuitMessage, SetWindowLongPtrW, GWLP_USERDATA, WM_CONTEXTMENU, WM_LBUTTONUP,
        WM_NCCREATE, WM_NCDESTROY, WM_RBUTTONUP,
    };

    if msg == WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize) };
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TrayWindowContext;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let ctx = unsafe { &mut *ptr };

    if msg == ctx.taskbar_created_msg && ctx.taskbar_created_msg != 0 {
        ctx.added = false;
        sync_tray_icon(hwnd, ctx, true);
        return LRESULT(0);
    }

    match msg {
        WM_TRAY_SYNC => {
            sync_tray_icon(hwnd, ctx, false);
            return LRESULT(0);
        }
        WM_TRAY_BALLOON => {
            show_pending_balloon(hwnd, ctx);
            return LRESULT(0);
        }
        WM_TRAY_QUIT => {
            if ctx.added {
                let mut nid = make_base_nid(hwnd);
                let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &mut nid) };
                ctx.added = false;
            }
            let _ = unsafe { DestroyWindow(hwnd) };
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        WM_TRAY_CALLBACK => {
            let ev = (lparam.0 as u32) & 0xFFFF;
            match ev {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => {
                    let _ = ctx.event_tx.try_send(HostEvent::TrayFocusOrCreate);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    show_context_menu(hwnd, ctx);
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            if ctx.added {
                let mut nid = make_base_nid(hwnd);
                let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &mut nid) };
                ctx.added = false;
            }
            if ctx.owns_icon && !ctx.icon.0.is_null() {
                let _ = unsafe { DestroyIcon(ctx.icon) };
            }
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            return LRESULT(0);
        }
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(windows)]
fn make_base_nid(
    hwnd: windows::Win32::Foundation::HWND,
) -> windows::Win32::UI::Shell::NOTIFYICONDATAW {
    use windows::Win32::UI::Shell::NOTIFYICONDATAW;
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    }
}

#[cfg(windows)]
fn copy_wide_truncated(src: &str, dst: &mut [u16]) {
    dst.fill(0);
    if dst.len() <= 1 {
        return;
    }
    let max = dst.len() - 1;
    for (i, unit) in src.encode_utf16().take(max).enumerate() {
        dst[i] = unit;
    }
}

#[cfg(windows)]
fn sync_tray_icon(
    hwnd: windows::Win32::Foundation::HWND,
    ctx: &mut TrayWindowContext,
    force_add: bool,
) {
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    };

    let (visible, tooltip) = match ctx.state.lock() {
        Ok(s) => (s.visible, s.tooltip.clone()),
        Err(_) => return,
    };

    if visible {
        let mut nid = make_base_nid(hwnd);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        nid.hIcon = ctx.icon;
        copy_wide_truncated(&tooltip, &mut nid.szTip);
        if !ctx.added || force_add {
            if unsafe { Shell_NotifyIconW(NIM_ADD, &mut nid) }.as_bool() {
                ctx.added = true;
            }
        } else {
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &mut nid) };
        }
    } else if ctx.added {
        let mut nid = make_base_nid(hwnd);
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &mut nid) };
        ctx.added = false;
    }
}

#[cfg(windows)]
fn show_pending_balloon(hwnd: windows::Win32::Foundation::HWND, ctx: &mut TrayWindowContext) {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_INFO, NIIF_INFO, NIM_MODIFY};

    if !ctx.added {
        return;
    }
    let balloon = ctx
        .state
        .lock()
        .ok()
        .and_then(|mut s| s.pending_balloon.take());
    let Some((title, body)) = balloon else {
        return;
    };
    let mut nid = make_base_nid(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    copy_wide_truncated(&title, &mut nid.szInfoTitle);
    copy_wide_truncated(&body, &mut nid.szInfo);
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &mut nid) };
}

#[cfg(windows)]
fn show_context_menu(hwnd: windows::Win32::Foundation::HWND, ctx: &TrayWindowContext) {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW, SetForegroundWindow,
        TrackPopupMenuEx, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
    };

    let entries: Vec<MenuEntry> = ctx
        .state
        .lock()
        .map(|s| s.entries.clone())
        .unwrap_or_default();

    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };

    let new_label = HSTRING::from("新建窗口");
    let _ = unsafe { AppendMenuW(menu, MF_STRING, CMD_NEW_WINDOW as usize, &new_label) };

    if !entries.is_empty() {
        let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, None) };
        for (idx, entry) in entries.iter().enumerate() {
            let label = HSTRING::from(&entry.text);
            let _ = unsafe {
                AppendMenuW(menu, MF_STRING, (CMD_PORT_BASE as usize) + idx, &label)
            };
        }
    }

    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, None) };
    let diag_label = HSTRING::from("导出诊断文件");
    let quit_label = HSTRING::from("退出");
    let _ = unsafe { AppendMenuW(menu, MF_STRING, CMD_DIAGNOSTICS as usize, &diag_label) };
    let _ = unsafe { AppendMenuW(menu, MF_STRING, CMD_QUIT as usize, &quit_label) };

    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let cmd = unsafe {
        TrackPopupMenuEx(
            menu,
            (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        )
    }
    .0 as u32;
    let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
    let _ = unsafe { DestroyMenu(menu) };

    match cmd {
        0 => {}
        CMD_NEW_WINDOW => {
            let _ = ctx.event_tx.try_send(HostEvent::TrayNewWindow);
        }
        CMD_DIAGNOSTICS => {
            let _ = ctx.event_tx.try_send(HostEvent::TrayExportDiagnostics);
        }
        CMD_QUIT => {
            let _ = ctx.event_tx.try_send(HostEvent::TrayQuit);
        }
        other if other >= CMD_PORT_BASE => {
            let idx = (other - CMD_PORT_BASE) as usize;
            if let Some(entry) = entries.get(idx) {
                if let Some(port) = port_from_menu_id(&entry.id) {
                    let _ = ctx
                        .event_tx
                        .try_send(HostEvent::TrayActivatePort(port.to_string()));
                }
            }
        }
        _ => {}
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn tray_controller_starts_toggles_updates_and_shuts_down_cleanly() {
        let (tx, _rx) = async_channel::unbounded();
        let mut tray = TrayController::start(tx, false).expect("托盘线程应正常启动");
        assert!(!tray.is_visible());
        tray.set_visible(true);
        assert!(tray.is_visible());
        tray.update(
            "NeoSerial · COM5".into(),
            vec![MenuEntry {
                id: "tray-port:COM5".into(),
                text: "打开 COM5 · 115200".into(),
            }],
        );
        tray.set_visible(false);
        assert!(!tray.is_visible());
        tray.shutdown();
    }
}
