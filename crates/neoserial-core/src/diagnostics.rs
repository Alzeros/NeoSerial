//! 纯 Rust 原生诊断与脱敏导出模块（替代原版 WebView2/rrweb/CDP 诊断体系）。
//!
//! 三层结构（对应计划第 4.6 节与第 8.3 节）：
//! 1. 结构化事件采集（进程内有界事件环 `512` 条 + 有界通道驱动的轮转 JSONL 文件）；
//! 2. `std::panic::set_hook` 链式捕获（保留已有 hook，落盘脱敏 `panic-*.json` 与堆栈）；
//! 3. 脱敏诊断包导出（`neoserial.gpui-diagnostics.v1`）：仅包含环境、脱敏配置摘要、
//!    窗口/连接/MCP 运行态、事件环与崩溃记录；绝不包含串口收发正文、API Key、
//!    Authorization 头、凭据与完整用户路径。

use std::collections::{BTreeSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender, TrySendError};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::connection::is_detached_label;
use crate::state::AppCore;

const FILE_LIMIT: u64 = 2 * 1024 * 1024;
const FILE_COUNT: usize = 8;
const RING_CAPACITY: usize = 512;
const WRITER_QUEUE_CAPACITY: usize = 256;
const MAX_PANIC_FILES: usize = 20;
const MAX_BACKTRACE_BYTES: usize = 32 * 1024;

pub const DIAGNOSTICS_SCHEMA: &str = "neoserial.gpui-diagnostics.v1";

/// 脱敏器：剥离敏感路径前缀、Windows 用户目录、认证凭据、API Key 与 URL 密码。
#[derive(Clone, Debug)]
pub struct Sanitizer {
    /// `(normalized_prefix, placeholder)`，按长度降序优先替换最具体的路径。
    path_replacements: Vec<(String, &'static str)>,
}

impl Sanitizer {
    pub fn from_env_and_paths(config_dir: &Path, local_dir: &Path) -> Self {
        let mut entries: Vec<(String, &'static str)> = Vec::new();
        let mut push_path = |p: &Path, tag: &'static str| {
            let lossy = p.to_string_lossy();
            let s = strip_verbatim(&lossy);
            let trimmed = s.trim().trim_end_matches(['\\', '/']);
            if trimmed.len() >= 3 {
                entries.push((trimmed.to_string(), tag));
            }
        };
        push_path(config_dir, "<CONFIG_DIR>");
        push_path(local_dir, "<LOCAL_DIR>");
        for (var, tag) in [
            ("APPDATA", "<APPDATA>"),
            ("LOCALAPPDATA", "<LOCALAPPDATA>"),
            ("USERPROFILE", "<USER_HOME>"),
            ("HOME", "<USER_HOME>"),
        ] {
            if let Ok(val) = std::env::var(var) {
                let p = PathBuf::from(val);
                push_path(&p, tag);
            }
        }
        Self::from_custom_paths(entries)
    }

    pub fn from_custom_paths(mut entries: Vec<(String, &'static str)>) -> Self {
        // 最长前缀优先，避免 <USER_HOME> 抢先覆盖更具体的 <APPDATA> / <LOCAL_DIR>。
        entries.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        Self {
            path_replacements: entries,
        }
    }

    /// 对任意自由文本执行脱敏。
    pub fn sanitize_text(&self, input: &str) -> String {
        let mut out = input.to_string();
        for (prefix, tag) in &self.path_replacements {
            out = replace_path_prefix_case_insensitive(&out, prefix, tag);
        }
        out = win_user_profile_re()
            .replace_all(&out, "<USER_HOME>")
            .into_owned();
        out = unix_user_home_re()
            .replace_all(&out, "<USER_HOME>")
            .into_owned();
        out = url_creds_re()
            .replace_all(&out, "${1}[REDACTED]@")
            .into_owned();
        out = auth_header_re()
            .replace_all(&out, "${1}[REDACTED]")
            .into_owned();
        out = bearer_re()
            .replace_all(&out, "Bearer [REDACTED]")
            .into_owned();
        out = secret_kv_re()
            .replace_all(&out, "${1}${2}[REDACTED]")
            .into_owned();
        out
    }

    /// 递归脱敏 JSON 值：敏感字段名直接置 `[REDACTED]`，其余字符串经过 `sanitize_text`。
    pub fn sanitize_value(&self, value: &Value) -> Value {
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
            Value::String(s) => Value::String(self.sanitize_text(s)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.sanitize_value(v)).collect())
            }
            Value::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                for (k, v) in map {
                    if is_sensitive_key(k) {
                        out.insert(k.clone(), Value::String("[REDACTED]".into()));
                    } else {
                        out.insert(k.clone(), self.sanitize_value(v));
                    }
                }
                Value::Object(out)
            }
        }
    }
}

