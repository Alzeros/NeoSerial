use std::collections::HashSet;

use tauri::{Emitter, Manager, State};

use crate::commands::connection::resolve_port;
use crate::connection::is_detached_label;
use crate::logging::port_log_manager::AttachOutcome;
pub use crate::logging::port_log_manager::LoggingStatus;
use crate::state::AppState;

const MAX_LOG_SNIPPET_BYTES: usize = 32 * 1024 * 1024;

/// 解析某端口当前应该接收 `logging-changed` 通知的 GUI 窗口。
/// 优先连接归属窗口（非 detached），其次日志自身记录的 owner_window。
fn resolve_gui_window_for_port(
    state: &AppState,
    port: &str,
    owner_override: Option<&str>,
) -> Option<String> {
    if let Ok(conns) = state.connections.lock() {
        if let Some(handle) = conns.get(port) {
            if let Ok(wl) = handle.window_label.read() {
                if !wl.is_empty() && !is_detached_label(&wl) {
                    return Some(wl.clone());
                }
            }
        }
    }
    owner_override
        .map(str::to_string)
        .or_else(|| state.port_loggers.owner_window(port))
        .filter(|wl| !wl.is_empty() && !is_detached_label(wl))
}

fn emit_logging_changed_to(app_handle: &tauri::AppHandle, window_label: &str, status: LoggingStatus) {
    if !window_label.is_empty() && !is_detached_label(window_label) {
        let _ = app_handle.emit_to(window_label, "logging-changed", status);
    }
}

fn emit_logging_changed_for_port(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    port: &str,
    owner_override: Option<&str>,
    status: LoggingStatus,
) {
    if let Some(label) = resolve_gui_window_for_port(state, port, owner_override) {
        emit_logging_changed_to(app_handle, &label, status);
    }
}

/// 校验 GUI 窗口是否允许操作该端口日志：
/// 防止未连接窗口借默认下拉项误操作其他窗口已连接、自动连接或已开启日志的端口。
fn validate_window_port_access(state: &AppState, port: &str, caller_label: &str) -> Result<(), String> {
    if let Ok(conns) = state.connections.lock() {
        if let Some(handle) = conns.get(port) {
            if handle.running.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(wl) = handle.window_label.read() {
                    if !is_detached_label(&wl) && wl.as_str() != caller_label {
                        return Err(format!("端口 {} 已在其他窗口连接", port));
                    }
                }
            }
        }
    }
    if let Ok(bindings) = state.auto_connect_bindings.lock() {
        if bindings
            .iter()
            .any(|(owner, binding)| owner != caller_label && binding.params.port == port)
        {
            return Err(format!("端口 {} 已在其他窗口开启自动连接", port));
        }
    }
    state
        .port_loggers
        .check_window_can_control(port, caller_label)
}

#[tauri::command]
pub async fn start_logging(
    app_handle: tauri::AppHandle,
    webview_window: tauri::WebviewWindow,
    port: String,
    path: Option<String>,
) -> Result<String, String> {
    let caller_label = webview_window.label().to_string();
    // 文件创建/目录创建是阻塞 IO,不放主线程。
    tauri::async_runtime::spawn_blocking(move || {
        start_logging_for_window_impl(&app_handle, &caller_label, &port, path)
    })
    .await
    .map_err(|e| format!("启动日志任务执行异常: {}", e))?
}

fn start_logging_for_window_impl(
    app_handle: &tauri::AppHandle,
    caller_label: &str,
    port: &str,
    path: Option<String>,
) -> Result<String, String> {
    let port = port.trim();
    if port.is_empty() {
        return Err("请先选择或连接串口".to_string());
    }
    let state = app_handle.try_state::<AppState>().ok_or("无法访问应用状态")?;
    validate_window_port_access(&state, port, caller_label)?;
    start_logging_for_port_impl(app_handle, port, path, Some(caller_label.to_string()))
}

