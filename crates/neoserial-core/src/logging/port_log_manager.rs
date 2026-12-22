use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use crossbeam_channel::{Receiver, Sender, TryRecvError};
use serde::Serialize;

use crate::logging::file_logger::FileLogger;
use crate::util::time_fmt::now_local_compact;

/// 单个串口的文件日志状态（按端口隔离）。
/// path: active 时是正在写的文件；停止后是该端口上次路径（前端据此显示"继续记录"）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LoggingStatus {
    pub port: String,
    pub active: bool,
    pub path: Option<String>,
    /// 写盘失败的原因（仅失败事件带），前端展示后该端口 logger 已被摘掉
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct StartError {
    pub message: String,
    /// 若新文件打开失败前已停掉该端口原有的活跃 logger，这里返回停止态以便通知前端刷新按钮
    pub stopped_previous: Option<Box<(Option<String>, LoggingStatus)>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AttachOutcome {
    /// 目标端口原本就有活跃日志（本窗口预开、后台分离或 MCP 启动），已绑定给当前窗口
    Attached { status: LoggingStatus },
    /// 目标端口存在其他窗口的未连接预占日志，已停止并通知原窗口，防止跨窗误录
    EvictedOther {
        prev_window: String,
        prev_status: LoggingStatus,
    },
    /// 目标端口当前无活跃日志
    Idle,
}

/// 清理端口名使其适合嵌入默认日志文件名（例如 `COM5` -> `COM5`, `/dev/ttyUSB0` -> `ttyUSB0`）。
pub fn sanitize_port_for_filename(port: &str) -> String {
    let trimmed = port.trim();
    if trimmed.is_empty() {
        return "port".to_string();
    }
    let base = trimmed
        .split(['/', '\\'])
        .rfind(|seg| !seg.is_empty())
        .unwrap_or(trimmed);
    let safe: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed_safe = safe.trim_matches('_');
    if trimmed_safe.is_empty() {
        "port".to_string()
    } else {
        trimmed_safe.to_string()
    }
}

/// 生成带端口名和时间戳的默认日志文件路径。
pub fn default_log_path(base_dir: &Path, port: &str, timestamp: &str) -> PathBuf {
    let safe_port = sanitize_port_for_filename(port);
    base_dir.join(format!("neoserial_{}_{}.log", safe_port, timestamp))
}

/// 规范化路径键用于跨端口同文件冲突比较。
/// 相对路径先补全当前目录；对存在的最深祖先做 canonicalize 后再拼回余下分段；
/// Windows 下剥离 `\\?\` 前缀、统一斜杠并忽略大小写。
pub fn normalize_path_key(path: &Path) -> String {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };

    let mut existing = abs.as_path();
    let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
    let resolved = loop {
        if let Ok(canon) = std::fs::canonicalize(existing) {
            let mut full = canon;
            for seg in missing_tail.into_iter().rev() {
                full.push(seg);
            }
            break full;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing_tail.push(name.to_os_string());
                existing = parent;
            }
            _ => break abs,
        }
    };

    let mut normalized = PathBuf::new();
    for comp in resolved.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }

    let raw = normalized.to_string_lossy().to_string();
    #[cfg(windows)]
    {
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        stripped.replace('/', "\\").to_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw
    }
}

#[derive(Default)]
struct PortLogEntry {
    logger: Option<FileLogger>,
    last_log_path: Option<String>,
    owner_window: Option<String>,
    generation: u64,
}

impl PortLogEntry {
    fn status(&self, port: &str) -> LoggingStatus {
        let active_path = self.logger.as_ref().map(|l| l.current_path());
        LoggingStatus {
            port: port.to_string(),
            active: active_path.is_some(),
            path: active_path.or_else(|| self.last_log_path.clone()),
            error: None,
        }
    }
}

#[derive(Default)]
struct PortLogInner {
    entries: HashMap<String, PortLogEntry>,
    /// 正在锁外执行 `FileLogger::start` 的端口 -> (规范化路径键, generation)。
    in_flight: HashMap<String, (String, u64)>,
    // 路径占用持续到写盘线程真正退出。取走 logger 后，读线程还可能在发送尾行。
    open_files: HashMap<String, (String, Receiver<()>)>,
    next_gen: u64,
}

