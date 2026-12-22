use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::sync::RwLock;
use std::time::Instant;

use crate::buffer::log_line::{Dir, LogLine};
use crate::buffer::rx_history::RxHistory;
use crate::connection::line_assembler::LineAssembler;
use crate::connection::port_wrapper::PortReader;
use crate::events::WindowEvent;
use crate::state::AppCore;
use crate::util::log_format::{format_line_for_file, DisplayConfig};

/// 把积攒的行 flush 出去：零拷贝推 `WindowEvent::RxLines(Vec<Arc<LogLine>>)` + 送文件日志。
fn emit_lines(
    core: &AppCore,
    port: &str,
    batch: Vec<Arc<LogLine>>,
    window_label: &Arc<RwLock<String>>,
) {
    let cfg = core.settings.lock().ok().map(|s| DisplayConfig {
        show_timestamp: s.ui.show_timestamp,
        log_send: s.ui.log_send,
        dir_label: if s.ui.log_dir_label == "full" {
            crate::util::log_format::DirLabel::Full
        } else {
            crate::util::log_format::DirLabel::Short
        },
    });
    let label = window_label.read().map(|s| s.clone()).unwrap_or_default();
    let sender = crate::services::logging::line_sender(core, port, &label);

    if let (Some(c), Some(tx)) = (&cfg, &sender) {
        for line in &batch {
            let formatted = format_line_for_file(line, c, false);
            if !formatted.is_empty() {
                let _ = tx.send(formatted);
            }
        }
    }
    core.emit_to(&label, WindowEvent::RxLines(batch));
}

/// 发送 rx-update 事件（定向到该连接归属的窗口）。
fn emit_rx_update(
    core: &AppCore,
    window_label: &Arc<RwLock<String>>,
    port: &str,
    rx_bytes: &Arc<AtomicU64>,
) {
    let total = rx_bytes.load(std::sync::atomic::Ordering::SeqCst);
    if let Ok(wl) = window_label.read() {
        core.emit_to(
            &wl,
            WindowEvent::RxUpdate(crate::connection::RxUpdate {
                total,
                port: port.to_string(),
            }),
        );
    }
}

/// 把 LineAssembler 中不换行的残尾（如 shell 的 "> " 提示符）补打为一行。
/// 残尾没有换行符，正常切行永远等不到，需在设备输出间歇（读超时）时主动取出。
fn flush_pending_tail(
    assembler: &mut LineAssembler,
    pending_lines: &mut Vec<LogLine>,
    line_index: &AtomicU64,
    error_keywords: &[String],
    flush_lines: &mut impl FnMut(&mut Vec<LogLine>),
) {
    let Some(tail) = assembler.flush() else {
        return;
    };
    if tail.is_empty() {
        return;
    }
    let idx = line_index.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let line = LogLine::now(Dir::Rx, tail, error_keywords, idx);
    pending_lines.push(line);
    flush_lines(pending_lines);
}

