//! 全局串口文件存盘与日志片段导出服务。

use std::sync::Arc;

use serde::Serialize;

use crate::events::GlobalEvent;
use crate::logging::file_logger::FileLogger;
use crate::state::AppCore;
use crate::util::time_fmt::now_local_compact;

const MAX_LOG_SNIPPET_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct LoggingStatus {
    pub active: bool,
    pub path: Option<String>,
    pub error: Option<String>,
}

pub fn logging_status(core: &AppCore) -> LoggingStatus {
    let active_path = core
        .file_logger
        .lock()
        .ok()
        .and_then(|fl| fl.as_ref().map(|l| l.current_path()));
    let last = core.last_log_path.lock().ok().and_then(|g| g.clone());
    LoggingStatus {
        active: active_path.is_some(),
        path: active_path.or(last),
        error: None,
    }
}

fn emit_logging_changed(core: &AppCore, status: LoggingStatus) {
    core.emit_global(GlobalEvent::LoggingChanged(status));
}

pub async fn start_logging(core: Arc<AppCore>, path: Option<String>) -> Result<String, String> {
    tokio::task::spawn_blocking(move || start_logging_impl(&core, path))
        .await
        .map_err(|e| format!("启动日志任务执行异常: {}", e))?
}

pub fn start_logging_impl(core: &Arc<AppCore>, path: Option<String>) -> Result<String, String> {
    let (actual_path, append) = match path {
        Some(p) => (p, false),
        None => {
            let last = core.last_log_path.lock().ok().and_then(|g| g.clone());
            match last {
                Some(p) => (p, true),
                None => {
                    let filename = format!("neoserial_{}.log", now_local_compact());
                    let p = core
                        .paths
                        .default_logs_dir()
                        .join(filename)
                        .to_string_lossy()
                        .to_string();
                    (p, false)
                }
            }
        }
    };

    if let Ok(mut fl) = core.file_logger.lock() {
        if let Some(old) = fl.take() {
            if let Ok(mut s) = core.line_sender.lock() {
                *s = None;
            }
            old.stop();
        }
    }

    let core_for_fail = Arc::clone(core);
    let fail_path = actual_path.clone();
    let logger = FileLogger::start(
        std::path::PathBuf::from(&actual_path),
        append,
        move |id, msg| on_logger_failed(&core_for_fail, id, fail_path, msg),
    )
    .map_err(|e| format!("启动日志失败: {}", e))?;

    {
        let mut last = core.last_log_path.lock().map_err(|e| e.to_string())?;
        *last = Some(actual_path.clone());
    }

    let sender = logger.line_sender();
    {
        let mut file_logger = core.file_logger.lock().map_err(|e| e.to_string())?;
        *file_logger = Some(logger);
    }
    {
        let mut sender_slot = core.line_sender.lock().map_err(|e| e.to_string())?;
        *sender_slot = Some(sender);
    }

    emit_logging_changed(
        core,
        LoggingStatus {
            active: true,
            path: Some(actual_path.clone()),
            error: None,
        },
    );
    Ok(actual_path)
}

fn on_logger_failed(core: &AppCore, failed_id: u64, path: String, msg: String) {
    let still_active = core
        .file_logger
        .lock()
        .ok()
        .map(|fl| fl.as_ref().is_some_and(|l| l.id() == failed_id))
        .unwrap_or(false);
    if still_active {
        if let Ok(mut s) = core.line_sender.lock() {
            *s = None;
        }
        if let Ok(mut fl) = core.file_logger.lock() {
            let _ = fl.take();
        }
    }
    emit_logging_changed(
        core,
        LoggingStatus {
            active: false,
            path: Some(path),
            error: Some(msg),
        },
    );
}

pub async fn stop_logging(core: Arc<AppCore>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || stop_logging_impl(&core))
        .await
        .map_err(|e| format!("停止日志任务执行异常: {}", e))?
}

pub fn stop_logging_impl(core: &AppCore) -> Result<(), String> {
    if let Ok(mut sender_slot) = core.line_sender.lock() {
        *sender_slot = None;
    }
    let logger = {
        let mut file_logger = core.file_logger.lock().map_err(|e| e.to_string())?;
        file_logger.take()
    };
    let Some(logger) = logger else {
        return Ok(());
    };
    logger.stop();
    emit_logging_changed(core, logging_status(core));
    Ok(())
}

pub fn get_logging_status(core: &AppCore) -> LoggingStatus {
    logging_status(core)
}

pub async fn export_log_snippet(path: String, text: String) -> Result<(), String> {
    if text.len() > MAX_LOG_SNIPPET_BYTES {
        return Err(format!(
            "日志片段超过 32 MiB UTF-8 文本大小限制（{} 字节）",
            text.len()
        ));
    }

    tokio::task::spawn_blocking(move || {
        std::fs::write(&path, text.as_bytes())
            .map_err(|error| format!("导出日志片段失败（{}）: {}", path, error))
    })
    .await
    .map_err(|error| format!("导出日志片段任务执行异常: {}", error))?
}

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