struct InFlightGuard<'a> {
    inner: &'a Mutex<PortLogInner>,
    port: String,
    generation: u64,
    armed: bool,
}

impl<'a> InFlightGuard<'a> {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut inner) = self.inner.lock() {
            if inner
                .in_flight
                .get(&self.port)
                .is_some_and(|(_, g)| *g == self.generation)
            {
                inner.in_flight.remove(&self.port);
            }
        }
    }
}

/// 按串口端口隔离的文件日志管理器。
/// 所有锁内操作仅为内存表读写，阻塞文件打开和 `FileLogger::stop` 一律在锁外执行，
/// 避免某个端口的慢盘操作阻塞其他端口读线程获取 `line_sender`。
#[derive(Default)]
pub struct PortLogManager {
    inner: Mutex<PortLogInner>,
}

impl PortLogManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// 热路径：仅在读/写线程调用，锁内做一次 HashMap 查找与 Sender clone。
    pub fn line_sender(&self, port: &str, source_window: Option<&str>) -> Option<Sender<String>> {
        let inner = self.inner.lock().ok()?;
        let entry = inner.entries.get(port)?;
        // 连接登记前可能已经收到数据，不能写进另一窗口预开的同端口文件。
        if let (Some(owner), Some(source)) = (entry.owner_window.as_deref(), source_window) {
            if owner != source {
                return None;
            }
        }
        entry.logger.as_ref().map(FileLogger::line_sender)
    }

    /// 当前正在记录日志的全部端口（按字典序稳定返回）。
    pub fn active_ports(&self) -> Vec<String> {
        let Ok(g) = self.inner.lock() else {
            return Vec::new();
        };
        let mut ports: Vec<String> = g
            .entries
            .iter()
            .filter(|(_, e)| e.logger.is_some())
            .map(|(p, _)| p.clone())
            .collect();
        ports.sort();
        ports
    }

    pub fn owner_window(&self, port: &str) -> Option<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.entries.get(port).and_then(|e| e.owner_window.clone()))
    }

    pub fn status_for_port(&self, port: &str) -> LoggingStatus {
        let Ok(g) = self.inner.lock() else {
            return LoggingStatus {
                port: port.to_string(),
                active: false,
                path: None,
                error: None,
            };
        };
        g.entries
            .get(port)
            .map(|e| e.status(port))
            .unwrap_or_else(|| LoggingStatus {
                port: port.to_string(),
                active: false,
                path: None,
                error: None,
            })
    }

    /// 按窗口归属过滤的端口日志状态：
    /// 只有当该端口归属本窗口（已连接、自动连接、或本窗口自行预占/曾持有）时才返回真实状态，
    /// 防止新开窗口下拉框默认选中他窗已连端口时误同步对方的日志路径。
    pub fn status_for_window(
        &self,
        port: &str,
        window_label: &str,
        is_connected_to_window: bool,
        is_auto_bound_to_window: bool,
    ) -> LoggingStatus {
        let idle = LoggingStatus {
            port: port.to_string(),
            active: false,
            path: None,
            error: None,
        };
        let Ok(g) = self.inner.lock() else {
            return idle;
        };
        let Some(entry) = g.entries.get(port) else {
            return idle;
        };
        let owned_by_self = entry.owner_window.as_deref() == Some(window_label);
        let active_and_unowned = entry.logger.is_some() && entry.owner_window.is_none();
        let visible = if is_connected_to_window || is_auto_bound_to_window {
            owned_by_self || active_and_unowned
        } else {
            owned_by_self
        };
        if visible {
            entry.status(port)
        } else {
            idle
        }
    }

    /// 校验 GUI 窗口是否允许操作该端口日志：若另一窗口已开启该端口的活跃日志则拒绝。
    pub fn check_window_can_control(&self, port: &str, caller_window: &str) -> Result<(), String> {
        let g = self.inner.lock().map_err(|e| e.to_string())?;
        if let Some(entry) = g.entries.get(port) {
            let busy = entry.logger.is_some() || g.in_flight.contains_key(port);
            if busy {
                if let Some(owner) = entry.owner_window.as_deref() {
                    if owner != caller_window {
                        return Err(format!("端口 {} 已在其他窗口开启日志记录", port));
                    }
                }
            }
        }
        Ok(())
    }

    /// 启动指定端口的文件日志。
    /// - `path = Some(p)`: 覆盖新建 `p` 并记为该端口 `last_log_path`
    /// - `path = None`: 若该端口有 `last_log_path` 则续写，否则在 `default_dir` 下生成带端口名的默认路径
    pub fn start(
        &self,
        port: &str,
        path: Option<String>,
        owner_window: Option<String>,
        default_dir: &Path,
        on_fail: impl FnOnce(u64, String) + Send + 'static,
    ) -> Result<LoggingStatus, StartError> {
        let port = port.trim();
        if port.is_empty() {
            return Err(StartError {
                message: "请先选择或连接串口".to_string(),
                stopped_previous: None,
            });
        }

        // 文件系统解析可能访问网络盘，不能占用收发线程取 sender 的锁。
        let (actual_path, append) = match path {
            Some(p) if p.trim().is_empty() => {
                return Err(StartError {
                    message: "日志文件路径不能为空".into(),
                    stopped_previous: None,
                })
            }
            Some(p) => (p.trim().to_owned(), false),
            None => match self.status_for_port(port).path {
                Some(p) => (p, true),
                None => (
                    default_log_path(default_dir, port, &now_local_compact())
                        .to_string_lossy()
                        .into_owned(),
                    false,
                ),
            },
        };
        let path_key = normalize_path_key(Path::new(&actual_path));
        let (generation, old_logger, prev_owner, prev_last_path) = {
            let mut inner = self.inner.lock().map_err(|e| StartError {
                message: e.to_string(),
                stopped_previous: None,
            })?;
            if inner.in_flight.contains_key(port) {
                return Err(StartError {
                    message: format!("端口 {} 正在启动日志，请稍候", port),
                    stopped_previous: None,
                });
            }
            // 两个窗口可能同时通过服务层检查，真正占用前再原子核对归属。
            if let Some(entry) = inner.entries.get(port) {
                if entry.logger.is_some()
                    && entry.owner_window.is_some()
                    && owner_window.is_some()
                    && entry.owner_window != owner_window
                {
                    return Err(StartError {
                        message: format!("端口 {} 已在其他窗口开启日志记录", port),
                        stopped_previous: None,
                    });
                }
            }
            inner
                .open_files
                .retain(|_, (_, done)| done.try_recv() != Err(TryRecvError::Disconnected));
            if let Some((other, _)) = inner.open_files.get(&path_key) {
                if other != port || !inner.entries.get(port).is_some_and(|e| e.logger.is_some()) {
                    return Err(StartError {
                        message: format!("该日志文件正被 {other} 占用，请选择其他路径"),
                        stopped_previous: None,
                    });
                }
            }
            if let Some(other) = inner.in_flight.iter().find_map(|(p, (k, _))| {
                if p != port && k == &path_key {
                    Some(p.clone())
                } else {
                    None
                }
            }) {
                return Err(StartError {
                    message: format!("该日志文件正被 {} 占用，请选择其他路径", other),
                    stopped_previous: None,
                });
            }

            inner.next_gen += 1;
            let generation = inner.next_gen;
            inner
                .in_flight
                .insert(port.to_string(), (path_key.clone(), generation));

            let entry = inner.entries.entry(port.to_string()).or_default();
            entry.generation = generation;
            let old_logger = entry.logger.take();
            let prev_owner = entry.owner_window.clone();
            let prev_last_path = entry.last_log_path.clone();

            // 打开文件期间的关窗和接管也能找到正确归属。
            entry.owner_window = owner_window;
            (generation, old_logger, prev_owner, prev_last_path)
        };

        let mut guard = InFlightGuard {
            inner: &self.inner,
            port: port.to_string(),
            generation,
            armed: true,
        };

        // 锁外停掉本端口旧 logger（确保同路径重开前旧句柄已 flush 并关闭）
        let had_old = old_logger.is_some();
        if let Some(old) = old_logger {
            old.stop();
        }

        let start_error = |message| StartError {
            message,
            stopped_previous: had_old.then(|| {
                Box::new((
                    prev_owner,
                    LoggingStatus {
                        port: port.to_string(),
                        active: false,
                        path: prev_last_path,
                        error: None,
                    },
                ))
            }),
        };
        {
            let inner = self.inner.lock().map_err(|e| StartError {
                message: e.to_string(),
                stopped_previous: None,
            })?;
            if inner.entries[port].generation != generation {
                return Err(start_error("日志启动已被取消".into()));
            }
            if inner
                .open_files
                .get(&path_key)
                .is_some_and(|(_, done)| done.try_recv() != Err(TryRecvError::Disconnected))
            {
                return Err(start_error("上一份日志仍在写入，请稍后重试".into()));
            }
        }
        let logger = FileLogger::start(PathBuf::from(&actual_path), append, on_fail)
            .map_err(|e| start_error(format!("启动日志失败: {e}")))?;

        let mut stale_logger: Option<FileLogger> = None;
        let result = {
            let mut inner = self.inner.lock().map_err(|e| StartError {
                message: e.to_string(),
                stopped_previous: None,
            })?;
            if inner
                .in_flight
                .get(port)
                .is_some_and(|(_, id)| *id == generation)
            {
                inner.in_flight.remove(port);
            }
            guard.disarm();
            inner
                .open_files
                .insert(path_key, (port.to_owned(), logger.completion()));

            let entry = inner.entries.entry(port.to_string()).or_default();
            if entry.generation != generation {
                // 打开文件期间本端口被 stop 或新 start 顶替，丢弃过期 logger
                stale_logger = Some(logger);
                Err(StartError {
                    message: "日志启动已被取消".to_string(),
                    stopped_previous: None,
                })
            } else {
                entry.last_log_path = Some(actual_path.clone());
                entry.logger = Some(logger);
                Ok(LoggingStatus {
                    port: port.to_string(),
                    active: true,
                    path: Some(actual_path),
                    error: None,
                })
            }
        };

        if let Some(stale) = stale_logger {
            stale.stop();
        }
        result
    }

    /// 停止指定端口的日志（锁外 flush 并等写盘线程退出），保留 `last_log_path` 供后续续写。
    /// 若该端口原本就在记录中，返回 `Some((owner_window, status))`；原本未记录则返回 `None`。
    pub fn stop(&self, port: &str) -> Option<(Option<String>, LoggingStatus)> {
        self.stop_matching(port, None)
    }

    /// 切换下拉项时仅撤销本窗口的预开，绝不停止刚接管的其他窗口。
    pub fn stop_matching(
        &self,
        port: &str,
        expected_owner: Option<&str>,
    ) -> Option<(Option<String>, LoggingStatus)> {
        let (old_logger, owner, last_path) = {
            let mut inner = self.inner.lock().ok()?;
            if let Some(label) = expected_owner {
                if inner.entries.get(port)?.owner_window.as_deref() != Some(label) {
                    return None;
                }
            }
            inner.next_gen += 1;
            let generation = inner.next_gen;
            let entry = inner.entries.get_mut(port)?;
            entry.generation = generation;
            let old = entry.logger.take();
            (old, entry.owner_window.clone(), entry.last_log_path.clone())
        };
        let logger = old_logger?;
        logger.stop();
        Some((
            owner,
            LoggingStatus {
                port: port.to_string(),
                active: false,
                path: last_path,
                error: None,
            },
        ))
    }

    /// 存盘线程写失败回调：按 `(port, failed_id)` 精准摘除，不误伤后来新开的 logger 或其他端口。
    pub fn handle_failure(
        &self,
        port: &str,
        failed_id: u64,
        path: String,
        msg: String,
    ) -> Option<(Option<String>, LoggingStatus)> {
        let mut inner = self.inner.lock().ok()?;
        let entry = inner.entries.get_mut(port)?;
        let still_active = entry.logger.as_ref().is_some_and(|l| l.id() == failed_id);
        if !still_active {
            return None;
        }
        // drop 而非 stop()：当前就在该存盘线程上执行
        let _ = entry.logger.take();
        Some((
            entry.owner_window.clone(),
            LoggingStatus {
                port: port.to_string(),
                active: false,
                path: Some(path),
                error: Some(msg),
            },
        ))
    }

    /// GUI 窗口连接或接管 `port` 时同步日志归属：
    /// - 若该端口日志由本窗口预开或处于无窗口态（后台分离/MCP），绑定给本窗口并回传活跃状态；
    /// - 若该端口存在另一窗口的未连接预占日志，停掉对方预占，避免跨窗误写入对方文件。
    pub fn attach_window(&self, port: &str, window_label: &str) -> AttachOutcome {
        let evicted = {
            let Ok(mut inner) = self.inner.lock() else {
                return AttachOutcome::Idle;
            };
            let inner = &mut *inner;
            let Some(entry) = inner.entries.get_mut(port) else {
                return AttachOutcome::Idle;
            };
            if entry.logger.is_none() && !inner.in_flight.contains_key(port) {
                return AttachOutcome::Idle;
            }
            match entry.owner_window.as_deref() {
                None => {
                    entry.owner_window = Some(window_label.to_string());
                    return AttachOutcome::Attached {
                        status: entry.status(port),
                    };
                }
                Some(owner) if owner == window_label => {
                    return AttachOutcome::Attached {
                        status: entry.status(port),
                    };
                }
                Some(other) => {
                    let prev_window = other.to_string();
                    let last_path = entry.last_log_path.clone();
                    let logger = entry.logger.take();
                    entry.owner_window = None;
                    inner.next_gen += 1;
                    entry.generation = inner.next_gen;
                    (prev_window, last_path, logger)
                }
            }
        };
        let (prev_window, last_path, logger) = evicted;
        if let Some(l) = logger {
            l.stop();
        }
        AttachOutcome::EvictedOther {
            prev_window,
            prev_status: LoggingStatus {
                port: port.to_string(),
                active: false,
                path: last_path,
                error: None,
            },
        }
    }

    /// 后台模式关窗或交还 agent 连接：保持日志继续录盘，仅解除窗口归属。
    pub fn detach_window(&self, port: &str, window_label: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(entry) = inner.entries.get_mut(port) {
                if entry.owner_window.as_deref() == Some(window_label) {
                    entry.owner_window = None;
                }
            }
        }
    }

    /// 窗口销毁时清理其名下所有未连接的预占日志，防止遗留打开的文件句柄。
    pub fn stop_unconnected_for_window(
        &self,
        window_label: &str,
        is_connected: impl Fn(&str) -> bool,
    ) -> Vec<(String, LoggingStatus)> {
        let mut to_stop: Vec<(String, FileLogger, LoggingStatus)> = Vec::new();
        if let Ok(mut inner) = self.inner.lock() {
            let candidate_ports: Vec<String> = inner
                .entries
                .iter()
                .filter(|(port, e)| {
                    e.owner_window.as_deref() == Some(window_label) && !is_connected(port)
                })
                .map(|(p, _)| p.clone())
                .collect();
            for port in candidate_ports {
                inner.next_gen += 1;
                let generation = inner.next_gen;
                if let Some(entry) = inner.entries.get_mut(&port) {
                    entry.generation = generation;
                    entry.owner_window = None;
                    if let Some(logger) = entry.logger.take() {
                        let status = LoggingStatus {
                            port: port.clone(),
                            active: false,
                            path: entry.last_log_path.clone(),
                            error: None,
                        };
                        to_stop.push((port, logger, status));
                    }
                }
            }
        }
        let mut stopped = Vec::with_capacity(to_stop.len());
        for (port, logger, status) in to_stop {
            logger.stop();
            stopped.push((port, status));
        }
        stopped
    }

    /// 应用退出时停止并 flush 全部活跃端口日志。
    pub fn stop_all(&self) -> Vec<(Option<String>, LoggingStatus)> {
        let mut to_stop: Vec<(Option<String>, FileLogger, LoggingStatus)> = Vec::new();
        if let Ok(mut inner) = self.inner.lock() {
            let ports: Vec<String> = inner.entries.keys().cloned().collect();
            for port in ports {
                inner.next_gen += 1;
                let generation = inner.next_gen;
                if let Some(entry) = inner.entries.get_mut(&port) {
                    entry.generation = generation;
                    if let Some(logger) = entry.logger.take() {
                        let status = LoggingStatus {
                            port: port.clone(),
                            active: false,
                            path: entry.last_log_path.clone(),
                            error: None,
                        };
                        to_stop.push((entry.owner_window.clone(), logger, status));
                    }
                }
            }
        }
        let mut stopped = Vec::with_capacity(to_stop.len());
        for (owner, logger, status) in to_stop {
            logger.stop();
            stopped.push((owner, status));
        }
        stopped
    }

    #[cfg(test)]
    pub fn active_logger_id(&self, port: &str) -> Option<u64> {
        self.inner.lock().ok().and_then(|g| {
            g.entries
                .get(port)
                .and_then(|e| e.logger.as_ref().map(|l| l.id()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "neoserial_port_log_{}_{}_{}",
                std::process::id(),
                tag,
                id
            ));
            fs::create_dir(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn sanitize_and_default_path_include_port() {
        assert_eq!(sanitize_port_for_filename("COM5"), "COM5");
        assert_eq!(sanitize_port_for_filename(" /dev/ttyUSB0 "), "ttyUSB0");
        assert_eq!(sanitize_port_for_filename(r"\\.\COM12"), "COM12");
        assert_eq!(sanitize_port_for_filename("   "), "port");

        let p = default_log_path(Path::new("/tmp/logs"), "COM5", "20261221_103000");
        assert_eq!(
            p,
            PathBuf::from("/tmp/logs").join("neoserial_COM5_20261221_103000.log")
        );
    }

    #[test]
    fn two_ports_write_concurrently_to_separate_files_without_mixing() {
        let dir = TempDir::new("concurrent");
        let mgr = PortLogManager::new();
        let file5 = dir.path.join("port5.log");
        let file6 = dir.path.join("port6.log");

        let s5 = mgr
            .start(
                "COM5",
                Some(file5.to_string_lossy().into()),
                Some("main".into()),
                &dir.path,
                |_, _| {},
            )
            .unwrap();
        let s6 = mgr
            .start(
                "COM6",
                Some(file6.to_string_lossy().into()),
                Some("win-1".into()),
                &dir.path,
                |_, _| {},
            )
            .unwrap();

        assert!(s5.active && s6.active);
        assert_eq!(s5.port, "COM5");
        assert_eq!(s6.port, "COM6");
        assert_eq!(
            mgr.active_ports(),
            vec!["COM5".to_string(), "COM6".to_string()]
        );

        mgr.line_sender("COM5", None)
            .unwrap()
            .send("COM5-LINE-1".into())
            .unwrap();
        mgr.line_sender("COM6", None)
            .unwrap()
            .send("COM6-LINE-1".into())
            .unwrap();
        mgr.line_sender("COM5", None)
            .unwrap()
            .send("COM5-LINE-2".into())
            .unwrap();

        // Stopping COM5 must flush COM5 while leaving COM6 active
        let (owner5, stopped5) = mgr.stop("COM5").unwrap();
        assert_eq!(owner5.as_deref(), Some("main"));
        assert!(!stopped5.active);
        assert_eq!(
            stopped5.path.as_deref(),
            Some(file5.to_string_lossy().as_ref())
        );
        assert!(mgr.line_sender("COM5", None).is_none());
        assert!(mgr.line_sender("COM6", None).is_some());

        mgr.line_sender("COM6", None)
            .unwrap()
            .send("COM6-LINE-2".into())
            .unwrap();
        mgr.stop("COM6").unwrap();

        assert_eq!(
            fs::read_to_string(&file5).unwrap(),
            "COM5-LINE-1\nCOM5-LINE-2\n"
        );
        assert_eq!(
            fs::read_to_string(&file6).unwrap(),
            "COM6-LINE-1\nCOM6-LINE-2\n"
        );
    }

    #[test]
    fn path_cannot_be_reopened_until_pending_lines_have_flushed() {
        let dir = TempDir::new("flush");
        let manager = PortLogManager::new();
        let path = dir.path.join("shared.log");
        let start = |port| {
            manager.start(
                port,
                Some(path.to_string_lossy().into()),
                None,
                &dir.path,
                |_, _| {},
            )
        };
        start("COM5").unwrap();
        let last_sender = manager.line_sender("COM5", None).unwrap();
        std::thread::scope(|scope| {
            let stop = scope.spawn(|| manager.stop("COM5"));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while manager.line_sender("COM5", None).is_some() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            let conflict = start("COM6");
            last_sender.send("tail".into()).unwrap();
            drop(last_sender);
            stop.join().unwrap().unwrap();
            assert!(
                conflict.is_err(),
                "COM6 opened the file while COM5 was draining"
            );
        });
        assert_eq!(fs::read_to_string(&path).unwrap(), "tail\n");
        start("COM6").unwrap();
        manager.stop_all();
    }

    #[test]
    fn rejects_same_path_conflict_across_ports_case_and_slash_insensitive() {
        let dir = TempDir::new("conflict");
        let mgr = PortLogManager::new();
        let file = dir.path.join("shared.log");

        mgr.start(
            "COM5",
            Some(file.to_string_lossy().into()),
            Some("main".into()),
            &dir.path,
            |_, _| {},
        )
        .unwrap();

        let alt = if cfg!(windows) {
            file.to_string_lossy().replace('\\', "/").to_uppercase()
        } else {
            file.to_string_lossy().into_owned()
        };
        let err = mgr
            .start(
                "COM6",
                Some(alt),
                Some("win-1".into()),
                &dir.path,
                |_, _| {},
            )
            .unwrap_err();
        assert!(
            err.message.contains("COM5"),
            "unexpected error: {}",
            err.message
        );
        assert!(
            mgr.line_sender("COM5", None).is_some(),
            "COM5 must stay active after COM6 conflict"
        );
        assert!(mgr.line_sender("COM6", None).is_none());

        mgr.stop_all();
    }

    #[test]
    fn resume_appends_to_last_log_path_per_port_and_default_path_contains_port() {
        let dir = TempDir::new("resume");
        let mgr = PortLogManager::new();

        // First start without path uses default path containing port name
        let first = mgr
            .start("COM5", None, Some("main".into()), &dir.path, |_, _| {})
            .unwrap();
        let path5 = first.path.clone().unwrap();
        assert!(path5.contains("neoserial_COM5_"), "path={path5}");
        mgr.line_sender("COM5", None)
            .unwrap()
            .send("part-1".into())
            .unwrap();
        mgr.stop("COM5").unwrap();

        // Second start without path appends to the same file
        let resumed = mgr
            .start("COM5", None, Some("main".into()), &dir.path, |_, _| {})
            .unwrap();
        assert_eq!(resumed.path.as_deref(), Some(path5.as_str()));
        mgr.line_sender("COM5", None)
            .unwrap()
            .send("part-2".into())
            .unwrap();
        mgr.stop("COM5").unwrap();

        assert_eq!(fs::read_to_string(&path5).unwrap(), "part-1\npart-2\n");
    }

    #[test]
    fn window_visibility_and_attach_evict_semantics() {
        let dir = TempDir::new("ownership");
        let mgr = PortLogManager::new();
        let file = dir.path.join("port5.log");

        // main pre-arms COM5
        mgr.start(
            "COM5",
            Some(file.to_string_lossy().into()),
            Some("main".into()),
            &dir.path,
            |_, _| {},
        )
        .unwrap();

        // main sees COM5 active; win-1 (unconnected, just happens to have COM5 in dropdown) sees idle
        assert!(mgr.status_for_window("COM5", "main", false, false).active);
        let win1_view = mgr.status_for_window("COM5", "win-1", false, false);
        assert!(!win1_view.active);
        assert!(win1_view.path.is_none());
        assert!(mgr.check_window_can_control("COM5", "win-1").is_err());

        // If win-1 actually connects COM5 while main only pre-armed it, main's pre-arm is evicted
        match mgr.attach_window("COM5", "win-1") {
            AttachOutcome::EvictedOther {
                prev_window,
                prev_status,
            } => {
                assert_eq!(prev_window, "main");
                assert!(!prev_status.active);
            }
            other => panic!("expected EvictedOther, got {:?}", other),
        }
        assert!(mgr.line_sender("COM5", None).is_none());

        // Background detach & reattach preserves active logger
        mgr.start(
            "COM5",
            Some(file.to_string_lossy().into()),
            Some("win-1".into()),
            &dir.path,
            |_, _| {},
        )
        .unwrap();
        mgr.detach_window("COM5", "win-1");
        assert!(mgr.owner_window("COM5").is_none());
        assert!(mgr.line_sender("COM5", None).is_some());

        match mgr.attach_window("COM5", "win-2") {
            AttachOutcome::Attached { status } => {
                assert!(status.active);
                assert_eq!(
                    status.path.as_deref(),
                    Some(file.to_string_lossy().as_ref())
                );
            }
            other => panic!("expected Attached, got {:?}", other),
        }
        assert_eq!(mgr.owner_window("COM5").as_deref(), Some("win-2"));

        mgr.stop_all();
    }

    #[test]
    fn stop_unconnected_for_window_cleans_only_unconnected_prearmed_ports() {
        let dir = TempDir::new("cleanup");
        let mgr = PortLogManager::new();
        let f5 = dir.path.join("port5.log");
        let f6 = dir.path.join("port6.log");

        mgr.start(
            "COM5",
            Some(f5.to_string_lossy().into()),
            Some("main".into()),
            &dir.path,
            |_, _| {},
        )
        .unwrap();
        mgr.start(
            "COM6",
            Some(f6.to_string_lossy().into()),
            Some("main".into()),
            &dir.path,
            |_, _| {},
        )
        .unwrap();

        // Suppose COM5 is connected, COM6 is unconnected pre-arm
        let stopped = mgr.stop_unconnected_for_window("main", |port| port == "COM5");
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].0, "COM6");
        assert!(mgr.line_sender("COM5", None).is_some());
        assert!(mgr.line_sender("COM6", None).is_none());

        mgr.stop_all();
    }

    #[test]
    fn failure_callback_clears_only_matching_port_and_ignores_stale_id() {
        let dir = TempDir::new("failure");
        let mgr = PortLogManager::new();
        let f5 = dir.path.join("port5.log");
        let f6 = dir.path.join("port6.log");

        mgr.start(
            "COM5",
            Some(f5.to_string_lossy().into()),
            Some("main".into()),
            &dir.path,
            |_, _| {},
        )
        .unwrap();
        mgr.start(
            "COM6",
            Some(f6.to_string_lossy().into()),
            Some("win-1".into()),
            &dir.path,
            |_, _| {},
        )
        .unwrap();

        // Wrong logger id must be ignored
        assert!(mgr
            .handle_failure("COM5", 0, f5.to_string_lossy().into(), "disk full".into())
            .is_none());
        assert!(mgr.line_sender("COM5", None).is_some());

        // Real logger id clears only COM5, keeps COM6 alive
        let id5 = mgr.active_logger_id("COM5").unwrap();
        let (owner, status) = mgr
            .handle_failure("COM5", id5, f5.to_string_lossy().into(), "disk full".into())
            .unwrap();
        assert_eq!(owner.as_deref(), Some("main"));
        assert!(!status.active);
        assert_eq!(status.error.as_deref(), Some("disk full"));
        assert!(mgr.line_sender("COM5", None).is_none());
        assert!(mgr.line_sender("COM6", None).is_some());

        mgr.stop_all();
    }
}
