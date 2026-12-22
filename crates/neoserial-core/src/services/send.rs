//! 串口数据发送、Tx 乐观回显与文件分块发送服务。

use std::sync::{Arc, RwLock};

use crate::buffer::log_line::{Dir, LogLine};
use crate::buffer::rx_history::RxHistory;
use crate::connection::WriteCommand;
use crate::events::WindowEvent;
use crate::services::connection::WindowPort;
use crate::state::AppCore;
use crate::util::codec::{ascii_to_bytes, hex_to_bytes, punct_to_halfwidth, LineEnding};
use crate::util::log_format::{format_line_for_file, DisplayConfig};

pub fn send(
    core: &AppCore,
    text: String,
    ending: &str,
    is_hex: bool,
    target: &WindowPort,
) -> Result<usize, String> {
    let (write_tx, rx_history, window_label, line_index) = {
        let conns = core.connections.lock().map_err(|e| e.to_string())?;
        let handle = conns.get(&target.port).ok_or("未连接串口")?;
        target.check(handle)?;
        (
            handle.write_tx.clone(),
            handle.rx_history.clone(),
            handle.window_label.clone(),
            handle.line_index.clone(),
        )
    };

    let mut data = if is_hex {
        hex_to_bytes(&text)?
    } else {
        let halfwidth = core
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

    let line_ending = match ending {
        "Cr" => LineEnding::Cr,
        "Lf" => LineEnding::Lf,
        "Crlf" => LineEnding::Crlf,
        _ => LineEnding::None,
    };
    line_ending.append_bytes(&mut data);

    let len = data.len();
    emit_tx_line(
        core,
        &target.port,
        &rx_history,
        &window_label,
        &line_index,
        data.clone(),
    );

    write_tx
        .send(WriteCommand::SendSilent(data))
        .map_err(|e| format!("发送队列写入失败: {}", e))?;

    Ok(len)
}

/// 提交发送行并回显、写文件日志。命令、脚本序列、MCP 与写完的文件块共用此路径。
pub fn emit_tx_line(
    core: &AppCore,
    port: &str,
    rx_history: &Arc<RxHistory>,
    window_label: &Arc<RwLock<String>>,
    line_index: &Arc<std::sync::atomic::AtomicU64>,
    data: Vec<u8>,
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
    let log_send = cfg.map(|c| c.log_send).unwrap_or(true);
    if log_send {
        let idx = line_index.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let line = LogLine::now(Dir::Tx, data, &[], idx);
        let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
        let sender = super::logging::line_sender(core, port, &wl);
        record_tx_line(rx_history, line, cfg.zip(sender), |committed| {
            core.emit_to(&wl, WindowEvent::TxLine(committed));
        });
    }
}

fn record_tx_line(
    history: &RxHistory,
    line: LogLine,
    file_log: Option<(DisplayConfig, crossbeam_channel::Sender<String>)>,
    emit: impl FnOnce(Arc<LogLine>),
) {
    let committed = history.push(Dir::Tx, line);
    if let Some((cfg, tx)) = file_log {
        let formatted = format_line_for_file(&committed, &cfg, false);
        if !formatted.is_empty() {
            let _ = tx.send(formatted);
        }
    }
    emit(committed);
}

pub async fn send_file(
    core: Arc<AppCore>,
    path: String,
    port: WindowPort,
) -> Result<usize, String> {
    tokio::task::spawn_blocking(move || send_file_impl(&core, path, port))
        .await
        .map_err(|e| format!("文件发送任务执行异常: {}", e))?
}

fn send_file_impl(core: &AppCore, path: String, target: WindowPort) -> Result<usize, String> {
    let (write_tx, running, window_label) = {
        let conns = core.connections.lock().map_err(|e| e.to_string())?;
        let handle = conns.get(&target.port).ok_or("未连接串口")?;
        target.check(handle)?;
        (
            handle.write_tx.clone(),
            handle.running.clone(),
            handle.window_label.clone(),
        )
    };

    let emit_progress = |sent: usize, total: usize| {
        let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
        core.emit_to(
            &wl,
            WindowEvent::FileSendProgress(FileSendProgress { sent, total }),
        );
    };
    crate::connection::file_send::send_file_tracked(&write_tx, &running, &path, emit_progress)
}

#[derive(Clone, Debug, serde::Serialize)]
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
            assert!(Arc::ptr_eq(&snapshot.rows[0].2, &event));
            let payload = serde_json::to_value(event.as_ref()).unwrap();
            assert_eq!(payload["seq"], 2);
            assert_eq!(payload["conn_id"], "sender.1");
            assert_eq!(payload["line_index"], 8);
            emitted = true;
        });
        assert!(emitted);
        assert_eq!(receiver.try_recv().unwrap(), "#8 [Tx] | AT");
    }
}