/// 启动指定端口日志的同步实现（在阻塞线程池执行）。GUI 命令与 MCP 工具共用。
/// 传 path → 新建/覆盖该文件(append=false),记录为该端口的 last_log_path;
/// 不传 path → 用该端口上次路径续写(append=true);无上次路径则生成带端口名的默认路径新建。
pub(crate) fn start_logging_for_port_impl(
    app_handle: &tauri::AppHandle,
    port: &str,
    path: Option<String>,
    owner_window: Option<String>,
) -> Result<String, String> {
    let state = app_handle.try_state::<AppState>().ok_or("无法访问应用状态")?;
    let port_owned = port.trim().to_string();
    if port_owned.is_empty() {
        return Err("请先选择或连接串口".to_string());
    }

    // 默认日志目录放缓存目录(%LOCALAPPDATA%):长时间抓包可能到 GB 级,
    // 不该跟着漫游配置同步。用户在界面上选了路径就写他选的地方,与此无关。
    let default_dir = crate::config::local_dir().join("logs");
    let app_for_fail = app_handle.clone();
    let fail_port = port_owned.clone();
    let path_for_fail = path.clone();

    let status = state
        .port_loggers
        .start(
            &port_owned,
            path,
            owner_window.clone(),
            &default_dir,
            move |id, msg| {
                on_logger_failed(&app_for_fail, &fail_port, id, path_for_fail, msg);
            },
        )
        .map_err(|err| {
            if let Some((prev_owner, prev_status)) = err.stopped_previous {
                emit_logging_changed_for_port(
                    app_handle,
                    &state,
                    &port_owned,
                    prev_owner.as_deref(),
                    prev_status,
                );
            }
            err.message
        })?;

    let actual_path = status.path.clone().unwrap_or_default();
    emit_logging_changed_for_port(
        app_handle,
        &state,
        &port_owned,
        owner_window.as_deref(),
        status,
    );
    Ok(actual_path)
}

/// 存盘线程写失败(磁盘满、U 盘/网络盘掉了)时在该线程上被调:线程已退出,不再收行。
/// 按 `(port, failed_id)` 精准摘除该端口 logger，只通知该端口归属窗口，不影响其他端口。
fn on_logger_failed(
    app_handle: &tauri::AppHandle,
    port: &str,
    failed_id: u64,
    requested_path: Option<String>,
    msg: String,
) {
    let Some(state) = app_handle.try_state::<AppState>() else {
        return;
    };
    let path = state
        .port_loggers
        .status_for_port(port)
        .path
        .or(requested_path)
        .unwrap_or_default();
    if let Some((owner, status)) = state
        .port_loggers
        .handle_failure(port, failed_id, path, msg)
    {
        emit_logging_changed_for_port(app_handle, &state, port, owner.as_deref(), status);
    }
}

#[tauri::command]
pub async fn stop_logging(
    app_handle: tauri::AppHandle,
    webview_window: tauri::WebviewWindow,
    port: String,
) -> Result<(), String> {
    let caller_label = webview_window.label().to_string();
    // logger.stop() 会等存盘线程写完,不放主线程。
    tauri::async_runtime::spawn_blocking(move || {
        let port = port.trim();
        if port.is_empty() {
            return Ok(());
        }
        let state = app_handle.try_state::<AppState>().ok_or("无法访问应用状态")?;
        validate_window_port_access(&state, port, &caller_label)?;
        stop_logging_port_impl(&app_handle, port)
    })
    .await
    .map_err(|e| format!("停止日志任务执行异常: {}", e))?
}

/// 停止指定端口的日志（锁外等存盘线程把缓冲写完）。未在记录时是 no-op。
pub(crate) fn stop_logging_port_impl(app_handle: &tauri::AppHandle, port: &str) -> Result<(), String> {
    let state = app_handle.try_state::<AppState>().ok_or("无法访问应用状态")?;
    let port = port.trim();
    if port.is_empty() {
        return Ok(());
    }
    if let Some((owner, status)) = state.port_loggers.stop(port) {
        emit_logging_changed_for_port(app_handle, &state, port, owner.as_deref(), status);
    }
    Ok(())
}

/// 停止并 flush 全部端口的活跃日志（应用退出流程共用）。
pub(crate) fn stop_all_logging_impl(app_handle: &tauri::AppHandle) -> Result<(), String> {
    let state = app_handle.try_state::<AppState>().ok_or("无法访问应用状态")?;
    for (owner, status) in state.port_loggers.stop_all() {
        if let Some(port) = status.port.clone() {
            emit_logging_changed_for_port(app_handle, &state, &port, owner.as_deref(), status);
        }
    }
    Ok(())
}

/// 窗口连接或接管某端口后同步该端口日志归属。
pub(crate) fn on_port_attached(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    port: &str,
    window_label: &str,
) {
    match state.port_loggers.attach_window(port, window_label) {
        AttachOutcome::Attached { status } => {
            emit_logging_changed_to(app_handle, window_label, status);
        }
        AttachOutcome::EvictedOther {
            prev_window,
            prev_status,
        } => {
            emit_logging_changed_to(app_handle, &prev_window, prev_status);
        }
        AttachOutcome::Idle => {}
    }
}

/// 后台模式关窗或交还 agent 连接时解除窗口归属，保持后台继续录盘。
pub(crate) fn on_port_detached(state: &AppState, port: &str, window_label: &str) {
    state.port_loggers.detach_window(port, window_label);
}

/// 轻量模式关窗释放连接后清除已销毁窗口的 owner 标记。
pub(crate) fn clear_port_log_owner(state: &AppState, port: &str, window_label: &str) {
    state.port_loggers.clear_owner(port, window_label);
}

