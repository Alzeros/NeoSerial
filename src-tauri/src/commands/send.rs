use std::sync::{Arc, RwLock};

use tauri::{State, Emitter, Manager};

use crate::state::AppState;
use crate::buffer::rx_history::RxHistory;
use crate::commands::connection::resolve_port;
use crate::connection::WriteCommand;
use crate::buffer::log_line::{Dir, LogLine};
use crate::util::codec::{LineEnding, hex_to_bytes, ascii_to_bytes, punct_to_halfwidth};
use crate::util::log_format::{DisplayConfig, format_line_for_file};

#[tauri::command]
pub fn send(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    text: String,
    ending: String,
    is_hex: bool,
    port: Option<String>,
) -> Result<usize, String> {
    // 块内取 handle 字段(clone Arc),出块即释放 connections 锁。
    // 避免 emit_tx_line / write_tx.send 持锁期间阻塞其他操作(disconnect/get_status 等)。
    let (resolved, write_tx, rx_history, window_label, line_index) = {
        let conns = state.connections.lock().map_err(|e| e.to_string())?;
        let resolved = resolve_port(&conns, port)?;
        let handle = conns.get(&resolved).ok_or("未连接串口")?;
        (resolved, handle.write_tx.clone(), handle.rx_history.clone(), handle.window_label.clone(), handle.line_index.clone())
    };

    // 解析数据。文本模式下按设置把中文标点转半角(见 punct_to_halfwidth):
    // 这是"输入法纠错",只作用于人手输入的路径,MCP 的 send 不走这里,照旧字面透传。
    let mut data = if is_hex {
        hex_to_bytes(&text)?
    } else {
        let halfwidth = state
            .settings
            .lock()
            .map(|s| s.ui.send_halfwidth_punct)
            .unwrap_or(true);
        if halfwidth {
            ascii_to_bytes(&punct_to_halfwidth(&text))
        } else {
            ascii_to_bytes(&text)
        }
    };

    // 追加行尾
    let line_ending = match ending.as_str() {
        "Cr" => LineEnding::Cr,
        "Lf" => LineEnding::Lf,
        "Crlf" => LineEnding::Crlf,
        _ => LineEnding::None,
    };
    line_ending.append_bytes(&mut data);

    let len = data.len();

    // 乐观回显：入队前先 emit tx-line + 写文件日志。
    // 串口写入受驱动延迟影响（USB 延迟定时器，实测每条 20-60ms 甚至更久），
    // 若等写入完成再回显，界面会显得卡顿。这里发起即回显，写线程静默写。
    emit_tx_line(&app_handle, &resolved, &rx_history, &window_label, &line_index, data.clone());

    // 通过 channel 发送给写线程（SendSilent：写线程只写不 emit，避免重复回显）
    write_tx.send(WriteCommand::SendSilent(data))
        .map_err(|e| format!("发送队列写入失败: {}", e))?;

    Ok(len)
}

/// 提交发送行并回显、写文件日志。命令、脚本序列和写完的文件块共用此路径。
/// - log_send=false 时不回显也不记录（"记录发送"开关）
/// - tx-line 定向到该连接归属的窗口(emit_to 读 window_label RwLock),多窗口下不串流
/// - 文件日志按 port 隔离，只写入该端口自己的存盘通道
pub fn emit_tx_line(
    app_handle: &tauri::AppHandle,
    port: &str,
    rx_history: &Arc<RxHistory>,
    window_label: &Arc<RwLock<String>>,
    line_index: &Arc<std::sync::atomic::AtomicU64>,
    data: Vec<u8>,
) {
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
            let sender = state.port_loggers.line_sender(port);
            (cfg, sender)
        }
        None => (None, None),
    };
    let log_send = cfg.map(|c| c.log_send).unwrap_or(true);
    if log_send {
        let idx = line_index.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let line = LogLine::now(Dir::Tx, data, &[], idx);
        record_tx_line(rx_history, line, cfg.zip(sender), |committed| {
            let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
            let _ = app_handle.emit_to(&wl, "tx-line", committed);
        });
    }
}

