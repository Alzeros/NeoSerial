//! 按需生成本机诊断报告。运行时只保留少量异常，只有崩溃记录会自动写盘。

use std::collections::VecDeque;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::connection::is_detached_label;
use crate::paths::StoragePaths;
use crate::state::AppCore;

const MAX_ERRORS: usize = 16;
const MAX_PANIC_FILES: usize = 20;
const MAX_BACKTRACE_BYTES: usize = 32 * 1024;

pub const DIAGNOSTICS_SCHEMA: &str = "neoserial.gpui-diagnostics.v2";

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
        if input.contains(['/', '\\']) {
            for (prefix, tag) in &self.path_replacements {
                out = replace_path_prefix_case_insensitive(&out, prefix, tag);
            }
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
    RE.get_or_init(|| {
        Regex::new(r"(?i)(authorization\s*[:=]\s*)(?:bearer|basic|token)?\s*\S+").unwrap()
    })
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

/// 不允许覆盖本地崩溃记录或将诊断报告本身纳入下次导出。
pub fn reject_storage_destination(dest: &Path, storage_dir: &Path) -> Result<(), String> {
    if dest.as_os_str().is_empty() {
        return Err("请选择导出文件路径".into());
    }
    if dest.starts_with(storage_dir) {
        return Err("不能导出到正在保留诊断记录的目录".into());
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
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DisplayDiagInfo {
    pub index: usize,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_factor: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GpuAdapterDiagInfo {
    pub name: String,
    pub software: bool,
    pub dedicated_video_mb: u64,
}

/// 不创建目录或启动后台任务。异常只在本次进程内保留。
pub struct DiagnosticsHub {
    dir: PathBuf,
    panics_dir: PathBuf,
    sanitizer: Sanitizer,
    started_at: Instant,
    errors: Mutex<VecDeque<Value>>,
}

impl DiagnosticsHub {
    pub fn new(paths: &StoragePaths) -> Arc<Self> {
        Arc::new(Self {
            dir: paths.diagnostics_dir(),
            panics_dir: paths.diagnostics_panics_dir(),
            sanitizer: Sanitizer::from_env_and_paths(&paths.config_dir, &paths.local_dir),
            started_at: Instant::now(),
            errors: Mutex::new(VecDeque::new()),
        })
    }

    pub fn diagnostics_dir(&self) -> &Path {
        &self.dir
    }

    pub fn panics_dir(&self) -> &Path {
        &self.panics_dir
    }

    fn uptime_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    /// 仅传入错误类别和非业务信息，不接收串口正文、工具参数或完整配置。
    pub fn record_error(&self, kind: &'static str, detail: &str) {
        let error = json!({
            "ts": chrono::Local::now().to_rfc3339(),
            "kind": kind,
            "detail": self.sanitizer.sanitize_text(detail).chars().take(512).collect::<String>(),
        });
        if let Ok(mut errors) = self.errors.lock() {
            if errors.len() >= MAX_ERRORS {
                errors.pop_front();
            }
            errors.push_back(error);
        }
    }

    fn recent_errors(&self) -> VecDeque<Value> {
        // panic hook 也会调用，不能等待正在崩溃的线程释放锁。
        self.errors
            .try_lock()
            .map(|e| e.clone())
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
            "recent_errors": self.recent_errors(),
        });
        let filename = format!(
            "panic-{}-{}.json",
            chrono::Local::now().format("%Y%m%d_%H%M%S_%f"),
            std::process::id()
        );
        let path = self.panics_dir.join(filename);
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        fs::write(&path, text)?;
        prune_crash_records(&self.panics_dir);
        Ok(path)
    }

    /// 只采集排障所需字段，不能直接序列化 Settings、串口历史或 MCP 调用记录。
    fn build_bundle(
        &self,
        core: &AppCore,
        env_info: &HostEnvironmentInfo,
        window_count: usize,
    ) -> Value {
        let settings = core.settings.lock().ok().map(|s| {
            json!({
                "theme": self.sanitizer.sanitize_text(&s.presets.theme),
                "display_mode": s.ui.display_mode,
                "text_encoding": s.ui.text_encoding,
                "ring_buffer_capacity": s.ui.ring_buffer_capacity,
                "log_buffer_max_bytes": s.ui.log_buffer_max_bytes,
                "background_mode": s.ui.background_mode,
            })
        });
        let connections = build_sanitized_connections_summary(core);
        let mcp = crate::get_mcp_status(core).ok();
        let logging = core.file_logger.lock().ok().map(|logger| logger.is_some());

        json!({
            "schema": DIAGNOSTICS_SCHEMA,
            "exported_at": chrono::Local::now().to_rfc3339(),
            "app_version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "uptime_ms": self.uptime_ms(),
            "environment": self.sanitizer.sanitize_value(&json!(env_info)),
            "settings_summary": settings,
            "runtime_state": {
                "window_count": window_count,
                "connections": self.sanitizer.sanitize_value(&json!(connections)),
                "mcp": mcp,
                "file_logging_active": logging,
            },
            "recent_errors": self.recent_errors(),
            "panics": read_crash_and_panic_records(&self.panics_dir, &self.sanitizer),
        })
    }

    /// 导出脱敏诊断包到指定路径（拒绝写入诊断存储目录内部，原子替换落盘）。
    pub fn export_bundle(
        &self,
        dest: &Path,
        core: &AppCore,
        env_info: &HostEnvironmentInfo,
        window_count: usize,
    ) -> Result<(), String> {
        reject_storage_destination(dest, self.diagnostics_dir())?;
        let bundle = self.build_bundle(core, env_info, window_count);
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| format!("创建导出目录失败: {e}"))?;
        }
        let bytes =
            serde_json::to_vec_pretty(&bundle).map_err(|e| format!("序列化诊断报告失败: {e}"))?;
        let tmp = dest.with_extension(format!("json.{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp).map_err(|e| format!("创建诊断文件失败: {e}"))?;
        let result = file.write_all(&bytes);
        drop(file);
        result.and_then(|_| fs::rename(&tmp, dest)).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("保存诊断文件失败: {e}")
        })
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

fn build_sanitized_connections_summary(core: &AppCore) -> Vec<Value> {
    let Ok(conns) = core.connections.lock() else {
        return Vec::new();
    };
    conns
        .values()
        .map(|h| {
            let label = h.window_label.read().map(|l| l.clone()).unwrap_or_default();
            json!({
                "port": h.port,
                "baud": h.baud,
                "detached": is_detached_label(&label),
                "mcp_origin": h.mcp_origin.load(Ordering::Relaxed),
                "tx_bytes": h.tx_bytes.load(Ordering::Relaxed),
                "rx_bytes": h.rx_bytes.load(Ordering::Relaxed),
            })
        })
        .collect()
}

/// Windows 异常和 Rust panic 共用配额。不要读取其他 JSON、旧事件日志或转储文件。
fn crash_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                s.ends_with(".json") && (s.starts_with("panic-") || s.starts_with("crash-"))
            })
        })
        .collect();
    // 文件名前缀不同，不能按全名排序，否则刚发生的 Windows 异常会被优先淘汰。
    files.sort_by_cached_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
    files
}

