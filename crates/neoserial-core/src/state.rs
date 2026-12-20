//! 应用核心共享状态 `AppCore`（取代旧版 `tauri::State<AppState>` 与全局静态变量）。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

use crossbeam_channel::Sender;

use crate::config::send_history::SendHistory;
use crate::config::settings::Settings;
use crate::connection::{ConnectingSet, ConnectionHandle};
use crate::events::{EventSink, GlobalEvent, WindowEvent};
use crate::host::HostBridge;
use crate::logging::file_logger::FileLogger;
use crate::mcp::call_log::McpCallLog;
use crate::mcp::registry::RegistryHandle;
use crate::paths::{CorePolicy, StoragePaths};
use crate::services::auto_connect::AutoConnectBinding;
use crate::services::sequence::SequenceState;

/// 纯 Rust 应用核心上下文（进程级单例，或测试中独立多实例）。
///
/// 消除所有全局静态（`DIRS`、`SEQUENCE_STATE`、`REFRESHING`），全部依赖显式注入。
pub struct AppCore {
    pub paths: StoragePaths,
    pub policy: CorePolicy,
    pub runtime: tokio::runtime::Handle,
    pub events: Arc<dyn EventSink>,
    pub host: Arc<dyn HostBridge>,

    /// 多连接句柄表：port → ConnectionHandle（与 MCP 共享同一 Arc）。
    pub connections: Arc<Mutex<HashMap<String, ConnectionHandle>>>,
    /// 在途连接端口占位集合（与 MCP 共享同一 Arc）。
    pub connecting: ConnectingSet,
    /// 串口窗口自动重连绑定表：window_label → AutoConnectBinding。
    pub auto_connect_bindings: Mutex<HashMap<String, Arc<AutoConnectBinding>>>,
    /// 自动重连绑定 ID 分配器。
    pub auto_connect_seq: AtomicU64,

    /// 脚本序列运行态表（per-port，取代旧版全局 `SEQUENCE_STATE`，与 MCP 共享同一 Arc）。
    pub sequences: Arc<Mutex<HashMap<String, SequenceState>>>,
    /// 脚本序列代际号分配器（取代旧版全局 `SEQUENCE_RUN_SEQ`）。
    pub sequence_run_seq: AtomicU64,

    /// 全局文件存盘器与行通道。
    pub file_logger: Mutex<Option<FileLogger>>,
    pub line_sender: Mutex<Option<Sender<String>>>,
    pub last_log_path: Mutex<Option<String>>,

    /// 持久化设置与发送历史。
    pub settings: Mutex<Settings>,
    pub send_history: Mutex<SendHistory>,

    /// 知识库索引刷新并发防重入标志（取代旧版全局 `REFRESHING`）。
    pub kb_refreshing: AtomicBool,

    /// MCP 实际监听端口、注册表句柄、工具调用环形缓冲。
    pub mcp_port: Mutex<Option<u16>>,
    pub registry: Mutex<Option<RegistryHandle>>,
    pub call_log: Arc<Mutex<McpCallLog>>,
}

impl AppCore {
    /// 构建 `AppCore`：加载显式路径下的设置与发送历史（先执行一次性存量数据迁移，绝不碰 WebView2 目录）。
    pub fn new(
        paths: StoragePaths,
        policy: CorePolicy,
        runtime: tokio::runtime::Handle,
        events: Arc<dyn EventSink>,
        host: Arc<dyn HostBridge>,
    ) -> Arc<Self> {
        crate::config::migrate::run_once(&paths);
        let settings = Settings::load_from(&paths.settings_file());
        let send_history = SendHistory::load_from(&paths.send_history_file());

        Arc::new(Self {
            paths,
            policy,
            runtime,
            events,
            host,
            connections: Arc::new(Mutex::new(HashMap::new())),
            connecting: Arc::new(Mutex::new(HashSet::new())),
            auto_connect_bindings: Mutex::new(HashMap::new()),
            auto_connect_seq: AtomicU64::new(1),
            sequences: Arc::new(Mutex::new(HashMap::new())),
            sequence_run_seq: AtomicU64::new(0),
            file_logger: Mutex::new(None),
            line_sender: Mutex::new(None),
            last_log_path: Mutex::new(None),
            settings: Mutex::new(settings),
            send_history: Mutex::new(send_history),
            kb_refreshing: AtomicBool::new(false),
            mcp_port: Mutex::new(None),
            registry: Mutex::new(None),
            call_log: Arc::new(Mutex::new(McpCallLog::new())),
        })
    }

    pub fn emit_to(&self, label: &str, event: WindowEvent) {
        self.events.emit_to(label, event);
    }

    pub fn emit_global(&self, event: GlobalEvent) {
        self.events.emit_global(event);
    }

    pub fn registry_clone(&self) -> Option<RegistryHandle> {
        self.registry.lock().ok().and_then(|g| g.clone())
    }

    pub fn background_mode(&self) -> bool {
        self.settings
            .lock()
            .map(|s| s.ui.background_mode)
            .unwrap_or_else(|_| crate::config::settings::default_background_mode())
    }
}
