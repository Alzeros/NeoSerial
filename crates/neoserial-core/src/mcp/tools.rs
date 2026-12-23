use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::buffer::log_line::{Dir, LogLine};
use crate::buffer::rx_history::RxHistory;
use crate::config::command_index::{CommandParameter, ManualDocument, MergedEntry};
use crate::connection::{spawn_connection, ConnectingGuard, SerialParams, WriteCommand};
use crate::events::{GlobalEvent, WindowEvent};
use crate::services::send::emit_tx_line;
use crate::util::codec::{ascii_to_bytes, hex_to_bytes, LineEnding};

use super::registry::ConnInfo;
use super::state::McpShared;
pub use super::wait::{wait_for, WaitForReq};
use super::wait::{Condition, WaitEnd};

// ============ 通用响应 ============

/// 所有工具的统一错误返回:{ ok: false, error } 。成功 { ok: true, ... }。
/// 不走 MCP 协议级 error,让 agent 从结果文本读到可操作中文错误。
#[derive(Clone, Debug, Serialize)]
pub struct ErrorResp {
    pub ok: bool,
    pub error: String,
}

impl ErrorResp {
    pub fn new(msg: impl Into<String>) -> Self {
        ErrorResp {
            ok: false,
            error: msg.into(),
        }
    }
}

// ============ list_ports ============

#[derive(Serialize)]
pub struct ListPortsResp {
    pub ok: bool,
    pub ports: Vec<String>,
}

pub fn list_ports(_shared: &McpShared) -> ListPortsResp {
    // MCP 契约保持 Vec<String>(只给端口号):设备名是 GUI hover 提示用的信息,
    // agent 按端口号 connect 即可,不掺进工具返回。
    let ports = crate::services::connection::list_ports_inner()
        .into_iter()
        .map(|p| p.port)
        .collect();
    ListPortsResp { ok: true, ports }
}

// ============ connect ============

/// 除 port/baud_rate 外均可省略,默认值与 server.rs 里 connect 工具 schema 声明的一致
/// (Eight / None / 1 / None)——agent 按 schema 只传必填字段时不能被拒。
#[derive(Deserialize)]
pub struct ConnectReq {
    pub port: String,
    pub baud_rate: u32,
    #[serde(default = "default_data_bits")]
    pub data_bits: String, // "Five".."Eight"
    #[serde(default = "default_none_str")]
    pub parity: String, // "None"|"Odd"|"Even"
    #[serde(default = "default_stop_bits")]
    pub stop_bits: u8, // 1|2
    #[serde(default = "default_none_str")]
    pub flow_control: String, // "None"|"Software"|"Hardware"
}

fn default_data_bits() -> String {
    "Eight".into()
}
fn default_none_str() -> String {
    "None".into()
}
fn default_stop_bits() -> u8 {
    1
}

#[derive(Serialize)]
pub struct ConnectResp {
    pub ok: bool,
    /// 新建连接的 I/O 模式(overlapped / independent / shared);复用已有连接时为 "reused"
    pub mode: Option<String>,
    /// true = 该 port 已被 GUI 或前次 MCP 连着,本次没有重开串口,参数以已有连接为准
    pub reused: bool,
    /// 连接实际的波特率(复用时是已有连接的,可能与本次请求不同——不同时会直接报错,见 connect)
    pub baud: u32,
    /// 复用时:已有连接归谁——"gui"(某个窗口正连着,人在看同一份数据)或 "agent"(前次 MCP 建的,无窗口)
    pub owner: Option<String>,
}

// ============ disconnect ============

#[derive(Deserialize)]
pub struct DisconnectReq {
    pub port: String,
}

pub fn disconnect(shared: &McpShared, req: DisconnectReq) -> Result<(), String> {
    let core = match shared.core() {
        Some(c) => c,
        None => return Err("无应用上下文,无法执行 disconnect".to_string()),
    };
    let seq_stopped = crate::services::sequence::sequence_stop_inner(
        &shared.connections,
        &shared.sequences,
        &req.port,
    )
    .unwrap_or(false);

    let (handle, snapshot): (Option<crate::connection::ConnectionHandle>, Vec<ConnInfo>) = {
        let mut conns = shared.connections.lock().map_err(|e| e.to_string())?;
        let removed = conns.remove(&req.port);
        let snap = conns
            .values()
            .map(|h| ConnInfo {
                com: h.port.clone(),
                baud: h.baud,
            })
            .collect();
        (removed, snap)
    };
    let window_label = handle
        .as_ref()
        .and_then(|h| h.window_label.read().ok().map(|g| g.clone()))
        .unwrap_or_else(|| crate::connection::detached_label(&req.port));
    if seq_stopped {
        core.emit_to(
            &window_label,
            WindowEvent::SequenceDone(crate::services::sequence::SequenceDone { aborted: true }),
        );
    }
    if let Some(handle) = handle {
        let _ = handle.write_tx.send(WriteCommand::Close);
        handle
            .running
            .store(false, std::sync::atomic::Ordering::SeqCst);
        if let Ok(e) = handle.exit.0.lock() {
            if !*e {
                let _ = handle
                    .exit
                    .1
                    .wait_timeout(e, std::time::Duration::from_secs(1));
            }
        }
        core.emit_to(
            &window_label,
            WindowEvent::ConnectionState(handle.connection_state(false)),
        );
    }
    let reconnecting = core
        .auto_connect_bindings
        .lock()
        .ok()
        .is_some_and(|bindings| bindings.values().any(|b| b.params.port == req.port));
    if !reconnecting {
        crate::services::logging::stop_port(core, &req.port);
    }
    if let Some(reg) = shared.registry.as_ref() {
        let _ = reg.update_connections(snapshot);
    }
    core.emit_global(GlobalEvent::McpConnectionsChanged);
    Ok(())
}

/// 连接串口(复用 spawn_connection + 端口占用文案)。
/// **复用语义**:若该 port 已被(GUI 或前次 MCP)连接且仍存活,直接复用返回 ok——
/// 不报冲突、不重建。agent 与人共享同一连接:agent 发命令的事件显示在 GUI 窗口
/// (用该连接的 window_label),GUI 能看到;agent 读同一份 rx_history。
/// 这符合 CLAUDE.md "NeoSerial 持有串口,agent 不直接占端口"——MCP 操作已有连接。
/// 复用不重开串口,请求参数不会生效:返回 reused:true 与实际 baud;请求的 baud_rate 与
/// 已有连接不同则报错——静默复用会让 agent 以为端口跑在它要的波特率上,收到乱码去怀疑设备。
///
/// **僵尸检测**:若 port 已存在但 running=false(reader/writer 已退出,如拔线),
/// 说明是 monitoring 线程还没来得及清理的僵尸 handle,remove 后重建,避免 agent
/// 操作死连接。
pub fn connect(shared: &McpShared, req: ConnectReq) -> Result<ConnectResp, ErrorResp> {
    // 参数先校验:不认识的取值直接报错,不静默退化(见 parse_data_bits 等)
    let data_bits = parse_data_bits(&req.data_bits).map_err(ErrorResp::new)?;
    let parity = parse_parity(&req.parity).map_err(ErrorResp::new)?;
    let stop_bits = parse_stop_bits(req.stop_bits).map_err(ErrorResp::new)?;
    let flow_control = parse_flow_control(&req.flow_control).map_err(ErrorResp::new)?;
    if req.baud_rate == 0 {
        return Err(ErrorResp::new("baud_rate 必须大于 0"));
    }
    // check→占位 持锁(原子),阻塞的 spawn 放锁外——否则打开一个坏端口期间,
    // 全局 connections 锁被独占,其它已连端口的 send/disconnect/get_status 全被挡住。
    let guard = {
        let mut conns = shared
            .connections
            .lock()
            .map_err(|e| ErrorResp::new(e.to_string()))?;
        if let Some(existing) = conns.get(&req.port) {
            // 僵尸:running=false → remove 重建(不直接返回 ok,否则操作的是死连接)
            if !existing.running.load(std::sync::atomic::Ordering::SeqCst) {
                conns.remove(&req.port);
            } else {
                // 复用:port 已连且仍存活 → 不重建。GUI 连的 agent 能操作,反之亦然。
                let owner = if existing
                    .window_label
                    .read()
                    .map(|l| crate::connection::is_detached_label(&l))
                    .unwrap_or(true)
                {
                    "agent"
                } else {
                    "gui"
                };
                if existing.baud != req.baud_rate {
                    return Err(ErrorResp::new(format!(
                        "端口 {} 已由 {} 以 {} 打开,与请求的 {} 不一致。要沿用该连接请按 {} 重新 connect;\
                         要改波特率须先 disconnect(会断开{}的连接)再 connect",
                        req.port,
                        if owner == "gui" { "GUI 窗口" } else { "agent" },
                        existing.baud,
                        req.baud_rate,
                        existing.baud,
                        if owner == "gui" { "用户" } else { "该" },
                    )));
                }
                return Ok(ConnectResp {
                    ok: true,
                    mode: Some("reused".to_string()),
                    reused: true,
                    baud: existing.baud,
                    owner: Some(owner.to_string()),
                });
            }
        }
        // 占位守 TOCTOU:另一个 connect(GUI 或本工具并发调用)在途时挡回,不二次 spawn。
        match ConnectingGuard::acquire(&shared.connecting, &req.port) {
            Some(g) => g,
            None => {
                return Err(ErrorResp::new(format!(
                    "端口 {} 正在连接中,请稍后重试",
                    req.port
                )))
            }
        }
    }; // conns 锁在此释放
    let params = SerialParams {
        port: req.port.clone(),
        baud_rate: req.baud_rate,
        data_bits,
        parity,
        stop_bits,
        flow_control,
    };
    // MCP 先连(GUI 没连)的连接:window_label = mcp-{port}。
    // 若用户后来在 GUI 窗口连同 port,GUI connect 应复用并把 window_label 改成该窗口 label
    // (见 Tauri connect 的复用逻辑)。这里只处理 MCP 首次建连。
    let window_label = crate::connection::detached_label(&req.port);
    let core = match shared.core() {
        Some(c) => Arc::clone(c),
        None => return Err(ErrorResp::new("无应用上下文,无法执行 connect")),
    };
    let (handle, mode) = match spawn_connection(
        params,
        Arc::clone(&core),
        window_label,
        shared.connections.clone(),
        shared.registry.clone(),
        true,
    ) {
        Ok(h) => h,
        Err(e) => {
            let lower = e.to_lowercase();
            let port_busy = lower.contains("access is denied")
                || lower.contains("being used by another process")
                || lower.contains("accessdenied")
                || lower.contains("permission");
            if port_busy {
                return Err(ErrorResp::new(
                    "端口被占用,可能上次连接未完全释放,请稍后重试",
                ));
            } else {
                return Err(ErrorResp::new(e));
            }
        }
    };
    let snapshot: Vec<ConnInfo> = {
        let mut conns = shared
            .connections
            .lock()
            .map_err(|e| ErrorResp::new(e.to_string()))?;
        conns.insert(req.port.clone(), handle);
        conns
            .values()
            .map(|h| ConnInfo {
                com: h.port.clone(),
                baud: h.baud,
            })
            .collect()
    };
    drop(guard);
    if let Some(reg) = shared.registry.as_ref() {
        let _ = reg.update_connections(snapshot);
    }
    core.emit_global(GlobalEvent::McpConnectionsChanged);
    Ok(ConnectResp {
        ok: true,
        mode: Some(mode),
        reused: false,
        baud: req.baud_rate,
        owner: None,
    })
}

