//! 自动重连绑定与单次重连尝试服务。

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::config::settings::{DataBits, FlowControl, Parity, StopBits};
use crate::connection::{
    ConnectingGuard, ConnectionHandle, ConnectionMode, ConnectionState, SerialParams, WriteCommand,
};
use crate::events::{GlobalEvent, WindowEvent};
use crate::state::AppCore;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutoConnectParams {
    pub port: String,
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow_control: FlowControl,
}

#[derive(Clone, Debug, Serialize)]
pub struct AutoConnectBinding {
    pub id: u64,
    pub params: AutoConnectParams,
}

// 注册前串口事件不能发往正式窗口，但文件存盘需要识别自动重连的原窗口。
const PENDING_PREFIX: &str = "auto-connect-pending-";

pub(crate) fn logging_owner(label: &str) -> &str {
    label.strip_prefix(PENDING_PREFIX).unwrap_or(label)
}

struct PendingConnection(Option<ConnectionHandle>);

impl PendingConnection {
    /// 持有 connections 锁时登记。返回的事件须在释放同一把锁之前发给窗口。
    fn register(
        mut self,
        connections: &mut HashMap<String, ConnectionHandle>,
        label: &str,
    ) -> Result<Option<ConnectionState>, String> {
        let handle = self.0.as_ref().ok_or("自动连接已取消")?;
        if connections.contains_key(&handle.port)
            || connections.values().any(|h| {
                h.window_label
                    .read()
                    .map(|owner| owner.as_str() == label)
                    .unwrap_or(false)
            })
        {
            return Ok(None);
        }
        if !handle.running.load(Ordering::SeqCst) || handle.rx_history.open_cursor().is_none() {
            return Ok(None);
        }
        *handle
            .window_label
            .write()
            .map_err(|error| error.to_string())? = label.to_string();
        let event = handle.connection_state(true);
        let handle = self.0.take().ok_or("自动连接已取消")?;
        connections.insert(handle.port.clone(), handle);
        Ok(Some(event))
    }
}

impl Drop for PendingConnection {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.running.store(false, Ordering::SeqCst);
            let _ = handle.write_tx.try_send(WriteCommand::Close);
        }
    }
}

pub fn cancel_window(
    core: &AppCore,
    label: &str,
) -> Result<Option<Arc<AutoConnectBinding>>, String> {
    let mut bindings = core
        .auto_connect_bindings
        .lock()
        .map_err(|error| error.to_string())?;
    let previous = bindings.remove(label);
    core.emit_to(label, WindowEvent::AutoConnectChanged(None));
    Ok(previous)
}

pub fn get_auto_connect(
    core: &AppCore,
    window_label: &str,
) -> Result<Option<AutoConnectBinding>, String> {
    let bindings = core
        .auto_connect_bindings
        .lock()
        .map_err(|error| error.to_string())?;
    Ok(bindings
        .get(window_label)
        .map(|binding| binding.as_ref().clone()))
}

pub fn set_auto_connect(
    core: &AppCore,
    window_label: &str,
    params: Option<AutoConnectParams>,
) -> Result<Option<AutoConnectBinding>, String> {
    let Some(mut params) = params else {
        cancel_window(core, window_label)?;
        return Ok(None);
    };
    if !core.policy.auto_connect_enabled {
        return Err("当前运行模式已禁用自动连接".to_string());
    }
    params.port = params.port.trim().to_string();
    if params.port.is_empty() || params.baud_rate == 0 || !matches!(params.stop_bits, 1 | 2) {
        return Err("请先选择有效的端口和串口参数".to_string());
    }
    let mut bindings = core
        .auto_connect_bindings
        .lock()
        .map_err(|error| error.to_string())?;
    if bindings
        .iter()
        .any(|(owner, binding)| owner != window_label && binding.params.port == params.port)
    {
        return Err(format!("端口 {} 已在其他窗口开启自动连接", params.port));
    }
    let binding = AutoConnectBinding {
        id: core.auto_connect_seq.fetch_add(1, Ordering::Relaxed),
        params,
    };
    bindings.insert(window_label.to_string(), Arc::new(binding.clone()));
    core.emit_to(
        window_label,
        WindowEvent::AutoConnectChanged(Some(binding.clone())),
    );
    Ok(Some(binding))
}

