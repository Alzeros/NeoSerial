use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::RwLock;
use std::time::Instant;

use tauri::{Emitter, Manager};
use crate::buffer::log_line::{Dir, LogLine};
use crate::buffer::rx_history::RxHistory;
use crate::connection::line_assembler::LineAssembler;
use crate::connection::port_wrapper::PortReader;
use crate::state::AppState;
use crate::util::log_format::{DisplayConfig, format_line_for_file};

/// 把积攒的行 flush 出去：emit rx-lines 批量事件给前端 + 送文件日志（若正在记录）。
/// rx-lines 定向到该连接归属的窗口(emit_to 读 window_label RwLock),多窗口下不串流。
/// RwLock 让 GUI 接管 MCP 连接时改 window_label,reader 自动用新值。
///
/// 批量 emit(旧版逐行 rx-line):每行一次 IPC 序列化/跨线程派发,高吞吐下
/// 前端被事件洪泛。批量化后行内容/顺序/时间戳语义不变,前端一次循环入 store。
fn emit_lines(app_handle: &tauri::AppHandle, batch: &[&LogLine], window_label: &Arc<RwLock<String>>) {
    // 一次性从 state 取出文件日志 sender、显示配置（全局共享,不从 connection 取）
    let (cfg, sender) = match app_handle.try_state::<AppState>() {
        Some(state) => {
            let cfg = state.settings.lock().ok().map(|s| DisplayConfig {
                show_timestamp: s.ui.show_timestamp,
                log_send: s.ui.log_send,
                dir_label: if s.ui.log_dir_label == "full" {
                    crate::util::log_format::DirLabel::Full
                } else {
                    crate::util::log_format::DirLabel::Short
                },
            });
            let sender = state
                .line_sender
                .lock()
                .ok()
                .and_then(|ls| ls.as_ref().cloned());
            (cfg, sender)
        }
        None => (None, None),
    };
    // 读当前 window_label(GUI 接管时改 RwLock,下次 flush 自动用新值)
    let label = window_label.read().map(|s| s.clone()).unwrap_or_default();

    let _ = app_handle.emit_to(&label, "rx-lines", batch);
    if let (Some(c), Some(tx)) = (&cfg, &sender) {
        for line in batch {
            let formatted = format_line_for_file(line, c, false);
            if !formatted.is_empty() {
                let _ = tx.send(formatted);
            }
        }
    }
}

/// 发送 rx-update 事件(定向到该连接归属的窗口)。total 现读现发,
/// 节流补发时也是最新累计值,终值不丢。
fn emit_rx_update(app_handle: &tauri::AppHandle, window_label: &Arc<RwLock<String>>, port: &str, rx_bytes: &Arc<AtomicU64>) {
    let total = rx_bytes.load(std::sync::atomic::Ordering::SeqCst);
    if let Ok(wl) = window_label.read() {
        let _ = app_handle.emit_to(&*wl, "rx-update", crate::connection::RxUpdate { total, port: port.to_string() });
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
fn load_error_keywords(app_handle: &tauri::AppHandle) -> Vec<String> {
    app_handle
        .try_state::<AppState>()
        .and_then(|st| {
            st.settings.lock().ok().map(|s| {
                s.error_keywords
                    .iter()
                    .map(|k| k.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .collect()
            })
        })
        .unwrap_or_default()
}

const ERROR_KEYWORDS_REFRESH: std::time::Duration = std::time::Duration::from_secs(1);

/// 启动串口读取线程。
pub fn spawn_reader(
    mut port: PortReader,
    running: Arc<AtomicBool>,
    rx_bytes: Arc<AtomicU64>,
    app_handle: tauri::AppHandle,
    rx_history: Arc<RxHistory>,
    port_name: String,
    window_label: Arc<RwLock<String>>,
    line_index: Arc<AtomicU64>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let shared = matches!(port, PortReader::Shared(_));
        read_loop(
            |buf| port.read(buf),
            &running, &rx_bytes, &rx_history, &line_index,
            || load_error_keywords(&app_handle),
            |lines| emit_lines(&app_handle, lines, &window_label),
            || emit_rx_update(&app_handle, &window_label, &port_name, &rx_bytes),
            |error| {
                // 共享端口锁错误可重试；其余错误结束读取。
                let retry = shared && error.kind() == std::io::ErrorKind::Other;
                let (message, source) = if retry {
                    (format!("读取端口锁错误: {}", error), crate::connection::SerialErrorSource::ReadLock)
                } else {
                    (format!("串口读取错误: {}", error), crate::connection::SerialErrorSource::Read)
                };
                if let Ok(wl) = window_label.read() {
                    let _ = app_handle.emit_to(&*wl, "error", crate::connection::ErrorEvent {
                        message, port: port_name.clone(), source,
                    });
                }
                retry
            },
        );
    })
}

fn read_loop(
    mut read: impl FnMut(&mut [u8]) -> std::io::Result<usize>,
    running: &AtomicBool,
    rx_bytes: &AtomicU64,
    rx_history: &RxHistory,
    line_index: &AtomicU64,
    load_keywords: impl Fn() -> Vec<String>,
    mut emit_lines: impl FnMut(&[&LogLine]),
    emit_update: impl Fn(),
    retry_read_error: impl Fn(&std::io::Error) -> bool,
) {
    let mut flush_lines = |lines: &mut Vec<LogLine>| {
        if !lines.is_empty() {
            let committed = rx_history.push_many(Dir::Rx, std::mem::take(lines));
            let batch: Vec<&LogLine> = committed.iter().map(Arc::as_ref).collect();
            emit_lines(&batch);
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
    let mut rx_update = crate::connection::EventThrottle::new(std::time::Duration::from_millis(100));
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
                if pending_lines.len() >= 16 || last_emit.elapsed() > std::time::Duration::from_millis(5) {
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
                flush_pending_tail(&mut assembler, &mut pending_lines, line_index, &error_keywords, &mut flush_lines);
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
        &mut assembler, &mut pending_lines, line_index, &error_keywords, &mut flush_lines,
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
            &running, &count, &history, &line_index,
            || vec!["RDY".to_owned()],
            |batch| {
                assert!(history.open_cursor().is_some(), "reader closed before final flush");
                let payload = serde_json::to_value(batch).unwrap();
                let snapshot = history.since_snapshot(emitted.len() as u64);
                assert_eq!(snapshot.rows.len(), batch.len(), "rx-lines emitted before commit");
                for (event, (seq, _, stored)) in payload.as_array().unwrap().iter().zip(snapshot.rows) {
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