// 枚举型字串参数:大小写不敏感,不认识的值直接报错。rmcp 不按 schema 校验入参,旧实现对
// 不认识的值静默退化成默认值(如 ending:"CRLF" → 无行尾),AT 命令没有回车永远不执行,
// agent 只会看到超时然后去怀疑设备——报错反而是对它最有用的信息。

fn parse_data_bits(s: &str) -> Result<crate::config::settings::DataBits, String> {
    use crate::config::settings::DataBits;
    match s.trim().to_ascii_lowercase().as_str() {
        "five" | "5" => Ok(DataBits::Five),
        "six" | "6" => Ok(DataBits::Six),
        "seven" | "7" => Ok(DataBits::Seven),
        "eight" | "8" => Ok(DataBits::Eight),
        _ => Err(format!(
            "data_bits 取值须为 Five|Six|Seven|Eight,收到 \"{}\"",
            s
        )),
    }
}
fn parse_parity(s: &str) -> Result<crate::config::settings::Parity, String> {
    use crate::config::settings::Parity;
    match s.trim().to_ascii_lowercase().as_str() {
        "none" => Ok(Parity::None),
        "odd" => Ok(Parity::Odd),
        "even" => Ok(Parity::Even),
        _ => Err(format!("parity 取值须为 None|Odd|Even,收到 \"{}\"", s)),
    }
}
fn parse_stop_bits(n: u8) -> Result<crate::config::settings::StopBits, String> {
    use crate::config::settings::StopBits;
    match n {
        1 => Ok(StopBits::One),
        2 => Ok(StopBits::Two),
        _ => Err(format!("stop_bits 取值须为 1|2,收到 {}", n)),
    }
}
fn parse_flow_control(s: &str) -> Result<crate::config::settings::FlowControl, String> {
    use crate::config::settings::FlowControl;
    match s.trim().to_ascii_lowercase().as_str() {
        "none" => Ok(FlowControl::None),
        "software" => Ok(FlowControl::Software),
        "hardware" => Ok(FlowControl::Hardware),
        _ => Err(format!(
            "flow_control 取值须为 None|Software|Hardware,收到 \"{}\"",
            s
        )),
    }
}
fn parse_line_ending(s: &str) -> Result<LineEnding, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "cr" => Ok(LineEnding::Cr),
        "lf" => Ok(LineEnding::Lf),
        "crlf" => Ok(LineEnding::Crlf),
        "none" => Ok(LineEnding::None),
        _ => Err(format!("ending 取值须为 Cr|Lf|Crlf|None,收到 \"{}\"", s)),
    }
}

// ============ get_status ============

#[derive(Serialize)]
pub struct StatusResp {
    pub ok: bool,
    pub connected: bool,
    pub port: Option<String>,
    pub baud: Option<u32>,
    pub tx_bytes: Option<u64>,
    pub rx_bytes: Option<u64>,
    /// 收发历史当前最大序号(tx+rx 共用同一计数器,per-conn)。
    pub seq: u64,
    /// CTS/DSR 电平。只在该连接流控为 Hardware 且平台能读时有值(三线接法下电平无意义),
    /// 否则 null。
    pub cts: Option<bool>,
    pub dsr: Option<bool>,
}

#[derive(Deserialize)]
pub struct StatusReq {
    pub port: String,
}

pub fn get_status(shared: &McpShared, req: StatusReq) -> StatusResp {
    let conns = shared.connections.lock().ok();
    let (connected, port, baud, tx_bytes, rx_bytes, seq, modem) = match conns.as_ref() {
        Some(g) => match g.get(&req.port) {
            Some(h) => (
                true,
                Some(h.port.clone()),
                Some(h.baud),
                Some(h.tx_bytes.load(std::sync::atomic::Ordering::SeqCst)),
                Some(h.rx_bytes.load(std::sync::atomic::Ordering::SeqCst)),
                h.rx_history.latest_seq(),
                h.modem_status(),
            ),
            None => (false, None, None, None, None, 0, None),
        },
        None => (false, None, None, None, None, 0, None),
    };
    StatusResp {
        ok: true,
        connected,
        port,
        baud,
        tx_bytes,
        rx_bytes,
        seq,
        cts: modem.map(|(c, _)| c),
        dsr: modem.map(|(_, d)| d),
    }
}

// ============ send / send_and_read ============

#[derive(Deserialize)]
pub struct SendReq {
    pub port: String,
    pub text: String,
    pub ending: Option<String>, // 默认 "Crlf"
    pub is_hex: Option<bool>,   // 默认 false
}

#[derive(Serialize)]
pub struct SendResp {
    pub ok: bool,
    pub sent: bool,
}

#[derive(Deserialize)]
pub struct SendAndReadReq {
    pub port: String,
    pub text: String,
    pub timeout_ms: u64,
    pub ending: Option<String>,
    pub is_hex: Option<bool>,
    pub expect: Option<Vec<String>>,
    pub regex: Option<bool>,
    pub case_sensitive: Option<bool>,
}

