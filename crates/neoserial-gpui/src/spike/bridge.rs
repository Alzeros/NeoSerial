//! P03 Spike 5: 后台 `tokio::runtime::Runtime` ↔ GPUI `async-channel` 帧级合并桥接。
//!
//! 验证要点：
//! 1. GPUI 主线程运行在 smol/Win32 事件循环，后台独立多工作线程 `tokio` 执行器运行异步流。
//! 2. 串口模拟数据经有界 `async-channel` 按批发送，接收端单次唤醒使用 `try_recv` 排空合并，
//!    防止高波特率洪峰触发逐批 UI 重绘风暴。
//! 3. 通道满时记录背压计数，不阻塞后台核心路径；销毁/关窗时 `tokio` 优雅关闭不残留线程。

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 模拟串口事件方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineDir {
    Rx,
    Tx,
}

/// 模拟串口日志行（与 M01 正式 `LogLine` 核心字段对齐）。
#[derive(Debug, Clone)]
pub struct SimulatedLine {
    pub seq: u64,
    pub ts: String,
    pub dir: LineDir,
    pub raw: Vec<u8>,
    pub ascii: String,
    pub is_error: bool,
}

/// 模拟流速率档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum StreamRate {
    Off = 0,
    /// 200 行/秒（常规高频模组日志）
    Moderate200 = 1,
    /// 2,000 行/秒（极限 921600bps 连续刷屏）
    Stress2000 = 2,
}

impl StreamRate {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Moderate200,
            2 => Self::Stress2000,
            _ => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "停止",
            Self::Moderate200 => "200 行/s",
            Self::Stress2000 => "2000 行/s",
        }
    }
}

/// 发送到 GPUI 的零拷贝批量事件。
#[derive(Debug, Clone)]
pub enum BridgeBatch {
    Lines(Vec<Arc<SimulatedLine>>),
}

/// 帧级合并抽干统计。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CoalesceStats {
    pub wakeups: u64,
    pub batches_drained: u64,
    pub lines_drained: u64,
    pub max_batches_per_wakeup: u64,
    pub max_lines_per_wakeup: u64,
}

/// 排空通道内当前所有已就绪的批次，合并为单次 UI 更新。
///
/// 典型用法：在 `cx.spawn` 中先 `rx.recv().await` 拿到第一批，再调用本函数合并其余已积压批次。
pub fn drain_coalesced(
    first: BridgeBatch,
    rx: &async_channel::Receiver<BridgeBatch>,
    max_extra_batches: usize,
    stats: &mut CoalesceStats,
) -> Vec<Arc<SimulatedLine>> {
    let mut merged = Vec::new();
    let mut batches_this_wakeup = 1u64;
    match first {
        BridgeBatch::Lines(mut batch) => merged.append(&mut batch),
    }

    for _ in 0..max_extra_batches {
        match rx.try_recv() {
            Ok(BridgeBatch::Lines(mut batch)) => {
                batches_this_wakeup += 1;
                merged.append(&mut batch);
            }
            Err(_) => break,
        }
    }

    let lines_this_wakeup = merged.len() as u64;
    stats.wakeups += 1;
    stats.batches_drained += batches_this_wakeup;
    stats.lines_drained += lines_this_wakeup;
    stats.max_batches_per_wakeup = stats.max_batches_per_wakeup.max(batches_this_wakeup);
    stats.max_lines_per_wakeup = stats.max_lines_per_wakeup.max(lines_this_wakeup);
    merged
}

/// 后台 Tokio 桥接运行时控制器。
pub struct TokioBridge {
    runtime: Option<tokio::runtime::Runtime>,
    rate: Arc<AtomicU8>,
    seq: Arc<AtomicU64>,
    dropped_batches: Arc<AtomicU64>,
    stopped: Arc<AtomicBool>,
    tx: async_channel::Sender<BridgeBatch>,
    rx: async_channel::Receiver<BridgeBatch>,
}

const CHANNEL_CAPACITY: usize = 2048;

impl TokioBridge {
    /// 启动 2 工作线程的后台 `tokio` 运行时，并挂起模拟串口流任务。
    pub fn start() -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("neoserial-tokio-spike")
            .enable_time()
            .build()
            .map_err(|e| format!("创建 tokio runtime 失败: {e}"))?;

        let (tx, rx) = async_channel::bounded(CHANNEL_CAPACITY);
        let rate = Arc::new(AtomicU8::new(StreamRate::Off as u8));
        let seq = Arc::new(AtomicU64::new(1));
        let dropped_batches = Arc::new(AtomicU64::new(0));
        let stopped = Arc::new(AtomicBool::new(false));

        let task_tx = tx.clone();
        let task_rate = Arc::clone(&rate);
        let task_seq = Arc::clone(&seq);
        let task_dropped = Arc::clone(&dropped_batches);
        let task_stopped = Arc::clone(&stopped);