fn strip_verbatim(raw: &str) -> &str {
    raw.strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\\.\"))
        .unwrap_or(raw)
}

fn replace_path_prefix_case_insensitive(text: &str, prefix: &str, tag: &str) -> String {
    if prefix.is_empty() {
        return text.to_string();
    }
    let variants = [prefix.replace('/', "\\"), prefix.replace('\\', "/")];
    let mut current = text.to_string();
    for needle in variants {
        if needle.is_empty() {
            continue;
        }
        let escaped = regex::escape(&needle);
        if let Ok(re) = Regex::new(&format!("(?i){escaped}")) {
            current = re.replace_all(&current, tag).into_owned();
        }
    }
    current
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "api_key"
            | "apikey"
            | "x-api-key"
            | "authorization"
            | "token"
            | "access_token"
            | "secret"
            | "password"
            | "passwd"
            | "credential"
            | "credentials"
            | "serial_data"
            | "raw_bytes"
            | "rx_payload"
            | "tx_payload"
            | "payload"
    )
}

fn win_user_profile_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)[a-z]:[\\/]Users[\\/][^\\/\s"'<>|]+"#).unwrap())
}

fn unix_user_home_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"/(?:Users|home)/[^/\s"'<>|]+"#).unwrap())
}

fn url_creds_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)([a-z][a-z0-9+.-]*://)([^/@\s:]+:[^/@\s]+)@").unwrap())
}

fn auth_header_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(authorization\s*[:=]\s*)(?:bearer|basic|token)?\s*\S+").unwrap())
}

fn bearer_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._\-~+/=]{6,}").unwrap())
}

fn secret_kv_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)\b(api[_-]?key|x-api-key|access[_-]?token|token|secret|password|passwd)(\s*[:=]\s*["']?)[^\s"',;}{)\]]+"#,
        )
        .unwrap()
    })
}

/// 轮转 JSONL 磁盘存储（防部分写入尾行、防写入超大单条记录）。
#[derive(Clone, Debug)]
pub struct DiagnosticStore {
    dir: PathBuf,
    limit: u64,
}

