//! `neoserial-core` — NeoSerial 纯 Rust 业务核心引擎（零 Tauri / 零 WebView2 依赖）。
//!
//! 为 GPUI 原生前端与无头测试提供统一的串口连接、收发历史、配置持久化、DPAPI 凭据、
//! 数据处理（帧构造/校验）、MCP Server（21 工具）与托盘/关窗策略能力。

pub mod buffer;
pub mod config;
pub mod connection;
pub mod dataproc;
pub mod diagnostics;
pub mod events;
pub mod host;
pub mod logging;
#[cfg(test)]
mod m05_runtime;
pub mod mcp;
pub mod paths;
pub mod policy;
pub mod services;
pub mod shared;
pub mod state;
pub mod ui_logic;
pub mod util;

use std::sync::Arc;

pub use events::{ChannelEventSink, CoreEvent, EventSink, GlobalEvent, NoopEventSink, WindowEvent};
pub use host::{HostBridge, NoopHostBridge};
pub use paths::{CorePolicy, DirMode, StoragePaths};
pub use state::AppCore;

pub use mcp::service::Status as McpStatusResp;

pub fn get_mcp_status(core: &AppCore) -> Result<McpStatusResp, String> {
    Ok(core.mcp.status())
}

/// 按策略与设置执行核心启动流程：
/// 1. 若 `policy.mcp_enabled` 且 `paths.mcp_registry` 为 `Some`，清理死 PID 残留；
///    若 `settings.mcp.auto_start` 为 true，绑定端口、登记 registry、拉起 MCP HTTP 服务与 5s 心跳。
/// 2. 知识库配置了地址与 Key 且 `auto_refresh` 开启时，后台触发一次索引刷新。
pub fn start_background_services(core: &Arc<AppCore>) {
    start_services(core, false);
}

pub fn start_services(core: &Arc<AppCore>, await_switch: bool) {
    if core.policy.mcp_enabled {
        if let Some(reg_path) = core.paths.mcp_registry.as_deref() {
            mcp::registry::cleanup_dead_at(reg_path);
        }
        let auto_start = core
            .settings
            .lock()
            .ok()
            .map(|s| s.mcp.auto_start)
            .unwrap_or(true);
        if auto_start && !await_switch {
            let _ = start_mcp(core);
        }
    }

    let cidx_cfg = core.settings.lock().ok().map(|s| s.command_index.clone());
    if let Some(cfg) = cidx_cfg {
        services::command_index::spawn_auto_refresh(Arc::clone(core), &cfg);
    }
}

pub fn start_mcp(core: &Arc<AppCore>) -> Option<u16> {
    let port = core.settings.lock().ok()?.mcp.port;
    // 初次启动由 AppHub 直接读取状态，不能插入早于串口连接事件的全局通知。
    bind_service(core, port).ok()
}

fn notify_service(core: &AppCore) {
    if let Ok(activity) = services::mcp_log::get_mcp_activity(core) {
        core.emit_global(GlobalEvent::McpActivity(activity));
    }
}

fn start_at(core: &Arc<AppCore>, port: u16) -> Result<u16, String> {
    let result = bind_service(core, port);
    notify_service(core);
    result
}

fn bind_service(core: &Arc<AppCore>, port: u16) -> Result<u16, String> {
    if !core.policy.mcp_enabled {
        return Err("当前运行策略已禁用 MCP".into());
    }
    core.mcp
        .start(true, port, core.policy.mcp_ephemeral_port, |bound| {
            let registry = core
                .paths
                .mcp_registry
                .as_deref()
                .and_then(|path| mcp::registry::RegistryHandle::register_at(path, bound).ok());
            Arc::new(mcp::state::McpShared::new(
                core.clone(),
                core.connections.clone(),
                core.connecting.clone(),
                core.sequences.clone(),
                registry,
                core.call_log.clone(),
            ))
        })
}

fn stop_checked(core: &AppCore) -> Result<(), String> {
    if !services::mcp_log::get_mcp_activity(core)?
        .activity
        .active
        .is_empty()
    {
        return Err("MCP 正在执行工具，请稍后重试".into());
    }
    core.mcp.stop_when_idle()?;
    notify_service(core);
    Ok(())
}

pub fn set_mcp_running(core: &Arc<AppCore>, running: bool) -> Result<McpStatusResp, String> {
    if shared::handoff::switching() {
        return Err("正在切换版本，请稍候".into());
    }
    if running {
        let port = core.settings.lock().map_err(|e| e.to_string())?.mcp.port;
        start_at(core, port)?;
    } else {
        stop_checked(core)?;
    }
    get_mcp_status(core)
}

pub fn accept_switch(core: &Arc<AppCore>, request: shared::handoff::Request) {
    let Ok(config) = core.settings.lock().map(|s| s.mcp.clone()) else {
        return;
    };
    let enabled = config.auto_start && core.policy.mcp_enabled && !core.policy.mcp_ephemeral_port;
    let core = core.clone();
    request.receive(enabled, config.port, core.mcp.port(), move || {
        start_at(&core, config.port)
    });
}

pub fn switch_to_classic(
    core: &Arc<AppCore>,
    keep: bool,
    release_id: Option<String>,
) -> Result<(), String> {
    let port = core.mcp.port();
    shared::switch::launch(
        false,
        keep,
        release_id.as_deref(),
        port,
        || core.switch_info(),
        || stop_checked(core),
        || start_at(core, port.ok_or("原版本未启动 MCP")?),
    )
}

/// 进程真正退出的唯一清理出口：断开全部连接 → 等待文件日志刷盘 → 注销 registry。
pub fn cleanup_and_shutdown(core: &Arc<AppCore>) {
    let ports: Vec<String> = core
        .connections
        .lock()
        .map(|c| c.keys().cloned().collect())
        .unwrap_or_default();
    for p in &ports {
        let _ = services::connection::disconnect_port(core, p);
    }
    core.port_loggers.stop_all();
    core.mcp.stop();
}