        runtime.spawn(async move {
            let start = Instant::now();
            // 10ms tick：200/s 每次发 2 行，2000/s 每次发 20 行（贴近真实 reader 16行/5ms 节拍）
            let mut ticker = tokio::time::interval(Duration::from_millis(10));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            while !task_stopped.load(Ordering::Relaxed) {
                ticker.tick().await;
                let lines_per_tick = match StreamRate::from_u8(task_rate.load(Ordering::Relaxed)) {
                    StreamRate::Off => continue,
                    StreamRate::Moderate200 => 2,
                    StreamRate::Stress2000 => 20,
                };
                let elapsed_ms = start.elapsed().as_millis();
                let mut batch = Vec::with_capacity(lines_per_tick);
                for _ in 0..lines_per_tick {
                    let s = task_seq.fetch_add(1, Ordering::Relaxed);
                    batch.push(Arc::new(make_simulated_line(s, elapsed_ms)));
                }
                if task_tx.try_send(BridgeBatch::Lines(batch)).is_err() {
                    task_dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        });

        Ok(Self {
            runtime: Some(runtime),
            rate,
            seq,
            dropped_batches,
            stopped,
            tx,
            rx,
        })
    }

    pub fn receiver(&self) -> async_channel::Receiver<BridgeBatch> {
        self.rx.clone()
    }

    pub fn set_rate(&self, rate: StreamRate) {
        self.rate.store(rate as u8, Ordering::Relaxed);
    }

    pub fn rate(&self) -> StreamRate {
        StreamRate::from_u8(self.rate.load(Ordering::Relaxed))
    }

    pub fn dropped_batches(&self) -> u64 {
        self.dropped_batches.load(Ordering::Relaxed)
    }

    /// 异步突增注入 `count` 行（按每批 64 行切分发送，验证帧级合并与万行虚拟列表性能）。
    pub fn trigger_burst(&self, count: usize) {
        let Some(rt) = &self.runtime else { return };
        let tx = self.tx.clone();
        let seq = Arc::clone(&self.seq);
        let dropped = Arc::clone(&self.dropped_batches);
        rt.spawn(async move {
            let mut remaining = count;
            let mut batch_idx = 0u128;
            while remaining > 0 {
                let n = remaining.min(64);
                let mut batch = Vec::with_capacity(n);
                for _ in 0..n {
                    let s = seq.fetch_add(1, Ordering::Relaxed);
                    batch.push(Arc::new(make_simulated_line(s, batch_idx * 3)));
                }
                if tx.send(BridgeBatch::Lines(batch)).await.is_err() {
                    dropped.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                remaining -= n;
                batch_idx += 1;
            }
        });
    }

    /// 推送一条手动发送的 TX 行（供 Spike 2 输入框测试使用）。
    pub fn push_tx_line(&self, text: String) {
        let s = self.seq.fetch_add(1, Ordering::Relaxed);
        let raw = text.as_bytes().to_vec();
        let line = Arc::new(SimulatedLine {
            seq: s,
            ts: format_ts(s * 17),
            dir: LineDir::Tx,
            raw,
            ascii: text,
            is_error: false,
        });
        if self.tx.try_send(BridgeBatch::Lines(vec![line])).is_err() {
            self.dropped_batches.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 显式优雅关闭后台 `tokio` 运行时（确保关窗退出时不残留后台线程）。
    pub fn shutdown(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.tx.close();
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_secs(1));
        }
    }
}

impl Drop for TokioBridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 生成贴近真实嵌入式模组场景的混合日志（AT 指令、中文日志、ERROR 行、长二进制帧）。
pub fn make_simulated_line(seq: u64, elapsed_ms: u128) -> SimulatedLine {
    let ts = format_ts(elapsed_ms as u64);
    let (dir, ascii, is_error, raw) = match seq % 7 {
        0 => {
            let s = format!(
                "+CSQ: {},99  信号强度正常 (模组在线 #{seq})",
                18 + (seq % 13)
            );
            let b = s.as_bytes().to_vec();
            (LineDir::Rx, s, false, b)
        }
        1 => {
            let s = format!("AT+CGATT?  // 查询附着状态 seq={seq}");
            let b = s.as_bytes().to_vec();
            (LineDir::Tx, s, false, b)
        }
        2 => {
            let s = format!("ERROR: +CME ERROR: 10 (SIM卡未就绪/超时重试 seq={seq})");
            let b = s.as_bytes().to_vec();
            (LineDir::Rx, s, true, b)
        }
        3 => {
            // 32 字节帧，专门测试 HEX 16/8/4/2/1 自适应折行
            let raw: Vec<u8> = (0..32)
                .map(|i| ((seq as usize + i * 11) & 0xFF) as u8)
                .collect();
            let s = format!(
                "[FRAME 32B] hdr=AA55 len=0x20 payload=测试帧#{seq} crc=0x{:04X}",
                (seq * 131) & 0xFFFF
            );
            (LineDir::Rx, s, false, raw)
        }
        4 => {
            let s = format!(
                "中文混排对齐测试: ABCDEF0123456789 温度=26.{}℃ 湿度=54% #{seq}",
                seq % 10
            );
            let b = s.as_bytes().to_vec();
            (LineDir::Rx, s, false, b)
        }
        5 => {
            let s = format!("+CEREG: 0,1,\"4E21\",\"03A8F102\",7  OK (驻网成功 #{seq})");
            let b = s.as_bytes().to_vec();
            (LineDir::Rx, s, false, b)
        }
        _ => {
            let s = format!(
                "RX_PACKET seq={seq:06} latency={}ms status=OK",
                2 + (seq % 19)
            );
            let b = s.as_bytes().to_vec();
            (LineDir::Rx, s, false, b)
        }
    };

    SimulatedLine {
        seq,
        ts,
        dir,
        raw,
        ascii,
        is_error,
    }
}

fn format_ts(ms_total: u64) -> String {
    let ms = ms_total % 1000;
    let total_secs = ms_total / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = (total_secs / 3600) % 24;
    format!("{hours:02}:{mins:02}:{secs:02}.{ms:03}")
}