impl DiagnosticStore {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            limit: FILE_LIMIT,
        }
    }

    pub fn with_limit(dir: PathBuf, limit: u64) -> Self {
        Self { dir, limit }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, index: usize) -> PathBuf {
        self.dir.join(if index == 0 {
            "native.jsonl".to_string()
        } else {
            format!("native.{index}.jsonl")
        })
    }

    pub fn append(&self, records: &[Value]) -> io::Result<()> {
        let lines = records
            .iter()
            .map(serde_json::to_vec)
            .collect::<Result<Vec<_>, _>>()?;
        if lines.iter().any(|line| line.len() as u64 + 1 > self.limit) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "诊断记录超出单文件上限",
            ));
        }
        fs::create_dir_all(&self.dir)?;
        for line in lines {
            let size = match fs::metadata(self.path(0)) {
                Ok(meta) => meta.len(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
                Err(e) => return Err(e),
            };
            let partial_tail = if size > 0 {
                let mut file = fs::File::open(self.path(0))?;
                file.seek(SeekFrom::End(-1))?;
                let mut last = [0u8; 1];
                file.read_exact(&mut last)?;
                last[0] != b'\n'
            } else {
                false
            };
            let rotate = size + u64::from(partial_tail) + line.len() as u64 + 1 > self.limit;
            if rotate {
                for idx in (1..FILE_COUNT).rev() {
                    let dst = self.path(idx);
                    match fs::remove_file(&dst) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    }
                    match fs::rename(self.path(idx - 1), &dst) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.path(0))?;
            if partial_tail && !rotate {
                file.write_all(b"\n")?;
            }
            file.write_all(&line)?;
            file.write_all(b"\n")?;
        }
        Ok(())
    }

    pub fn snapshot(&self) -> io::Result<Vec<Value>> {
        let mut records = Vec::new();
        for idx in (0..FILE_COUNT).rev() {
            let path = self.path(idx);
            match fs::metadata(&path) {
                Ok(meta) if meta.len() > self.limit => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "诊断日志超出大小上限",
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
            let bytes = fs::read(path)?;
            for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
                match serde_json::from_slice::<Value>(line) {
                    Ok(rec) => records.push(rec),
                    Err(_) => records.push(json!({
                        "kind": "storage.incomplete_record",
                        "level": "warn",
                    })),
                }
            }
        }
        Ok(records)
    }
}

/// 拒绝导出到诊断存储目录内部，避免边读边写破坏或覆盖轮转文件。
pub fn reject_storage_destination(dest: &Path, storage_dir: &Path) -> Result<(), String> {
    if dest.as_os_str().is_empty() {
        return Err("请选择导出文件路径".into());
    }
    let resolved = dest.canonicalize().or_else(|_| {
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let canon_parent = parent
            .canonicalize()
            .map_err(|e| format!("无法解析导出目录: {e}"))?;
        Ok::<PathBuf, String>(canon_parent.join(dest.file_name().unwrap_or_default()))
    })?;
    if let Ok(canon_storage) = storage_dir.canonicalize() {
        if resolved.starts_with(&canon_storage) {
            return Err("不能导出到正在保留诊断记录的目录".into());
        }
    }
    Ok(())
}