/// 窗口销毁时清理其名下所有未连接的预占日志，防止关闭窗口遗留打开的文件句柄。
pub(crate) fn cleanup_window_unconnected_loggers(state: &AppState, window_label: &str) {
    let connected_ports: HashSet<String> = state
        .connections
        .lock()
        .map(|conns| {
            conns
                .iter()
                .filter(|(_, h)| h.running.load(std::sync::atomic::Ordering::SeqCst))
                .map(|(p, _)| p.clone())
                .collect()
        })
        .unwrap_or_default();
    let _ = state
        .port_loggers
        .stop_unconnected_for_window(window_label, |port| connected_ports.contains(port));
}

/// MCP start_logging：传 `port` 按该端口启动（支持连接前预开）；不传则从当前唯一连接解析。
pub(crate) fn mcp_start_logging_impl(
    app_handle: &tauri::AppHandle,
    port: Option<String>,
    path: Option<String>,
) -> Result<(String, String), String> {
    let state = app_handle.try_state::<AppState>().ok_or("无法访问应用状态")?;
    let explicit_port = port
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());

    let (target_port, gui_owner) = {
        let conns = state.connections.lock().map_err(|e| e.to_string())?;
        let target = match explicit_port {
            Some(p) => p,
            None => resolve_port(&conns, None).map_err(|err| {
                if conns.is_empty() {
                    "未连接串口，请先连接或指定 port".to_string()
                } else {
                    err
                }
            })?,
        };
        let gui_owner = conns.get(&target).and_then(|h| {
            h.window_label
                .read()
                .ok()
                .filter(|wl| !wl.is_empty() && !is_detached_label(wl))
                .map(|wl| wl.clone())
        });
        (target, gui_owner)
    };

    let actual_path = start_logging_for_port_impl(app_handle, &target_port, path, gui_owner)?;
    Ok((target_port, actual_path))
}

/// MCP stop_logging：传 `port` 停该端口；不传时 0 活跃为 no-op，1 活跃停该口，多活跃报错要求指定。
pub(crate) fn mcp_stop_logging_impl(
    app_handle: &tauri::AppHandle,
    port: Option<String>,
) -> Result<(), String> {
    let state = app_handle.try_state::<AppState>().ok_or("无法访问应用状态")?;
    if let Some(p) = port.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()) {
        return stop_logging_port_impl(app_handle, &p);
    }
    let active = state.port_loggers.active_ports();
    match active.len() {
        0 => Ok(()),
        1 => stop_logging_port_impl(app_handle, &active[0]),
        _ => Err("多个端口正在记录日志，请指定 port".to_string()),
    }
}

#[tauri::command]
pub fn get_logging_status(
    state: State<'_, AppState>,
    webview_window: tauri::WebviewWindow,
    port: Option<String>,
) -> LoggingStatus {
    let caller_label = webview_window.label();
    let requested = port
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());

    let (target_port, is_connected_to_window) = {
        let conns = state.connections.lock().ok();
        let connected_port_for_window = conns.as_ref().and_then(|map| {
            map.values()
                .find(|h| {
                    h.running.load(std::sync::atomic::Ordering::SeqCst)
                        && h.window_label
                            .read()
                            .map(|wl| wl.as_str() == caller_label)
                            .unwrap_or(false)
                })
                .map(|h| h.port.clone())
        });
        match requested {
            Some(p) => {
                let connected_here = connected_port_for_window.as_deref() == Some(p.as_str());
                (Some(p), connected_here)
            }
            None => match connected_port_for_window {
                Some(p) => (Some(p), true),
                None => (None, false),
            },
        }
    };

    let auto_bound_port = state
        .auto_connect_bindings
        .lock()
        .ok()
        .and_then(|bindings| bindings.get(caller_label).map(|b| b.params.port.clone()));

    let target_port = target_port
        .or_else(|| auto_bound_port.clone())
        .or_else(|| state.port_loggers.active_port_for_window(caller_label));

    let Some(target) = target_port else {
        return LoggingStatus {
            port: None,
            active: false,
            path: None,
            error: None,
        };
    };

    let is_auto_bound = auto_bound_port.as_deref() == Some(target.as_str());
    state.port_loggers.status_for_window(
        &target,
        caller_label,
        is_connected_to_window,
        is_auto_bound,
    )
}

#[tauri::command]
pub async fn export_log_snippet(path: String, text: String) -> Result<(), String> {
    if text.len() > MAX_LOG_SNIPPET_BYTES {
        return Err(format!(
            "日志片段超过 32 MiB UTF-8 文本大小限制（{} 字节）",
            text.len()
        ));
    }

    tauri::async_runtime::spawn_blocking(move || {
        std::fs::write(&path, text.as_bytes())
            .map_err(|error| format!("导出日志片段失败（{}）: {}", path, error))
    })
    .await
    .map_err(|error| format!("导出日志片段任务执行异常: {}", error))?
}

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
