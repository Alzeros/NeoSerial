use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::sync::RwLock;

use crossbeam_channel::Receiver;

use crate::buffer::rx_history::RxHistory;
use crate::connection::port_wrapper::PortWriter;
use crate::connection::WriteCommand;
use crate::events::WindowEvent;
use crate::services::send::emit_tx_line;
use crate::state::AppCore;

/// 启动串口写入线程。从 channel 接收命令并写入端口。
#[allow(clippy::too_many_arguments)]
pub fn spawn_writer(
    mut port: PortWriter,
    write_rx: Receiver<WriteCommand>,
    running: Arc<AtomicBool>,
    tx_bytes: Arc<AtomicU64>,
    core: Arc<AppCore>,
    rx_history: Arc<RxHistory>,
    port_name: String,
    window_label: Arc<RwLock<String>>,
    line_index: Arc<AtomicU64>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut tx_update =
            crate::connection::EventThrottle::new(std::time::Duration::from_millis(100));
        while running.load(std::sync::atomic::Ordering::SeqCst) {
            match write_rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(cmd) => {
                    let (data, emit_line, tracker) = match cmd {
                        WriteCommand::FileChunk(data, tracker) => (data, true, Some(tracker)),
                        WriteCommand::SendSilent(data) => (data, false, None),
                        WriteCommand::Close => break,
                    };
                    if tracker.as_ref().is_some_and(|t| t.failed()) {
                        continue;
                    }
                    if tracker.as_ref().is_some_and(|t| t.cancelled()) {
                        continue;
                    }
                    let data_len = data.len();
                    let (written, write_err) = write_all(&mut port, &data, &running);
                    if let Some(t) = &tracker {
                        t.record(
                            written,
                            write_err.as_ref().map(|e| e.to_string()).as_deref(),
                        );
                    }
                    if written > 0 {
                        let _ =
                            tx_bytes.fetch_add(written as u64, std::sync::atomic::Ordering::SeqCst);
                        if tx_update.on_activity() {
                            let total = tx_bytes.load(std::sync::atomic::Ordering::SeqCst);
                            let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
                            core.emit_to(
                                &wl,
                                WindowEvent::TxUpdate(crate::connection::TxUpdate {
                                    total,
                                    port: port_name.clone(),
                                }),
                            );
                        }
                    }
                    match write_err {
                        None => {
                            if emit_line {
                                emit_tx_line(
                                    &core,
                                    &port_name,
                                    &rx_history,
                                    &window_label,
                                    &line_index,
                                    data,
                                );
                            }
                        }
                        Some(e) => {
                            let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
                            core.emit_to(
                                &wl,
                                WindowEvent::Error(crate::connection::ErrorEvent {
                                    message: format!(
                                        "发送失败: {} (已写出 {}/{} 字节)",
                                        e, written, data_len
                                    ),
                                    port: port_name.clone(),
                                    source: crate::connection::SerialErrorSource::Write,
                                }),
                            );
                        }
                    }
                }
                Err(_) => {
                    if tx_update.take_pending() {
                        let total = tx_bytes.load(std::sync::atomic::Ordering::SeqCst);
                        let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
                        core.emit_to(
                            &wl,
                            WindowEvent::TxUpdate(crate::connection::TxUpdate {
                                total,
                                port: port_name.clone(),
                            }),
                        );
                    }
                }
            }
        }
        if tx_update.take_pending() {
            let total = tx_bytes.load(std::sync::atomic::Ordering::SeqCst);
            let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
            core.emit_to(
                &wl,
                WindowEvent::TxUpdate(crate::connection::TxUpdate {
                    total,
                    port: port_name.clone(),
                }),
            );
        }
    })
}

/// 写超时且一个字节都没出去,累计多久才算设备真卡住。
/// USB 转串口驱动的发送缓冲可达数 MB,排空期间接收新写入的粒度可能是秒级
/// (COM44 实测:连发几个 1.5MB 文件后,1KB 块出现过 >0.7s 一字节不收、随后又恢复的停顿),
/// 单次超时(线速 ×2 + 500ms)就放弃会让大文件半途而废。零进展持续超过此值才报错。
const WRITE_STALL_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// 把 data 全部写进端口。单次 write 可能短写——overlapped 超时取消前只出去了一部分,
/// 或 serialport 的 write 只接受了一部分——循环补写余下,直到写完或出错。
/// 超时且零进展的写会重试(见 [`WRITE_STALL_LIMIT`]),连接已在断开(running=false)则不再重试。
/// 返回 (已写出字节数, 首个错误)。
fn write_all(
    port: &mut PortWriter,
    data: &[u8],
    running: &AtomicBool,
) -> (usize, Option<std::io::Error>) {
    write_all_with(
        |d| port.write_data(d),
        data,
        running,
        WRITE_STALL_LIMIT,
        std::time::Instant::now,
    )
}