pub async fn auto_connect_once(
    core: Arc<AppCore>,
    window_label: String,
    binding_id: u64,
) -> Result<bool, String> {
    if !core.policy.auto_connect_enabled {
        return Ok(false);
    }
    tokio::task::spawn_blocking(move || attempt_connection(&core, &window_label, binding_id))
        .await
        .map_err(|error| format!("自动连接任务执行异常: {}", error))?
}

fn attempt_connection(core: &Arc<AppCore>, label: &str, binding_id: u64) -> Result<bool, String> {
    let binding = {
        let bindings = core
            .auto_connect_bindings
            .lock()
            .map_err(|error| error.to_string())?;
        let Some(binding) = bindings.get(label).filter(|b| b.id == binding_id) else {
            return Ok(false);
        };
        binding.clone()
    };
    let params = &binding.params;
    let _connecting = {
        let connections = core.connections.lock().map_err(|error| error.to_string())?;
        if let Some(existing) = connections.get(&params.port) {
            let owned = existing.running.load(Ordering::SeqCst)
                && existing
                    .window_label
                    .read()
                    .map(|owner| owner.as_str() == label)
                    .unwrap_or(false);
            if owned {
                core.emit_to(
                    label,
                    WindowEvent::ConnectionState(existing.connection_state(true)),
                );
            }
            return Ok(owned);
        }
        if connections.values().any(|handle| {
            handle
                .window_label
                .read()
                .map(|owner| owner.as_str() == label)
                .unwrap_or(false)
        }) {
            return Ok(false);
        }
        let Some(guard) = ConnectingGuard::acquire(&core.connecting, &params.port) else {
            return Ok(false);
        };
        guard
    };
    let serial_params = SerialParams {
        port: params.port.clone(),
        baud_rate: params.baud_rate,
        data_bits: params.data_bits,
        parity: params.parity,
        stop_bits: if params.stop_bits == 2 {
            StopBits::Two
        } else {
            StopBits::One
        },
        flow_control: params.flow_control,
    };
    let (handle, mode) = crate::connection::spawn_connection(
        serial_params,
        Arc::clone(core),
        format!("{PENDING_PREFIX}{label}"),
        core.connections.clone(),
        core.registry_clone(),
        false,
    )?;
    let pending = PendingConnection(Some(handle));
    let bindings = core
        .auto_connect_bindings
        .lock()
        .map_err(|error| error.to_string())?;
    if !bindings
        .get(label)
        .is_some_and(|current| current.id == binding_id)
        || !core.host.window_exists(label)
    {
        return Ok(false);
    }
    let snapshot = {
        let mut connections = core.connections.lock().map_err(|error| error.to_string())?;
        let Some(event) = pending.register(&mut connections, label)? else {
            return Ok(false);
        };
        core.emit_to(label, WindowEvent::ConnectionState(event));
        connections
            .values()
            .map(|handle| crate::mcp::registry::ConnInfo {
                com: handle.port.clone(),
                baud: handle.baud,
            })
            .collect()
    };
    core.emit_to(label, WindowEvent::ConnectionMode(ConnectionMode { mode }));
    drop(bindings);
    super::logging::on_port_attached(core, &params.port, label);
    if let Some(registry) = core.registry_clone() {
        let _ = registry.update_connections(snapshot);
    }
    core.emit_global(GlobalEvent::McpConnectionsChanged);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::state::test_support::fake_connection;

    #[test]
    fn registration_refuses_a_connection_lost_after_spawn() {
        for reader_closed in [false, true] {
            let mut connections = HashMap::new();
            let (handle, _writes) = fake_connection("COM7");
            let original_owner = handle.window_label.clone();
            let pending_owner = original_owner.read().unwrap().clone();
            if reader_closed {
                handle.rx_history.close();
            } else {
                handle.running.store(false, Ordering::SeqCst);
            }
            let event = PendingConnection(Some(handle))
                .register(&mut connections, "main")
                .unwrap();
            assert!(event.is_none());
            assert!(connections.is_empty());
            assert_eq!(*original_owner.read().unwrap(), pending_owner);

            let (next, _writes) = fake_connection("COM7");
            let event = PendingConnection(Some(next))
                .register(&mut connections, "main")
                .unwrap()
                .unwrap();
            assert!(event.connected);
            assert_eq!(event.port.as_deref(), Some("COM7"));
            assert_eq!(*connections["COM7"].window_label.read().unwrap(), "main");
        }
    }
}