/// 宿主注入的环境信息快照（GPU、DPI、Windows 版本等）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HostEnvironmentInfo {
    pub channel: String,
    pub windows_version: String,
    pub dpi_awareness: String,
    pub displays: Vec<DisplayDiagInfo>,
    pub gpu_adapters: Vec<GpuAdapterDiagInfo>,
    pub single_instance_id: String,
    pub tray_active: bool,
    pub background_tasks: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DisplayDiagInfo {
    pub index: usize,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GpuAdapterDiagInfo {
    pub name: String,
    pub software: bool,
    pub dedicated_video_mb: u64,
}

/// 进程级原生诊断中心。
pub struct DiagnosticsHub {
    store: DiagnosticStore,
    panics_dir: PathBuf,
    sanitizer: Sanitizer,
    started_at: Instant,
    seq: AtomicU64,
    dropped: AtomicU64,
    ring: Mutex<VecDeque<Value>>,
    writer_tx: Mutex<Option<Sender<Value>>>,
    writer_thread: Mutex<Option<JoinHandle<()>>>,
}

impl DiagnosticsHub {
    pub fn start(config_dir: &Path, local_dir: &Path) -> Arc<Self> {
        let diag_dir = local_dir.join("diagnostics");
        let panics_dir = diag_dir.join("panics");
        let store = DiagnosticStore::new(diag_dir);
        let sanitizer = Sanitizer::from_env_and_paths(config_dir, local_dir);
        let (tx, rx): (Sender<Value>, Receiver<Value>) =
            crossbeam_channel::bounded(WRITER_QUEUE_CAPACITY);

        let writer_store = store.clone();
        let handle = std::thread::Builder::new()
            .name("neoserial-diag".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut batch = vec![first];
                    while batch.len() < 32 {
                        match rx.try_recv() {
                            Ok(next) => batch.push(next),
                            Err(_) => break,
                        }
                    }
                    let _ = writer_store.append(&batch);
                }
            })
            .ok();

        Arc::new(Self {
            store,
            panics_dir,
            sanitizer,
            started_at: Instant::now(),
            seq: AtomicU64::new(1),
            dropped: AtomicU64::new(0),
            ring: Mutex::new(VecDeque::with_capacity(RING_CAPACITY)),
            writer_tx: Mutex::new(Some(tx)),
            writer_thread: Mutex::new(handle),
        })
    }

    pub fn diagnostics_dir(&self) -> &Path {
        self.store.dir()
    }

    pub fn panics_dir(&self) -> &Path {
        &self.panics_dir
    }

    pub fn sanitizer(&self) -> &Sanitizer {
        &self.sanitizer
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn uptime_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    /// 写入一条脱敏诊断事件（永不阻塞调用线程；写盘队列满时累加丢弃计数）。
    pub fn record(&self, level: &str, target: &str, kind: &str, data: Value) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let entry = json!({
            "seq": seq,
            "ts": chrono::Local::now().to_rfc3339(),
            "level": level,
            "target": target,
            "kind": kind,
            "data": self.sanitizer.sanitize_value(&data),
        });
        if let Ok(mut ring) = self.ring.lock() {
            if ring.len() >= RING_CAPACITY {
                ring.pop_front();
            }
            ring.push_back(entry.clone());
        }
        if let Ok(guard) = self.writer_tx.lock() {
            if let Some(tx) = guard.as_ref() {
                if let Err(TrySendError::Full(_)) = tx.try_send(entry) {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    /// 获取进程内最近事件环副本。
    pub fn recent_events(&self, max_count: usize) -> Vec<Value> {
        self.ring
            .lock()
            .map(|r| {
                let skip = r.len().saturating_sub(max_count);
                r.iter().skip(skip).cloned().collect()
            })
            .unwrap_or_default()
    }

    /// 记录一次脱敏后的 panic JSON 文件（并保留最近 `MAX_PANIC_FILES` 份）。
    pub fn write_panic_record(
        &self,
        thread_name: &str,
        location: &str,
        message: &str,
        backtrace: &str,
    ) -> io::Result<PathBuf> {
        fs::create_dir_all(&self.panics_dir)?;
        let sanitized_bt = {
            let mut text = self.sanitizer.sanitize_text(backtrace);
            if text.len() > MAX_BACKTRACE_BYTES {
                let mut cut = MAX_BACKTRACE_BYTES;
                while !text.is_char_boundary(cut) {
                    cut -= 1;
                }
                text.truncate(cut);
                text.push_str("\n...[truncated]");
            }
            text
        };
        let payload = json!({
            "kind": "panic",
            "ts": chrono::Local::now().to_rfc3339(),
            "app_version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "pid": std::process::id(),
            "uptime_ms": self.uptime_ms(),
            "thread": self.sanitizer.sanitize_text(thread_name),
            "location": self.sanitizer.sanitize_text(location),
            "message": self.sanitizer.sanitize_text(message),
            "backtrace": sanitized_bt,
            "recent_events": self.recent_events(32),
        });
        let filename = format!(
            "panic-{}-{}.json",
            crate::util::time_fmt::now_local_compact(),
            std::process::id()
        );
        let path = self.panics_dir.join(filename);
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        fs::write(&path, text)?;
        let _ = self.store.append(&[json!({
            "seq": self.seq.fetch_add(1, Ordering::Relaxed),
            "ts": chrono::Local::now().to_rfc3339(),
            "level": "error",
            "target": "panic",
            "kind": "process.panic",
            "data": {
                "thread": self.sanitizer.sanitize_text(thread_name),
                "location": self.sanitizer.sanitize_text(location),
                "message": self.sanitizer.sanitize_text(message),
            }
        })]);
        prune_old_files(&self.panics_dir, MAX_PANIC_FILES);
        Ok(path)
    }

    /// 统计历史 panic/crash 记录条数。
    pub fn panic_record_count(&self) -> usize {
        read_crash_and_panic_records(&self.panics_dir, &self.sanitizer).len()
    }

    /// 优雅关闭后台落盘线程（在进程退出清理阶段调用，确保尾条诊断事件落盘）。
    pub fn shutdown(&self) {
        if let Ok(mut tx) = self.writer_tx.lock() {
            *tx = None;
        }
        if let Ok(mut handle) = self.writer_thread.lock() {
            if let Some(t) = handle.take() {
                let _ = t.join();
            }
        }
    }

    /// 生成完整脱敏诊断包 JSON（不含串口正文、密钥与完整用户路径）。
    pub fn build_bundle(
        &self,
        core: &AppCore,
        env_info: &HostEnvironmentInfo,
        live_windows: &[String],
        event_wakeups: u64,
        events_processed: u64,
    ) -> Result<Value, String> {
        let settings_summary = build_sanitized_settings_summary(core);
        let connections_summary = build_sanitized_connections_summary(core);
        let mcp_summary = build_sanitized_mcp_summary(core);
        let file_logging_active = core
            .file_logger
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false);

        let mut events = self.store.snapshot().unwrap_or_default();
        let mut seen_seq: BTreeSet<u64> = events
            .iter()
            .filter_map(|v| v.get("seq").and_then(Value::as_u64))
            .collect();
        for ev in self.recent_events(RING_CAPACITY) {
            let seq = ev.get("seq").and_then(Value::as_u64);
            if seq.is_none_or(|s| seen_seq.insert(s)) {
                events.push(ev);
            }
        }

        let panics = read_crash_and_panic_records(&self.panics_dir, &self.sanitizer);
        let env_sanitized = self
            .sanitizer
            .sanitize_value(&serde_json::to_value(env_info).unwrap_or_default());

        Ok(json!({
            "schema": DIAGNOSTICS_SCHEMA,
            "exported_at": chrono::Local::now().to_rfc3339(),
            "app_version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "pid": std::process::id(),
            "uptime_ms": self.uptime_ms(),
            "dir_mode": core.paths.mode,
            "policy": {
                "mcp_enabled": core.policy.mcp_enabled,
                "mcp_ephemeral_port": core.policy.mcp_ephemeral_port,
                "updates_enabled": core.policy.updates_enabled,
                "auto_connect_enabled": core.policy.auto_connect_enabled,
            },
            "environment": env_sanitized,
            "settings_summary": settings_summary,
            "runtime_state": {
                "live_windows": live_windows,
                "connections": connections_summary,
                "mcp": mcp_summary,
                "file_logging_active": file_logging_active,
                "event_wakeups": event_wakeups,
                "events_processed": events_processed,
                "dropped_diagnostic_records": self.dropped_count(),
            },
            "privacy_guarantee": {
                "serial_traffic_excluded": true,
                "credentials_and_tokens_excluded": true,
                "user_paths_redacted": true,
            },
            "events": events,
            "panics": panics,
        }))
    }

    /// 导出脱敏诊断包到指定路径（拒绝写入诊断存储目录内部，原子替换落盘）。
    pub fn export_bundle(
        &self,
        dest: &Path,
        core: &AppCore,
        env_info: &HostEnvironmentInfo,
        live_windows: &[String],
        event_wakeups: u64,
        events_processed: u64,
    ) -> Result<(), String> {
        reject_storage_destination(dest, self.store.dir())?;
        let bundle = self.build_bundle(
            core,
            env_info,
            live_windows,
            event_wakeups,
            events_processed,
        )?;
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| format!("创建导出目录失败: {e}"))?;
        }
        let tmp = dest.with_extension("json.tmp");
        let file = fs::File::create(&tmp).map_err(|e| format!("创建诊断文件失败: {e}"))?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, &bundle)
            .map_err(|e| format!("序列化诊断报告失败: {e}"))?;
        writer
            .flush()
            .map_err(|e| format!("写入诊断报告失败: {e}"))?;
        drop(writer);
        if dest.exists() {
            let _ = fs::remove_file(dest);
        }
        fs::rename(&tmp, dest).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("保存诊断文件失败: {e}")
        })?;
        self.record("info", "diagnostics", "diagnostics.exported", json!({}));
        Ok(())
    }
}

