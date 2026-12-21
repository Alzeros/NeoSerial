//! Windows 原生宿主集成模块（R01）：
//! - `single_instance`: 独立命名互斥量 + 命名管道二次启动唤醒（与 Tauri 正式版完全隔离）
//! - `tray`: 独立线程 Win32 系统托盘图标、动态端口菜单、`WM_TASKBARCREATED` 恢复与气球提示
//! - `dialog`: 非阻塞 STA COM 原生 Vista+ 文件打开/保存对话框（支持过滤器、初始目录与零窗托盘导出）
//! - `sysinfo`: Windows 版本、DXGI 显卡/WARP、PerMonitorV2 DPI 探测与 best-effort 异常/minidump 捕获

pub mod dialog;
pub mod single_instance;
pub mod sysinfo;
pub mod tray;

use neoserial_core::ui_logic::updater::UpdateAssetKind;
use std::path::Path;

/// 只识别安装器写入的固定主程序与专属卸载器组合。
/// 其他文件名的便携版即使和安装版放在一起也不会切换更新方式。
pub fn distribution(exe: &Path) -> std::io::Result<UpdateAssetKind> {
    if exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("neoserial-gpui.exe"))
    {
        match exe
            .with_file_name("Uninstall-NeoSerial-GPUI.exe")
            .metadata()
        {
            Ok(meta) if meta.is_file() => return Ok(UpdateAssetKind::Installer),
            Ok(_) => return Err(std::io::Error::other("GPUI 卸载程序路径异常")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(UpdateAssetKind::PortableExe)
}

/// 宿主层向 `AppHub`（GPUI 主线程）投递的进程级事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    /// 二次启动唤醒（聚焦已有串口窗口或新建空白窗口）。
    ActivateFromSecondaryLaunch { args: Vec<String> },
    /// 托盘左键点击（聚焦已有串口窗口或新建空白窗口）。
    TrayFocusOrCreate,
    /// 托盘菜单“新建窗口”。
    TrayNewWindow,
    /// 托盘菜单点击已连接端口（无窗口则开窗接管，有窗口则拉回前台）。
    TrayActivatePort(String),
    /// 托盘菜单“导出诊断文件”。
    TrayExportDiagnostics,
    /// 托盘菜单“退出”。
    TrayQuit,
}
