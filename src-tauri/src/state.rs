use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tauri::AppHandle;

use crate::config::settings::Settings;
use crate::connection::ConnectionHandle;
use crate::logging::port_log_manager::PortLogManager;
use crate::mcp::call_log::McpCallLog;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SettingsOpenRequest {
    pub request_id: Option<u64>,
    pub section: String,
    pub ext_module: Option<String>,
    pub anchor: Option<String>,
}

/// 应用全局状态。
pub struct AppState {
    pub shared: Option<crate::shared::Store>,
    /// 多连接句柄表:port → ConnectionHandle。Arc<Mutex<>> 是为与 MCP handler 共享**同一**连接状态
    /// (手动断开和 agent 断开操作同一个 Mutex,失去"同一条数据流"意义则败)。
    /// Tauri command 用 resolve_port 从中取出指定端口或唯一连接。
    pub connections: Arc<Mutex<HashMap<String, ConnectionHandle>>>,
    /// 在途连接的端口集合(打开串口是阻塞操作,不能持 connections 锁做)。
    /// 与 McpShared.connecting 必须是**同一个 Arc** clone,否则 GUI 与 agent 各占一份,
    /// 两边同时 connect 同一 port 时防不住 TOCTOU。见 ConnectingGuard。
    pub connecting: crate::connection::ConnectingSet,
    pub auto_connect_bindings:
        Mutex<HashMap<String, Arc<crate::commands::auto_connect::AutoConnectBinding>>>,
    /// 按端口隔离的文件日志管理器：每个串口独立拥有 FileLogger / line_sender / last_log_path，
    /// 多窗口并发录盘互不串流。
    pub port_loggers: Arc<PortLogManager>,
    pub settings: Mutex<Settings>,
    /// 输入框发送历史(最近在前,上限 500)。后端持有真相:push/clear 在这里改、落盘、广播,
    /// 前端只镜像事件推来的全量列表,多窗口同时发送不会互相覆盖。
    pub send_history: Mutex<crate::config::send_history::SendHistory>,
    pub mcp: crate::mcp::service::Service,
    pub incoming_switch: Mutex<Option<crate::shared::handoff::Request>>,
    /// MCP 工具调用记录(环形,上限 200)。与 McpShared.call_log 同一 Arc:
    /// call_tool 写,前端 get_mcp_call_log 读。
    pub call_log: Arc<Mutex<McpCallLog>>,
    /// 开窗时若带 port,把 {窗口label→(port,baud)} 记进此 pending,
    /// 新窗口 onMount 调 take_pending_takeover 取走后自动 connect 接管。
    /// 用 pending 而非 emit 事件:窗口 JS 加载有先后,事件可能早于监听注册丢失。
    pub pending_takeover: Mutex<std::collections::HashMap<String, (String, u32)>>,
    pub pending_settings: Mutex<Option<SettingsOpenRequest>>,
    #[allow(dead_code)]
    pub handle: AppHandle,
}

impl AppState {
    pub fn new(handle: AppHandle, mut settings: Settings) -> Self {
        let shared = crate::shared::Store::discover(
            false,
            &crate::config::config_dir(),
            crate::config::dir_mode() == crate::config::DirMode::Standard,
        );
        let history = if let Some(db) = &shared {
            if let Err(error) = db.refresh(&mut settings) {
                log::warn!("共享偏好读取失败：{error}");
            }
            crate::config::send_history::SendHistory::from_items(db.history().unwrap_or_default())
        } else {
            crate::config::send_history::SendHistory::load()
        };
        AppState {
            shared,
            connections: Arc::new(Mutex::new(HashMap::new())),
            connecting: Arc::new(Mutex::new(std::collections::HashSet::new())),
            auto_connect_bindings: Mutex::new(HashMap::new()),
            port_loggers: Arc::new(PortLogManager::new()),
            settings: Mutex::new(settings),
            send_history: Mutex::new(history),
            mcp: Default::default(),
            incoming_switch: Mutex::new(None),
            call_log: Arc::new(Mutex::new(McpCallLog::new())),
            pending_takeover: Mutex::new(std::collections::HashMap::new()),
            pending_settings: Mutex::new(None),
            handle,
        }
    }
}

pub(crate) fn watch_shared(app: &AppHandle) {
    use tauri::{Emitter, Manager};
    if app.state::<AppState>().shared.is_none() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let mut monitor = crate::shared::Monitor::default();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let Some(state) = app.try_state::<AppState>() else {
                break;
            };
            let Some(db) = &state.shared else { break };
            let [sequence, history, prefs] = monitor.changes(db);
            if prefs {
                let updated = state
                    .settings
                    .lock()
                    .ok()
                    .is_some_and(|mut s| db.refresh(&mut s).is_ok());
                if updated {
                    let _ = app.emit("settings-changed", ());
                }
            }
            if history {
                if let Ok(mut h) = state.send_history.lock() {
                    if let Ok(items) = db.history() {
                        if h.items() != items {
                            *h =
                                crate::config::send_history::SendHistory::from_items(items.clone());
                            let _ = app
                                .emit("send-history-changed", serde_json::json!({"items":items}));
                        }
                    }
                }
            }
            if sequence {
                let _ = app.emit("sequence-changed", serde_json::json!({"source":"shared"}));
            }
        }
    });
}

impl AppState {
    pub fn switch_info(&self) -> crate::shared::switch::SwitchInfo {
        let mut ports: Vec<String> = self
            .connections
            .lock()
            .map(|g| g.keys().cloned().collect())
            .unwrap_or_default();
        let busy = crate::connection::file_send::transferring()
            || self.connecting.lock().map_or(true, |g| !g.is_empty())
            || ports
                .iter()
                .any(|p| crate::commands::sequence::sequence_get_state(p).0);
        ports.extend(self.port_loggers.active_ports());
        let mut bound = true;
        if let Ok(bindings) = self.auto_connect_bindings.lock() {
            bound = !bindings.is_empty();
            ports.extend(bindings.values().map(|b| b.params.port.clone()));
        }
        let mut info = crate::shared::switch::info(true, self.shared.as_ref(), ports, busy);
        if let [port] = info.ports.as_slice() {
            if !bound && !busy && !self.port_loggers.status_for_port(port).active {
                info.release_id = self
                    .connections
                    .lock()
                    .ok()
                    .and_then(|map| map.get(port).and_then(crate::shared::switch::release_id));
            }
        }
        info
    }
}