/// 从设置取错误关键词(Rx 行含任一关键词即 is_error,前端标红)。剔除空白项。
/// reader 线程按 ERROR_KEYWORDS_REFRESH 周期重取,设置页改了关键词几秒内生效,不必重连。
fn load_error_keywords(core: &AppCore) -> Vec<String> {
    core.settings
        .lock()
        .ok()
        .map(|s| {
            s.error_keywords
                .iter()
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

const ERROR_KEYWORDS_REFRESH: std::time::Duration = std::time::Duration::from_secs(1);

/// 启动串口读取线程。
#[allow(clippy::too_many_arguments)]
pub fn spawn_reader(
    mut port: PortReader,
    running: Arc<AtomicBool>,
    rx_bytes: Arc<AtomicU64>,
    core: Arc<AppCore>,
    rx_history: Arc<RxHistory>,
    port_name: String,
    window_label: Arc<RwLock<String>>,
    line_index: Arc<AtomicU64>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let shared = matches!(port, PortReader::Shared(_));
        read_loop(
            |buf| port.read(buf),
            &running,
            &rx_bytes,
            &rx_history,
            &line_index,
            || load_error_keywords(&core),
            |lines| emit_lines(&core, &port_name, lines, &window_label),
            || emit_rx_update(&core, &window_label, &port_name, &rx_bytes),
            |error| {
                let retry = shared && error.kind() == std::io::ErrorKind::Other;
                let (message, source) = if retry {
                    (
                        format!("读取端口锁错误: {}", error),
                        crate::connection::SerialErrorSource::ReadLock,
                    )
                } else {
                    (
                        format!("串口读取错误: {}", error),
                        crate::connection::SerialErrorSource::Read,
                    )
                };
                if let Ok(wl) = window_label.read() {
                    core.emit_to(
                        &wl,
                        WindowEvent::Error(crate::connection::ErrorEvent {
                            message,
                            port: port_name.clone(),
                            source,
                        }),
                    );
                }
                retry
            },
        );
    })
}

#[allow(clippy::too_many_arguments)]
fn read_loop(
    mut read: impl FnMut(&mut [u8]) -> std::io::Result<usize>,
    running: &AtomicBool,
    rx_bytes: &AtomicU64,
    rx_history: &RxHistory,
    line_index: &AtomicU64,
    load_keywords: impl Fn() -> Vec<String>,
    mut emit_lines: impl FnMut(Vec<Arc<LogLine>>),
    emit_update: impl Fn(),
    retry_read_error: impl Fn(&std::io::Error) -> bool,
) {
    let mut flush_lines = |lines: &mut Vec<LogLine>| {
        if !lines.is_empty() {
            let committed = rx_history.push_many(Dir::Rx, std::mem::take(lines));
            emit_lines(committed);
        }
    };
    // 4KB 读缓冲:高波特率下减少 read 系统调用次数(1KB 在 921600 波特率下
    // ~90 次/秒,3M 波特率更高)。行切分与批量 flush 语义与 chunk 大小无关。
    let mut buf = [0u8; 4096];
    let mut assembler = LineAssembler::new();
    let mut last_emit = Instant::now();
    let mut pending_lines: Vec<LogLine> = Vec::with_capacity(16);
    // rx-update 节流:≥100ms 一个(高波特率下每次 read 都发会冲垮 IPC),
    // 压下的记 pending,读超时(空闲)/线程退出前补发,字节终值不丢。
    let mut rx_update =
        crate::connection::EventThrottle::new(std::time::Duration::from_millis(100));
    // 错误关键词快照:每行都锁一次 settings 太重,按周期重取(循环每 ≤20ms 转一圈)
    let mut error_keywords = load_keywords();
    let mut keywords_refreshed = Instant::now();

    while running.load(std::sync::atomic::Ordering::SeqCst) {
        if keywords_refreshed.elapsed() >= ERROR_KEYWORDS_REFRESH {
            error_keywords = load_keywords();
            keywords_refreshed = Instant::now();
        }
        match read(&mut buf) {
            Ok(n) if n > 0 => {
                rx_bytes.fetch_add(n as u64, std::sync::atomic::Ordering::SeqCst);
                let lines = assembler.feed(&buf[..n]);
                // 每行独立取时间戳:串口调试常需看各行到达的精确时序
                // (响应延迟、分帧间隔)。开销 ~0.5μs/行,远小于 IPC/切分成本,
                // 批量 emit 节流收益不受影响(仍攒 16 行/5ms 一批 emit)。
                for raw in lines {
                    let idx = line_index.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let line = LogLine::now(Dir::Rx, raw, &error_keywords, idx);
                    pending_lines.push(line);
                }

                // 批量 emit：攒够 16 行或超过 5ms
                if pending_lines.len() >= 16
                    || last_emit.elapsed() > std::time::Duration::from_millis(5)
                {
                    flush_lines(&mut pending_lines);
                    last_emit = Instant::now();
                }

                // rx-update 节流发送(定向到该连接归属的窗口)
                if rx_update.on_activity() {
                    emit_update();
                }
            }
            Ok(_) => {
                // 超时：有数据也可能在等下一批，先 flush 已有行
                flush_lines(&mut pending_lines);
                if rx_update.take_pending() {
                    emit_update();
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {
                // 超时（读超时到）：此刻通常意味着设备输出告一段落，
                // 把不换行的残尾（如 shell 的 "> " 提示符）也补打出来，
                // 避免残留行滞留到下一批、带上下一个时间戳。
                flush_lines(&mut pending_lines);
                flush_pending_tail(
                    &mut assembler,
                    &mut pending_lines,
                    line_index,
                    &error_keywords,
                    &mut flush_lines,
                );
                if rx_update.take_pending() {
                    emit_update();
                }
            }
            Err(e) if retry_read_error(&e) => continue,
            Err(_) => {
                running.store(false, std::sync::atomic::Ordering::SeqCst);
                break;
            }
        }
    }
    // 完整行和未换行的残尾都已提交后，等待者才能看到关闭状态。
    flush_lines(&mut pending_lines);
    flush_pending_tail(
        &mut assembler,
        &mut pending_lines,
        line_index,
        &error_keywords,
        &mut flush_lines,
    );
    rx_history.close();
    // 补发 pending 的 rx-update 终值(拔线/断开时计数器定格在准确值)
    if rx_update.take_pending() {
        emit_update();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn file_logging_isolates_rx_and_tx_across_windows() {
        use crate::services::{connection::WindowPort, logging, send::send};
        use crate::{AppCore, ChannelEventSink, CorePolicy, NoopHostBridge, StoragePaths};
        let dir = std::env::temp_dir().join(format!("neo-log-routes-{}", rand::random::<u64>()));
        std::fs::create_dir(&dir).unwrap();
        let (sink, _events) = ChannelEventSink::unbounded();
        let core = AppCore::new(
            StoragePaths::isolated(dir.clone()),
            CorePolicy::dev_isolated(),
            tokio::runtime::Handle::current(),
            sink,
            Arc::new(NoopHostBridge),
        );
        core.settings.lock().unwrap().ui.log_send = true;
        let mut receivers = Vec::new();
        let mut targets = Vec::new();
        for (port, label) in [("COM5", "win-a"), ("COM6", "win-b")] {
            let (mut h, rx) = crate::mcp::state::test_support::fake_connection(port);
            *h.window_label.write().unwrap() = label.into();
            let conn_id = format!("test-{port}");
            h.rx_history = Arc::new(RxHistory::with_conn_id(100, conn_id.clone()));
            receivers.push(rx);
            core.connections.lock().unwrap().insert(port.into(), h);
            targets.push(WindowPort {
                label: label.into(),
                port: port.into(),
                conn_id,
            });
        }
        // 打开串口会先启动读线程，登记连接和清理另一窗口的预开日志发生在之后。
        let prearmed = dir.join("prearmed.log");
        logging::start_for_window(
            &core,
            "win-b",
            "COM7",
            Some(prearmed.to_string_lossy().into_owned()),
        )
        .unwrap();
        let early = Arc::new(LogLine::now(Dir::Rx, b"early".to_vec(), &[], 1));
        emit_lines(
            &core,
            "COM7",
            vec![early],
            &Arc::new(RwLock::new("win-a".into())),
        );
        logging::on_port_attached(&core, "COM7", "win-a");
        let before_attach = std::fs::read_to_string(prearmed).unwrap();
        let traffic = |p: &WindowPort, stage: &str| {
            send(&core, format!("{}-{stage}-TX", p.port), "Crlf", false, p).unwrap();
            let conns = core.connections.lock().unwrap();
            let h = &conns[&p.port];
            let raw = format!("{}-{stage}-RX", p.port).into_bytes();
            let index = h.line_index.fetch_add(1, Ordering::SeqCst) + 1;
            let batch = h
                .rx_history
                .push_many(Dir::Rx, vec![LogLine::now(Dir::Rx, raw, &[], index)]);
            emit_lines(&core, &h.port, batch, &h.window_label);
        };
        let file_a = dir.join("port-a.log");
        let file_b = dir.join("port-b.log");
        logging::start_for_window(
            &core,
            "win-a",
            "COM5",
            Some(file_a.to_string_lossy().into_owned()),
        )
        .unwrap();
        for p in &targets {
            traffic(p, "first");
        }
        logging::start_for_window(
            &core,
            "win-b",
            "COM6",
            Some(file_b.to_string_lossy().into_owned()),
        )
        .unwrap();
        for p in &targets {
            traffic(p, "both");
        }
        logging::stop_for_window(&core, "win-b", "COM6").unwrap();
        for p in &targets {
            traffic(p, "last");
        }
        logging::stop_for_window(&core, "win-a", "COM5").unwrap();
        let a = std::fs::read_to_string(file_a).unwrap();
        let b = std::fs::read_to_string(file_b).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(!a.contains("COM6") && !b.contains("COM5"), "{a}\n{b}");
        for direction in ["RX", "TX"] {
            for stage in ["first", "both", "last"] {
                assert!(a.contains(&format!("COM5-{stage}-{direction}")));
            }
            assert!(b.contains(&format!("COM6-both-{direction}")));
        }
        assert_eq!(b.lines().count(), 2);
        assert!(before_attach.is_empty(), "{before_attach}");
    }

    #[test]
    fn read_error_flushes_unterminated_rdy_before_closing_history() {
        let history = RxHistory::with_conn_id(4, "reader.1".into());
        let running = AtomicBool::new(true);
        let count = AtomicU64::new(0);
        let line_index = AtomicU64::new(0);
        let mut input = Some(b"boot\nOK\nRDY".as_slice());
        let mut emitted = Vec::new();

        read_loop(
            |buf| {
                let chunk = input.take().ok_or(ErrorKind::BrokenPipe)?;
                buf[..chunk.len()].copy_from_slice(chunk);
                Ok(chunk.len())
            },
            &running,
            &count,
            &history,
            &line_index,
            || vec!["RDY".to_owned()],
            |batch| {
                assert!(
                    history.open_cursor().is_some(),
                    "reader closed before final flush"
                );
                let payload = serde_json::to_value(&batch).unwrap();
                let snapshot = history.since_snapshot(emitted.len() as u64);
                assert_eq!(
                    snapshot.rows.len(),
                    batch.len(),
                    "rx-lines emitted before commit"
                );
                for (event, (seq, _, stored)) in
                    payload.as_array().unwrap().iter().zip(snapshot.rows)
                {
                    assert_eq!(event["seq"], seq);
                    assert_eq!(event["conn_id"], "reader.1");
                    assert_eq!(*event, serde_json::to_value(stored.as_ref()).unwrap());
                }
                emitted.extend(batch.iter().map(|line| line.ascii.clone()));
            },
            || {},
            |error: &Error| {
                assert_eq!(error.kind(), ErrorKind::BrokenPipe);
                false
            },
        );

        assert!(!running.load(Ordering::SeqCst));
        assert_eq!(count.load(Ordering::SeqCst), 11);
        assert_eq!(emitted, ["boot", "OK", "RDY"]);
        let snap = history.since_snapshot(0);
        assert!(snap.closed);
        assert_eq!(snap.rows.len(), 3);
        let (seq, dir, tail) = &snap.rows[2];
        assert_eq!((*seq, *dir, tail.line_index), (3, Dir::Rx, 3));
        assert_eq!(tail.raw, b"RDY");
        assert!(tail.is_error);
    }
}