fn record_tx_line(
    history: &RxHistory,
    line: LogLine,
    file_log: Option<(DisplayConfig, crossbeam_channel::Sender<String>)>,
    emit: impl FnOnce(&LogLine),
) {
    let committed = history.push(Dir::Tx, line);
    emit(committed.as_ref());
    if let Some((cfg, tx)) = file_log {
        let formatted = format_line_for_file(&committed, &cfg, false);
        if !formatted.is_empty() {
            let _ = tx.send(formatted);
        }
    }
}

#[tauri::command]
pub async fn send_file(
    app_handle: tauri::AppHandle,
    path: String,
    port: Option<String>,
) -> Result<usize, String> {
    // 文件读取 + 分块入队是阻塞 IO,放主线程会冻结 UI;丢阻塞线程池执行。
    // 返回值/进度事件语义与同步版一致。
    let handle = app_handle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = handle.try_state::<AppState>().ok_or("无法访问应用状态")?;
        send_file_impl(&state, &handle, path, port)
    })
    .await
    .map_err(|e| format!("文件发送任务执行异常: {}", e))?
}

/// send_file 的同步实现(在阻塞线程池执行)。切块入队与"写完才返回"见
/// connection::file_send;这里只负责把进度定向发给连接归属的窗口。
fn send_file_impl(
    state: &AppState,
    app_handle: &tauri::AppHandle,
    path: String,
    port: Option<String>,
) -> Result<usize, String> {
    let (write_tx, running, window_label) = {
        let conns = state.connections.lock().map_err(|e| e.to_string())?;
        let resolved = resolve_port(&conns, port)?;
        let handle = conns.get(&resolved).ok_or("未连接串口")?;
        (handle.write_tx.clone(), handle.running.clone(), handle.window_label.clone())
    };
    // 锁已在块内释放,文件读 + 入队 + 等写完都不持 connections 锁

    // 每次 emit 重新读 window_label:发送中窗口接管/交还连接,进度跟着去新窗口。
    let emit_progress = |sent: usize, total: usize| {
        let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
        let _ = app_handle.emit_to(&wl, "file-send-progress", FileSendProgress { sent, total });
    };
    crate::connection::file_send::send_file_tracked(&write_tx, &running, &path, emit_progress)
}

/// sent 是写线程已实际写进驱动的字节数(不是入队数),total 为文件大小。
#[derive(Clone, serde::Serialize)]
pub struct FileSendProgress {
    pub sent: usize,
    pub total: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tx_event_borrows_the_committed_line_and_preserves_file_output() {
        let history = RxHistory::with_conn_id(4, "sender.1".into());
        history.push(Dir::Rx, LogLine::now(Dir::Rx, b"ready".to_vec(), &[], 1));
        let line = LogLine::now(Dir::Tx, b"AT\r\n".to_vec(), &[], 8);
        let (sender, receiver) = crossbeam_channel::unbounded();
        let cfg = DisplayConfig {
            show_timestamp: false,
            log_send: true,
            dir_label: crate::util::log_format::DirLabel::Short,
        };
        let mut emitted = false;
        record_tx_line(&history, line, Some((cfg, sender)), |event| {
            let snapshot = history.since_snapshot(1);
            assert_eq!(snapshot.rows.len(), 1, "tx-line emitted before commit");
            assert!(std::ptr::eq(snapshot.rows[0].2.as_ref(), event));
            let payload = serde_json::to_value(event).unwrap();
            assert_eq!(payload["seq"], 2);
            assert_eq!(payload["conn_id"], "sender.1");
            assert_eq!(payload["line_index"], 8);
            emitted = true;
        });
        assert!(emitted);
        assert_eq!(receiver.try_recv().unwrap(), "#8 [Tx] | AT");
    }
}
