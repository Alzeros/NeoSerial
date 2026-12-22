use super::*;
use crate::mcp::state::test_support::fake_connection;
use crate::policy::tray::ConnPolicy;
use crate::services::{auto_connect, connection};
use crate::{ChannelEventSink, CoreEvent, CorePolicy, NoopHostBridge, StoragePaths};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const LIMIT_BYTES: usize = 32 * 1024 * 1024;

struct TestDirectory {
    root: PathBuf,
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = root.join(format!(
            "neoserial-snippet-export-{}-{}-{}",
            std::process::id(),
            timestamp,
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self { root, path }
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        if self.path.is_absolute() && self.path.parent() == Some(self.root.as_path()) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn export(path: &Path, text: &str) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(export_log_snippet(
        path.to_str().unwrap().to_string(),
        text.to_string(),
    ))
}

#[test]
fn export_log_snippet_round_trips_utf8_without_json_wrapping() {
    let directory = TestDirectory::new();
    let path = directory.path.join("日志片段-🦀.txt");
    let text = "[接收] 中文 café 🦀\r\n[发送] \"AT\\测试\"\n\0原样保留";

    export(&path, text).unwrap();

    assert_eq!(fs::read(&path).unwrap(), text.as_bytes());
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn export_log_snippet_overwrites_and_truncates_existing_file() {
    let directory = TestDirectory::new();
    let path = directory.path.join("selected.txt");
    fs::write(&path, "old contents that must be fully replaced").unwrap();

    export(&path, "新\n").unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), "新\n");
}

#[test]
fn export_log_snippet_rejects_directory_destination_with_path() {
    let directory = TestDirectory::new();

    let error = export(&directory.path, "snippet").unwrap_err();

    assert!(error.contains(directory.path.to_str().unwrap()), "{error}");
    assert!(directory.path.is_dir());
}

#[test]
fn export_log_snippet_rejects_missing_parent_without_creating_it() {
    let directory = TestDirectory::new();
    let parent = directory.path.join("missing");
    let path = parent.join("snippet.txt");

    let error = export(&path, "snippet").unwrap_err();

    assert!(error.contains(path.to_str().unwrap()), "{error}");
    assert!(!parent.exists());
}

#[test]
fn export_log_snippet_rejects_file_as_parent() {
    let directory = TestDirectory::new();
    let parent = directory.path.join("not-a-directory");
    fs::write(&parent, "unchanged").unwrap();
    let path = parent.join("snippet.txt");

    let error = export(&path, "snippet").unwrap_err();

    assert!(error.contains(path.to_str().unwrap()), "{error}");
    assert_eq!(fs::read_to_string(&parent).unwrap(), "unchanged");
}

#[test]
fn export_log_snippet_rejects_empty_destination() {
    assert!(export(Path::new(""), "snippet").is_err());
}

#[test]
fn export_log_snippet_rejects_oversize_utf8_before_overwriting() {
    let directory = TestDirectory::new();
    let path = directory.path.join("selected.txt");
    fs::write(&path, "keep existing content").unwrap();
    let text = "🦀".repeat(LIMIT_BYTES / 4 + 1);

    let error = export(&path, &text).unwrap_err();

    assert!(error.contains("32 MiB"), "{error}");
    assert!(error.contains("UTF-8"), "{error}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep existing content");
}

#[test]
fn export_log_snippet_rejects_oversize_before_creating_file() {
    let directory = TestDirectory::new();
    let path = directory.path.join("new.txt");
    let text = "x".repeat(LIMIT_BYTES + 1);

    let error = export(&path, &text).unwrap_err();

    assert!(error.contains("32 MiB"), "{error}");
    assert!(!path.exists());
}

#[test]
fn export_log_snippet_accepts_exact_byte_limit() {
    let directory = TestDirectory::new();
    let path = directory.path.join("limit.txt");
    let text = "🦀".repeat(LIMIT_BYTES / 4);

    export(&path, &text).unwrap();

    assert_eq!(fs::read(&path).unwrap(), text.as_bytes());
}

#[test]
fn export_log_snippet_allows_empty_text_and_truncates_file() {
    let directory = TestDirectory::new();
    let path = directory.path.join("empty.txt");
    fs::write(&path, "old content").unwrap();

    export(&path, "").unwrap();

    assert!(fs::read(&path).unwrap().is_empty());
}

fn harness(dir: &TestDirectory) -> (Arc<AppCore>, async_channel::Receiver<CoreEvent>) {
    let (sink, events) = ChannelEventSink::unbounded();
    let core = AppCore::new(
        StoragePaths::isolated(dir.path.clone()),
        CorePolicy {
            auto_connect_enabled: true,
            ..CorePolicy::dev_isolated()
        },
        tokio::runtime::Handle::current(),
        sink,
        Arc::new(NoopHostBridge),
    );
    (core, events)
}

fn insert_connection(core: &AppCore, port: &str, label: &str) {
    let (mut handle, _rx) = fake_connection(port);
    handle.rx_history = Arc::new(crate::buffer::rx_history::RxHistory::with_conn_id(
        32,
        format!("{port}-id"),
    ));
    *handle.window_label.write().unwrap() = label.into();
    handle.mcp_origin.store(false, Ordering::SeqCst);
    *handle.exit.0.lock().unwrap() = true;
    core.connections.lock().unwrap().insert(port.into(), handle);
}

#[tokio::test]
async fn prearmed_logging_notifies_only_its_owner_and_rejects_other_windows() {
    let dir = TestDirectory::new();
    let (core, events) = harness(&dir);
    assert!(start_for_window(&core, "main", "", None).is_err());
    let path = start_for_window(&core, "main", "COM5", None).unwrap();
    assert!(path.contains("neoserial_COM5_"));
    assert!(window_status(&core, "other", "COM5").path.is_none());
    assert!(stop_for_window(&core, "other", "COM5").is_err());
    assert!(start_for_window(&core, "other", "COM5", None).is_err());
    stop_if_owned(&core, "other", "COM5");
    assert!(window_status(&core, "main", "COM5").active);
    stop_if_owned(&core, "main", "COM5");
    for active in [true, false] {
        let CoreEvent::Window {
            label,
            event: WindowEvent::LoggingChanged(status),
        } = events.try_recv().unwrap()
        else {
            panic!("expected a targeted logging event")
        };
        assert_eq!(label, "main");
        assert_eq!(status.active, active);
        assert_eq!(status.port, "COM5");
        assert_eq!(status.path.as_deref(), Some(path.as_str()));
    }
    assert!(events.try_recv().is_err());
    start_for_window(&core, "main", "COM6", None).unwrap();
    connection::release_window_connections(&core, "main", ConnPolicy::DetachAll);
    assert!(core.port_loggers.active_ports().is_empty());
}

#[tokio::test]
async fn background_reattach_keeps_writing_and_lightweight_close_flushes_only_its_port() {
    let dir = TestDirectory::new();
    let (core, _events) = harness(&dir);
    insert_connection(&core, "COM5", "main");
    insert_connection(&core, "COM6", "other");
    assert!(start_for_window(&core, "other", "COM5", None).is_err());
    let path = start_for_window(&core, "main", "COM5", None).unwrap();
    start_for_window(&core, "other", "COM6", None).unwrap();
    let line = |text: &str| {
        core.port_loggers
            .line_sender("COM5", None)
            .unwrap()
            .send(text.to_string())
            .unwrap()
    };
    line("a");
    connection::release_window_connections(&core, "main", ConnPolicy::DetachAll);
    assert!(core.port_loggers.owner_window("COM5").is_none());
    line("b");
    let target = connection::get_mcp_only_connections(&core)
        .unwrap()
        .pop()
        .unwrap();
    connection::attach_mcp_connection(&core, "new", &target).unwrap();
    assert!(window_status(&core, "new", "COM5").active);
    line("c");
    connection::release_window_connections(&core, "new", ConnPolicy::ReleaseGuiKeepAgent);
    assert_eq!(fs::read_to_string(path).unwrap(), "a\nb\nc\n");
    assert_eq!(core.port_loggers.active_ports(), ["COM6"]);
    crate::cleanup_and_shutdown(&core);
    assert!(core.port_loggers.active_ports().is_empty());
}

#[tokio::test]
async fn auto_reconnect_keeps_same_logger_until_manual_disconnect_while_waiting() {
    use crate::config::settings::{DataBits, FlowControl, Parity};
    let dir = TestDirectory::new();
    let (core, _events) = harness(&dir);
    let params = auto_connect::AutoConnectParams {
        port: "COM5".into(),
        baud_rate: 115200,
        data_bits: DataBits::Eight,
        parity: Parity::None,
        stop_bits: 1,
        flow_control: FlowControl::None,
    };
    auto_connect::set_auto_connect(&core, "main", Some(params)).unwrap();
    assert!(start_for_window(&core, "other", "COM5", None).is_err());
    let path = start_for_window(&core, "main", "COM5", None).unwrap();
    let id = core.port_loggers.active_logger_id("COM5").unwrap();
    for text in ["before", "after"] {
        assert!(line_sender(&core, "COM5", "auto-connect-pending-other").is_none());
        line_sender(&core, "COM5", "auto-connect-pending-main")
            .unwrap()
            .send(text.into())
            .unwrap();
        insert_connection(&core, "COM5", "main");
        on_port_attached(&core, "COM5", "main");
        assert_eq!(core.port_loggers.active_logger_id("COM5"), Some(id));
        core.connections.lock().unwrap().remove("COM5");
    }
    connection::disconnect(core.clone(), "main".into(), None)
        .await
        .unwrap();
    assert!(core.port_loggers.active_ports().is_empty());
    assert_eq!(fs::read_to_string(path).unwrap(), "before\nafter\n");
}

#[tokio::test]
async fn mcp_resolves_only_unambiguous_targets_and_manual_disconnect_stops_one() {
    let dir = TestDirectory::new();
    let (core, _events) = harness(&dir);
    assert!(mcp_start(&core, None, None).is_err());
    mcp_stop(&core, None).unwrap();
    mcp_start(&core, Some("COM6".into()), None).unwrap();
    insert_connection(&core, "COM5", "main");
    assert_eq!(mcp_start(&core, None, None).unwrap().0, "COM5");
    insert_connection(&core, "COM6", "other");
    on_port_attached(&core, "COM6", "other");
    assert!(mcp_start(&core, None, None).is_err());
    assert!(mcp_stop(&core, None).is_err());
    assert_eq!(core.port_loggers.active_ports(), ["COM5", "COM6"]);
    mcp_stop(&core, Some("COM6".into())).unwrap();
    assert_eq!(core.port_loggers.active_ports(), ["COM5"]);
    mcp_start(&core, Some("COM6".into()), None).unwrap();
    connection::disconnect(core.clone(), "main".into(), Some("COM5".into()))
        .await
        .unwrap();
    assert_eq!(core.port_loggers.active_ports(), ["COM6"]);
    mcp_stop(&core, None).unwrap();
    assert!(core.port_loggers.active_ports().is_empty());
}