#[derive(Default, Serialize)]
pub struct SendAndReadResp {
    pub ok: bool,
    pub sent: bool,
    pub responses: Vec<String>,
    pub timed_out: bool,
    pub seq0: u64,
    pub seq1: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_line: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disconnected: Option<bool>,
    /// 本次调用被取消(客户端取消通知或断开连接)。取消 = true 时不该重发命令。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<bool>,
    /// 取消后能不能安全重发。
    /// - 发送**前**被取消:命令没出去,重发安全 → true;
    /// - 发送**后**被取消:命令可能已被设备接收 → false,只能续读。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    /// 取消/失败时的说明,写清楚下一步该做什么(续读,而不是重发)。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 解析发送数据:text + ending + is_hex → Vec<u8>。
/// 复用 commands/send.rs 的解析逻辑(ascii_to_bytes / hex_to_bytes / LineEnding)。
fn parse_send_data(
    text: &str,
    ending: &Option<String>,
    is_hex: &Option<bool>,
) -> Result<Vec<u8>, String> {
    let is_hex = is_hex.unwrap_or(false);
    let mut data = if is_hex {
        hex_to_bytes(text)?
    } else {
        ascii_to_bytes(text)
    };
    let le = parse_line_ending(ending.as_deref().unwrap_or("Crlf"))?;
    le.append_bytes(&mut data);
    Ok(data)
}

/// 发送(复用 write_tx + emit_tx_line),不读。返回该 port 的 rx_history Arc,
/// 供 send_and_read 后续 latest_seq/since/notify 使用——**不持有 connections 锁跨 await**。
/// 锁只在取 handle + push tx + 发写命令的同步段持有,返回前释放;send_and_read
/// 后续用返回的 Arc 直接调 rx_history 的方法,无需再锁 connections(避免长 await 持锁)。
fn do_send(shared: &McpShared, port: &str, data: Vec<u8>) -> Result<(Arc<RxHistory>, u64), String> {
    let conn = shared.connections.lock().map_err(|e| e.to_string())?;
    let handle = conn
        .get(port)
        .ok_or_else(|| format!("端口 {} 未连接", port))?;
    if !handle.running.load(std::sync::atomic::Ordering::SeqCst)
        || handle.rx_history.open_cursor().is_none()
    {
        return Err(format!("端口 {} 未连接", port));
    }
    if let Some(core) = shared.core() {
        emit_tx_line(
            core,
            &handle.port,
            &handle.rx_history,
            &handle.window_label,
            &handle.line_index,
            data.clone(),
        );
    }
    let seq0 = handle.rx_history.latest_seq();
    handle
        .write_tx
        .send(WriteCommand::SendSilent(data))
        .map_err(|e| format!("发送队列写入失败: {}", e))?;
    Ok((handle.rx_history.clone(), seq0))
}

pub fn send(shared: &McpShared, req: SendReq) -> Result<SendResp, ErrorResp> {
    let data = match parse_send_data(&req.text, &req.ending, &req.is_hex) {
        Ok(d) => d,
        Err(e) => return Err(ErrorResp::new(e)),
    };
    match do_send(shared, &req.port, data) {
        Ok(_) => Ok(SendResp {
            ok: true,
            sent: true,
        }),
        Err(e) => Err(ErrorResp::new(e)),
    }
}

// ============ get_rx_since ============

#[derive(Deserialize)]
pub struct GetHistorySinceReq {
    pub port: String,
    pub seq: u64,
    pub max_lines: Option<usize>,
    /// true 时每行 text 返回 hex dump(非可打印字节不丢);默认 false 返回 ascii。
    /// 纯 hex 数据(如 AA 0D 0A)在 ascii 模式下会显示空,agent 应切 is_hex=true 重查。
    pub is_hex: Option<bool>,
}

/// 历史行:方向(rx/tx)+ 文本(按 is_hex 选 ascii/hex)+ 行号(index)+ 序号(seq)。
#[derive(Serialize)]
pub struct HistoryLine {
    pub dir: String,
    pub text: String,
    /// 到达时间 `HH:MM:SS.mmm`,与界面日志/存盘文件一致,便于 agent 写结论时引用。
    pub ts: String,
    /// 到达时间 Unix 毫秒,给 agent 直接做横轴/算间隔。旧数据(连接前)为 0。
    pub ts_ms: u64,
    /// 本次连接期间的行号(tx+rx 共用,开端口=1)。
    /// 旧历史(连接前已存的,line_index=0)按返回顺序回填递增,保证连续可读。
    pub index: u64,
    /// 该行的全局序号,与请求参数 `seq` 同一空间(index 是 per-conn 行号,不能当游标用)。
    /// agent 可拿任意一行的 seq 当下次查询游标,实现精确续读与去重。
    pub seq: u64,
}

impl HistoryLine {
    pub(super) fn from_record(seq: u64, dir: Dir, line: &LogLine, is_hex: bool) -> Self {
        Self {
            seq,
            dir: match dir {
                Dir::Rx => "rx",
                Dir::Tx => "tx",
            }
            .into(),
            text: if is_hex {
                line.hex()
            } else {
                line.ascii.clone()
            },
            ts: line.ts.clone(),
            ts_ms: line.ts_ms,
            index: line.line_index,
        }
    }
}

#[derive(Serialize)]
pub struct GetHistorySinceResp {
    pub ok: bool,
    pub lines: Vec<HistoryLine>,
    /// 下次查询应传入的游标 = **本次实际返回的最后一行的 seq**。
    /// 被 max_lines 截断时它不等于全量最大序号——否则被截掉的行永久取不回。
    pub latest_seq: u64,
    /// true = 还有更多新行未返回(被 max_lines 截断)。
    /// agent 应立刻用本次的 latest_seq 继续拉,直到 truncated=false。
    pub truncated: bool,
    /// true = 检测到空洞:游标之后的部分行已被 ring buffer 容量挤出,无法取回。
    /// 据此区分"数据不完整"与"没有新数据",而不是把有洞的流当完整流。
    pub dropped: bool,
}

/// 拉取序号 > seq 的全部历史行(tx+rx,带方向)。供 agent 主动查对话流/异步 URC。
/// 用指定 port 的 per-conn rx_history:多连接不串数据。
pub fn get_history_since(shared: &McpShared, req: GetHistorySinceReq) -> GetHistorySinceResp {
    // 取该 port 的 per-conn rx_history(锁只用于取 Arc,不跨 await)
    let rx_history = match shared.connections.lock() {
        Ok(conns) => match conns.get(&req.port) {
            Some(h) => h.rx_history.clone(),
            None => {
                return GetHistorySinceResp {
                    ok: false,
                    lines: Vec::new(),
                    latest_seq: 0,
                    truncated: false,
                    dropped: false,
                };
            }
        },
        Err(_) => {
            return GetHistorySinceResp {
                ok: false,
                lines: Vec::new(),
                latest_seq: 0,
                truncated: false,
                dropped: false,
            };
        }
    };
    build_history_resp(
        &rx_history,
        req.seq,
        req.max_lines,
        req.is_hex.unwrap_or(false),
    )
}

/// 从 history 读取并组装响应。与 McpShared / AppHandle 解耦,便于直接单测游标语义
/// (截断时 latest_seq 必须只推进到已返回的末行,否则丢数据)。
fn build_history_resp(
    rx_history: &RxHistory,
    req_seq: u64,
    max_lines: Option<usize>,
    is_hex: bool,
) -> GetHistorySinceResp {
    let snap = rx_history.since_snapshot(req_seq);
    let latest = snap.latest_seq;
    let dropped = snap
        .oldest_seq
        .is_some_and(|seq| seq > req_seq.saturating_add(1));
    let limit = max_lines.unwrap_or(usize::MAX);
    let truncated = snap.rows.len() > limit;
    let mut fill_idx = 0;
    let lines: Vec<_> = snap
        .rows
        .into_iter()
        .take(limit)
        .map(|(seq, dir, line)| {
            let mut row = HistoryLine::from_record(seq, dir, &line, is_hex);
            if row.index == 0 {
                fill_idx += 1;
                row.index = fill_idx;
            }
            row
        })
        .collect();
    // 截断后游标只能推进到"实际返回的最后一行",不能返回全量最大序号:
    // 否则末行与 latest 之间那批行(agent 从没见过)会被游标跳过而永久丢失,
    // 且响应里没有任何线索能把游标退回去 —— 对话流出现无法察觉的空洞。
    // max_lines=0 的极端情况:一行都没返回,游标必须原地不动(返回 req.seq),
    // 否则一次调用就吞掉整段历史。
    let latest_seq = if truncated {
        lines.last().map(|l| l.seq).unwrap_or(req_seq)
    } else {
        latest
    };
    GetHistorySinceResp {
        ok: true,
        lines,
        latest_seq,
        truncated,
        dropped,
    }
}

// ============ send_and_read (async) ============

/// 先校验条件并取得发送前游标，再按指定模式收集本连接的 Rx。
pub async fn send_and_read(
    shared: &McpShared,
    req: SendAndReadReq,
    ct: Option<&tokio_util::sync::CancellationToken>,
) -> Result<SendAndReadResp, ErrorResp> {
    let data = parse_send_data(&req.text, &req.ending, &req.is_hex).map_err(ErrorResp::new)?;
    let is_hex = req.is_hex.unwrap_or(false);
    let regex = req.regex.unwrap_or(false);
    let condition = match &req.expect {
        Some(patterns) => Some(Condition::compile(
            patterns,
            req.timeout_ms,
            regex,
            req.case_sensitive.unwrap_or(true),
            is_hex,
        )?),
        None if regex => return Err(ErrorResp::new("regex=true 需要同时提供 expect")),
        None => None,
    };
    let ct = ct.cloned().unwrap_or_default();
    if ct.is_cancelled() {
        return Ok(SendAndReadResp {
            matched: condition.as_ref().map(|_| false),
            cancelled: Some(true),
            retryable: Some(true),
            error: Some("调用在发送前被取消:命令未发出,没有数据需要续读,可按需重发".into()),
            ..Default::default()
        });
    }
    let (history, seq0) = do_send(shared, &req.port, data).map_err(ErrorResp::new)?;
    let mut resp = SendAndReadResp {
        ok: true,
        sent: true,
        seq0,
        seq1: seq0,
        ..Default::default()
    };
    if let Some(condition) = condition {
        let outcome = condition
            .read(&history, seq0, &ct, |_, line| {
                resp.responses.push(if is_hex {
                    line.hex()
                } else {
                    line.ascii.clone()
                });
            })
            .await;
        resp.seq1 = outcome.seq1;
        resp.elapsed_ms = Some(outcome.elapsed_ms);
        resp.matched = Some(matches!(outcome.end, WaitEnd::Matched(_)));
        match outcome.end {
            WaitEnd::Matched(pattern) => {
                resp.matched_pattern = Some(pattern);
                resp.matched_line = resp.responses.last().cloned();
            }
            WaitEnd::TimedOut => resp.timed_out = true,
            WaitEnd::Cancelled => resp.cancelled = Some(true),
            WaitEnd::Closed => {
                resp.ok = false;
                resp.disconnected = Some(true);
                resp.retryable = Some(false);
                resp.error = Some(format!(
                    "等待期间端口 {} 已断开，命令已入队，请勿重发",
                    req.port
                ));
            }
        }
    } else {
        let gap = Duration::from_millis(req.timeout_ms.max(50));
        let mut elapsed = false;
        let mut cursor = seq0;
        loop {
            let notified = history.notify().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let snap = history.since_snapshot(cursor);
            let before = resp.responses.len();
            for (_, dir, line) in snap.rows {
                if dir == Dir::Rx {
                    resp.responses.push(if is_hex {
                        line.hex()
                    } else {
                        line.ascii.clone()
                    });
                }
            }
            cursor = snap.latest_seq;
            if resp.responses.len() > before {
                resp.seq1 = cursor;
                elapsed = false;
            }
            if ct.is_cancelled() {
                resp.cancelled = Some(true);
                break;
            }
            if elapsed {
                resp.timed_out = true;
                break;
            }
            // 到期/取消后仍回循环取最后一次快照。静默模式保持原有的断连返回形态。
            tokio::select! {
                r = timeout(gap, notified) => elapsed = r.is_err(),
                _ = ct.cancelled() => {},
            }
        }
    }
    if resp.cancelled == Some(true) {
        resp.ok = false;
        resp.retryable = Some(false);
        resp.error = Some(format!("已发送后被取消:命令可能已被设备接收,不要重发;用 get_history_since({}, {}) 续读已到达的数据", req.port, resp.seq1));
    }
    Ok(resp)
}

// ============ reset_stats ============

#[derive(Deserialize)]
pub struct ResetStatsReq {
    pub port: String,
}

#[derive(Serialize)]
pub struct ResetStatsResp {
    pub ok: bool,
}

/// 清零指定 port 的收发字节统计。
pub fn reset_stats(shared: &McpShared, req: ResetStatsReq) -> ResetStatsResp {
    let conns = match shared.connections.lock() {
        Ok(c) => c,
        Err(_) => return ResetStatsResp { ok: false },
    };
    if let Some(h) = conns.get(&req.port) {
        h.tx_bytes.store(0, std::sync::atomic::Ordering::SeqCst);
        h.rx_bytes.store(0, std::sync::atomic::Ordering::SeqCst);
        ResetStatsResp { ok: true }
    } else {
        ResetStatsResp { ok: false }
    }
}

// ============ send_file ============

#[derive(Deserialize)]
pub struct SendFileReq {
    pub port: String,
    pub path: String,
}

#[derive(Serialize)]
pub struct SendFileResp {
    pub ok: bool,
    /// 实际写进串口的字节数。取消时是**下界**(取消瞬间快照):在途的最后一块可能
    /// 随后完成,最终实际写出至多比该值多一个写入块(1024 字节)。
    pub sent: usize,
    /// 文件总字节数。
    pub total: Option<usize>,
    /// 本次发送被取消。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<bool>,
    /// 取消后能不能安全重发。一律 false:设备可能已收到半个文件,必须人工确认。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    /// 取消时的说明,写清楚下一步该做什么。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 发送文件(二进制安全)。分块 1024 字节写入,写线程把最后一块写进驱动才返回,
/// sent 即文件大小;中途断开/写错返回 ok:false 并带"已写出 x/y 字节"。
/// 与 GUI 共用 connection::file_send 的实现,进度不回报(agent 只看返回)。
///
/// **取消语义(S7)**:客户端取消/断开 → 停止后续写出,已排队的块被丢弃,
/// 返回已写出字节数与文件总长,cancelled=true、retryable=false。
/// **不会**自动从文件头重发:设备可能已经收到半个文件,需要人工确认设备状态。
pub fn send_file(
    shared: &McpShared,
    req: SendFileReq,
    ct: Option<&tokio_util::sync::CancellationToken>,
) -> Result<SendFileResp, ErrorResp> {
    let (write_tx, running) = {
        let conns = shared
            .connections
            .lock()
            .map_err(|e| ErrorResp::new(e.to_string()))?;
        let handle = conns
            .get(&req.port)
            .ok_or_else(|| ErrorResp::new(format!("端口 {} 未连接", req.port)))?;
        (handle.write_tx.clone(), handle.running.clone())
    };
    let outcome = crate::connection::file_send::send_file_tracked_with_cancel(
        &write_tx,
        &running,
        &req.path,
        ct,
        |_, _| {},
    )
    .map_err(ErrorResp::new)?;
    if outcome.cancelled {
        return Ok(SendFileResp {
            ok: false,
            sent: outcome.written,
            total: Some(outcome.total),
            cancelled: Some(true),
            retryable: Some(false),
            error: Some(format!(
                "发送文件被取消:已写出至少 {}/{} 字节(下界:在途的最后一块可能随后完成)。设备可能已收到半个文件,不要自动重发,请先人工确认设备状态再决定是否重传",
                outcome.written, outcome.total
            )),
        });
    }
    Ok(SendFileResp {
        ok: true,
        sent: outcome.written,
        total: Some(outcome.total),
        cancelled: None,
        retryable: None,
        error: None,
    })
}

// ============ logging (按端口隔离) ============

#[derive(Deserialize)]
pub struct StartLoggingReq {
    pub port: Option<String>,
    pub path: Option<String>,
}

#[derive(Serialize)]
pub struct StartLoggingResp {
    pub ok: bool,
    pub port: String,
    pub path: String,
}

pub fn start_logging(
    shared: &McpShared,
    req: StartLoggingReq,
) -> Result<StartLoggingResp, ErrorResp> {
    let core = shared
        .core()
        .ok_or_else(|| ErrorResp::new("无应用上下文,无法启动存盘"))?;
    let (port, path) =
        crate::services::logging::mcp_start(core, req.port, req.path).map_err(ErrorResp::new)?;
    Ok(StartLoggingResp {
        ok: true,
        port,
        path,
    })
}

#[derive(Deserialize)]
pub struct StopLoggingReq {
    pub port: Option<String>,
}

#[derive(Serialize)]
pub struct StopLoggingResp {
    pub ok: bool,
}

pub fn stop_logging(shared: &McpShared, req: StopLoggingReq) -> Result<StopLoggingResp, ErrorResp> {
    let core = shared
        .core()
        .ok_or_else(|| ErrorResp::new("无应用上下文,无法停止存盘"))?;
    crate::services::logging::mcp_stop(core, req.port).map_err(ErrorResp::new)?;
    Ok(StopLoggingResp { ok: true })
}

// ============ sequence_run / sequence_stop ============

/// MCP 简化版序列命令:command 必填,其余可选(enabled 默认 true,enter 默认 true)。
#[derive(Deserialize)]
pub struct McpSequenceCommand {
    pub command: String,
    #[serde(default)]
    pub hex: bool,
    #[serde(default = "default_true")]
    pub enter: bool,
    #[serde(default)]
    pub delay_ms: u32,
}
fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct SequenceRunReq {
    pub port: String,
    pub commands: Vec<McpSequenceCommand>,
    pub run_count: u32,
    #[serde(default)]
    pub loop_interval: u32,
}

#[derive(Serialize)]
pub struct SequenceRunResp {
    pub ok: bool,
}
/// 跑脚本序列:多条命令批量下发,支持循环(run_count)和行间延时。与 GUI sequence_run 同逻辑。
pub fn sequence_run(shared: &McpShared, req: SequenceRunReq) -> Result<SequenceRunResp, ErrorResp> {
    use crate::services::sequence::{sequence_run_inner, SequenceCommand};
    let cmds: Vec<SequenceCommand> = req
        .commands
        .into_iter()
        .map(|c| SequenceCommand {
            enabled: true,
            command: c.command,
            hex: c.hex,
            enter: c.enter,
            delay_ms: c.delay_ms,
        })
        .collect();
    let core = shared
        .core()
        .ok_or_else(|| ErrorResp::new("无应用上下文,无法启动序列"))?;
    sequence_run_inner(
        Arc::clone(core),
        &shared.connections,
        &req.port,
        cmds,
        req.run_count,
        req.loop_interval,
    )
    .map(|_| SequenceRunResp { ok: true })
    .map_err(ErrorResp::new)
}

#[derive(Deserialize)]
pub struct SequenceStopReq {
    pub port: String,
}

#[derive(Serialize)]
pub struct SequenceStopResp {
    pub ok: bool,
}

pub fn sequence_stop(
    shared: &McpShared,
    req: SequenceStopReq,
) -> Result<SequenceStopResp, ErrorResp> {
    use crate::services::sequence::sequence_stop_inner;
    sequence_stop_inner(&shared.connections, &shared.sequences, &req.port)
        .map(|_| SequenceStopResp { ok: true })
        .map_err(ErrorResp::new)
}

// ============ get_sequence_status ============

#[derive(Deserialize)]
pub struct SequenceStatusReq {
    pub port: String,
}

#[derive(Serialize)]
pub struct SequenceStatusResp {
    pub ok: bool,
    pub running: bool,
    pub completed: bool,
    pub current_index: usize,
    pub total: usize,
}

pub fn sequence_status(shared: &McpShared, req: SequenceStatusReq) -> SequenceStatusResp {
    let (running, completed, current_index, total) =
        crate::services::sequence::sequence_get_state(&shared.sequences, &req.port);
    SequenceStatusResp {
        ok: true,
        running,
        completed,
        current_index,
        total,
    }
}

// ============ 知识库指令查询(kb_search / kb_get / kb_manuals) ============
//
// 三个工具都只读本地缓存 %APPDATA%/neoserial/command-index.json,不发网络请求:
// 知识库接口有 rpm 限流与日配额,刷新是"人在设置页点"的动作,agent 查手册不该消耗配额。
// 缓存为空(没配知识库 / 没刷过 / 联想关着从没拉过)时给出带处置办法的错误,而不是空结果——
// 空结果会让 agent 以为"手册里没这条指令",继续凭记忆猜指令。

#[derive(Deserialize)]
pub struct KbSearchReq {
    pub query: String,
    /// 返回条数上限,默认 10,最大 50
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Serialize)]
pub struct KbSearchItem {
    pub command: String,
    /// 中文名/一句话功能(手册 LLM 抽取,可能就是指令本身)
    pub name: String,
    pub manual: String,
    pub page_no: Option<i64>,
    /// 同名指令还出现在几本别的手册里(0 = 只此一处)。>0 时 manual/page_no 只代表排最前那本,
    /// 各本的语法/参数/示例可能有分歧,发指令前用 kb_get 看 also_in。
    pub also_in_count: usize,
}

#[derive(Serialize)]
pub struct KbSearchResp {
    pub ok: bool,
    /// 命中总数(未截断);> items.len() 说明还有更多,请收窄 query
    pub total: usize,
    pub items: Vec<KbSearchItem>,
}

#[derive(Deserialize)]
pub struct KbGetReq {
    pub command: String,
}

#[derive(Serialize)]
pub struct KbSource {
    pub manual: String,
    pub page_no: Option<i64>,
    pub name: String,
    pub syntax: String,
    /// 与 primary 同构:这本手册自己的参数表。别拿 primary 的参数去套这一版语法。
    pub parameters: Vec<CommandParameter>,
    pub example: String,
}

#[derive(Serialize)]
pub struct KbGetResp {
    pub ok: bool,
    pub command: String,
    pub name: String,
    pub syntax: String,
    pub parameters: Vec<CommandParameter>,
    pub example: String,
    pub summary: String,
    pub manual: String,
    pub page_no: Option<i64>,
    /// 同名指令在其他手册里的记录(语法/示例可能不同)
    pub also_in: Vec<KbSource>,
}

#[derive(Serialize)]
pub struct KbManualItem {
    pub id: i64,
    pub title: String,
    /// 本地缓存里这本手册有多少条指令
    pub cached_commands: usize,
    /// 服务器报的条数;与 cached_commands 不等说明这本没拉全
    pub server_commands: i64,
    /// "" 未提取 / running 提取中 / done 已提取 / failed 失败
    pub cmd_status: String,
    pub groups: Vec<String>,
}

#[derive(Serialize)]
pub struct KbManualsResp {
    pub ok: bool,
    /// 上次全量刷新时间(RFC 3339);null = 从未刷新
    pub fetched_at: Option<String>,
    pub manuals: Vec<KbManualItem>,
}

/// 载入缓存;缓存里没有可查的指令时返回带处置办法的错误(区分未配置/未刷新)。
fn load_kb_cache(
    shared: &McpShared,
) -> Result<crate::config::command_index::CommandIndexCache, ErrorResp> {
    if let Some(core) = shared.core() {
        let cache = crate::config::command_index::CommandIndexCache::load_from(
            &core.paths.command_index_file(),
        );
        if !cache.commands.is_empty() {
            return Ok(cache);
        }
        let base = core
            .settings
            .lock()
            .map(|s| s.command_index.effective_base_url())
            .unwrap_or_default();
        let configured = !base.is_empty()
            && !core
                .shared
                .as_ref()
                .map(|db| db.key_for(&base))
                .unwrap_or_else(|| {
                    crate::config::secret::effective_api_key_at(&core.paths.credential_file())
                })
                .is_empty();
        return Err(ErrorResp::new(if configured {
            "本地指令索引为空:请在 NeoSerial 设置 → 扩展 → 指令联想 点『刷新指令库』后重试"
        } else {
            "知识库未配置:请在 NeoSerial 设置 → 扩展 → 指令联想 填服务器地址与 API Key,再点『刷新指令库』"
        }));
    }
    Err(ErrorResp::new(
        "知识库未配置:请在 NeoSerial 设置 → 扩展 → 指令联想 填服务器地址与 API Key,再点『刷新指令库』",
    ))
}

/// 合并条目 → kb_search 的一项。`also_in_count` 是"这条指令还在几本别的手册里":
/// 列表层面看不出重复的话,agent 会照 primary 的语法直接发,不知道别本写法不同。
fn to_search_item(e: &MergedEntry<'_>, documents: &[ManualDocument]) -> KbSearchItem {
    KbSearchItem {
        command: e.key.clone(),
        name: e.primary.name.clone(),
        manual: crate::config::command_index::doc_title(documents, e.primary.document_id),
        page_no: e.primary.page_no,
        also_in_count: e.also_in.len(),
    }
}

/// 合并条目 → kb_get 响应。顶层是 primary(手册列表里排最前那本),别本进 `also_in`,
/// **每本各带自己的 name/syntax/parameters/example**——同一条指令在不同模组的手册里
/// 参数表常常不一样,拿 primary 的参数去套别本的语法就会发出错误指令。
fn to_get_resp(e: &MergedEntry<'_>, documents: &[ManualDocument]) -> KbGetResp {
    KbGetResp {
        ok: true,
        command: e.key.clone(),
        name: e.primary.name.clone(),
        syntax: e.primary.syntax.clone(),
        parameters: e.primary.parameters.clone(),
        example: e.primary.example.clone(),
        summary: e.primary.summary.clone(),
        manual: crate::config::command_index::doc_title(documents, e.primary.document_id),
        page_no: e.primary.page_no,
        also_in: e
            .also_in
            .iter()
            .map(|r| KbSource {
                manual: crate::config::command_index::doc_title(documents, r.document_id),
                page_no: r.page_no,
                name: r.name.clone(),
                syntax: r.syntax.clone(),
                parameters: r.parameters.clone(),
                example: r.example.clone(),
            })
            .collect(),
    }
}

/// 搜手册指令(多关键词,匹配指令名/中文名/摘要,大小写无关)。只读本地缓存。
pub fn kb_search(shared: &McpShared, req: KbSearchReq) -> Result<KbSearchResp, ErrorResp> {
    if req.query.trim().is_empty() {
        return Err(ErrorResp::new("query 不能为空"));
    }
    let cache = load_kb_cache(shared)?;
    let entries = crate::config::command_index::merged_entries(&cache);
    let hits = crate::config::command_index::search_entries(&entries, &req.query);
    let limit = req.limit.unwrap_or(10).clamp(1, 50);
    let items = hits
        .iter()
        .take(limit)
        .map(|e| to_search_item(e, &cache.documents))
        .collect();
    Ok(KbSearchResp {
        ok: true,
        total: hits.len(),
        items,
    })
}

/// 取一条指令的完整记录(语法/参数表/示例/摘要/来源)。command 大小写无关,须是完整指令名。
pub fn kb_get(shared: &McpShared, req: KbGetReq) -> Result<KbGetResp, ErrorResp> {
    let cache = load_kb_cache(shared)?;
    let entries = crate::config::command_index::merged_entries(&cache);
    let Some(e) = crate::config::command_index::find_entry(&entries, &req.command) else {
        return Err(ErrorResp::new(format!(
            "手册里没有指令 {};用 kb_search 按关键词找",
            req.command.trim()
        )));
    };
    Ok(to_get_resp(e, &cache.documents))
}

/// 列本地缓存里的手册(能查到什么)。手册列表本身在缓存里就有,不请求服务器。
pub fn kb_manuals(shared: &McpShared) -> Result<KbManualsResp, ErrorResp> {
    let cache = load_kb_cache(shared)?;
    let counts = crate::config::command_index::cached_counts(&cache);
    let manuals = cache
        .documents
        .iter()
        .map(|d| KbManualItem {
            id: d.id,
            title: d.title.clone(),
            cached_commands: counts.get(&d.id).copied().unwrap_or(0),
            server_commands: d.cmd_count,
            cmd_status: d.cmd_status.clone(),
            groups: d.group_names.clone(),
        })
        .collect();
    Ok(KbManualsResp {
        ok: true,
        fetched_at: cache.fetched_at.clone(),
        manuals,
    })
}

// ============ get_settings / save_settings ============

#[derive(Serialize)]
pub struct GetSettingsResp {
    pub ok: bool,
    pub settings: Option<crate::config::settings::Settings>,
}

/// 读当前配置(波特率预设/显示模式/编码/MCP 设置等)。
pub fn get_settings(shared: &McpShared) -> GetSettingsResp {
    let Some(core) = shared.core() else {
        return GetSettingsResp {
            ok: false,
            settings: None,
        };
    };
    let s = core.settings.lock().ok().map(|g| g.clone());
    GetSettingsResp {
        ok: s.is_some(),
        settings: s,
    }
}

#[derive(Deserialize)]
pub struct SaveSettingsReq {
    pub settings: crate::config::settings::Settings,
}

#[derive(Serialize)]
pub struct SaveSettingsResp {
    pub ok: bool,
}

pub fn save_settings(
    shared: &McpShared,
    req: SaveSettingsReq,
) -> Result<SaveSettingsResp, ErrorResp> {
    let core = shared
        .core()
        .ok_or_else(|| ErrorResp::new("无应用上下文,无法保存配置"))?;
    let bg_mode = crate::services::config::save_settings_impl(core, req.settings)
        .map_err(|e| ErrorResp::new(format!("保存失败: {}", e)))?;
    core.host.sync_background_mode(bg_mode);
    crate::services::command_index::enforce_history_limit(core);
    core.emit_global(GlobalEvent::SettingsChanged);
    Ok(SaveSettingsResp { ok: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    // ============ send_and_read 取消语义(S6) ============

    mod cancel {
        use super::super::*;
        use crate::buffer::log_line::{Dir, LogLine};
        use crate::mcp::state::test_support::{fake_connection, test_shared};
        use tokio_util::sync::CancellationToken;

        fn req(port: &str) -> SendAndReadReq {
            SendAndReadReq {
                port: port.to_string(),
                text: "AT".to_string(),
                timeout_ms: 5000,
                ending: None,
                is_hex: None,
                expect: None,
                regex: None,
                case_sensitive: None,
            }
        }

        #[tokio::test]
        async fn invalid_expect_is_rejected_before_enqueue() {
            let shared = test_shared();
            let (handle, rx) = fake_connection("COM-expect");
            shared
                .connections
                .lock()
                .unwrap()
                .insert("COM-expect".into(), handle);
            for args in [
                serde_json::json!({"expect":["("], "regex":true}),
                serde_json::json!({"regex":true}),
                serde_json::json!({"expect":[]}),
                serde_json::json!({"expect":["OK"], "timeout_ms":600001}),
            ] {
                let mut r = serde_json::json!({"port":"COM-expect","text":"AT","timeout_ms":50});
                r.as_object_mut()
                    .unwrap()
                    .extend(args.as_object().unwrap().clone());
                assert!(
                    send_and_read(&shared, serde_json::from_value(r).unwrap(), None)
                        .await
                        .is_err()
                );
                assert!(rx.try_recv().is_err());
            }
        }

        /// 发送前就取消:命令不许发出去,没有 TX、没有 RX。
        #[tokio::test]
        async fn cancelled_before_send_does_not_touch_the_port() {
            let shared = test_shared();
            let (handle, rx) = fake_connection("COM-cancel");
            shared
                .connections
                .lock()
                .unwrap()
                .insert("COM-cancel".to_string(), handle);

            let ct = CancellationToken::new();
            ct.cancel();
            let resp = send_and_read(&shared, req("COM-cancel"), Some(&ct))
                .await
                .unwrap();

            assert!(!resp.ok, "被取消的调用不算成功");
            assert!(!resp.sent, "命令不该发出去");
            assert_eq!(resp.cancelled, Some(true));
            assert_eq!(resp.retryable, Some(true), "没发出去,重发是安全的");
            assert!(resp.responses.is_empty());
            assert!(rx.try_recv().is_err(), "写队列应为空:命令没发出去");
        }

        /// 等待中被取消:及时返回,已收到的行与游标都不丢。
        #[tokio::test]
        async fn cancelled_while_waiting_keeps_received_lines_and_cursor() {
            let shared = test_shared();
            let (handle, _rx) = fake_connection("COM-cancel");
            let history = handle.rx_history.clone();
            shared
                .connections
                .lock()
                .unwrap()
                .insert("COM-cancel".to_string(), handle);

            let ct = CancellationToken::new();
            let ct2 = ct.clone();
            let shared_for_call = shared.clone();
            let call = tokio::spawn(async move {
                send_and_read(&shared_for_call, req("COM-cancel"), Some(&ct2))
                    .await
                    .unwrap()
            });

            // 先来一行 rx,再取消:已收到的行不能丢
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            history.push(
                Dir::Rx,
                LogLine::new("08:00:00.000".into(), Dir::Rx, b"OK-1".to_vec(), &[], 1),
            );
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            ct.cancel();

            // 取消后应很快返回(远小于 timeout_ms=5000)
            let started = std::time::Instant::now();
            let resp = tokio::time::timeout(std::time::Duration::from_secs(3), call)
                .await
                .expect("取消后应很快返回")
                .expect("任务不该 panic");
            assert!(started.elapsed() < std::time::Duration::from_secs(3));

            assert!(!resp.ok, "被取消的调用不算成功");
            assert!(resp.sent, "命令已经发出去了");
            assert_eq!(resp.cancelled, Some(true));
            assert_eq!(resp.retryable, Some(false), "命令可能已被设备接收,不能重发");
            assert_eq!(resp.responses, vec!["OK-1".to_string()], "已收到的行不能丢");
            assert!(resp.seq1 >= 1, "游标要指向已收到的行,实际 {}", resp.seq1);
            let err = resp.error.expect("取消要有说明");
            assert!(
                err.contains("get_history_since"),
                "错误信息要指路续读: {}",
                err
            );

            // 取消后新到的数据仍能按 seq1 续读
            history.push(
                Dir::Rx,
                LogLine::new("08:00:00.001".into(), Dir::Rx, b"OK-2".to_vec(), &[], 2),
            );
            let after = get_history_since(
                &shared,
                GetHistorySinceReq {
                    port: "COM-cancel".into(),
                    seq: resp.seq1,
                    max_lines: None,
                    is_hex: None,
                },
            );
            assert_eq!(after.lines.len(), 1, "取消后新到的数据应能续读到");
            assert_eq!(after.lines[0].text, "OK-2");
        }

        /// 设备持续输出时取消:收数据分支是唯一反复经过的地方,取消必须在这里生效,
        /// 不能等到静默间隙出现。已收到的行与游标都保留,取消后新数据可续读。
        #[tokio::test]
        async fn cancelled_while_device_streams_stops_promptly() {
            let shared = test_shared();
            let (handle, _rx) = fake_connection("COM-stream");
            let history = handle.rx_history.clone();
            shared
                .connections
                .lock()
                .unwrap()
                .insert("COM-stream".to_string(), handle);

            let ct = CancellationToken::new();
            let ct_for_call = ct.clone();
            let shared_for_call = shared.clone();
            let call = tokio::spawn(async move {
                send_and_read(&shared_for_call, req("COM-stream"), Some(&ct_for_call))
                    .await
                    .unwrap()
            });

            // 模拟设备持续输出:每 2ms 一行,持续压过静默间隙
            let feeder_history = history.clone();
            let feeder = tokio::spawn(async move {
                let mut i = 0u64;
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                    i += 1;
                    feeder_history.push(
                        Dir::Rx,
                        LogLine::new(
                            format!("08:00:00.{:03}", i % 1000),
                            Dir::Rx,
                            format!("L{}", i).into_bytes(),
                            &[],
                            i,
                        ),
                    );
                }
            });

            // 让流跑一会儿再取消:调用必须立即返回,不能等满 timeout_ms=5000
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            ct.cancel();
            let started = std::time::Instant::now();
            let resp = tokio::time::timeout(std::time::Duration::from_secs(3), call)
                .await
                .expect("持续输出时取消也应很快返回")
                .expect("任务不该 panic");
            feeder.abort();
            assert!(started.elapsed() < std::time::Duration::from_secs(3));

            assert_eq!(resp.cancelled, Some(true));
            assert_eq!(resp.retryable, Some(false), "命令已发出,不能重发");
            assert!(!resp.responses.is_empty(), "已收到的行要保留");
            assert!(resp.seq1 >= 1, "游标要推进到已收的末行,实际 {}", resp.seq1);
            let err = resp.error.expect("取消要有说明");
            assert!(
                err.contains("get_history_since"),
                "错误信息要指路续读: {}",
                err
            );

            // 取消后新到的数据仍能按 seq1 续读
            history.push(
                Dir::Rx,
                LogLine::new(
                    "08:00:59.000".into(),
                    Dir::Rx,
                    b"L-after".to_vec(),
                    &[],
                    999,
                ),
            );
            let after = get_history_since(
                &shared,
                GetHistorySinceReq {
                    port: "COM-stream".into(),
                    seq: resp.seq1,
                    max_lines: None,
                    is_hex: None,
                },
            );
            assert_eq!(after.lines.len(), 1, "取消后新到的数据应能续读到");
            assert_eq!(after.lines[0].text, "L-after");
        }

        /// 没有令牌时行为不变:仍然按静默间隙超时返回。
        #[tokio::test]
        async fn without_token_behaviour_is_unchanged() {
            let shared = test_shared();
            let (handle, _rx) = fake_connection("COM-plain");
            shared
                .connections
                .lock()
                .unwrap()
                .insert("COM-plain".to_string(), handle);
            let mut r = req("COM-plain");
            r.timeout_ms = 120;
            let resp = send_and_read(&shared, r, None).await.unwrap();
            assert!(resp.ok);
            assert!(resp.sent);
            assert!(resp.timed_out, "没有响应时应静默超时");
            assert_eq!(resp.cancelled, None, "正常路径不该带 cancelled 字段");
            assert_eq!(resp.retryable, None, "正常路径不该带 retryable 字段");
            assert_eq!(resp.error, None, "正常路径不该带 error 字段");
        }
    }

    // ============ send_file 取消语义(S7) ============

    mod cancel_file {
        use super::*;
        use crate::mcp::state::test_support::{fake_connection, test_shared};
        use tokio_util::sync::CancellationToken;

        fn temp_file(name: &str, len: usize) -> std::path::PathBuf {
            let p =
                std::env::temp_dir().join(format!("neoserial_mcp_{}_{}", std::process::id(), name));
            std::fs::write(&p, vec![0xA5u8; len]).unwrap();
            p
        }

        fn req(port: &str, path: &str) -> SendFileReq {
            SendFileReq {
                port: port.to_string(),
                path: path.to_string(),
            }
        }

        /// 取消的文件发送:如实报告已写出字节与总长,不许自动重发。
        #[tokio::test]
        async fn cancelled_file_send_reports_partial_progress() {
            let shared = test_shared();
            let (handle, _rx) = fake_connection("COM-file");
            shared
                .connections
                .lock()
                .unwrap()
                .insert("COM-file".to_string(), handle);
            let p = temp_file("cancelled", 4096);
            let ct = CancellationToken::new();
            ct.cancel();
            let resp = send_file(&shared, req("COM-file", p.to_str().unwrap()), Some(&ct)).unwrap();
            assert!(!resp.ok, "被取消的文件发送不算成功");
            assert_eq!(resp.cancelled, Some(true));
            assert_eq!(
                resp.retryable,
                Some(false),
                "设备可能已收到半个文件,不能自动重发"
            );
            assert_eq!(resp.total, Some(4096));
            assert!(resp.sent <= 4096, "已写字节数不能超过文件总长");
            let err = resp.error.expect("取消要有说明");
            assert!(
                err.contains("不要自动重发"),
                "错误说明要写清不能自动重发: {}",
                err
            );
            let _ = std::fs::remove_file(p);
        }

        /// 没被取消时行为不变:整份文件发完,ok=true。
        #[tokio::test]
        async fn normal_file_send_is_unchanged() {
            let shared = test_shared();
            let (handle, rx) = fake_connection("COM-file");
            shared
                .connections
                .lock()
                .unwrap()
                .insert("COM-file".to_string(), handle);
            // send_file 要等写线程把最后一块写进驱动才返回:这里补一个假写线程
            // (2048 字节 = 2 块;写完这两块就收工,免得 join 一直等下去)
            let writer = std::thread::spawn(move || {
                let mut chunks = 0;
                while let Ok(cmd) = rx.recv() {
                    if let crate::connection::WriteCommand::FileChunk(data, tracker) = cmd {
                        tracker.record(data.len(), None);
                        chunks += 1;
                        if chunks >= 2 {
                            break;
                        }
                    }
                }
            });
            let p = temp_file("normal", 2048);
            let resp = send_file(&shared, req("COM-file", p.to_str().unwrap()), None).unwrap();
            assert!(resp.ok);
            assert_eq!(resp.sent, 2048);
            assert_eq!(resp.total, Some(2048));
            assert_eq!(resp.cancelled, None, "正常路径不该带 cancelled 字段");
            assert_eq!(resp.retryable, None, "正常路径不该带 retryable 字段");
            assert_eq!(resp.error, None, "正常路径不该带 error 字段");
            writer.join().ok();
            let _ = std::fs::remove_file(p);
        }
    }

    /// KB 成功形态对照 outputSchema:结构由构造的缓存数据经**真实转换函数**生成
    /// (无需真实缓存文件与 GUI),防止 schema 与响应 struct 字段漂移。
    /// 空缓存/未配置等错误形态已由 HTTP 黑盒覆盖。
    #[test]
    fn test_kb_success_shapes_match_output_schema() {
        fn validate(tool: &str, instance: &serde_json::Value) {
            let schema = crate::mcp::server::output_schema(tool);
            crate::mcp::protocol_tests::validate_schema(&schema, instance, &schema, "$")
                .unwrap_or_else(|e| {
                    panic!(
                        "{} 的成功形态不符合 outputSchema: {} ({})",
                        tool, e, instance
                    )
                });
        }
        let cache = crate::config::command_index::CommandIndexCache {
            documents: vec![kb_doc(1, "手册A"), kb_doc(2, "手册B")],
            commands: vec![
                crate::config::command_index::ManualCommand {
                    syntax: "AT+QCFG=<a>".into(),
                    parameters: vec![param("a")],
                    ..kb_cmd(10, 1, "AT+QCFG")
                },
                crate::config::command_index::ManualCommand {
                    syntax: "AT+QCFG=<x>,<y>".into(),
                    parameters: vec![param("x"), param("y")],
                    ..kb_cmd(11, 2, "AT+QCFG")
                },
                kb_cmd(12, 1, "AT+CSQ"),
            ],
            ..Default::default()
        };
        let entries = crate::config::command_index::merged_entries(&cache);

        // kb_get:含 also_in 与参数表的完整形态(取跨手册重复的 AT+QCFG)
        let qcfg = entries
            .iter()
            .find(|e| e.key == "AT+QCFG")
            .expect("前置:构造的缓存里应有 AT+QCFG");
        let resp = to_get_resp(qcfg, &cache.documents);
        assert_eq!(resp.also_in.len(), 1, "前置:应含别本记录");
        validate("kb_get", &serde_json::to_value(resp).unwrap());

        // kb_search:列表形态
        let items: Vec<KbSearchItem> = entries
            .iter()
            .map(|e| to_search_item(e, &cache.documents))
            .collect();
        let resp = KbSearchResp {
            ok: true,
            total: items.len(),
            items,
        };
        validate("kb_search", &serde_json::to_value(resp).unwrap());

        // kb_manuals:手册列表形态(直接构造 struct)
        let resp = KbManualsResp {
            ok: true,
            fetched_at: Some("2026-10-28T00:00:00+08:00".into()),
            manuals: vec![KbManualItem {
                id: 1,
                title: "手册A".into(),
                cached_commands: 2,
                server_commands: 2,
                cmd_status: "done".into(),
                groups: vec!["分组1".into()],
            }],
        };
        validate("kb_manuals", &serde_json::to_value(resp).unwrap());
    }

    #[test]
    fn test_parse_send_ascii_default_crlf() {
        let d = parse_send_data("AT", &None, &None).unwrap();
        assert_eq!(d, b"AT\r\n");
    }

    #[test]
    fn test_parse_send_hex() {
        let d = parse_send_data("41 54", &Some("None".into()), &Some(true)).unwrap();
        assert_eq!(d, b"AT");
    }

    #[test]
    fn test_parse_send_lf_only() {
        let d = parse_send_data("OK", &Some("Lf".into()), &None).unwrap();
        assert_eq!(d, b"OK\n");
    }

    #[test]
    fn test_parse_send_bad_hex_err() {
        assert!(parse_send_data("ZZ", &None, &Some(true)).is_err());
    }

    #[test]
    fn test_parse_send_empty_text_still_adds_ending() {
        let d = parse_send_data("", &Some("Crlf".into()), &None).unwrap();
        assert_eq!(d, b"\r\n");
    }

    /// ending 大小写不敏感("CRLF"/"crlf" 是 LLM 最常见的写法),但不认识的值必须报错,
    /// 不能像旧实现那样静默变成"无行尾"——那会让 AT 命令永远不执行而 agent 毫无线索。
    #[test]
    fn test_parse_send_ending_case_insensitive_but_strict() {
        assert_eq!(
            parse_send_data("AT", &Some("CRLF".into()), &None).unwrap(),
            b"AT\r\n"
        );
        assert_eq!(
            parse_send_data("AT", &Some("cr".into()), &None).unwrap(),
            b"AT\r"
        );
        assert_eq!(
            parse_send_data("AT", &Some("NONE".into()), &None).unwrap(),
            b"AT"
        );
        let err = parse_send_data("AT", &Some("\\r\\n".into()), &None).unwrap_err();
        assert!(
            err.contains("ending") && err.contains("Cr|Lf|Crlf|None"),
            "{}",
            err
        );
    }

    /// connect 的枚举参数同样:接受大小写变体与 data_bits 的数字写法,拒绝其他一切。
    #[test]
    fn test_connect_enum_params_strict() {
        use crate::config::settings::{DataBits, FlowControl, Parity, StopBits};
        assert_eq!(parse_data_bits("eight").unwrap(), DataBits::Eight);
        assert_eq!(parse_data_bits("7").unwrap(), DataBits::Seven);
        assert!(parse_data_bits("9")
            .unwrap_err()
            .contains("Five|Six|Seven|Eight"));
        assert_eq!(parse_parity("none").unwrap(), Parity::None);
        assert!(parse_parity("N").is_err());
        assert_eq!(parse_stop_bits(2).unwrap(), StopBits::Two);
        assert!(parse_stop_bits(3).unwrap_err().contains("1|2"));
        assert_eq!(
            parse_flow_control("Hardware").unwrap(),
            FlowControl::Hardware
        );
        assert!(parse_flow_control("RTS/CTS")
            .unwrap_err()
            .contains("None|Software|Hardware"));
    }

    /// connect 的 schema 把 data_bits/parity/stop_bits/flow_control 标为可选带默认值,
    /// 反序列化必须接受只传 port+baud_rate 的请求,且默认值与 schema 声明一致
    /// (Eight / None / 1 / None)。
    #[test]
    fn test_connect_req_optional_fields_take_schema_defaults() {
        let req: ConnectReq = serde_json::from_value(serde_json::json!({
            "port": "COM3",
            "baud_rate": 115200
        }))
        .expect("只传必填字段应能反序列化");
        assert_eq!(req.port, "COM3");
        assert_eq!(req.baud_rate, 115200);
        assert_eq!(req.data_bits, "Eight");
        assert_eq!(req.parity, "None");
        assert_eq!(req.stop_bits, 1);
        assert_eq!(req.flow_control, "None");
    }

    #[test]
    fn test_connect_req_explicit_fields_override_defaults() {
        let req: ConnectReq = serde_json::from_value(serde_json::json!({
            "port": "COM3",
            "baud_rate": 9600,
            "data_bits": "Seven",
            "parity": "Even",
            "stop_bits": 2,
            "flow_control": "Hardware"
        }))
        .unwrap();
        assert_eq!(req.data_bits, "Seven");
        assert_eq!(req.parity, "Even");
        assert_eq!(req.stop_bits, 2);
        assert_eq!(req.flow_control, "Hardware");
    }

    // ============ get_history_since 游标语义(截断不丢数据) ============

    mod history_cursor {
        use super::super::build_history_resp;
        use crate::buffer::log_line::{Dir, LogLine};
        use crate::buffer::rx_history::RxHistory;

        /// 每行的 ts / ts_ms 原样透传给 agent(agent 用 ts_ms 做时间轴、算命令→响应延迟)。
        #[test]
        fn test_history_lines_carry_timestamps() {
            let h = RxHistory::new(10);
            let mut tx = LogLine::new("10:12:19.740".into(), Dir::Tx, b"AT".to_vec(), &[], 1);
            tx.ts_ms = 1_789_870_339_740;
            let mut rx = LogLine::new("10:12:19.803".into(), Dir::Rx, b"OK".to_vec(), &[], 2);
            rx.ts_ms = 1_789_870_339_803;
            h.push(Dir::Tx, tx);
            h.push(Dir::Rx, rx);

            let resp = build_history_resp(&h, 0, None, false);
            assert_eq!(resp.lines.len(), 2);
            assert_eq!(resp.lines[0].ts, "10:12:19.740");
            assert_eq!(resp.lines[0].ts_ms, 1_789_870_339_740);
            assert_eq!(resp.lines[1].ts, "10:12:19.803");
            assert_eq!(
                resp.lines[1].ts_ms - resp.lines[0].ts_ms,
                63,
                "响应延迟直接相减可得"
            );
        }

        fn line(content: &[u8]) -> LogLine {
            LogLine::new("08:00:00.000".into(), Dir::Rx, content.to_vec(), &[], 0)
        }

        fn history_with(n: usize, cap: usize) -> RxHistory {
            let h = RxHistory::new(cap);
            for i in 1..=n {
                h.push(Dir::Rx, line(format!("L{}", i).as_bytes()));
            }
            h
        }

        /// 回归测试(本次修复的核心):截断时 latest_seq 必须等于已返回的末行 seq。
        /// 旧实现返回全量最大序号 → agent 拿它当游标 → 被截掉的行永久拉不回来。
        #[test]
        fn truncated_cursor_stops_at_last_returned_line() {
            let h = history_with(10, 100);
            let r = build_history_resp(&h, 0, Some(3), false);
            assert_eq!(r.lines.len(), 3);
            assert!(r.truncated);
            // 保留最旧 3 条 → seq 1,2,3;游标必须停在 3,不能是 10
            assert_eq!(r.lines.last().unwrap().seq, 3);
            assert_eq!(r.latest_seq, 3);
        }

        /// 用返回的 latest_seq 反复续拉,必须完整取回全部 10 行、零重复零丢失。
        #[test]
        fn repeated_pulls_cover_every_line() {
            let h = history_with(10, 100);
            let mut cursor = 0u64;
            let mut seen: Vec<String> = Vec::new();
            loop {
                let r = build_history_resp(&h, cursor, Some(3), false);
                if r.lines.is_empty() {
                    break;
                }
                seen.extend(r.lines.iter().map(|l| l.text.clone()));
                cursor = r.latest_seq;
                if !r.truncated {
                    break;
                }
            }
            let expect: Vec<String> = (1..=10).map(|i| format!("L{}", i)).collect();
            assert_eq!(seen, expect, "续拉应无缝覆盖全部行");
        }

        /// max_lines=0:一行都没返回,游标必须原地不动。
        /// 若返回全量最大序号,一次调用就把整段历史吞掉(最坏的丢数据形态)。
        #[test]
        fn zero_max_lines_does_not_advance_cursor() {
            let h = history_with(5, 100);
            let r = build_history_resp(&h, 0, Some(0), false);
            assert!(r.lines.is_empty());
            assert!(r.truncated);
            assert_eq!(r.latest_seq, 0, "游标不得前移,否则 5 行全丢");
            // 用返回的游标重拉,数据还在
            let again = build_history_resp(&h, r.latest_seq, None, false);
            assert_eq!(again.lines.len(), 5);
        }

        /// 未截断时 latest_seq 仍是全量最大序号,truncated=false。
        #[test]
        fn untruncated_returns_full_latest() {
            let h = history_with(4, 100);
            let r = build_history_resp(&h, 0, Some(10), false);
            assert_eq!(r.lines.len(), 4);
            assert!(!r.truncated);
            assert_eq!(r.latest_seq, 4);
            // max_lines 恰好等于行数,也不算截断
            let exact = build_history_resp(&h, 0, Some(4), false);
            assert!(!exact.truncated);
            assert_eq!(exact.latest_seq, 4);
        }

        /// 无新数据:空 lines,游标不回退。
        #[test]
        fn no_new_data_keeps_cursor() {
            let h = history_with(3, 100);
            let r = build_history_resp(&h, 3, Some(10), false);
            assert!(r.lines.is_empty());
            assert!(!r.truncated);
            assert_eq!(r.latest_seq, 3);
            assert!(!r.dropped);
        }

        /// ring buffer 容量溢出:游标之后的行已被挤出 → dropped=true。
        /// 这段数据取不回来,但至少 agent 能知道流不完整,而非误判"没数据"。
        #[test]
        fn evicted_lines_reported_as_dropped() {
            let h = history_with(10, 3); // 只留 seq 8,9,10
            let r = build_history_resp(&h, 2, None, false);
            assert!(r.dropped, "游标 2 之后的 seq 3..7 已被挤出,应报 dropped");
            assert_eq!(r.lines.len(), 3);
            assert_eq!(r.lines.first().unwrap().seq, 8);
            // 未溢出的正常续读不误报
            let fresh = history_with(3, 100);
            assert!(!build_history_resp(&fresh, 0, None, false).dropped);
            // 游标紧邻 buffer 内最旧行(oldest == seq+1),是无缝续读,不算空洞
            assert!(!build_history_resp(&h, 7, None, false).dropped);
        }

        /// 每行都带 seq,且与请求参数同一空间:可用任意一行的 seq 当游标续读。
        #[test]
        fn per_line_seq_usable_as_cursor() {
            let h = history_with(5, 100);
            let all = build_history_resp(&h, 0, None, false);
            let mid = all.lines[1].seq; // 第二行 seq=2
            let rest = build_history_resp(&h, mid, None, false);
            assert_eq!(rest.lines.len(), 3);
            assert_eq!(rest.lines.first().unwrap().text, "L3");
        }
    }

    // ============ per-connection history 隔离契约 ============

    /// 两个独立 RxHistory,push 到 A 不影响 B —— 验证多连接不串数据。
    /// 这是 Task 4 的核心契约:每个 ConnectionHandle 持自己的 rx_history,
    /// send_and_read/get_history_since 按指定 port 取对应 history,不共用全局。
    #[test]
    fn test_per_conn_history_isolation() {
        use crate::buffer::log_line::{Dir, LogLine};
        use crate::buffer::rx_history::RxHistory;
        use std::sync::Arc;

        fn rx(content: &[u8]) -> LogLine {
            LogLine::new("08:00:00.000".into(), Dir::Rx, content.to_vec(), &[], 0)
        }

        let a = Arc::new(RxHistory::new(100));
        let b = Arc::new(RxHistory::new(100));
        // A push 两行
        a.push(Dir::Rx, rx(b"OK-A1"));
        a.push(Dir::Rx, rx(b"OK-A2"));
        // B push 一行
        b.push(Dir::Rx, rx(b"OK-B1"));

        // A 只有自己的两行,不含 B
        let (rows_a, latest_a) = a.since(0);
        assert_eq!(rows_a.len(), 2);
        assert_eq!(rows_a[0].2.ascii, "OK-A1");
        assert_eq!(rows_a[1].2.ascii, "OK-A2");
        assert_eq!(latest_a, 2);
        // B 只有一行,不含 A
        let (rows_b, latest_b) = b.since(0);
        assert_eq!(rows_b.len(), 1);
        assert_eq!(rows_b[0].2.ascii, "OK-B1");
        assert_eq!(latest_b, 1);
        // seq 各自单调,不共享计数器
        assert_ne!(a.latest_seq(), b.latest_seq());
    }

    // ============ 同名指令跨手册重复 ============

    fn kb_doc(id: i64, title: &str) -> ManualDocument {
        ManualDocument {
            id,
            title: title.into(),
            filename: String::new(),
            status: "done".into(),
            cmd_status: "done".into(),
            cmd_count: 0,
            category_id: 0,
            updated_at: String::new(),
            group_names: Vec::new(),
            extra: Default::default(),
        }
    }

    fn kb_cmd(
        id: i64,
        document_id: i64,
        command: &str,
    ) -> crate::config::command_index::ManualCommand {
        crate::config::command_index::ManualCommand {
            id,
            document_id,
            command: command.into(),
            name: String::new(),
            syntax: String::new(),
            parameters: Vec::new(),
            example: String::new(),
            page_no: None,
            summary: String::new(),
            extra: Default::default(),
        }
    }

    fn param(name: &str) -> CommandParameter {
        CommandParameter {
            name: name.into(),
            required: true,
            description: String::new(),
            extra: Default::default(),
        }
    }

    /// kb_get 的 also_in 必须带**那本手册自己**的语法与参数表。
    /// 拿 primary 的参数去套别本的语法 = 让 agent 发出错误指令,这是重复指令最容易踩的坑。
    #[test]
    fn test_kb_get_also_in_carries_each_manual_own_record() {
        let cache = crate::config::command_index::CommandIndexCache {
            // 文档顺序即优先级:A 在前 → primary
            documents: vec![kb_doc(1, "手册A"), kb_doc(2, "手册B")],
            commands: vec![
                crate::config::command_index::ManualCommand {
                    syntax: "AT+QCFG=<a>".into(),
                    parameters: vec![param("a")],
                    ..kb_cmd(10, 1, "AT+QCFG")
                },
                crate::config::command_index::ManualCommand {
                    syntax: "AT+QCFG=<x>,<y>".into(),
                    parameters: vec![param("x"), param("y")],
                    ..kb_cmd(11, 2, "AT+QCFG")
                },
            ],
            ..Default::default()
        };
        let entries = crate::config::command_index::merged_entries(&cache);
        let resp = to_get_resp(&entries[0], &cache.documents);

        assert_eq!(resp.manual, "手册A");
        assert_eq!(resp.syntax, "AT+QCFG=<a>");
        assert_eq!(resp.parameters.len(), 1, "顶层是 primary 的参数表");
        assert_eq!(resp.also_in.len(), 1);
        assert_eq!(resp.also_in[0].manual, "手册B");
        assert_eq!(resp.also_in[0].syntax, "AT+QCFG=<x>,<y>");
        assert_eq!(
            resp.also_in[0]
                .parameters
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            vec!["x", "y"],
            "also_in 带自己那本的参数表,不是 primary 的副本"
        );
    }

    /// kb_search 每项报同名指令还在几本别的手册里(0 = 只此一处),合并后不重复出现两行。
    #[test]
    fn test_kb_search_item_reports_also_in_count() {
        let cache = crate::config::command_index::CommandIndexCache {
            documents: vec![kb_doc(1, "手册A"), kb_doc(2, "手册B"), kb_doc(3, "手册C")],
            commands: vec![
                kb_cmd(10, 1, "AT+CSQ"),
                kb_cmd(11, 2, "at+csq "), // 脏数据也算同一条(去空格 + 大写后比)
                kb_cmd(12, 3, "AT+CSQ"),
                kb_cmd(13, 1, "AT+CGMR"),
            ],
            ..Default::default()
        };
        let entries = crate::config::command_index::merged_entries(&cache);
        let items: Vec<KbSearchItem> = entries
            .iter()
            .map(|e| to_search_item(e, &cache.documents))
            .collect();

        let cgmr = items.iter().find(|i| i.command == "AT+CGMR").unwrap();
        assert_eq!(cgmr.also_in_count, 0, "只此一处");
        let csq = items.iter().find(|i| i.command == "AT+CSQ").unwrap();
        assert_eq!(csq.also_in_count, 2, "另外两本手册也有");
        assert_eq!(csq.manual, "手册A", "manual 只代表排最前那本");
        assert_eq!(items.len(), 2, "合并后一条指令一项");
    }
}
