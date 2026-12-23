use std::collections::HashMap;
use std::sync::atomic::Ordering as AtomicOrdering;
use std::sync::Arc;

use crate::connection::{
    detached_label, is_detached_label, spawn_connection, ConnectingGuard, ConnectionHandle,
    SerialParams, WriteCommand,
};
use crate::events::{GlobalEvent, WindowEvent};
use crate::policy::tray::{sort_ports_natural, ConnPolicy};
use crate::state::AppCore;

/// 解析目标端口:供 Tauri command / MCP 工具从 `connections` 取出唯一连接或校验指定端口。
///
/// - `None` + 0 连接:报错(未连接)
/// - `None` + 1 连接:返回该 port(保持单连接行为,前端不传 port 时取唯一)
/// - `None` + 2+ 连接:报"多个连接,请指定端口"
/// - `Some(p)` 存在:返回 p
/// - `Some(p)` 不存在:报"端口 X 未连接"
pub fn resolve_port(
    conns: &HashMap<String, ConnectionHandle>,
    port: Option<String>,
) -> Result<String, String> {
    match port {
        Some(p) => {
            if conns.contains_key(&p) {
                Ok(p)
            } else {
                Err(format!("端口 {} 未连接", p))
            }
        }
        None => {
            if conns.is_empty() {
                Err("未连接串口".to_string())
            } else if conns.len() == 1 {
                Ok(conns.keys().next().unwrap().clone())
            } else {
                Err("多个连接,请指定端口".to_string())
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn connect(
    core: Arc<AppCore>,
    caller_label: String,
    port: String,
    baud_rate: u32,
    data_bits: String,
    parity: String,
    stop_bits: u8,
    flow_control: String,
) -> Result<(), String> {
    super::auto_connect::cancel_window(&core, &caller_label)?;
    tokio::task::spawn_blocking(move || {
        connect_impl(
            &core,
            caller_label,
            port,
            baud_rate,
            data_bits,
            parity,
            stop_bits,
            flow_control,
        )
    })
    .await
    .map_err(|e| format!("连接任务执行异常: {}", e))?
}

#[allow(clippy::too_many_arguments)]
fn connect_impl(
    core: &Arc<AppCore>,
    caller_label: String,
    port: String,
    baud_rate: u32,
    data_bits: String,
    parity: String,
    stop_bits: u8,
    flow_control: String,
) -> Result<(), String> {
    let data_bits = match data_bits.as_str() {
        "Five" => crate::config::settings::DataBits::Five,
        "Six" => crate::config::settings::DataBits::Six,
        "Seven" => crate::config::settings::DataBits::Seven,
        _ => crate::config::settings::DataBits::Eight,
    };
    let parity = match parity.as_str() {
        "Odd" => crate::config::settings::Parity::Odd,
        "Even" => crate::config::settings::Parity::Even,
        _ => crate::config::settings::Parity::None,
    };
    let stop_bits = match stop_bits {
        2 => crate::config::settings::StopBits::Two,
        _ => crate::config::settings::StopBits::One,
    };
    let flow_control = match flow_control.as_str() {
        "Software" => crate::config::settings::FlowControl::Software,
        "Hardware" => crate::config::settings::FlowControl::Hardware,
        _ => crate::config::settings::FlowControl::None,
    };

    let params = SerialParams {
        port: port.clone(),
        baud_rate,
        data_bits,
        parity,
        stop_bits,
        flow_control,
    };

    // check→占位 持锁(原子,防 TOCTOU),真正的 spawn 放到锁外。
    // 不能持锁贯穿到 spawn:spawn_connection 内的 serialport open + DTR/RTS 拉高是阻塞
    // 调用(实测可卡数秒),持全局 connections 锁做它会把其它已连端口的
    // send/disconnect/get_status/reset_stats 一起冻住。改用 ConnectingGuard 占位守 TOCTOU。
    let guard = {
        let mut conns = core.connections.lock().map_err(|e| e.to_string())?;
        check_window_available(core, &conns, &caller_label)?;
        if let Some(existing) = conns.get(&port) {
            if is_zombie(existing) {
                conns.remove(&port);
            } else if existing_label_is_mcp(existing) {
                *existing.window_label.write().map_err(|e| e.to_string())? = caller_label.clone();
                core.emit_to(
                    &caller_label,
                    WindowEvent::ConnectionState(existing.connection_state(true)),
                );
                drop(conns);
                super::logging::on_port_attached(core, &port, &caller_label);
                core.emit_global(GlobalEvent::McpConnectionsChanged);
                return Ok(());
            } else {
                return Err(format!("端口 {} 已连接", port));
            }
        }
        match ConnectingGuard::acquire(&core.connecting, &port) {
            Some(g) => g,
            None => return Err(format!("端口 {} 正在连接中,请稍后重试", port)),
        }
    };

    let (handle, _mode) = match spawn_connection(
        params,
        Arc::clone(core),
        caller_label.clone(),
        core.connections.clone(),
        core.registry_clone(),
        false,
    ) {
        Ok(h) => h,
        Err(e) => {
            let lower = e.to_lowercase();
            let port_busy = lower.contains("access is denied")
                || lower.contains("being used by another process")
                || lower.contains("accessdenied")
                || lower.contains("permission");
            if port_busy {
                return Err("端口被占用,可能上次连接未完全释放,请稍后重试".to_string());
            }
            return Err(e);
        }
    };
    let snapshot: Vec<crate::mcp::registry::ConnInfo> = {
        let mut conns = core.connections.lock().map_err(|e| e.to_string())?;
        if is_zombie(&handle) {
            return Err(format!("端口 {} 在连接过程中已断开", port));
        }
        // 打开串口可能耗时数秒，窗口已关闭或被另一条连接占用时不可再登记。
        if let Err(e) = check_window_available(core, &conns, &caller_label) {
            handle.running.store(false, AtomicOrdering::SeqCst);
            let _ = handle.write_tx.try_send(WriteCommand::Close);
            return Err(e);
        }
        let event = handle.connection_state(true);
        conns.insert(port.clone(), handle);
        core.emit_to(&caller_label, WindowEvent::ConnectionState(event));
        conns
            .values()
            .map(|h| crate::mcp::registry::ConnInfo {
                com: h.port.clone(),
                baud: h.baud,
            })
            .collect()
    };
    drop(guard);
    super::logging::on_port_attached(core, &port, &caller_label);
    if let Some(reg) = core.registry_clone() {
        let _ = reg.update_connections(snapshot);
    }
    core.emit_global(GlobalEvent::McpConnectionsChanged);
    Ok(())
}

/// 已有连接当前是否没有窗口显示(label 为 mcp-{port}):agent 建的、或窗口关掉后留在后台的。
/// GUI connect 命中时挂上(改成本窗口 label),不重开串口。
fn existing_label_is_mcp(h: &ConnectionHandle) -> bool {
    h.window_label
        .read()
        .ok()
        .map(|s| is_detached_label(&s))
        .unwrap_or(false)
}

fn check_window_available(
    core: &AppCore,
    conns: &HashMap<String, ConnectionHandle>,
    label: &str,
) -> Result<(), String> {
    if !core.host.window_exists(label) {
        return Err("串口窗口已关闭".into());
    }
    if conns
        .values()
        .any(|h| !is_zombie(h) && h.window_label.read().is_ok_and(|wl| *wl == label))
    {
        return Err("当前窗口已经连接串口".into());
    }
    Ok(())
}

/// 判断已有连接是否为僵尸(reader/writer 已退出但 handle 仍残留在 map)。
/// 被动断开(拔线)时 reader 报错退出 → monitoring 线程未及时 remove 前,
/// 此 handle running=false 但仍在 map 中。重连 connect 命中它时按僵尸处理:
/// remove 后重建,不报"已连接"卡死重连。
fn is_zombie(h: &ConnectionHandle) -> bool {
    !h.running.load(std::sync::atomic::Ordering::SeqCst)
}

pub async fn disconnect(
    core: Arc<AppCore>,
    caller_label: String,
    port: Option<String>,
) -> Result<(), String> {
    let binding = super::auto_connect::cancel_window(&core, &caller_label)?;
    tokio::task::spawn_blocking(move || {
        let resolved = {
            let conns = core.connections.lock().map_err(|e| e.to_string())?;
            if let Some(binding) = &binding {
                let target = port.as_deref().unwrap_or(&binding.params.port);
                if !conns.get(target).is_some_and(|connection| {
                    connection
                        .window_label
                        .read()
                        .map(|owner| owner.as_str() == caller_label)
                        .unwrap_or(false)
                }) {
                    drop(conns);
                    super::logging::stop_if_owned(&core, &caller_label, &binding.params.port);
                    return Ok(());
                }
            }
            let resolved = resolve_port(&conns, port)?;
            if !conns.get(&resolved).is_some_and(|connection| {
                connection
                    .window_label
                    .read()
                    .map(|owner| owner.as_str() == caller_label.as_str())
                    .unwrap_or(false)
            }) {
                return Err("该端口不属于当前窗口".to_string());
            }
            resolved
        };
        disconnect_owned_port(&core, &resolved, Some(&caller_label))?;
        // 等待读写线程提交尾行后再刷新文件，异常掉线由自动重连继续写同一文件。
        super::logging::stop_if_owned(&core, &caller_label, &resolved);
        Ok(())
    })
    .await
    .map_err(|e| format!("断开连接任务执行异常: {}", e))?
}

pub fn release_window_connections(core: &AppCore, window_label: &str, policy: ConnPolicy) {
    let _ = super::auto_connect::cancel_window(core, window_label);
    let (detached, to_disconnect): (Vec<String>, Vec<String>) = {
        let Ok(conns) = core.connections.lock() else {
            return;
        };
        let mut detached = Vec::new();
        let mut to_disconnect = Vec::new();
        for h in conns.values() {
            let is_ours = h
                .window_label
                .read()
                .ok()
                .map(|wl| wl.as_str() == window_label)
                .unwrap_or(false);
            if !is_ours {
                continue;
            }
            let keep = match policy {
                ConnPolicy::DetachAll => true,
                ConnPolicy::ReleaseGuiKeepAgent => h.mcp_origin.load(AtomicOrdering::SeqCst),
            };
            if keep {
                if let Ok(mut wl) = h.window_label.write() {
                    *wl = detached_label(&h.port);
                }
                core.port_loggers.detach_window(&h.port, window_label);
                detached.push(h.port.clone());
            } else {
                to_disconnect.push(h.port.clone());
            }
        }
        (detached, to_disconnect)
    };
    if !detached.is_empty() {
        core.emit_global(GlobalEvent::McpConnectionsChanged);
    }
    for p in &to_disconnect {
        if disconnect_owned_port(core, p, Some(window_label)).is_ok() {
            super::logging::stop_if_owned(core, window_label, p);
        }
    }
    // 后台连接已解除窗口归属，剩下的是关闭窗口的未连接预开或已停的上次路径。
    core.port_loggers
        .stop_unconnected_for_window(window_label, |_| false);
}

pub fn disconnect_port(core: &AppCore, port: &str) -> Result<(), String> {
    disconnect_owned_port(core, port, None)
}

fn disconnect_owned_port(
    core: &AppCore,
    port: &str,
    expected_owner: Option<&str>,
) -> Result<(), String> {
    disconnect_checked(core, port, expected_owner, None)
}

pub fn switch_to_classic(
    core: &AppCore,
    keep: bool,
    release_id: Option<String>,
) -> Result<(), String> {
    use crate::shared::switch;
    let info = core.switch_info();
    if let Some(id) = release_id {
        let port = switch::check_release(&info, &id)?;
        switch::launch(false, &info, true)?;
        disconnect_checked(core, &port, None, Some(&id))
    } else {
        switch::launch(false, &info, keep)
    }
}

fn disconnect_checked(
    core: &AppCore,
    port: &str,
    expected_owner: Option<&str>,
    expected_id: Option<&str>,
) -> Result<(), String> {
    let (handle, seq_stopped) = {
        let mut conns = core.connections.lock().map_err(|e| e.to_string())?;
        let Some(existing) = conns.get(port) else {
            return Ok(());
        };
        if let Some(id) = expected_id {
            if crate::shared::switch::release_id(existing).as_deref() != Some(id)
                || crate::connection::file_send::transferring()
                || crate::services::sequence::sequence_get_state(&core.sequences, port).0
                || core.port_loggers.status_for_port(port).active
            {
                return Err("连接已变化或正在使用，已保留当前连接".into());
            }
        }
        if let Some(label) = expected_owner {
            if !existing
                .window_label
                .read()
                .is_ok_and(|owner| *owner == label)
            {
                return Err("该端口已被其他窗口接管".into());
            }
        }
        let stopped = crate::services::sequence::sequence_abort(&core.sequences, port);
        (conns.remove(port).unwrap(), stopped)
    };
    let window_label = handle.window_label.clone();
    handle.running.store(false, AtomicOrdering::SeqCst);
    let _ = handle.write_tx.try_send(WriteCommand::Close);
    if let Ok(e) = handle.exit.0.lock() {
        if !*e {
            let _ = handle
                .exit
                .1
                .wait_timeout(e, std::time::Duration::from_secs(1));
        }
    }
    let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
    if seq_stopped {
        core.emit_to(
            &wl,
            WindowEvent::SequenceDone(crate::services::sequence::SequenceDone { aborted: true }),
        );
    }
    core.emit_to(
        &wl,
        WindowEvent::ConnectionState(handle.connection_state(false)),
    );
    core.emit_global(GlobalEvent::McpConnectionsChanged);
    Ok(())
}

/// 一条可用串口:端口号 + 设备名(设备名没有时为 None)。设备名取设备管理器
/// 同款的友好名:Windows 上由 util::port_names 的 SetupAPI 枚举提供
/// (SPDRP_FRIENDLYNAME,如 "USB-SERIAL CH340 (COM3)"),serialport 自身只对
/// USB 设备填名字(product 字段),SetupAPI 没拿到时退回它。
#[derive(serde::Serialize, Clone)]
pub struct PortEntry {
    pub port: String,
    pub device: Option<String>,
}

/// serialport 自带信息的兜底提取:USB 设备在 Windows 上 product 即友好名,
/// 为空退回 manufacturer;非 USB / 未知类型没有可展示的名字。
fn device_name(port_type: &serialport::SerialPortType) -> Option<String> {
    let non_empty = |s: &Option<String>| {
        s.as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    match port_type {
        serialport::SerialPortType::UsbPort(usb) => {
            non_empty(&usb.product).or_else(|| non_empty(&usb.manufacturer))
        }
        _ => None,
    }
}

/// 内部:列出可用串口(端口号 + 设备名)。供 Tauri command 和 MCP 工具共用。
pub fn list_ports_inner() -> Vec<PortEntry> {
    // 端口集合以 serialport 为准(它还处理注册表兜底枚举);设备名优先取
    // SetupAPI 友好名(覆盖所有设备类型,包括主板串口/蓝牙/虚拟串口),
    // 取不到再退回 serialport 的 USB 信息。
    let friendly_names = crate::util::port_names::friendly_names_by_port();
    serialport::available_ports()
        .map(|ports| {
            ports
                .into_iter()
                .map(|p| PortEntry {
                    device: friendly_names
                        .get(&p.port_name)
                        .cloned()
                        .or_else(|| device_name(&p.port_type)),
                    port: p.port_name,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub async fn list_ports() -> Result<Vec<PortEntry>, String> {
    let ports = tokio::task::spawn_blocking(list_ports_inner)
        .await
        .map_err(|e| format!("枚举串口任务执行异常: {}", e))?;
    Ok(ports)
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct McpOnlyConn {
    pub port: String,
    pub baud: u32,
    pub conn_id: String,
}

pub fn get_mcp_only_connections(core: &AppCore) -> Result<Vec<McpOnlyConn>, String> {
    let conns = core.connections.lock().map_err(|e| e.to_string())?;
    let mut list: Vec<McpOnlyConn> = conns
        .values()
        .filter(|h| !is_zombie(h) && existing_label_is_mcp(h))
        .filter_map(|h| {
            Some(McpOnlyConn {
                port: h.port.clone(),
                baud: h.baud,
                conn_id: h.rx_history.conn_id()?.to_owned(),
            })
        })
        .collect();
    list.sort_by(|a, b| a.port.cmp(&b.port));
    Ok(list)
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ModemStatusResp {
    pub connected: bool,
    pub cts: bool,
    pub dsr: bool,
}

pub fn get_modem_status(core: &AppCore, port: &str) -> Result<ModemStatusResp, String> {
    let conns = core.connections.lock().map_err(|e| e.to_string())?;
    Ok(match conns.get(port).and_then(|h| h.modem_status()) {
        Some((cts, dsr)) => ModemStatusResp {
            connected: true,
            cts,
            dsr,
        },
        None => ModemStatusResp {
            connected: false,
            cts: false,
            dsr: false,
        },
    })
}

pub fn agent_connected_ports(core: &AppCore) -> Vec<String> {
    core.connections
        .lock()
        .map(|c| agent_connected_ports_in(&c))
        .unwrap_or_default()
}

fn agent_connected_ports_in(conns: &HashMap<String, ConnectionHandle>) -> Vec<String> {
    let mut ports: Vec<String> = conns
        .values()
        .filter(|h| h.mcp_origin.load(AtomicOrdering::SeqCst) && !is_zombie(h))
        .map(|h| h.port.clone())
        .collect();
    sort_ports_natural(&mut ports);
    ports
}

pub fn get_window_history(
    core: &AppCore,
    port: &str,
    expected_conn_id: Option<&str>,
) -> Result<Vec<Arc<crate::buffer::log_line::LogLine>>, String> {
    let history = {
        let conns = core.connections.lock().map_err(|e| e.to_string())?;
        match (conns.get(port), expected_conn_id) {
            (Some(h), Some(id)) if h.rx_history.conn_id() == Some(id) && !is_zombie(h) => {
                h.rx_history.clone()
            }
            (_, Some(_)) => return Err("回填连接已断开或更换".into()),
            (Some(h), None) => h.rx_history.clone(),
            (None, None) => return Ok(Vec::new()),
        }
    };
    let snapshot = history.since_snapshot(0);
    if expected_conn_id.is_some() && snapshot.closed {
        return Err("回填连接已断开或更换".into());
    }
    Ok(snapshot.rows.into_iter().map(|(_, _, line)| line).collect())
}

#[derive(Default, serde::Serialize)]
pub struct AiLogRefValidation {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_seq: Option<u64>,
}

fn validate_ref(
    mcp_running: bool,
    handle: Option<&ConnectionHandle>,
    conn_id: &str,
    min_seq: u64,
    max_seq: u64,
) -> AiLogRefValidation {
    let invalid = |message: &str| AiLogRefValidation {
        error: Some(message.into()),
        ..Default::default()
    };
    if min_seq == 0 || max_seq < min_seq {
        return invalid("所选日志缺少有效序号，请改用普通复制");
    }
    if !mcp_running {
        return invalid("MCP 服务未运行，请在设置中启用或改用普通复制");
    }
    let disconnected = "所选日志所属连接已断开或重连，请改用普通复制";
    let Some(h) = handle.filter(|h| !is_zombie(h) && h.rx_history.conn_id() == Some(conn_id))
    else {
        return invalid(disconnected);
    };
    let (oldest_seq, latest_seq, closed) = h.rx_history.bounds_snapshot();
    if closed {
        return invalid(disconnected);
    }
    let error = match oldest_seq {
        None => Some("当前连接没有可读取的历史，请改用普通复制".into()),
        Some(first) if min_seq < first => Some(format!(
            "所选区间已被淘汰（最早可查 seq: {first}），请改用普通复制"
        )),
        _ if max_seq > latest_seq => Some("所选序号超出当前连接范围，请改用普通复制".into()),
        _ => None,
    };
    AiLogRefValidation {
        ok: error.is_none(),
        error,
        oldest_seq,
        latest_seq: Some(latest_seq),
    }
}

pub fn validate_ai_log_ref(
    core: &AppCore,
    port: &str,
    conn_id: &str,
    min_seq: u64,
    max_seq: u64,
) -> Result<AiLogRefValidation, String> {
    let running = core.mcp_port.lock().map_err(|e| e.to_string())?.is_some();
    let conns = core.connections.lock().map_err(|e| e.to_string())?;
    Ok(validate_ref(
        running,
        conns.get(port),
        conn_id,
        min_seq,
        max_seq,
    ))
}

/// 仅接管菜单选中的那次物理连接。菜单打开后断线、重连或被抢先接管都不能重新打开设备。
pub fn attach_mcp_connection(
    core: &AppCore,
    label: &str,
    target: &McpOnlyConn,
) -> Result<(), String> {
    let conns = core.connections.lock().map_err(|e| e.to_string())?;
    let handle = conns
        .get(&target.port)
        .filter(|h| !is_zombie(h) && h.rx_history.conn_id() == Some(target.conn_id.as_str()))
        .ok_or_else(|| format!("{} 已断开或重连，请重新选择", target.port))?;
    check_window_available(core, &conns, label)?;
    {
        let mut owner = handle.window_label.write().map_err(|e| e.to_string())?;
        if !is_detached_label(&owner) {
            return Err(format!("{} 已被其他窗口接管", target.port));
        }
        *owner = label.to_owned();
    }
    core.emit_to(
        label,
        WindowEvent::ConnectionState(handle.connection_state(true)),
    );
    drop(conns);
    super::logging::on_port_attached(core, &target.port, label);
    core.emit_global(GlobalEvent::McpConnectionsChanged);
    Ok(())
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct WindowConnState {
    pub ok: bool,
    pub port: Option<String>,
    pub connected: bool,
    pub conn_id: Option<String>,
    pub baud: Option<u32>,
    pub tx_bytes: Option<u64>,
    pub rx_bytes: Option<u64>,
}

pub fn get_window_conn_state(core: &AppCore, label: &str) -> Result<WindowConnState, String> {
    let conns = core.connections.lock().map_err(|e| e.to_string())?;
    let found = conns.values().find(|h| {
        !is_zombie(h)
            && h.window_label
                .read()
                .map(|wl| wl.as_str() == label)
                .unwrap_or(false)
    });
    match found {
        Some(h) => Ok(WindowConnState {
            ok: true,
            port: Some(h.port.clone()),
            connected: true,
            conn_id: h.rx_history.conn_id().map(str::to_owned),
            baud: Some(h.baud),
            tx_bytes: Some(h.tx_bytes.load(AtomicOrdering::SeqCst)),
            rx_bytes: Some(h.rx_bytes.load(AtomicOrdering::SeqCst)),
        }),
        None => Ok(WindowConnState {
            ok: true,
            port: None,
            connected: false,
            conn_id: None,
            baud: None,
            tx_bytes: None,
            rx_bytes: None,
        }),
    }
}

/// GUI 操作必须绑定窗口和物理连接。仅按 COM 号查找可能命中刚刚重连的另一窗口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowPort {
    pub label: String,
    pub port: String,
    pub conn_id: String,
}

impl WindowPort {
    pub(super) fn check(&self, handle: &ConnectionHandle) -> Result<(), String> {
        if is_zombie(handle)
            || handle.port != self.port
            || handle.rx_history.conn_id() != Some(self.conn_id.as_str())
            || !handle
                .window_label
                .read()
                .is_ok_and(|owner| *owner == self.label)
        {
            return Err("串口已断开、重连或变更归属，请确认当前连接".into());
        }
        Ok(())
    }
}

pub fn reset_stats(core: &AppCore, target: &WindowPort) -> Result<(), String> {
    let resolved = target.port.clone();
    let conns = core.connections.lock().map_err(|e| e.to_string())?;
    {
        let handle = conns.get(&resolved).ok_or("未连接串口")?;
        target.check(handle)?;
        let window_label = handle.window_label.clone();
        handle.tx_bytes.store(0, AtomicOrdering::SeqCst);
        handle.rx_bytes.store(0, AtomicOrdering::SeqCst);
        let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
        core.emit_to(
            &wl,
            WindowEvent::TxUpdate(crate::connection::TxUpdate {
                total: 0,
                port: resolved.clone(),
            }),
        );
        core.emit_to(
            &wl,
            WindowEvent::RxUpdate(crate::connection::RxUpdate {
                total: 0,
                port: resolved,
            }),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::Arc;

    use crossbeam_channel::bounded;

    use crate::buffer::rx_history::RxHistory;

    /// 构造测试用 ConnectionHandle:bounded channel + 各 Arc 字段 + rx_history。
    fn mock_handle(port: &str) -> ConnectionHandle {
        let (write_tx, _write_rx) = bounded::<WriteCommand>(8);
        ConnectionHandle {
            running: Arc::new(AtomicBool::new(true)),
            tx_bytes: Arc::new(AtomicU64::new(0)),
            rx_bytes: Arc::new(AtomicU64::new(0)),
            write_tx,
            exit: Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new())),
            port: port.to_string(),
            baud: 115200,
            rx_history: Arc::new(RxHistory::new(100)),
            window_label: Arc::new(std::sync::RwLock::new(format!("win-{}", port))),
            line_index: Arc::new(AtomicU64::new(0)),
            mcp_origin: Arc::new(AtomicBool::new(false)),
            flow_control: crate::config::settings::FlowControl::None,
            status_port: crate::connection::StatusPort::default(),
        }
    }

    /// 非硬件流控的连接没有查询句柄,CTS/DSR 一律"不可用"(界面不显示灯、MCP 给 null)。
    #[test]
    fn test_modem_status_unavailable_without_hardware_flow_control() {
        let h = mock_handle("COM3");
        assert_eq!(h.flow_control, crate::config::settings::FlowControl::None);
        assert!(h.status_port.is_none());
        assert_eq!(h.modem_status(), None);
    }

    /// 构造僵尸 handle:running=false,模拟 reader/writer 已退出(拔线等被动断开)
    /// 但 handle 仍残留在 connections map 的状态。
    fn mock_zombie_handle(port: &str) -> ConnectionHandle {
        let h = mock_handle(port);
        h.running.store(false, std::sync::atomic::Ordering::SeqCst);
        h
    }

    #[test]
    fn ai_log_ref_requires_live_identity_and_whole_retained_range() {
        use crate::buffer::log_line::{Dir, LogLine};
        let mut h = mock_handle("COM3");
        let id = crate::connection::new_connection_id();
        h.rx_history = Arc::new(RxHistory::with_conn_id(2, id.clone()));
        let valid =
            |port: Option<&ConnectionHandle>, start, end| validate_ref(true, port, &id, start, end);
        assert!(!valid(Some(&h), 0, 1).ok);
        assert!(!valid(Some(&h), 2, 1).ok);
        assert!(!valid(None, 1, 1).ok);
        assert!(!valid(Some(&h), 1, 1).ok);
        for text in [b"A", b"B", b"C"] {
            h.rx_history.push(
                Dir::Rx,
                LogLine::new(String::new(), Dir::Rx, text.to_vec(), &[], 0),
            );
        }
        let expired = valid(Some(&h), 1, 3);
        assert!(!expired.ok);
        assert_eq!((expired.oldest_seq, expired.latest_seq), (Some(2), Some(3)));
        assert!(!valid(Some(&h), 3, 4).ok);
        assert!(valid(Some(&h), 2, 3).ok);
        assert!(!validate_ref(false, Some(&h), &id, 2, 3).ok);
        let other = crate::connection::new_connection_id();
        assert_ne!(other, id);
        assert!(!validate_ref(true, Some(&h), &other, 2, 3).ok);
        assert_eq!(
            h.connection_state(true).conn_id.as_deref(),
            Some(id.as_str())
        );
        assert_eq!(
            h.connection_state(false).conn_id.as_deref(),
            Some(id.as_str())
        );
        h.running.store(false, AtomicOrdering::SeqCst);
        assert!(!valid(Some(&h), 2, 3).ok);
        h.running.store(true, AtomicOrdering::SeqCst);
        h.rx_history.close();
        assert!(!valid(Some(&h), 2, 3).ok);
    }

    /// 退出会掐断的 agent 连接 = agent 建的(mcp_origin)且仍存活;GUI 自建的和僵尸不算;
    /// 有没有窗口挂着都算(退出时一律断开);按 COM 号自然排序供提示文案用。
    #[test]
    fn test_agent_connected_ports_in_filters_origin_and_liveness() {
        let mut conns = HashMap::new();
        conns.insert("COM3".to_string(), mock_handle("COM3"));
        let a13 = mock_handle("COM13");
        a13.mcp_origin
            .store(true, std::sync::atomic::Ordering::SeqCst);
        conns.insert("COM13".to_string(), a13);
        let a5 = mock_handle("COM5");
        a5.mcp_origin
            .store(true, std::sync::atomic::Ordering::SeqCst);
        *a5.window_label.write().unwrap() = crate::connection::detached_label("COM5");
        conns.insert("COM5".to_string(), a5);
        let dead = mock_zombie_handle("COM9");
        dead.mcp_origin
            .store(true, std::sync::atomic::Ordering::SeqCst);
        conns.insert("COM9".to_string(), dead);

        assert_eq!(
            agent_connected_ports_in(&conns),
            vec!["COM5".to_string(), "COM13".to_string()]
        );
    }

    #[test]
    fn test_resolve_port_none_single_connection() {
        let mut conns = HashMap::new();
        conns.insert("COM3".to_string(), mock_handle("COM3"));
        assert_eq!(resolve_port(&conns, None).unwrap(), "COM3");
    }

    #[test]
    fn test_resolve_port_none_empty() {
        let conns: HashMap<String, ConnectionHandle> = HashMap::new();
        assert!(resolve_port(&conns, None).is_err());
    }

    #[test]
    fn test_resolve_port_none_multiple() {
        let mut conns = HashMap::new();
        conns.insert("COM3".to_string(), mock_handle("COM3"));
        conns.insert("COM5".to_string(), mock_handle("COM5"));
        let err = resolve_port(&conns, None).unwrap_err();
        assert!(err.contains("多个"), "应提示多个连接,实际: {}", err);
    }

    #[test]
    fn test_resolve_port_some_exists() {
        let mut conns = HashMap::new();
        conns.insert("COM3".to_string(), mock_handle("COM3"));
        assert_eq!(
            resolve_port(&conns, Some("COM3".to_string())).unwrap(),
            "COM3"
        );
    }

    #[test]
    fn test_resolve_port_some_not_exists() {
        let mut conns = HashMap::new();
        conns.insert("COM3".to_string(), mock_handle("COM3"));
        let err = resolve_port(&conns, Some("COM9".to_string())).unwrap_err();
        assert!(err.contains("COM9"), "应包含端口名,实际: {}", err);
    }

    // ===== 僵尸连接检测契约 =====
    // 拔线等被动断开时 reader 报错退出 → monitoring 线程 remove 前,
    // handle 仍残留在 map 且 running=false。重连 connect 命中时按僵尸处理,
    // 不报"已连接"卡死重连。以下测试锁定判定逻辑:running=false 即僵尸。

    #[test]
    fn test_alive_handle_not_zombie() {
        // 正常存活连接:running=true → 非僵尸
        let h = mock_handle("COM3");
        assert!(!is_zombie(&h), "存活连接不应判为僵尸");
    }

    #[test]
    fn test_dead_handle_is_zombie() {
        // reader/writer 已退出:running=false → 僵尸
        let h = mock_zombie_handle("COM3");
        assert!(is_zombie(&h), "running=false 的残留 handle 应判为僵尸");
    }

    #[test]
    fn test_zombie_label_not_mcp() {
        // 僵尸 handle 的 window_label 判定不受 running 影响:
        // win-{port} label 非 mcp 前缀,existing_label_is_mcp 返回 false。
        // (确认僵尸分支靠 running 判定,不与 mcp 接管分支混淆)
        let h = mock_zombie_handle("COM3");
        assert!(!existing_label_is_mcp(&h));
    }

    // ===== 设备名提取(端口下拉 hover 提示的数据源)=====
    // Windows 上 serialport 把 SPDRP_FRIENDLYNAME 填进 UsbPortInfo.product,
    // SPDRP_MFG 填进 manufacturer;非 USB / 未知类型没有可展示名字。
    fn usb_info(product: Option<&str>, manufacturer: Option<&str>) -> serialport::SerialPortType {
        serialport::SerialPortType::UsbPort(serialport::UsbPortInfo {
            vid: 0x1A86,
            pid: 0x7523,
            serial_number: None,
            manufacturer: manufacturer.map(str::to_string),
            product: product.map(str::to_string),
        })
    }

    #[test]
    fn test_device_name_prefers_usb_friendly_name() {
        // CH340 类设备:product 是 "USB-SERIAL CH340 (COM3)"
        assert_eq!(
            device_name(&usb_info(Some("USB-SERIAL CH340 (COM3)"), Some("wch.cn"))),
            Some("USB-SERIAL CH340 (COM3)".to_string())
        );
    }

    #[test]
    fn test_device_name_falls_back_to_manufacturer_when_product_empty() {
        assert_eq!(
            device_name(&usb_info(Some("  "), Some("FTDI"))),
            Some("FTDI".to_string())
        );
    }

    #[test]
    fn test_device_name_none_for_unknown_port_type() {
        // 注册表枚举出的未知类型端口没有设备名,hover 不显示提示
        assert_eq!(device_name(&serialport::SerialPortType::Unknown), None);
        assert_eq!(device_name(&serialport::SerialPortType::PciPort), None);
        assert_eq!(
            device_name(&serialport::SerialPortType::BluetoothPort),
            None
        );
    }

    /// 手工诊断用:`cargo test --lib -- --ignored dump`:
    /// 打印本机 list_ports_inner 的实际返回(端口 + 设备名)。用户反馈
    /// "有的 COM 没名字"时,先跑这个看是 SetupAPI 没枚举到还是合并没接上。
    #[test]
    #[ignore]
    fn dump_list_ports() {
        for p in list_ports_inner() {
            println!("  {} => {:?}", p.port, p.device);
        }
    }
}
