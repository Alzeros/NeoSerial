pub mod file_send;
pub mod line_assembler;
pub mod port_wrapper;
pub mod reader;
#[cfg(target_os = "windows")]
pub mod win_port;
pub mod writer;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

use crossbeam_channel::{bounded, Sender};
use serde::Serialize;

use crate::buffer::rx_history::RxHistory;
use crate::config::settings::{DataBits, FlowControl, Parity, StopBits};
use crate::events::{GlobalEvent, WindowEvent};
use crate::state::AppCore;

/// "无窗口显示"连接的 window_label 前缀。连接归属不在任何窗口时 label 为 `mcp-{port}`:
/// agent 经 MCP 建连时初始如此;后台模式下窗口关闭、连接留在后台时也回到这个状态。
/// 事件 emit_to 到这个 label 没有接收者(等于丢弃),GUI 窗口挂上去时改成该窗口 label。
const DETACHED_LABEL_PREFIX: &str = "mcp-";

/// References survive in clipboards across restarts. A COM name and per-process counter alone can repeat.
pub(crate) fn new_connection_id() -> String {
    static INSTANCE: std::sync::LazyLock<u128> = std::sync::LazyLock::new(rand::random);
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!(
        "{:032x}.{}",
        *INSTANCE,
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// 无窗口连接的 label:`COM3` → `mcp-COM3`。
pub fn detached_label(port: &str) -> String {
    format!("{}{}", DETACHED_LABEL_PREFIX, port)
}

/// label 是否表示"无窗口显示"(见 [`detached_label`])。
pub fn is_detached_label(label: &str) -> bool {
    label.starts_with(DETACHED_LABEL_PREFIX)
}

/// 发送到写线程的命令。
pub enum WriteCommand {
    /// 文件的一块:写入并 emit tx-line,写完把实际写出字节记到 tracker
    /// (send_file 据此报进度、等最后一块写完;见 [`file_send::FileSendTracker`])。
    FileChunk(Vec<u8>, Arc<file_send::FileSendTracker>),
    /// 只写串口不 emit tx-line（调用方已自行 emit）。用于手动发送与脚本序列：
    /// 发起方先回显,writer 异步写,避免写阻塞拖慢发起节奏。
    SendSilent(Vec<u8>),
    Close,
}

/// 串口参数。
#[derive(Clone, Debug)]
pub struct SerialParams {
    pub port: String,
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
}

/// 连接句柄 — 持有写线程的 sender、运行标志、线程退出通知。
pub struct ConnectionHandle {
    pub running: Arc<AtomicBool>,
    pub tx_bytes: Arc<AtomicU64>,
    pub rx_bytes: Arc<AtomicU64>,
    pub write_tx: Sender<WriteCommand>,
    /// reader/writer 线程退出通知。monitoring 线程 join 完两者后置 true+notify_all。
    /// disconnect 持锁 wait_timeout 等它,保证旧连接释放完才返回(消重连竞态)。
    pub exit: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    /// 连接的串口名(如 "COM3"),供 get_status 返回。
    pub port: String,
    /// 连接的波特率,供 get_status 返回。
    pub baud: u32,
    /// 该连接的独立收发历史。reader push Rx,emit_tx_line/writer push Tx,
    /// MCP send_and_read/get_history_since 查询。per-connection 隔离,不串数据。
    pub rx_history: Arc<RxHistory>,
    /// 该连接归属的窗口 label。reader/writer emit_to 读它定向事件。
    /// 用 Arc<RwLock<String>>:GUI 接管 MCP 连接时改此值,reader/writer 自动读新 label,
    /// 事件定向到接管的 GUI 窗口(无需重启线程)。MCP connect 初始 mcp-{port},
    /// GUI 窗口 connect 复用时改成该窗口 label。
    pub window_label: Arc<std::sync::RwLock<String>>,
    /// 本次连接期间的单调行号计数器(tx+rx 共用)。开端口=0,每构造一行 +1。
    /// 连接关闭(新建连接)自然重置(新 Arc=0)。供 LogLine.line_index。
    pub line_index: Arc<AtomicU64>,
    /// 连接出身是否为 MCP:true=agent 经 MCP connect 建的(GUI 接管后关窗口
    /// 应回退到 mcp label,连接留着);false=GUI 窗口自己 connect 新建的
    /// (关窗口应断开)。供 CloseRequested 区分回退还是断开。
    pub mcp_origin: Arc<AtomicBool>,
    /// 连接时选的流控。CTS/DSR 监视与查询只在 Hardware 时启用:三线接法下这两根线
    /// 悬空,读到的是芯片内部上拉的固定值,显示出来只会误导。
    pub flow_control: FlowControl,
    /// CTS/DSR 查询用独立句柄(读当前电平),与 reader/writer/监视线程的句柄互不干扰。
    /// 只在 flow_control == Hardware 时为 Some;非 Windows 恒为 None。
    pub status_port: StatusPort,
}

impl ConnectionHandle {
    pub fn connection_state(&self, connected: bool) -> ConnectionState {
        ConnectionState {
            connected,
            port: Some(self.port.clone()),
            baud_rate: connected.then_some(self.baud),
            conn_id: self.rx_history.conn_id().map(str::to_owned),
        }
    }

    /// 当前 (CTS, DSR) 电平。不是硬件流控 / 非 Windows / 驱动读取失败 → None。
    /// Tauri 命令 get_modem_status 与 MCP get_status 共用,判据只此一处。
    pub fn modem_status(&self) -> Option<(bool, bool)> {
        #[cfg(target_os = "windows")]
        {
            let sp = self.status_port.as_ref()?;
            let guard = sp.lock().ok()?;
            guard.modem_status().ok()
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }
}

/// CTS/DSR 查询句柄类型:Windows 为独立 WinPort 句柄,其他平台/测试 mock 为占位。
#[cfg(target_os = "windows")]
pub type StatusPort = Option<Arc<std::sync::Mutex<win_port::WinPort>>>;
#[cfg(not(target_os = "windows"))]
pub type StatusPort = Option<()>;

/// 发送给前端的 Tx 更新事件。
#[derive(Clone, Debug, Serialize)]
pub struct TxUpdate {
    pub total: u64,
    pub port: String,
}

/// 发送给前端的 Rx 更新事件。
#[derive(Clone, Debug, Serialize)]
pub struct RxUpdate {
    pub total: u64,
    pub port: String,
}

/// CTS/DSR 电平事件:事件驱动(WaitCommEvent),变化才发,emit 到连接归属窗口。
#[derive(Clone, Debug, Serialize)]
pub struct ModemStatus {
    pub port: String,
    /// 本机 CTS 引脚电平(对端驱动,通常接对端 RTS)
    pub cts: bool,
    /// 本机 DSR 引脚电平(对端驱动)
    pub dsr: bool,
}

/// 连接状态变化事件。
#[derive(Clone, Debug, Serialize)]
pub struct ConnectionState {
    pub connected: bool,
    /// 建立和断开事件都标识各自的物理连接，包括已被同端口新连接取代的旧连接。
    pub conn_id: Option<String>,
    pub port: Option<String>,
    /// 波特率(连接成功时带;断开为 None)。供前端回填端口/波特率下拉框。
    pub baud_rate: Option<u32>,
}

/// 串口错误来源，用于区分读取中断和需要用户处理的操作错误。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialErrorSource {
    Read,
    ReadLock,
    Write,
}

/// 错误事件。携带端口身份，避免自动重连时误隐藏其他端口的错误。
#[derive(Clone, Debug, Serialize)]
pub struct ErrorEvent {
    pub message: String,
    pub port: String,
    pub source: SerialErrorSource,
}

/// 连接模式。
#[derive(Clone, Debug, Serialize)]
pub struct ConnectionMode {
    /// "independent" 表示独立句柄模式，"shared" 表示共享端口降级模式
    pub mode: String,
}

/// 事件节流器:限制事件最小发射间隔,窗口内被压下的更新记 pending,
/// 由调用方在空闲/线程退出路径 [`EventThrottle::take_pending`] 补发。
///
/// 用于 rx-update/tx-update 这类"终值重要、中间值可合并"的计数器事件:
/// 高波特率下每次 read/write 都 emit 会以每秒成百上千个事件冲垮 IPC 与前端,
/// 节流后只有计数器刷新粒度变粗(≤ min_interval + 空闲检测周期),终值永不丢。
pub struct EventThrottle {
    min_interval: std::time::Duration,
    last_emit: Option<std::time::Instant>,
    pending: bool,
}

impl EventThrottle {
    pub fn new(min_interval: std::time::Duration) -> Self {
        EventThrottle {
            min_interval,
            last_emit: None,
            pending: false,
        }
    }

    /// 有新数据时调用。返回 true = 到点,应立即 emit;false = 已记 pending。
    pub fn on_activity(&mut self) -> bool {
        let due = self
            .last_emit
            .is_none_or(|t| t.elapsed() >= self.min_interval);
        if due {
            self.last_emit = Some(std::time::Instant::now());
            self.pending = false;
            true
        } else {
            self.pending = true;
            false
        }
    }

    /// 空闲/退出时调用。返回 true = 有被压下的更新需补发(标记已清)。
    pub fn take_pending(&mut self) -> bool {
        if self.pending {
            self.pending = false;
            // 补发也占用一个节流窗口,避免空闲补发后紧跟的密集活动立即再发
            self.last_emit = Some(std::time::Instant::now());
            true
        } else {
            false
        }
    }
}

/// 在途连接的端口集合。connect 在放掉 `connections` 锁之前把 port 记进来占位,
/// 打开完成(或失败)后移除。见 [`ConnectingGuard`]。
pub type ConnectingSet = Arc<Mutex<HashSet<String>>>;

/// 在途连接占位守卫:创建时把 port 记入 `connecting` 集合,Drop 时自动移除。
///
/// 为什么需要它:`spawn_connection` 里的 `serialport::open()` 与 DTR/RTS 拉高是**阻塞**
/// 驱动调用(Windows 上实测可卡数百 ms 到十几秒)。若为了防 TOCTOU 而全程持 `connections`
/// 全局锁,打开一个坏端口期间,其它所有已连端口的 send/disconnect/get_status/reset_stats
/// 都会被这把锁挡住——正好违背"并发收发不阻塞"。
///
/// 所以拆成:持锁期间只做检查 + 占位(原子),阻塞的 open 放到锁外,完成后重取锁 insert。
/// 占位守住了 TOCTOU:并发的第二个 connect 即使看到 `connections` 里没有该 port,
/// 也会在 `acquire` 处被挡回,不会二次 spawn 造成连接泄漏。
///
/// 用 RAII 而非手动 remove:`spawn_connection` 失败有多条 early return 分支(端口占用
/// 文案、通用错误…),漏掉任一条都会留下永久幽灵占位,该端口从此再也连不上。
pub struct ConnectingGuard {
    set: ConnectingSet,
    port: String,
}

impl ConnectingGuard {
    /// 尝试为 port 占位。已有在途连接返回 None(调用方应报"正在连接中")。
    ///
    /// **必须在持 `connections` 锁期间调用**——"port 不在 connections"的检查与占位
    /// 只有在同一临界区内才是原子的。锁序固定为 connections → connecting,勿反向。
    pub fn acquire(set: &ConnectingSet, port: &str) -> Option<ConnectingGuard> {
        let mut in_flight = set.lock().ok()?;
        if !in_flight.insert(port.to_string()) {
            return None;
        }
        Some(ConnectingGuard {
            set: set.clone(),
            port: port.to_string(),
        })
    }
}

impl Drop for ConnectingGuard {
    fn drop(&mut self) {
        if let Ok(mut in_flight) = self.set.lock() {
            in_flight.remove(&self.port);
        }
    }
}

/// 建立串口连接。成功返回 (ConnectionHandle, mode_str)，失败返回错误信息。
/// mode_str: "independent"(独立句柄) 或 "shared"(共享端口降级)。
///
/// 策略：
/// 1. 首先尝试 port.try_clone()，为读/写线程各持有一个独立句柄（无锁，性能最优）
/// 2. 如果克隆失败（某些 USB 转串口芯片不支持），降级为 Arc<Mutex<>> 共享单个端口
///
/// `connections` 与 `registry`:监控线程在 reader/writer 退出后(含拔线等被动断开),
/// 从 map remove 本连接的僵尸 handle 并更新 registry——否则重连会撞到残留条目报"已连接"。
/// 主动 disconnect 也走同一 remove 路径(disconnect 先 remove,此处幂等)。
pub fn spawn_connection(
    params: SerialParams,
    core: Arc<AppCore>,
    window_label: String,
    connections: Arc<Mutex<HashMap<String, ConnectionHandle>>>,
    registry: Option<crate::mcp::registry::RegistryHandle>,
    mcp_origin: bool,
) -> Result<(ConnectionHandle, String), String> {
    #[cfg(not(target_os = "windows"))]
    let data_bits = match params.data_bits {
        DataBits::Five => serialport::DataBits::Five,
        DataBits::Six => serialport::DataBits::Six,
        DataBits::Seven => serialport::DataBits::Seven,
        DataBits::Eight => serialport::DataBits::Eight,
    };
    #[cfg(not(target_os = "windows"))]
    let parity = match params.parity {
        Parity::None => serialport::Parity::None,
        Parity::Odd => serialport::Parity::Odd,
        Parity::Even => serialport::Parity::Even,
    };
    #[cfg(not(target_os = "windows"))]
    let stop_bits = match params.stop_bits {
        StopBits::One => serialport::StopBits::One,
        StopBits::Two => serialport::StopBits::Two,
    };
    #[cfg(not(target_os = "windows"))]
    let flow_control = match params.flow_control {
        FlowControl::None => serialport::FlowControl::None,
        FlowControl::Software => serialport::FlowControl::Software,
        FlowControl::Hardware => serialport::FlowControl::Hardware,
    };

    // Windows: 用原生 overlapped I/O 打开端口（serialport 的同步 WriteFile 会阻塞数秒）。
    // 其他平台: 用 serialport crate。
    #[cfg(target_os = "windows")]
    let (reader_port, writer_port, status_port, watcher_port, mode_str) = {
        let win_port = win_port::WinPort::open(
            &params.port,
            params.baud_rate,
            match params.data_bits {
                DataBits::Five => 5,
                DataBits::Six => 6,
                DataBits::Seven => 7,
                DataBits::Eight => 8,
            },
            match params.parity {
                Parity::None => "none",
                Parity::Odd => "odd",
                Parity::Even => "even",
            },
            match params.stop_bits {
                StopBits::One => 1,
                StopBits::Two => 2,
            },
            match params.flow_control {
                FlowControl::None => "none",
                FlowControl::Software => "software",
                FlowControl::Hardware => "hardware",
            },
        )
        .map_err(|e| format!("打开串口失败: {}", e))?;

        let writer = win_port
            .try_clone()
            .map_err(|e| format!("克隆端口失败: {}", e))?;
        // status:CTS/DSR 查询用;watcher:变化监视线程用。只在硬件流控时才建(接了 RTS/CTS
        // 线电平才有意义),三线用户不多开句柄、不多起线程。
        // reader/writer/查询/监视各持独立句柄(DuplicateHandle 出的句柄独立关闭,互不影响)。
        let (status, watcher) = if params.flow_control == FlowControl::Hardware {
            let status = win_port
                .try_clone()
                .map_err(|e| format!("克隆端口失败: {}", e))?;
            let watcher = win_port
                .try_clone()
                .map_err(|e| format!("克隆端口失败: {}", e))?;
            (Some(status), Some(watcher))
        } else {
            (None, None)
        };

        log::info!("[Connection] 使用 Windows 原生 overlapped I/O");
        (win_port, writer, status, watcher, "overlapped".to_string())
    };

    #[cfg(not(target_os = "windows"))]
    let (reader_port, writer_port, status_port, mode_str) = {
        // Unix 上 serialport::new 返回 Box<dyn SerialPort>,下面的
        // write_data_terminal_ready 等需要 &mut self,故此处必须 mut。
        let mut port = serialport::new(&params.port, params.baud_rate)
            .data_bits(data_bits)
            .parity(parity)
            .stop_bits(stop_bits)
            .flow_control(flow_control)
            .timeout(std::time::Duration::from_millis(20))
            .open()
            .map_err(|e| format!("打开串口失败: {}", e))?;

        let _ = port.write_data_terminal_ready(true);
        let _ = port.write_request_to_send(true);

        match port.try_clone() {
            Ok(cloned) => {
                log::info!("[Connection] 使用独立句柄模式");
                (
                    port_wrapper::PortReader::Owned(cloned),
                    port_wrapper::PortWriter::Owned(port),
                    None::<()>,
                    "independent".to_string(),
                )
            }
            Err(e) => {
                log::warn!("[Connection] try_clone 失败 ({}), 降级为共享端口模式", e);
                let shared = Arc::new(Mutex::new(port));
                (
                    port_wrapper::PortReader::Shared(shared.clone()),
                    port_wrapper::PortWriter::Shared(shared),
                    None::<()>,
                    "shared".to_string(),
                )
            }
        }
    };

    // Windows:包成共享的查询句柄(类型随 StatusPort 别名;非 Windows 分支已是占位类型)
    #[cfg(target_os = "windows")]
    let status_port: StatusPort = status_port.map(|p| Arc::new(std::sync::Mutex::new(p)));

    let running = Arc::new(AtomicBool::new(true));
    let tx_bytes = Arc::new(AtomicU64::new(0));
    let rx_bytes = Arc::new(AtomicU64::new(0));
    let exit = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let rx_history = Arc::new(RxHistory::with_conn_id(10_000, new_connection_id()));
    // window_label 用 Arc<RwLock>:reader/writer 持 clone,emit 时读;GUI 接管时改值,线程自动用新 label
    let window_label = Arc::new(std::sync::RwLock::new(window_label));
    // per-conn 行号计数器(开端口=0,每行 +1,新建连接自然重置)
    let line_index = Arc::new(AtomicU64::new(0));
    // 连接出身:MCP 建的=true(关窗口回退不断),GUI 建的=false(关窗口断开)
    let mcp_origin = Arc::new(AtomicBool::new(mcp_origin));

    // 创建写通道
    let (write_tx, write_rx) = bounded::<WriteCommand>(64);

    let handle = ConnectionHandle {
        running: running.clone(),
        tx_bytes: tx_bytes.clone(),
        rx_bytes: rx_bytes.clone(),
        write_tx,
        exit: exit.clone(),
        port: params.port.clone(),
        baud: params.baud_rate,
        rx_history: rx_history.clone(),
        window_label: window_label.clone(),
        line_index: line_index.clone(),
        mcp_origin: mcp_origin.clone(),
        flow_control: params.flow_control,
        status_port,
    };

    // 启动 reader 和 writer 线程
    #[cfg(target_os = "windows")]
    let (reader_handle, writer_handle) = {
        let r_handle = reader::spawn_reader(
            port_wrapper::PortReader::Win(reader_port),
            running.clone(),
            rx_bytes.clone(),
            core.clone(),
            rx_history.clone(),
            params.port.clone(),
            window_label.clone(),
            line_index.clone(),
        );
        let w_handle = writer::spawn_writer(
            port_wrapper::PortWriter::Win(writer_port),
            write_rx,
            running.clone(),
            tx_bytes.clone(),
            core.clone(),
            rx_history.clone(),
            params.port.clone(),
            window_label.clone(),
            line_index.clone(),
        );
        (r_handle, w_handle)
    };

    #[cfg(not(target_os = "windows"))]
    let (reader_handle, writer_handle) = {
        let r_handle = reader::spawn_reader(
            reader_port,
            running.clone(),
            rx_bytes.clone(),
            core.clone(),
            rx_history.clone(),
            params.port.clone(),
            window_label.clone(),
            line_index.clone(),
        );
        let w_handle = writer::spawn_writer(
            writer_port,
            write_rx,
            running.clone(),
            tx_bytes.clone(),
            core.clone(),
            rx_history.clone(),
            params.port.clone(),
            window_label.clone(),
            line_index.clone(),
        );
        (r_handle, w_handle)
    };

    // CTS/DSR 监视线程(仅 Windows,仅硬件流控):事件驱动,变化即 emit modem-status 到连接归属窗口。
    #[cfg(target_os = "windows")]
    let watcher_handle = watcher_port.map(|watcher_port| {
        let running_w = running.clone();
        let core_w = core.clone();
        let port_w = params.port.clone();
        let label_w = window_label.clone();
        std::thread::spawn(move || {
            log::info!(
                "[Connection] CTS/DSR 监视启动 ({}): WaitCommEvent 事件驱动",
                port_w
            );
            if let Err(e) = watcher_port.watch_modem_status(&running_w, |cts, dsr| {
                let label = label_w.read().map(|g| g.clone()).unwrap_or_default();
                core_w.emit_to(
                    &label,
                    WindowEvent::ModemStatus(ModemStatus {
                        port: port_w.clone(),
                        cts,
                        dsr,
                    }),
                );
            }) {
                log::info!("[Connection] CTS/DSR 监视退出: {}", e);
            }
        })
    });

    // 发送连接模式事件
    {
        let wl = window_label.read().map_err(|e| e.to_string())?;
        core.emit_to(
            &wl,
            WindowEvent::ConnectionMode(ConnectionMode {
                mode: mode_str.clone(),
            }),
        );
    }

    // 监控线程：等待读/写线程都退出后，清理状态并通知前端
    let port_name = params.port.clone();
    let disconnect_event = handle.connection_state(false);
    let window_label_clone = window_label.clone();
    let core_clone = core.clone();
    let running_clone = running.clone();
    let exit_clone = exit.clone();
    let connections_clone = connections.clone();
    let registry_clone = registry.clone();
    std::thread::spawn(move || {
        // 阻塞等待两个线程真正退出
        let _ = reader_handle.join();
        // reader panic 也要让 writer 退出，monitor 才能发布兜底关闭信号。
        running_clone.store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = writer_handle.join();
        rx_history.close();
        #[cfg(target_os = "windows")]
        if let Some(h) = watcher_handle {
            let _ = h.join();
        }
        if let Ok(mut e) = exit_clone.0.lock() {
            *e = true;
            exit_clone.1.notify_all();
        }
        let (snapshot, removed_zombie): (Vec<crate::mcp::registry::ConnInfo>, bool) = {
            if let Ok(mut conns) = connections_clone.lock() {
                let ours = conns
                    .get(&port_name)
                    .map(|h| Arc::as_ptr(&h.window_label) as usize);
                let is_ours =
                    ours.is_some_and(|addr| addr == (Arc::as_ptr(&window_label_clone) as usize));
                if is_ours {
                    conns.remove(&port_name);
                }
                let snapshot = conns
                    .values()
                    .map(|h| crate::mcp::registry::ConnInfo {
                        com: h.port.clone(),
                        baud: h.baud,
                    })
                    .collect();
                (snapshot, is_ours)
            } else {
                (Vec::new(), false)
            }
        };
        let seq_aborted = removed_zombie
            && crate::services::sequence::sequence_abort(&core_clone.sequences, &port_name);
        if let Some(reg) = registry_clone.as_ref() {
            let _ = reg.update_connections(snapshot);
        }
        core_clone.emit_global(GlobalEvent::McpConnectionsChanged);
        if let Ok(wl) = window_label_clone.read() {
            if seq_aborted {
                core_clone.emit_to(
                    &wl,
                    WindowEvent::SequenceDone(crate::services::sequence::SequenceDone {
                        aborted: true,
                    }),
                );
            }
            core_clone.emit_to(&wl, WindowEvent::ConnectionState(disconnect_event));
        }
    });

    // 调用方把 handle 登记到连接表后才通知窗口，确保事件触发的回填能查到这份历史。
    Ok((handle, mode_str))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detached_label_roundtrip() {
        assert_eq!(detached_label("COM3"), "mcp-COM3");
        assert!(is_detached_label(&detached_label("COM12")));
        // 窗口 label 都不是"无窗口"
        assert!(!is_detached_label("main"));
        assert!(!is_detached_label("win-3"));
        assert!(!is_detached_label(""));
    }

    #[test]
    fn test_event_throttle_first_emit_immediate() {
        let mut t = EventThrottle::new(std::time::Duration::from_secs(3600));
        assert!(t.on_activity(), "首次应立即放行");
        assert!(!t.on_activity(), "窗口内应压制并记 pending");
        assert!(t.take_pending(), "有 pending 需补发");
        assert!(!t.take_pending(), "取过即清,不重复补发");
        assert!(!t.on_activity(), "补发占用了窗口,继续压制");
    }

    #[test]
    fn test_event_throttle_window_expires() {
        let mut t = EventThrottle::new(std::time::Duration::from_millis(1));
        assert!(t.on_activity());
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(t.on_activity(), "窗口过期后应放行");
    }

    #[test]
    fn test_event_throttle_no_pending_no_flush() {
        let mut t = EventThrottle::new(std::time::Duration::from_secs(3600));
        assert!(t.on_activity());
        // 已立即 emit 且无压制,空闲补发应为 no-op
        assert!(!t.take_pending());
    }
}
