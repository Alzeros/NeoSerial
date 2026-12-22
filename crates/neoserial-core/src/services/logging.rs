//! 每个串口独立的文件存盘、窗口归属与日志片段导出。

use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::connection::is_detached_label;
use crate::events::WindowEvent;
use crate::logging::port_log_manager::AttachOutcome;
pub use crate::logging::port_log_manager::LoggingStatus;
use crate::state::AppCore;

const MAX_LOG_SNIPPET_BYTES: usize = 32 * 1024 * 1024;

/// 后台连接按端口继续写；有窗口的连接还须匹配预开日志的归属。
pub(crate) fn line_sender(
    core: &AppCore,
    port: &str,
    label: &str,
) -> Option<crossbeam_channel::Sender<String>> {
    let owner = (!is_detached_label(label)).then(|| super::auto_connect::logging_owner(label));
    core.port_loggers.line_sender(port, owner)
}

fn gui_owner(core: &AppCore, port: &str) -> Option<String> {
    let connections = core.connections.lock().ok()?;
    let handle = connections.get(port)?;
    let label = handle.window_label.read().ok()?;
    (handle.running.load(Ordering::SeqCst) && !label.is_empty() && !is_detached_label(&label))
        .then(|| label.clone())
}

fn check_access(core: &AppCore, label: &str, port: &str) -> Result<(), String> {
    if port.is_empty() {
        return Err("请先选择或连接串口".into());
    }
    if !core.host.window_exists(label) {
        return Err("串口窗口已关闭".into());
    }
    if gui_owner(core, port).is_some_and(|owner| owner != label) {
        return Err(format!("端口 {port} 已在其他窗口连接"));
    }
    if core
        .auto_connect_bindings
        .lock()
        .map_err(|e| e.to_string())?
        .iter()
        .any(|(owner, b)| owner != label && b.params.port == port)
    {
        return Err(format!("端口 {port} 已在其他窗口开启自动连接"));
    }
    core.port_loggers.check_window_can_control(port, label)
}

/// 仅返回当前窗口有权查看的路径，新窗口的默认选中项可能正被另一窗口使用。
pub fn window_status(core: &AppCore, label: &str, port: &str) -> LoggingStatus {
    let connected = gui_owner(core, port).as_deref() == Some(label);
    let bound = core
        .auto_connect_bindings
        .lock()
        .ok()
        .is_some_and(|bindings| bindings.get(label).is_some_and(|b| b.params.port == port));
    core.port_loggers
        .status_for_window(port, label, connected, bound)
}

fn notify(core: &AppCore, owner: Option<String>, status: LoggingStatus) {
    if let Some(label) = owner.or_else(|| gui_owner(core, &status.port)) {
        core.emit_to(&label, WindowEvent::LoggingChanged(status));
    }
}

/// 调用方在阻塞线程上打开文件。回调只持有弱引用，避免 logger 与 AppCore 循环引用。
fn start_for_port(
    core: &Arc<AppCore>,
    port: &str,
    path: Option<String>,
    owner: Option<String>,
) -> Result<String, String> {
    let weak = Arc::downgrade(core);
    let fail_port = port.to_owned();
    let status = core
        .port_loggers
        .start(
            port,
            path,
            owner,
            &core.paths.default_logs_dir(),
            move |id, msg| {
                let Some(core) = weak.upgrade() else { return };
                let path = core
                    .port_loggers
                    .status_for_port(&fail_port)
                    .path
                    .unwrap_or_default();
                if let Some((owner, status)) =
                    core.port_loggers.handle_failure(&fail_port, id, path, msg)
                {
                    notify(&core, owner, status);
                }
            },
        )
        .map_err(|error| {
            if let Some(stopped) = error.stopped_previous {
                let (owner, status) = *stopped;
                notify(core, owner, status);
            }
            error.message
        })?;
    let actual_path = status.path.clone().unwrap_or_default();
    notify(core, core.port_loggers.owner_window(port), status);
    Ok(actual_path)
}

pub fn start_for_window(
    core: &Arc<AppCore>,
    label: &str,
    port: &str,
    path: Option<String>,
) -> Result<String, String> {
    let port = port.trim();
    check_access(core, label, port)?;
    let path = start_for_port(core, port, path, Some(label.to_owned()))?;
    if !core.host.window_exists(label) || gui_owner(core, port).is_some_and(|owner| owner != label)
    {
        stop_if_owned(core, label, port);
        return Err("串口窗口已关闭或端口已被接管".into());
    }
    Ok(path)
}

pub fn stop_for_window(core: &AppCore, label: &str, port: &str) -> Result<(), String> {
    let port = port.trim();
    check_access(core, label, port)?;
    stop_port(core, port);
    Ok(())
}

pub(crate) fn stop_port(core: &AppCore, port: &str) {
    if let Some((owner, status)) = core.port_loggers.stop(port) {
        notify(core, owner, status);
    }
}

/// 切换选择或主动断开时，只停止仍归此窗口的日志，避免误停刚接管的窗口。
pub fn stop_if_owned(core: &AppCore, label: &str, port: &str) {
    if let Some((owner, status)) = core.port_loggers.stop_matching(port, Some(label)) {
        notify(core, owner, status);
    }
}

pub(crate) fn on_port_attached(core: &AppCore, port: &str, label: &str) {
    match core.port_loggers.attach_window(port, label) {
        AttachOutcome::Attached { status } => {
            core.emit_to(label, WindowEvent::LoggingChanged(status))
        }
        AttachOutcome::EvictedOther {
            prev_window,
            prev_status,
        } => core.emit_to(&prev_window, WindowEvent::LoggingChanged(prev_status)),
        AttachOutcome::Idle => {}
    }
}

/// MCP 显式指定端口时允许预开。省略时只允许唯一连接，禁止猜测目标。
pub(crate) fn mcp_start(
    core: &Arc<AppCore>,
    port: Option<String>,
    path: Option<String>,
) -> Result<(String, String), String> {
    let port = match port.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(port) => port.to_owned(),
        None => {
            let conns = core.connections.lock().map_err(|e| e.to_string())?;
            if conns.len() != 1 {
                return Err("请指定 port，只有单个串口已连接时可以省略".into());
            }
            super::connection::resolve_port(&conns, None)?
        }
    };
    let owner = gui_owner(core, &port).or_else(|| core.port_loggers.owner_window(&port));
    let path = start_for_port(core, &port, path, owner)?;
    Ok((port, path))
}

pub(crate) fn mcp_stop(core: &AppCore, port: Option<String>) -> Result<(), String> {
    if let Some(port) = port.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        stop_port(core, port);
    } else {
        match core.port_loggers.active_ports().as_slice() {
            [] => {}
            [only] => stop_port(core, only),
            _ => return Err("多个端口正在记录日志，请指定 port".into()),
        }
    }
    Ok(())
}

pub async fn export_log_snippet(path: String, text: String) -> Result<(), String> {
    if text.len() > MAX_LOG_SNIPPET_BYTES {
        return Err(format!(
            "日志片段超过 32 MiB UTF-8 文本大小限制（{} 字节）",
            text.len()
        ));
    }

    tokio::task::spawn_blocking(move || {
        std::fs::write(&path, text.as_bytes())
            .map_err(|error| format!("导出日志片段失败（{}）: {}", path, error))
    })
    .await
    .map_err(|error| format!("导出日志片段任务执行异常: {}", error))?
}

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
