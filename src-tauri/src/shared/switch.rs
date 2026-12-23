//! 只允许启动固定产品的已安装程序，界面不能指定可执行路径、参数或命令。
use super::Store;
use std::path::PathBuf;

#[derive(Clone, Debug, serde::Serialize)]
pub struct SwitchInfo {
    pub version: Option<String>,
    pub compatible: bool,
    pub shared: bool,
    pub notice: String,
    pub ports: Vec<String>,
    /// 仅有一个普通前台连接时可明确选择释放。用连接实例 ID 防止误断重连后的串口。
    pub release_id: Option<String>,
    pub busy: bool,
}

pub fn compatible(v: &str) -> bool {
    let mut parts = v.trim_start_matches('v').split('.');
    let version = (
        parts.next().and_then(|s| s.parse::<u32>().ok()),
        parts.next().and_then(|s| s.parse::<u32>().ok()),
        parts.next().and_then(|s| s.parse::<u32>().ok()),
    );
    parts.next().is_none() && matches!(version,(Some(a),Some(b),Some(_)) if (a,b)>=(0,4))
}
pub fn guard(busy: bool, ports: &[String], keep: bool) -> Result<(), String> {
    if busy {
        return Err("正在连接、发送文件或执行序列，请完成后再切换。".into());
    }
    if !ports.is_empty() && !keep {
        return Err(format!(
            "{} 正被占用。请先在当前版本结束任务并断开，或选择「同时打开」。",
            ports.join("、")
        ));
    }
    Ok(())
}

pub fn info(native: bool, store: Option<&Store>, mut ports: Vec<String>, busy: bool) -> SwitchInfo {
    ports.sort();
    ports.dedup();
    let version = installed(native).map(|(_, v)| v);
    SwitchInfo {
        compatible: version.as_deref().is_some_and(compatible),
        version,
        release_id: None,
        ports,
        busy,
        shared: store.is_some_and(|db| db.blocked.is_none()),
        notice: store
            .map(|s| s.notice.clone())
            .unwrap_or_else(|| "当前使用独立数据目录。".into()),
    }
}

/// 「同时打开」只唤醒另一版。「切换」在对端收到并确认请求后返回，由宿主真正退出。
pub fn launch(
    native: bool,
    keep: bool,
    release_id: Option<&str>,
    source_port: Option<u16>,
    current: impl Fn() -> SwitchInfo,
    stop: impl FnOnce() -> Result<(), String>,
    restore: impl FnOnce() -> Result<u16, String>,
) -> Result<(), String> {
    let validate = || {
        let info = current();
        if let Some(expected) = release_id {
            check_release(&info, expected)?;
        } else {
            guard(info.busy, &info.ports, keep)?;
        }
        Ok(())
    };
    validate()?;
    let (path, version) = installed(native).ok_or("未找到已安装的另一版本，请先下载安装包")?;
    if !compatible(&version) {
        return Err("请先将另一版本升级到 0.4.0 或更高版本".into());
    }
    let mut cmd = std::process::Command::new(path);
    let spawn = |cmd: &mut std::process::Command| {
        cmd.spawn()
            .map(|_| ())
            .map_err(|e| format!("启动失败：{e}"))
    };
    if keep {
        return spawn(&mut cmd);
    }
    super::handoff::transfer(
        source_port,
        |arg| spawn(cmd.arg(arg)),
        validate,
        stop,
        restore,
    )
}

#[cfg(windows)]
fn installed(native: bool) -> Option<(PathBuf, String)> {
    use windows_sys::Win32::System::Registry::*;
    fn query(hive: HKEY, path: &[u16], name: &str, view: u32) -> Option<String> {
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        let mut buf = vec![0u16; 32768];
        let mut size = (buf.len() * 2) as u32;
        // 两个字符串均以 NUL 结尾，输出缓冲按字节传入，注册表句柄来自系统预定义根。
        let status = unsafe {
            RegGetValueW(
                hive,
                path.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ | view,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        String::from_utf16(&buf[..buf.iter().position(|&x| x == 0)?]).ok()
    }
    let (product, exe) = if native {
        ("NeoSerial.GPUI", "neoserial-gpui.exe")
    } else {
        ("NeoSerial", "neoserial.exe")
    };
    let key: Vec<_> = format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{product}")
        .encode_utf16()
        .chain([0])
        .collect();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
            let Some(dir) = query(hive, &key, "InstallLocation", view) else {
                continue;
            };
            let dir = PathBuf::from(dir.trim().trim_matches('"'));
            if !dir.is_absolute() || dir.to_string_lossy().starts_with(r"\\") {
                continue;
            }
            let path = dir.join(exe);
            if path.is_file() {
                return Some((
                    path,
                    query(hive, &key, "DisplayVersion", view).unwrap_or_default(),
                ));
            }
        }
    }
    None
}
#[cfg(not(windows))]
fn installed(_: bool) -> Option<(PathBuf, String)> {
    None
}

pub fn release_id(handle: &crate::connection::ConnectionHandle) -> Option<String> {
    use std::sync::atomic::Ordering;
    if handle.mcp_origin.load(Ordering::SeqCst)
        || !handle.running.load(Ordering::SeqCst)
        || crate::connection::is_detached_label(handle.window_label.read().ok()?.as_str())
    {
        return None;
    }
    handle.rx_history.conn_id().map(str::to_owned)
}

pub fn check_release(info: &SwitchInfo, expected: &str) -> Result<String, String> {
    if let [port] = info.ports.as_slice() {
        if !info.busy && info.release_id.as_deref() == Some(expected) {
            return Ok(port.clone());
        }
    }
    Err("连接已变化或正在使用，请重新检测。".into())
}
