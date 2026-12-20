//! Windows 原生 Vista+ COM 文件对话框（`IFileOpenDialog` / `IFileSaveDialog`）。
//!
//! 相比 GPUI 默认的 `prompt_for_paths` / `prompt_for_new_path`：
//! - 支持自定义文件类型过滤（如 `*.json`、`*.json;*.ini`、`*.log;*.txt`）与默认扩展名；
//! - 支持打开对话框指定初始目录与自定义窗口标题；
//! - 运行在独立 STA 线程，永不阻塞 GPUI 渲染线程与串口收发；
//! - 零窗口后台态（托盘导出诊断文件）下同样可稳定弹出。

use std::path::{Path, PathBuf};

/// 文件过滤器条目（例如 `FileFilter::new("JSON 文件", "*.json")`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub name: String,
    pub pattern: String,
}

impl FileFilter {
    pub fn new(name: impl Into<String>, pattern: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            pattern: pattern.into(),
        }
    }
}

/// 打开文件对话框配置。
#[derive(Clone, Debug, Default)]
pub struct OpenFileRequest {
    pub title: String,
    pub initial_dir: Option<PathBuf>,
    pub filters: Vec<FileFilter>,
}

/// 保存文件对话框配置。
#[derive(Clone, Debug, Default)]
pub struct SaveFileRequest {
    pub title: String,
    pub initial_dir: Option<PathBuf>,
    pub default_name: Option<String>,
    pub default_ext: Option<String>,
    pub filters: Vec<FileFilter>,
}

/// 在独立 STA 线程异步弹出原生“打开文件”对话框。
pub fn open_file_async(
    request: OpenFileRequest,
) -> async_channel::Receiver<Result<Option<PathBuf>, String>> {
    let (tx, rx) = async_channel::bounded(1);
    let spawn_res = std::thread::Builder::new()
        .name("neoserial-file-open".into())
        .spawn(move || {
            let res = run_open_dialog(&request);
            let _ = tx.send_blocking(res);
        });
    if let Err(e) = spawn_res {
        let (err_tx, err_rx) = async_channel::bounded(1);
        let _ = err_tx.send_blocking(Err(format!("无法启动文件选择对话框线程: {e}")));
        return err_rx;
    }
    rx
}

/// 在独立 STA 线程异步弹出原生“保存文件”对话框。
pub fn save_file_async(
    request: SaveFileRequest,
) -> async_channel::Receiver<Result<Option<PathBuf>, String>> {
    let (tx, rx) = async_channel::bounded(1);
    let spawn_res = std::thread::Builder::new()
        .name("neoserial-file-save".into())
        .spawn(move || {
            let res = run_save_dialog(&request);
            let _ = tx.send_blocking(res);
        });
    if let Err(e) = spawn_res {
        let (err_tx, err_rx) = async_channel::bounded(1);
        let _ = err_tx.send_blocking(Err(format!("无法启动文件保存对话框线程: {e}")));
        return err_rx;
    }
    rx
}

/// 规范化默认扩展名（去掉前导 `.` 与空白）。
pub fn normalize_default_ext(ext: &str) -> Option<String> {
    let clean = ext.trim().trim_start_matches('.');
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

#[cfg(windows)]
struct ComStaGuard;

#[cfg(windows)]
impl ComStaGuard {
    fn init() -> Result<Self, String> {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|e| format!("初始化 COM STA 失败: {e}"))?;
        Ok(Self)
    }
}

#[cfg(windows)]
impl Drop for ComStaGuard {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::System::Com::CoUninitialize();
        }
    }
}

#[cfg(windows)]
fn resolve_initial_shell_item(
    dir: Option<&Path>,
) -> Option<windows::Win32::UI::Shell::IShellItem> {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName};

    let dir = dir?;
    if !dir.is_dir() {
        return None;
    }
    let canon = dir.canonicalize().ok()?;
    let simplified = dunce::simplified(&canon);
    let wide = HSTRING::from(simplified.as_os_str());
    unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&wide, None) }.ok()
}