/// [`write_all`] 的可测试内核:注入端口和单调时钟，测试无需依赖线程调度与真实 sleep。
fn write_all_with(
    mut write: impl FnMut(&[u8]) -> std::io::Result<usize>,
    data: &[u8],
    running: &AtomicBool,
    stall_limit: std::time::Duration,
    mut now: impl FnMut() -> std::time::Instant,
) -> (usize, Option<std::io::Error>) {
    let mut written = 0usize;
    // 第一次零进展超时的起点(取该次 write 发起时刻,这次等掉的时间也算进停顿)
    let mut stall_start: Option<std::time::Instant> = None;
    while written < data.len() {
        let attempt = now();
        match write(&data[written..]) {
            Ok(0) => {
                return (
                    written,
                    Some(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "端口未接受任何字节",
                    )),
                );
            }
            Ok(n) => {
                written += n;
                stall_start = None;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                let since = *stall_start.get_or_insert(attempt);
                if now().duration_since(since) >= stall_limit
                    || !running.load(std::sync::atomic::Ordering::SeqCst)
                {
                    return (written, Some(e));
                }
            }
            Err(e) => return (written, Some(e)),
        }
    }
    (written, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::io::{Error, ErrorKind};
    use std::time::{Duration, Instant};

    fn timed_out() -> Error {
        Error::new(ErrorKind::TimedOut, "write 超时")
    }

    #[test]
    fn test_transient_timeouts_are_retried_until_the_write_goes_through() {
        let running = AtomicBool::new(true);
        let mut calls = 0;
        let (written, err) = write_all_with(
            |d| {
                calls += 1;
                if calls <= 2 {
                    Err(timed_out())
                } else {
                    Ok(d.len())
                }
            },
            &[0u8; 1024],
            &running,
            Duration::from_secs(3),
            Instant::now,
        );
        assert_eq!((written, err.is_none()), (1024, true));
        assert_eq!(calls, 3, "两次超时后第三次写成功");
    }

    #[test]
    fn test_stall_limit_includes_the_first_attempt() {
        let running = AtomicBool::new(true);
        let start = Instant::now();
        let clock = Cell::new(start);
        let mut calls = 0;
        let (written, err) = write_all_with(
            |_| {
                calls += 1;
                clock.set(clock.get() + Duration::from_millis(25));
                Err(timed_out())
            },
            &[0u8; 1024],
            &running,
            Duration::from_millis(100),
            || clock.get(),
        );
        assert_eq!(written, 0);
        assert_eq!(err.map(|e| e.kind()), Some(ErrorKind::TimedOut));
        assert_eq!(
            calls, 4,
            "累计停顿达到上限时放弃，包含第一次 write 的等待时间"
        );
        assert_eq!(
            clock.get().duration_since(start),
            Duration::from_millis(100)
        );
    }

    #[test]
    fn test_progress_resets_the_stall_clock() {
        // 每次超时前先短写 1 字节:有进展就不算卡住,哪怕总耗时远超 limit
        let running = AtomicBool::new(true);
        let start = Instant::now();
        let clock = Cell::new(start);
        let mut calls = 0;
        let (written, err) = write_all_with(
            |_| {
                calls += 1;
                clock.set(clock.get() + Duration::from_millis(15));
                if calls % 2 == 1 {
                    Ok(1)
                } else {
                    Err(timed_out())
                }
            },
            &[0u8; 8],
            &running,
            Duration::from_millis(40),
            || clock.get(),
        );
        assert_eq!((written, err.is_none()), (8, true));
        assert_eq!(calls, 15);
        assert_eq!(
            clock.get().duration_since(start),
            Duration::from_millis(225)
        );
    }

    #[test]
    fn test_timeout_while_disconnecting_does_not_retry() {
        let running = AtomicBool::new(false);
        let mut calls = 0;
        let (written, err) = write_all_with(
            |_| {
                calls += 1;
                Err(timed_out())
            },
            &[0u8; 1024],
            &running,
            Duration::from_secs(3),
            Instant::now,
        );
        assert_eq!((written, calls), (0, 1));
        assert_eq!(err.map(|e| e.kind()), Some(ErrorKind::TimedOut));
    }

    #[test]
    fn test_short_writes_are_completed_and_other_errors_abort() {
        let running = AtomicBool::new(true);
        let mut calls = 0;
        let (written, err) = write_all_with(
            |d| {
                calls += 1;
                Ok(d.len().min(300))
            },
            &[0u8; 1000],
            &running,
            Duration::from_secs(3),
            Instant::now,
        );
        assert_eq!((written, err.is_none(), calls), (1000, true, 4));

        let (written, err) = write_all_with(
            |_| Err(Error::new(ErrorKind::BrokenPipe, "设备已拔出")),
            &[0u8; 10],
            &running,
            Duration::from_secs(3),
            Instant::now,
        );
        assert_eq!(written, 0);
        assert_eq!(err.map(|e| e.kind()), Some(ErrorKind::BrokenPipe));
    }
}
