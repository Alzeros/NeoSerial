//! 零序列化强类型领域事件与 `EventSink` 抽象。
//!
//! 取代原先基于字符串的 `tauri::Emitter::emit` / `emit_to` + JSON 序列化往返，
//! 高频 `RxLines` 直接传递 `Vec<Arc<LogLine>>` 到 GPUI 事件泵。

use std::sync::Arc;

use crate::buffer::log_line::LogLine;
use crate::connection::{
    ConnectionMode, ConnectionState, ErrorEvent, ModemStatus, RxUpdate, TxUpdate,
};
use crate::mcp::activity::McpActivityState;
use crate::mcp::call_log::McpCallRecord;
use crate::services::auto_connect::AutoConnectBinding;
use crate::services::logging::LoggingStatus;
use crate::services::send::FileSendProgress;
use crate::services::sequence::{SequenceDone, SequenceProgress};

/// 定向投递到单个串口窗口（按 `window_label` 路由）的领域事件。
#[derive(Clone, Debug)]
pub enum WindowEvent {
    RxLines(Vec<Arc<LogLine>>),
    TxLine(Arc<LogLine>),
    ConnectionState(ConnectionState),
    ConnectionMode(ConnectionMode),
    AutoConnectChanged(Option<AutoConnectBinding>),
    RxUpdate(RxUpdate),
    TxUpdate(TxUpdate),
    ModemStatus(ModemStatus),
    FileSendProgress(FileSendProgress),
    SequenceProgress(SequenceProgress),
    SequenceDone(SequenceDone),
    Error(ErrorEvent),
}

/// 进程级全局广播领域事件（全部窗口/托盘共享）。
#[derive(Clone, Debug)]
pub enum GlobalEvent {
    SettingsChanged,
    LoggingChanged(LoggingStatus),
    SendHistoryChanged(Vec<String>),
    SequenceChanged { source: String },
    CommandIndexChanged,
    McpConnectionsChanged,
    McpCall(McpCallRecord),
    McpCallLogCleared,
    McpActivity(McpActivityState),
}

/// 统一事件信封（便于 `async-channel` 单通道投递给 GPUI 主线程）。
#[derive(Clone, Debug)]
pub enum CoreEvent {
    Window { label: String, event: WindowEvent },
    Global(GlobalEvent),
}

/// 核心引擎向 UI / 宿主推送领域事件的唯一接口。
pub trait EventSink: Send + Sync + 'static {
    fn emit_to(&self, label: &str, event: WindowEvent);
    fn emit_global(&self, event: GlobalEvent);
}

/// 空实现（无头模式、单元测试与无 GUI 协议测试夹具）。
#[derive(Default)]
pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn emit_to(&self, _label: &str, _event: WindowEvent) {}
    fn emit_global(&self, _event: GlobalEvent) {}
}

/// 基于 `async-channel` 的非阻塞事件汇，供 GPUI 侧 `cx.spawn` + `try_recv` 帧级合并消费。
pub struct ChannelEventSink {
    tx: async_channel::Sender<CoreEvent>,
}

impl ChannelEventSink {
    pub fn bounded(cap: usize) -> (Arc<Self>, async_channel::Receiver<CoreEvent>) {
        let (tx, rx) = async_channel::bounded(cap);
        (Arc::new(Self { tx }), rx)
    }

    pub fn unbounded() -> (Arc<Self>, async_channel::Receiver<CoreEvent>) {
        let (tx, rx) = async_channel::unbounded();
        (Arc::new(Self { tx }), rx)
    }
}

impl EventSink for ChannelEventSink {
    fn emit_to(&self, label: &str, event: WindowEvent) {
        let _ = self.tx.try_send(CoreEvent::Window {
            label: label.to_string(),
            event,
        });
    }

    fn emit_global(&self, event: GlobalEvent) {
        let _ = self.tx.try_send(CoreEvent::Global(event));
    }
}
