use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::connection::ConnectionHandle;
use crate::mcp::call_log::McpCallLog;
use crate::mcp::registry::RegistryHandle;
use crate::services::sequence::SequenceMap;
use crate::state::AppCore;

/// MCP handler 与核心服务共享的状态。
pub struct McpShared {
    /// 核心应用上下文。生产路径恒为 `Some`；无头协议测试夹具中为 `None`。
    pub core: Option<Arc<AppCore>>,
    pub connections: Arc<Mutex<HashMap<String, ConnectionHandle>>>,
    pub connecting: crate::connection::ConnectingSet,
    pub sequences: SequenceMap,
    pub registry: Option<RegistryHandle>,
    pub call_log: Arc<Mutex<McpCallLog>>,
    pub tool_gate: Arc<tokio::sync::Semaphore>,
    pub tool_gate_priority: Arc<tokio::sync::Semaphore>,
}

impl McpShared {
    pub fn new(
        core: Arc<AppCore>,
        connections: Arc<Mutex<HashMap<String, ConnectionHandle>>>,
        connecting: crate::connection::ConnectingSet,
        sequences: SequenceMap,
        registry: Option<RegistryHandle>,
        call_log: Arc<Mutex<McpCallLog>>,
    ) -> Self {
        McpShared {
            core: Some(core),
            connections,
            connecting,
            sequences,
            registry,
            call_log,
            tool_gate: Arc::new(tokio::sync::Semaphore::new(
                crate::mcp::server::MCP_MAX_CONCURRENT_REQUESTS,
            )),
            tool_gate_priority: Arc::new(tokio::sync::Semaphore::new(
                crate::mcp::server::MCP_PRIORITY_TOOL_CONCURRENCY,
            )),
        }
    }

    pub fn core(&self) -> Option<&Arc<AppCore>> {
        self.core.as_ref()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub(crate) fn test_shared() -> Arc<McpShared> {
        Arc::new(McpShared {
            core: None,
            connections: Arc::new(Mutex::new(HashMap::new())),
            connecting: crate::connection::ConnectingSet::default(),
            sequences: Arc::new(Mutex::new(HashMap::new())),
            registry: None,
            call_log: Arc::new(Mutex::new(Default::default())),
            tool_gate: Arc::new(tokio::sync::Semaphore::new(
                crate::mcp::server::MCP_MAX_CONCURRENT_REQUESTS,
            )),
            tool_gate_priority: Arc::new(tokio::sync::Semaphore::new(
                crate::mcp::server::MCP_PRIORITY_TOOL_CONCURRENCY,
            )),
        })
    }

    pub(crate) fn fake_connection(
        port: &str,
    ) -> (
        crate::connection::ConnectionHandle,
        crossbeam_channel::Receiver<crate::connection::WriteCommand>,
    ) {
        let (tx, rx) = crossbeam_channel::bounded::<crate::connection::WriteCommand>(256);
        let handle = crate::connection::ConnectionHandle {
            running: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            tx_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            rx_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            write_tx: tx,
            exit: Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new())),
            port: port.to_string(),
            baud: 115200,
            rx_history: Arc::new(crate::buffer::rx_history::RxHistory::new(1000)),
            window_label: Arc::new(std::sync::RwLock::new(format!("mcp-{}", port))),
            line_index: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            mcp_origin: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            flow_control: crate::config::settings::FlowControl::None,
            status_port: None,
        };
        (handle, rx)
    }
}