pub fn prune_crash_records(dir: &Path) {
    for old in crash_files(dir).into_iter().skip(MAX_PANIC_FILES) {
        let _ = fs::remove_file(old);
    }
}

fn read_crash_and_panic_records(dir: &Path, sanitizer: &Sanitizer) -> Vec<Value> {
    crash_files(dir)
        .into_iter()
        .filter_map(|path| {
            let mut record: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
            let obj = record.as_object_mut()?;
            if !matches!(obj.get("kind")?.as_str()?, "panic" | "unhandled_exception") {
                return None;
            }
            // 旧版 panic 文件带有日常操作轨迹，只取排障需要的字段。
            obj.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "kind"
                        | "ts"
                        | "app_version"
                        | "os"
                        | "arch"
                        | "pid"
                        | "tid"
                        | "uptime_ms"
                        | "thread"
                        | "location"
                        | "message"
                        | "backtrace"
                        | "exception_code"
                        | "exception_address"
                        | "recent_errors"
                )
            });
            Some(sanitizer.sanitize_value(&record))
        })
        .take(MAX_PANIC_FILES)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::NoopEventSink;
    use crate::host::NoopHostBridge;
    use crate::paths::{CorePolicy, StoragePaths};
    use std::sync::atomic::AtomicU64;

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
            (
                r"C:\Users\Alice\AppData\Local\neoserial-gpui-dev".into(),
                "<LOCAL_DIR>",
            ),
            (r"C:\Users\Alice".into(), "<USER_HOME>"),
        ]);
        let raw = r#"Failed at C:\Users\Alice\AppData\Local\neoserial-gpui-dev\settings.json and C:\Users\Bob\secret.txt with Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload and api_key="sk-123456" and https://admin:hunter2@kb.internal/api"#;
        let clean = sanitizer.sanitize_text(raw);
        assert!(!clean.contains("Alice"), "泄露用户名 Alice: {clean}");
        assert!(!clean.contains("Bob"), "泄露用户名 Bob: {clean}");
        assert!(
            !clean.contains("eyJhbGciOiJIUzI1NiJ9"),
            "泄露 Bearer Token: {clean}"
        );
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
    fn recent_errors_are_bounded_in_memory_only() {
        let tmp = TempDir::new("errors");
        let paths = StoragePaths::isolated(tmp.0.clone());
        let hub = DiagnosticsHub::new(&paths);
        for i in 0..MAX_ERRORS + 3 {
            hub.record_error("serial.read_failed", &format!("COM{i}"));
        }
        let errors = hub.recent_errors();
        assert_eq!(errors.len(), MAX_ERRORS);
        assert_eq!(errors[0]["detail"], "COM3");
        assert!(!paths.diagnostics_dir().exists());
        assert!(DiagnosticsHub::new(&paths).recent_errors().is_empty());
    }

    #[test]
    fn crash_retention_only_touches_owned_json_and_drops_legacy_events() {
        let tmp = TempDir::new("crashes");
        let dir = &tmp.0;
        let sanitizer = Sanitizer::from_custom_paths(Vec::new());
        for i in 0..MAX_PANIC_FILES + 3 {
            let (prefix, kind) = if i % 2 == 0 {
                ("panic", "panic")
            } else {
                ("crash", "unhandled_exception")
            };
            fs::write(
                dir.join(format!("{prefix}-{i}.json")),
                json!({"kind":kind,"recent_events":[{"kind":"app.bootstrap"}]}).to_string(),
            )
            .unwrap();
        }
        fs::write(dir.join("other.json"), "{}").unwrap();
        fs::write(dir.join("crash-42.dmp"), "dump").unwrap();
        prune_crash_records(dir);
        assert_eq!(crash_files(dir).len(), MAX_PANIC_FILES);
        let records = read_crash_and_panic_records(dir, &sanitizer);
        assert_eq!(records.len(), MAX_PANIC_FILES);
        assert!(records.iter().all(|r| r.get("recent_events").is_none()));
        assert!(dir.join("other.json").exists());
        assert!(dir.join("crash-42.dmp").exists());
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

        let hub = DiagnosticsHub::new(&paths);
        hub.record_error(
            "tray.init_failed",
            r"Bearer my-secret-token-999 C:\Users\TestUser\file.txt",
        );
        hub.write_panic_record(
            "main",
            r"C:\Users\TestUser\src\main.rs:42:5",
            "panic with api_key=abc123456",
            "frame 0: C:\\Users\\TestUser\\app.rs",
        )
        .unwrap();
        // 即使保留了旧版轮转文件，也不再读取或修改。
        let legacy = paths.diagnostics_dir().join("native.jsonl");
        fs::write(&legacy, r#"{"kind":"legacy_private_event"}"#).unwrap();

        // 拒绝导出到诊断目录自身
        let bad_dest = hub.diagnostics_dir().join("leak.json");
        assert!(hub
            .export_bundle(&bad_dest, &core, &HostEnvironmentInfo::default(), 1,)
            .is_err());

        // 正常导出到外部文件
        let out_file = tmp.0.join("exported-diag.json");
        hub.export_bundle(&out_file, &core, &HostEnvironmentInfo::default(), 1)
            .unwrap();

        // 原子替换同名文件。
        hub.export_bundle(&out_file, &core, &HostEnvironmentInfo::default(), 1)
            .unwrap();
        let text = fs::read_to_string(&out_file).unwrap();
        assert!(!text.contains("secret-kb.internal"), "不得泄露知识库 URL");
        assert!(
            !text.contains("SECRET_DEVICE_TOKEN"),
            "不得泄露用户错误关键词原文"
        );
        assert!(
            !text.contains("my-secret-token-999"),
            "不得泄露 Bearer Token"
        );
        assert!(!text.contains("abc123456"), "不得泄露 panic 里的 api_key");
        assert!(!text.contains("TestUser"), "不得泄露用户名路径");

        let report: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["schema"], DIAGNOSTICS_SCHEMA);
        assert_eq!(report["runtime_state"]["window_count"], 1);
        assert!(report.get("events").is_none());
        assert!(report["runtime_state"].get("events_processed").is_none());
        assert!(report["settings_summary"].get("command_index").is_none());
        assert!(!text.contains("legacy_private_event"));
        assert_eq!(
            fs::read_to_string(legacy).unwrap(),
            r#"{"kind":"legacy_private_event"}"#
        );
        assert_eq!(report["panics"].as_array().unwrap().len(), 1);
        assert_eq!(report["recent_errors"][0]["kind"], "tray.init_failed");
        assert_eq!(
            report["panics"][0]["recent_errors"],
            report["recent_errors"]
        );
    }
}