/// 生成默认诊断包建议文件名。
pub fn default_diagnostics_filename() -> String {
    format!(
        "neoserial-gpui-diagnostics-{}.json",
        crate::util::time_fmt::now_local_compact()
    )
}

/// 安装进程级链式 `panic::set_hook`（严格保留原有 hook）。
pub fn install_panic_hook(hub: Arc<DiagnosticsHub>) {
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".into()
        };
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let _ = hub.write_panic_record(&thread_name, &location, &message, &bt);
        prev(info);
    }));
}

fn build_sanitized_settings_summary(core: &AppCore) -> Value {
    let kb_cred = crate::services::command_index::kb_credential_status(core);
    let Ok(s) = core.settings.lock() else {
        return json!({ "error": "settings_lock_poisoned" });
    };
    json!({
        "config_version": s.version,
        "serial_defaults": {
            "baud_rate": s.serial_defaults.baud_rate,
            "data_bits": s.serial_defaults.data_bits,
            "parity": s.serial_defaults.parity,
            "stop_bits": s.serial_defaults.stop_bits,
            "flow_control": s.serial_defaults.flow_control,
        },
        "ui": {
            "display_mode": s.ui.display_mode,
            "line_ending": s.ui.line_ending,
            "text_encoding": s.ui.text_encoding,
            "ring_buffer_capacity": s.ui.ring_buffer_capacity,
            "log_buffer_max_bytes": s.ui.log_buffer_max_bytes,
            "pause_follow_on_scroll": s.ui.pause_follow_on_scroll,
            "background_mode": s.ui.background_mode,
            "tray_hint_shown": s.ui.tray_hint_shown,
            "log_font_size": s.ui.log_font_size,
            "log_line_height": s.ui.log_line_height,
            "log_dir_label": s.ui.log_dir_label,
            "show_log_tools": s.ui.show_log_tools,
            "show_file_log_panel": s.ui.show_file_log_panel,
            "show_suggest_tab": s.ui.show_suggest_tab,
            "show_data_tab": s.ui.show_data_tab,
            "show_mcp_tab": s.ui.show_mcp_tab,
        },
        "theme": s.presets.theme,
        "baud_presets_count": s.presets.baud_rates.len(),
        "command_groups_count": s.command_groups.len(),
        "error_keywords_count": s.error_keywords.len(),
        "mcp": {
            "auto_start": s.mcp.auto_start,
            "preferred_port": s.mcp.port,
        },
        "command_index": {
            "suggest_enabled": s.command_index.suggest_enabled,
            "auto_refresh": s.command_index.auto_refresh,
            "base_url_configured": !s.command_index.effective_base_url().is_empty(),
            "api_key_configured": kb_cred.user_key == crate::config::secret::KeyState::Set
                || kb_cred.builtin_api_key,
            "disabled_docs_count": s.command_index.disabled_doc_ids.len(),
        },
        "updater": {
            "auto_check": s.updater.auto_check,
            "checked_version": s.updater.checked_version,
            "available_version": s.updater.available_version,
            "ignored_version": s.updater.ignored_version,
        },
    })
}

