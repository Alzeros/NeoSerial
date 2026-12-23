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

/// MCP 运行状态查询结果。
#[derive(Clone, Debug, serde::Serialize)]
pub struct McpStatusResp {
    pub running: bool,
    pub port: Option<u16>,
}

/// 查询当前 MCP 服务状态。
pub fn get_mcp_status(core: &AppCore) -> Result<McpStatusResp, String> {
    let port = *core.mcp_port.lock().map_err(|e| e.to_string())?;
    Ok(McpStatusResp {
        running: port.is_some(),
        port,
    })
}

/// 按策略与设置执行核心启动流程：
/// 1. 若 `policy.mcp_enabled` 且 `paths.mcp_registry` 为 `Some`，清理死 PID 残留；
///    若 `settings.mcp.auto_start` 为 true，绑定端口、登记 registry、拉起 MCP HTTP 服务与 5s 心跳。
/// 2. 知识库配置了地址与 Key 且 `auto_refresh` 开启时，后台触发一次索引刷新。
pub fn start_background_services(core: &Arc<AppCore>) {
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
        if auto_start {
            let _ = start_mcp(core);
        }
    }

    let cidx_cfg = core.settings.lock().ok().map(|s| s.command_index.clone());
    if let Some(cfg) = cidx_cfg {
        services::command_index::spawn_auto_refresh(Arc::clone(core), &cfg);
    }
}

/// 绑定端口 + 登记 registry（若 `paths.mcp_registry` 启用）+ 启动 MCP HTTP 服务与心跳任务。
pub fn start_mcp(core: &Arc<AppCore>) -> Option<u16> {
    if !core.policy.mcp_enabled {
        return None;
    }
    let preferred_port = if core.policy.mcp_ephemeral_port {
        0
    } else {
        core.settings
            .lock()
            .map(|s| s.mcp.port)
            .unwrap_or(config::settings::DEFAULT_MCP_PORT)
    };
    let (port, listener) = match mcp::server::bind_port(preferred_port) {
        Ok(p) => p,
        Err(e) => {
            log::error!("MCP 端口 {} bind 失败: {}", preferred_port, e);
            return None;
        }
    };
    if let Ok(mut mp) = core.mcp_port.lock() {
        *mp = Some(port);
    }
    let registry = core
        .paths
        .mcp_registry
        .as_deref()
        .and_then(|path| mcp::registry::RegistryHandle::register_at(path, port).ok());
    if let Ok(mut reg_slot) = core.registry.lock() {
        *reg_slot = registry.clone();
    }

    let mcp_shared = Arc::new(mcp::state::McpShared::new(
        Arc::clone(core),
        core.connections.clone(),
        core.connecting.clone(),
        core.sequences.clone(),
        registry.clone(),
        core.call_log.clone(),
    ));

    let shared_clone = Arc::clone(&mcp_shared);
    core.runtime.spawn(async move {
        if let Err(e) = mcp::server::run_server(shared_clone, listener).await {
            log::error!("MCP server 退出: {}", e);
        }
    });

    if registry.is_some() {
        let weak = Arc::downgrade(core);
        core.runtime.spawn(async move {
            loop {
                // 登记已写入首次心跳。与注销使用同一把锁，避免退出后被心跳补登记。
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                let Some(core) = weak.upgrade() else { break };
                let Ok(slot) = core.registry.lock() else {
                    break;
                };
                let Some(reg) = slot.as_ref().filter(|r| r.port() == port) else {
                    break;
                };
                let _ = reg.heartbeat();
            }
        });
    }

    Some(port)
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
    if let Some(reg) = core.registry.lock().ok().and_then(|mut slot| slot.take()) {
        let _ = reg.unregister();
    }
    if let Ok(mut port) = core.mcp_port.lock() {
        *port = None;
    }
}