#[cfg(windows)]
fn build_filter_specs(
    filters: &[FileFilter],
) -> (
    Vec<(windows::core::HSTRING, windows::core::HSTRING)>,
    Vec<windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC>,
) {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;

    let mut owned: Vec<(HSTRING, HSTRING)> = filters
        .iter()
        .map(|f| (HSTRING::from(&f.name), HSTRING::from(&f.pattern)))
        .collect();
    if owned.is_empty() {
        owned.push((HSTRING::from("所有文件 (*.*)"), HSTRING::from("*.*")));
    }
    let specs: Vec<COMDLG_FILTERSPEC> = owned
        .iter()
        .map(|(name, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();
    (owned, specs)
}

#[cfg(windows)]
fn run_open_dialog(request: &OpenFileRequest) -> Result<Option<PathBuf>, String> {
    use windows::core::{HSTRING, HRESULT};
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
    };

    let _com = ComStaGuard::init()?;
    let dialog: IFileOpenDialog = unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) }
        .map_err(|e| format!("创建打开文件对话框失败: {e}"))?;

    unsafe {
        dialog
            .SetOptions(FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)
            .map_err(|e| format!("设置打开对话框选项失败: {e}"))?;
        if !request.title.trim().is_empty() {
            let _ = dialog.SetTitle(&HSTRING::from(&request.title));
        }
        if let Some(folder) = resolve_initial_shell_item(request.initial_dir.as_deref()) {
            let _ = dialog.SetFolder(&folder);
        }
        let (_owned, specs) = build_filter_specs(&request.filters);
        let _ = dialog.SetFileTypes(&specs);

        if let Err(err) = dialog.Show(None) {
            if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(format!("打开文件对话框失败: {err}"));
        }

        let item = dialog
            .GetResult()
            .map_err(|e| format!("读取所选文件失败: {e}"))?;
        let pwstr = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|e| format!("读取文件路径失败: {e}"))?;
        let path_str = pwstr
            .to_string()
            .map_err(|e| format!("解析文件路径失败: {e}"))?;
        CoTaskMemFree(Some(pwstr.0 as *const _));
        Ok(Some(PathBuf::from(path_str)))
    }
}

#[cfg(windows)]
fn run_save_dialog(request: &SaveFileRequest) -> Result<Option<PathBuf>, String> {
    use windows::core::{HSTRING, HRESULT};
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
    use windows::Win32::UI::Shell::{
        FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
        FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
    };

    let _com = ComStaGuard::init()?;
    let dialog: IFileSaveDialog = unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL) }
        .map_err(|e| format!("创建保存文件对话框失败: {e}"))?;

    unsafe {
        dialog
            .SetOptions(FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .map_err(|e| format!("设置保存对话框选项失败: {e}"))?;
        if !request.title.trim().is_empty() {
            let _ = dialog.SetTitle(&HSTRING::from(&request.title));
        }
        if let Some(folder) = resolve_initial_shell_item(request.initial_dir.as_deref()) {
            let _ = dialog.SetFolder(&folder);
        }
        if let Some(name) = request.default_name.as_deref().filter(|s| !s.is_empty()) {
            let _ = dialog.SetFileName(&HSTRING::from(name));
        }
        if let Some(ext) = request
            .default_ext
            .as_deref()
            .and_then(normalize_default_ext)
        {
            let _ = dialog.SetDefaultExtension(&HSTRING::from(ext));
        }
        let (_owned, specs) = build_filter_specs(&request.filters);
        let _ = dialog.SetFileTypes(&specs);

        if let Err(err) = dialog.Show(None) {
            if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(format!("保存文件对话框失败: {err}"));
        }

        let item = dialog
            .GetResult()
            .map_err(|e| format!("读取保存路径失败: {e}"))?;
        let pwstr = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|e| format!("读取保存路径名称失败: {e}"))?;
        let path_str = pwstr
            .to_string()
            .map_err(|e| format!("解析保存路径失败: {e}"))?;
        CoTaskMemFree(Some(pwstr.0 as *const _));
        Ok(Some(PathBuf::from(path_str)))
    }
}

#[cfg(not(windows))]
fn run_open_dialog(_request: &OpenFileRequest) -> Result<Option<PathBuf>, String> {
    Err("当前仅支持 Windows 原生文件对话框".into())
}

#[cfg(not(windows))]
fn run_save_dialog(_request: &SaveFileRequest) -> Result<Option<PathBuf>, String> {
    Err("当前仅支持 Windows 原生文件对话框".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_default_extensions() {
        assert_eq!(normalize_default_ext(".json").as_deref(), Some("json"));
        assert_eq!(normalize_default_ext("  log ").as_deref(), Some("log"));
        assert_eq!(normalize_default_ext(".").as_deref(), None);
        assert_eq!(normalize_default_ext("").as_deref(), None);
    }

    #[cfg(windows)]
    #[test]
    fn builds_non_empty_com_filter_specs() {
        let (_owned, specs) = build_filter_specs(&[]);
        assert_eq!(specs.len(), 1);
        let (_owned2, specs2) = build_filter_specs(&[
            FileFilter::new("JSON 文件", "*.json"),
            FileFilter::new("INI 文件", "*.ini"),
        ]);
        assert_eq!(specs2.len(), 2);
    }
}