fn build_sanitized_connections_summary(core: &AppCore) -> Vec<Value> {
    let Ok(conns) = core.connections.lock() else {
        return Vec::new();
    };
    conns
        .values()
        .map(|h| {
            let label = h
                .window_label
                .read()
                .map(|l| l.clone())
                .unwrap_or_default();
            json!({
                "port": h.port,
                "baud": h.baud,
                "conn_id": h.rx_history.conn_id(),
                "detached": is_detached_label(&label),
                "window_label": label,
                "mcp_origin": h.mcp_origin.load(Ordering::Relaxed),
                "tx_bytes": h.tx_bytes.load(Ordering::Relaxed),
                "rx_bytes": h.rx_bytes.load(Ordering::Relaxed),
            })
        })
        .collect()
}

fn build_sanitized_mcp_summary(core: &AppCore) -> Value {
    let port = core.mcp_port.lock().ok().and_then(|g| *g);
    let call_records = crate::services::mcp_log::get_mcp_call_log(core);
    let recent_calls: Vec<Value> = call_records
        .iter()
        .rev()
        .take(25)
        .map(|rec| {
            // 仅记录工具名、时间、耗时与成功状态，绝不导出参数与串口响应。
            json!({
                "ts": rec.ts,
                "tool": rec.tool,
                "ok": rec.ok,
                "duration_ms": rec.duration_ms,
            })
        })
        .collect();
    json!({
        "running": port.is_some(),
        "port": port,
        "call_log_count": call_records.len(),
        "recent_calls": recent_calls,
    })
}

fn read_crash_and_panic_records(panics_dir: &Path, sanitizer: &Sanitizer) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(panics_dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json")))
        .collect();
    files.sort();
    let skip = files.len().saturating_sub(MAX_PANIC_FILES);
    files
        .into_iter()
        .skip(skip)
        .filter_map(|p| {
            let raw = fs::read_to_string(&p).ok()?;
            let val: Value = serde_json::from_str(&raw).ok()?;
            Some(sanitizer.sanitize_value(&val))
        })
        .collect()
}

fn prune_old_files(dir: &Path, max_keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.is_file())
        .collect();
    if files.len() <= max_keep {
        return;
    }
    files.sort();
    for old in &files[..files.len() - max_keep] {
        let _ = fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::NoopEventSink;
    use crate::host::NoopHostBridge;
    use crate::paths::{CorePolicy, StoragePaths};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "neoserial-diag-{}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
                tag
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sanitizer_redacts_paths_credentials_and_tokens() {
        let sanitizer = Sanitizer::from_custom_paths(vec![
            (r"C:\Users\Alice\AppData\Local\neoserial-gpui-dev".into(), "<LOCAL_DIR>"),
            (r"C:\Users\Alice".into(), "<USER_HOME>"),
        ]);
        let raw = r#"Failed at C:\Users\Alice\AppData\Local\neoserial-gpui-dev\settings.json and C:\Users\Bob\secret.txt with Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload and api_key="sk-123456" and https://admin:hunter2@kb.internal/api"#;
        let clean = sanitizer.sanitize_text(raw);
        assert!(!clean.contains("Alice"), "泄露用户名 Alice: {clean}");
        assert!(!clean.contains("Bob"), "泄露用户名 Bob: {clean}");
        assert!(!clean.contains("eyJhbGciOiJIUzI1NiJ9"), "泄露 Bearer Token: {clean}");
        assert!(!clean.contains("sk-123456"), "泄露 api_key: {clean}");
        assert!(!clean.contains("hunter2"), "泄露 URL 密码: {clean}");
        assert!(clean.contains("<LOCAL_DIR>"));
        assert!(clean.contains("<USER_HOME>"));
        assert!(clean.contains("[REDACTED]"));

        let obj = json!({
            "api_key": "super-secret",
            "payload": "AT+CPIN=1234",
            "path": r"C:\Users\Alice\foo.txt",
        });
        let clean_obj = sanitizer.sanitize_value(&obj);
        assert_eq!(clean_obj["api_key"], "[REDACTED]");
        assert_eq!(clean_obj["payload"], "[REDACTED]");
        assert!(!clean_obj["path"].as_str().unwrap().contains("Alice"));
    }

    #[test]
    fn diagnostic_store_rotates_and_recovers_from_partial_tail() {
        let tmp = TempDir::new("rotate");
        let store = DiagnosticStore::with_limit(tmp.0.join("diag"), 200);
        for seq in 0..30 {
            store
                .append(&[json!({ "seq": seq, "msg": "中文 🦀".repeat(3) })])
                .unwrap();
        }
        OpenOptions::new()
            .append(true)
            .open(store.path(0))
            .unwrap()
            .write_all(b"{broken-tail")
            .unwrap();
        store.append(&[json!({ "seq": 999 })]).unwrap();

        let snap = store.snapshot().unwrap();
        assert!(snap.iter().any(|r| r["kind"] == "storage.incomplete_record"));
        assert_eq!(snap.last().unwrap()["seq"], 999);
    }

    #[test]
    fn export_bundle_sanitizes_settings_excludes_serial_data_and_rejects_storage_dir() {
        let tmp = TempDir::new("export");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let paths = StoragePaths::isolated(tmp.0.join("data"));
        let core = AppCore::new(
            paths.clone(),
            CorePolicy::dev_isolated(),
            rt.handle().clone(),
            Arc::new(NoopEventSink),
            Arc::new(NoopHostBridge),
        );
        {
            let mut s = core.settings.lock().unwrap();
            s.command_index.base_url = "https://secret-kb.internal:8443".into();
            s.error_keywords.push("SECRET_DEVICE_TOKEN".into());
        }

        let hub = DiagnosticsHub::start(&paths.config_dir, &paths.local_dir);
        hub.record(
            "info",
            "host",
            "app.started",
            json!({ "note": r"Bearer my-secret-token-999 C:\Users\TestUser\file.txt" }),
        );
        hub.write_panic_record(
            "main",
            r"C:\Users\TestUser\src\main.rs:42:5",
            "panic with api_key=abc123456",
            "frame 0: C:\\Users\\TestUser\\app.rs",
        )
        .unwrap();
        hub.shutdown();

        // 拒绝导出到诊断目录自身
        let bad_dest = hub.diagnostics_dir().join("leak.json");
        assert!(hub
            .export_bundle(
                &bad_dest,
                &core,
                &HostEnvironmentInfo::default(),
                &["main".into()],
                10,
                25,
            )
            .is_err());

        // 正常导出到外部文件
        let out_file = tmp.0.join("exported-diag.json");
        hub.export_bundle(
            &out_file,
            &core,
            &HostEnvironmentInfo {
                channel: "gpui-dev".into(),
                windows_version: "Windows 11".into(),
                dpi_awareness: "PerMonitorV2".into(),
                ..Default::default()
            },
            &["main".into()],
            10,
            25,
        )
        .unwrap();

        let text = fs::read_to_string(&out_file).unwrap();
        assert!(!text.contains("secret-kb.internal"), "不得泄露知识库 URL");
        assert!(!text.contains("SECRET_DEVICE_TOKEN"), "不得泄露用户错误关键词原文");
        assert!(!text.contains("my-secret-token-999"), "不得泄露 Bearer Token");
        assert!(!text.contains("abc123456"), "不得泄露 panic 里的 api_key");
        assert!(!text.contains("TestUser"), "不得泄露用户名路径");

        let report: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["schema"], DIAGNOSTICS_SCHEMA);
        assert_eq!(report["settings_summary"]["command_index"]["base_url_configured"], true);
        assert_eq!(report["privacy_guarantee"]["serial_traffic_excluded"], true);
        assert_eq!(report["panics"].as_array().unwrap().len(), 1);
        assert!(!report["events"].as_array().unwrap().is_empty());
    }
}
