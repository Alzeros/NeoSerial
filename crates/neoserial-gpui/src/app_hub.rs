//! 进程级应用状态中心 `AppHub`、`GpuiHostBridge` 与 `CoreEvent` 帧级合并泵。
//!
//! 统一连接后台 `neoserial-core::AppCore`（独立 Tokio Runtime + 串口 OS 线程）、
//! Windows 原生宿主（单实例唤醒、系统托盘、系统通知、原生文件对话框）、
//! 原生脱敏诊断中心、GPUI 独立更新客户端与 GPUI 主线程窗口实体：
//! - 窗口注册与生命周期感知（供 `HostBridge::window_exists`、单实例与托盘切换查询）；
//! - 帧级合并 `coalesce_core_events()`：合并同帧同窗口的多个 `RxLines` 批，防止高波特率重绘风暴；
//! - 进程级全局状态镜像（设置、发送历史、存盘状态、MCP 状态、更新状态），零 IPC 跨窗口同步。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use gpui_kit::gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, EventEmitter, Global, QuitMode,
    SystemNotification, Task,
};
use neoserial_core::config::settings::{Settings, UiSettings};
use neoserial_core::connection::is_detached_label;
use neoserial_core::diagnostics::{
    default_diagnostics_filename, DiagnosticsHub, DisplayDiagInfo, HostEnvironmentInfo,
};
use neoserial_core::mcp::activity::McpActivityState;
use neoserial_core::mcp::call_log::McpCallRecord;
use neoserial_core::policy::tray::{
    format_tray_hint_body, format_tray_tooltip, is_serial_window_label, menu_entries, TrayConn,
};
use neoserial_core::services::connection::McpOnlyConn;
use neoserial_core::services::logging::LoggingStatus;
use neoserial_core::ui_logic::suggest::ManualIndex;
use neoserial_core::ui_logic::theme::CustomThemePalette;
use neoserial_core::ui_logic::updater::{
    self, DownloadProgress, ResolvedGpuiUpdate, UpdateAssetKind, UpdateChannelConfig,
};
use neoserial_core::{
    cleanup_and_shutdown, start_background_services, AppCore, ChannelEventSink, CoreEvent,
    CorePolicy, GlobalEvent, HostBridge, StoragePaths, WindowEvent,
};
use serde_json::json;

use crate::host::dialog::{FileFilter, SaveFileRequest};
use crate::host::single_instance::SingleInstanceGuard;
use crate::host::tray::TrayController;
use crate::host::HostEvent;
use crate::script_draft::ScriptDraft;

/// GPUI 宿主回调桥：向 `neoserial-core` 汇报存活窗口与后台模式切换。
pub struct GpuiHostBridge {
    live_windows: Arc<RwLock<HashSet<String>>>,
    background_mode: Arc<AtomicBool>,
}

impl GpuiHostBridge {
    pub fn new(initial_bg: bool) -> Self {
        Self {
            live_windows: Arc::new(RwLock::new(HashSet::new())),
            background_mode: Arc::new(AtomicBool::new(initial_bg)),
        }
    }

    pub fn register_window(&self, label: &str) {
        if let Ok(mut set) = self.live_windows.write() {
            set.insert(label.to_string());
        }
    }

    pub fn unregister_window(&self, label: &str) {
        if let Ok(mut set) = self.live_windows.write() {
            set.remove(label);
        }
    }

    pub fn live_window_count(&self) -> usize {
        self.live_windows.read().map(|s| s.len()).unwrap_or(0)
    }

    pub fn live_window_labels(&self) -> Vec<String> {
        let mut labels: Vec<String> = self
            .live_windows
            .read()
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        labels.sort();
        labels
    }

    pub fn background_mode_flag(&self) -> bool {
        self.background_mode.load(Ordering::SeqCst)
    }
}

impl HostBridge for GpuiHostBridge {
    fn window_exists(&self, label: &str) -> bool {
        self.live_windows
            .read()
            .map(|s| s.contains(label))
            .unwrap_or(false)
    }

    fn sync_background_mode(&self, enabled: bool) {
        self.background_mode.store(enabled, Ordering::SeqCst);
    }
}

/// 纯函数：将单次唤醒内从 `async-channel` 排空的一组 `CoreEvent` 做帧级合并。
///
/// 合并规则：
/// - 相邻发往同一 `label` 的 `WindowEvent::RxLines` 合并为单批 `Vec<Arc<LogLine>>`；
/// - 其余事件严格保持到达顺序，确保 `ConnectionState` / `TxLine` / `Error` 时序不乱。
pub fn coalesce_core_events(events: Vec<CoreEvent>) -> Vec<CoreEvent> {
    let mut out: Vec<CoreEvent> = Vec::with_capacity(events.len());
    for ev in events {
        match ev {
            CoreEvent::Window {
                label,
                event: WindowEvent::RxLines(mut next_batch),
            } => {
                if let Some(CoreEvent::Window {
                    label: prev_label,
                    event: WindowEvent::RxLines(prev_batch),
                }) = out.last_mut()
                {
                    if *prev_label == label {
                        prev_batch.append(&mut next_batch);
                        continue;
                    }
                }
                out.push(CoreEvent::Window {
                    label,
                    event: WindowEvent::RxLines(next_batch),
                });
            }
            other => out.push(other),
        }
    }
    out
}

/// GPUI 独立更新器前端状态机（对齐原 `UpdaterCard.svelte`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdaterUiState {
    Idle { latest: bool },
    Checking,
    Available { version: String },
    Downloading { downloaded: u64, total: u64 },
    Installing,
    Error(String),
}

impl Default for UpdaterUiState {
    fn default() -> Self {
        Self::Idle { latest: false }
    }
}

/// 由 `AppHub` 向已订阅 GPUI 视图派发的统一事件。
#[derive(Clone, Debug)]
pub enum HubNotification {
    Window {
        label: String,
        event: WindowEvent,
    },
    Global(GlobalEvent),
    ScriptsChanged {
        source: String,
        structure: bool,
    },
    ToolChanged {
        kind: neoserial_core::dataproc::ui_model::Tool,
        replacement: bool,
    },
    ScriptStatus,
    ManualReady,
    AppearanceChanged,
    ThemeSaved,
    UpdaterChanged,
}

/// 进程级核心宿主上下文（持有 `AppCore`、`TokioRuntime`、原生诊断中心、托盘与全局状态镜像）。
pub struct AppHub {
    runtime: Option<tokio::runtime::Runtime>,
    pub core: Arc<AppCore>,
    pub host: Arc<GpuiHostBridge>,
    pub diagnostics: Arc<DiagnosticsHub>,
    pub settings: Settings,
    preview: serde_json::Value,
    preview_ui: Option<UiSettings>,
    pub editor_palette: Option<CustomThemePalette>,
    pub send_history: Vec<String>,
    pub scripts: ScriptDraft,
    pub manuals: ManualIndex,
    pub manual_error: Option<String>,
    manual_load: Option<Task<()>>,
    pub logging_status: LoggingStatus,
    pub mcp_only_connections: Vec<McpOnlyConn>,
    pub mcp_activity: Option<McpActivityState>,
    pub mcp_call_log: Vec<McpCallRecord>,
    serial_windows: HashMap<String, AnyWindowHandle>,
    tray: Option<TrayController>,
    single_instance: Option<SingleInstanceGuard>,
    pub instance_id: String,
    pub system_notifications_enabled: bool,
    pub host_attached: bool,
    quit_requested: bool,
    last_background_mode: bool,
    pub activation_count: u64,
    pub updater_config: UpdateChannelConfig,
    pub updater_state: UpdaterUiState,
    pub updater_release_notes: String,
    pub updater_resolved: Option<ResolvedGpuiUpdate>,
    pub updater_pref_error: Option<String>,
    pub updater_saving_pref: bool,
    updater_epoch: u64,
    updater_manual_override: bool,
    _updater_flash_task: Option<Task<()>>,
    _updater_auto_task: Option<Task<()>>,
    next_win_seq: AtomicU32,
    pub event_wakeups: u64,
    pub events_processed: u64,
    _pump_task: Option<Task<()>>,
    _single_inst_task: Option<Task<()>>,
    _tray_task: Option<Task<()>>,
}

impl EventEmitter<HubNotification> for AppHub {}

/// 供任意窗口通过 `cx.global::<GlobalAppHub>()` 获取 `Entity<AppHub>`。
#[derive(Clone)]
pub struct GlobalAppHub(pub Entity<AppHub>);

impl Global for GlobalAppHub {}

impl AppHub {
    /// 启动后台 `tokio` 运行时、装配 `AppCore`、启动原生诊断中心并挂起 GPUI 帧级事件泵。
    pub fn bootstrap(
        paths: StoragePaths,
        policy: CorePolicy,
        cx: &mut App,
    ) -> Result<Entity<Self>, String> {
        let diagnostics = DiagnosticsHub::start(&paths.config_dir, &paths.local_dir);
        diagnostics.record(
            "info",
            "app",
            "app.bootstrap",
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "dir_mode": paths.mode,
                "mcp_enabled": policy.mcp_enabled,
                "updates_enabled": policy.updates_enabled,
                "auto_connect_enabled": policy.auto_connect_enabled,
            }),
        );

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("neoserial-core-rt")
            .enable_all()
            .build()
            .map_err(|e| format!("创建 core tokio 运行时失败: {e}"))?;

        let (sink, rx) = ChannelEventSink::bounded(4096);
        let host = Arc::new(GpuiHostBridge::new(false));
        let core = AppCore::new(paths, policy, runtime.handle().clone(), sink, host.clone());
        let initial_bg = core.background_mode();
        host.sync_background_mode(initial_bg);
        start_background_services(&core);

        let settings = neoserial_core::services::config::get_settings(&core)
            .unwrap_or_else(|_| Settings::default_settings());
        let send_history =
            neoserial_core::services::command_index::send_history_load(&core).unwrap_or_default();
        let logging_status = neoserial_core::services::logging::get_logging_status(&core);
        let mcp_only_connections =
            neoserial_core::services::connection::get_mcp_only_connections(&core)
                .unwrap_or_default();
        let mcp_activity = neoserial_core::services::mcp_log::get_mcp_activity(&core).ok();
        let mcp_call_log = neoserial_core::services::mcp_log::get_mcp_call_log(&core);

        // 根据持久化设置应用初始主题
        let init_custom: HashMap<String, String> = settings
            .presets
            .custom_theme
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        crate::theme::apply_neo_theme(&settings.presets.theme, Some(&init_custom), cx);

        let initial_updater_state =
            derive_updater_state_from_settings(&settings.updater, env!("CARGO_PKG_VERSION"));
        let initial_release_notes = if matches!(initial_updater_state, UpdaterUiState::Available { .. })
        {
            settings.updater.release_notes.clone()
        } else {
            String::new()
        };

        let scripts = ScriptDraft::load(&core);
        let hub = cx.new(|cx: &mut Context<Self>| {
            let pump_task = cx.spawn(async move |this, cx| {
                while let Ok(first) = rx.recv().await {
                    let mut raw_batch = Vec::with_capacity(32);
                    raw_batch.push(first);
                    for _ in 0..512 {
                        match rx.try_recv() {
                            Ok(ev) => raw_batch.push(ev),
                            Err(_) => break,
                        }
                    }
                    let coalesced = coalesce_core_events(raw_batch);
                    let ok = this.update(cx, |hub, cx| {
                        hub.event_wakeups += 1;
                        hub.events_processed += coalesced.len() as u64;
                        for ev in coalesced {
                            hub.handle_core_event(ev, cx);
                        }
                        cx.notify();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            });

            Self {
                runtime: Some(runtime),
                core,
                host,
                diagnostics,
                settings,
                preview: serde_json::json!({}),
                preview_ui: None,
                editor_palette: None,
                send_history,
                scripts,
                manuals: ManualIndex::default(),
                manual_error: None,
                manual_load: None,
                logging_status,
                mcp_only_connections,
                mcp_activity,
                mcp_call_log,
                serial_windows: HashMap::new(),
                tray: None,
                single_instance: None,
                instance_id: crate::dev_profile::DEV_INSTANCE_ID.to_string(),
                system_notifications_enabled: false,
                host_attached: false,
                quit_requested: false,
                last_background_mode: initial_bg,
                activation_count: 0,
                updater_config: UpdateChannelConfig::default_gpui(),
                updater_state: initial_updater_state,
                updater_release_notes: initial_release_notes,
                updater_resolved: None,
                updater_pref_error: None,
                updater_saving_pref: false,
                updater_epoch: 0,
                updater_manual_override: false,
                _updater_flash_task: None,
                _updater_auto_task: None,
                next_win_seq: AtomicU32::new(1),
                event_wakeups: 0,
                events_processed: 0,
                _pump_task: Some(pump_task),
                _single_inst_task: None,
                _tray_task: None,
            }
        });

        cx.set_global(GlobalAppHub(hub.clone()));
        crate::views::settings::install(cx);
        hub.update(cx, |this, cx| {
            this.load_manuals(cx);
            if this.scripts.dirty() {
                this.schedule_script_save(cx);
            }
        });
        Ok(hub)
    }

    /// 挂接 Windows 原生宿主能力（单实例管道、系统托盘、系统通知响应与自动更新调度）。
    pub fn attach_windows_host(
        &mut self,
        instance_id: String,
        single_instance: Option<SingleInstanceGuard>,
        wake_rx: Option<async_channel::Receiver<HostEvent>>,
        enable_tray: bool,
        enable_system_notifications: bool,
        updater_override: Option<UpdateChannelConfig>,
        cx: &mut Context<Self>,
    ) {
        self.instance_id = instance_id;
        self.single_instance = single_instance;
        self.system_notifications_enabled = enable_system_notifications;
        self.host_attached = true;
        if let Some(cfg) = updater_override {
            self.updater_config = cfg;
        }

        if let Some(rx) = wake_rx {
            self._single_inst_task = Some(cx.spawn(async move |this, cx| {
                while let Ok(ev) = rx.recv().await {
                    let ok = this.update(cx, |hub, cx| hub.handle_host_event(ev, cx));
                    if ok.is_err() {
                        break;
                    }
                }
            }));
        }

        if enable_tray {
            // Windows 上 GPUI 默认 QuitMode::LastWindowClosed，关末窗会自动 PostQuitMessage；
            // 接入托盘后必须改为 Explicit，由 on_window_closed + should_keep_running_in_background 决定退出或驻留。
            cx.set_quit_mode(QuitMode::Explicit);
            let (tray_tx, tray_rx) = async_channel::unbounded::<HostEvent>();
            let initial_bg = self.core.background_mode();
            match TrayController::start(tray_tx, initial_bg) {
                Ok(tray) => {
                    self.tray = Some(tray);
                    self.sync_tray_snapshot();
                    self._tray_task = Some(cx.spawn(async move |this, cx| {
                        while let Ok(ev) = tray_rx.recv().await {
                            let ok = this.update(cx, |hub, cx| hub.handle_host_event(ev, cx));
                            if ok.is_err() {
                                break;
                            }
                        }
                    }));
                }
                Err(err) => {
                    self.diagnostics.record(
                        "warn",
                        "tray",
                        "tray.init_failed",
                        json!({ "error": err }),
                    );
                }
            }
        }

        if enable_system_notifications {
            cx.on_system_notification_response(|_resp, cx| {
                focus_any_or_create_serial_window(cx);
            });
        }

        self.diagnostics.record(
            "info",
            "host",
            "host.attached",
            json!({
                "tray_installed": self.tray.is_some(),
                "tray_visible": self.tray_active(),
                "updates_enabled": self.core.policy.updates_enabled,
            }),
        );

        self.schedule_automatic_update_check(cx);
    }

    pub fn tray_installed(&self) -> bool {
        self.tray.is_some()
    }

    pub fn tray_active(&self) -> bool {
        self.tray.as_ref().is_some_and(TrayController::is_visible)
    }

    /// 后台常驻判断：显式退出为 false；仅在开启后台模式且托盘可见时允许零窗口驻留。
    pub fn should_keep_running_in_background(&self) -> bool {
        !self.quit_requested && self.core.background_mode() && self.tray_active()
    }

    pub fn is_quit_requested(&self) -> bool {
        self.quit_requested
    }

    /// 进程统一退出入口（托盘“退出”、设置页“退出”、轻量模式关末窗）。
    pub fn request_quit(&mut self, cx: &mut Context<Self>) {
        if self.quit_requested {
            return;
        }
        self.quit_requested = true;
        self.diagnostics
            .record("info", "host", "app.quit_requested", json!({}));
        cx.defer(|cx| {
            let hub = cx.global::<GlobalAppHub>().0.clone();
            hub.update(cx, |h, _| h.shutdown());
            cx.quit();
        });
    }

    fn handle_host_event(&mut self, event: HostEvent, cx: &mut Context<Self>) {
        match event {
            HostEvent::ActivateFromSecondaryLaunch { args } => {
                self.activation_count += 1;
                self.diagnostics.record(
                    "info",
                    "single_instance",
                    "single_instance.activated",
                    json!({ "arg_count": args.len(), "activations": self.activation_count }),
                );
                cx.defer(|cx| focus_any_or_create_serial_window(cx));
            }
            HostEvent::TrayFocusOrCreate => {
                self.diagnostics
                    .record("info", "tray", "tray.left_click", json!({}));
                cx.defer(|cx| focus_any_or_create_serial_window(cx));
            }
            HostEvent::TrayNewWindow => {
                self.diagnostics
                    .record("info", "tray", "tray.new_window", json!({}));
                cx.defer(|cx| {
                    let label = cx
                        .global::<GlobalAppHub>()
                        .0
                        .read(cx)
                        .next_window_label();
                    crate::views::serial_window::open_serial_window(label, cx);
                });
            }
            HostEvent::TrayActivatePort(port) => {
                self.diagnostics.record(
                    "info",
                    "tray",
                    "tray.activate_port",
                    json!({ "port": port }),
                );
                cx.defer(move |cx| activate_port_from_tray(&port, cx));
            }
            HostEvent::TrayExportDiagnostics => {
                self.diagnostics
                    .record("info", "tray", "tray.export_diagnostics", json!({}));
                self.export_diagnostics_via_dialog(true, cx);
            }
            HostEvent::TrayQuit => {
                self.request_quit(cx);
            }
        }
    }

    fn sync_tray_snapshot(&self) {
        let Some(tray) = &self.tray else {
            return;
        };
        let bg = self.core.background_mode();
        tray.set_visible(bg);
        if !bg {
            return;
        }
        let conns: Vec<TrayConn> = self
            .core
            .connections
            .lock()
            .map(|map| {
                map.values()
                    .map(|h| TrayConn {
                        port: h.port.clone(),
                        baud: h.baud,
                        window_label: h
                            .window_label
                            .read()
                            .map(|l| l.clone())
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let ports: Vec<String> = conns.iter().map(|c| c.port.clone()).collect();
        tray.update(format_tray_tooltip(&ports), menu_entries(&conns));
    }

    /// 首次在后台模式关掉最后一个窗口时发送一次性系统通知并落盘 `tray_hint_shown`。
    pub fn maybe_send_tray_hint(&mut self, cx: &mut Context<Self>) {
        let first_time = self
            .core
            .settings
            .lock()
            .map(|mut s| {
                let first = s.mark_tray_hint_shown();
                if first {
                    let _ = s.save_to(&self.core.paths.settings_file());
                }
                first
            })
            .unwrap_or(false);
        if !first_time {
            return;
        }
        self.refresh_settings(cx);
        let ports: Vec<String> = self
            .core
            .connections
            .lock()
            .map(|c| c.keys().cloned().collect())
            .unwrap_or_default();
        let body = format_tray_hint_body(&ports);
        self.diagnostics.record(
            "info",
            "tray",
            "tray.first_hide_hint",
            json!({ "connected_ports": ports.len() }),
        );
        self.notify_system("tray-hint", "NeoSerial 仍在后台运行", &body, cx);
    }

    /// 发送原生 Windows 系统通知（优先 GPUI WinRT Toast，未启用时在托盘可见时降级为气球）。
    pub fn notify_system(&self, tag: &str, title: &str, body: &str, cx: &mut App) {
        if self.system_notifications_enabled {
            cx.show_system_notification(SystemNotification {
                tag: tag.to_string().into(),
                title: title.to_string().into(),
                body: body.to_string().into(),
                actions: Vec::new(),
            });
        } else if let Some(tray) = &self.tray {
            tray.show_balloon(title.to_string(), body.to_string());
        }
    }

    /// 采集脱敏宿主环境信息（OS、PerMonitorV2 DPI、显示器缩放、DXGI 显卡/WARP、后台任务）。
    pub fn collect_host_environment(&self, cx: &App) -> HostEnvironmentInfo {
        let displays: Vec<DisplayDiagInfo> = cx
            .displays()
            .into_iter()
            .enumerate()
            .map(|(index, d)| {
                let bounds = d.bounds();
                DisplayDiagInfo {
                    index,
                    width: f32::from(bounds.size.width).round().max(0.0) as u32,
                    height: f32::from(bounds.size.height).round().max(0.0) as u32,
                    scale_factor: 0.0,
                }
            })
            .collect();
        let mut tasks = vec!["core-event-pump".to_string(), "diagnostics-writer".to_string()];
        if self.tray.is_some() {
            tasks.push("win32-tray-loop".into());
        }
        if self.single_instance.is_some() {
            tasks.push("single-instance-pipe".into());
        }
        if self
            .core
            .mcp_port
            .lock()
            .ok()
            .and_then(|p| *p)
            .is_some()
        {
            tasks.push("mcp-http-server".into());
        }
        crate::host::sysinfo::collect_environment_info(
            "gpui-dev",
            &self.instance_id,
            self.tray_active(),
            displays,
            tasks,
        )
    }

    /// 弹出原生保存对话框并导出脱敏诊断包（供托盘零窗入口复用）。
    pub fn export_diagnostics_via_dialog(
        &self,
        notify_os: bool,
        cx: &mut Context<Self>,
    ) {
        let env_info = self.collect_host_environment(cx);
        let core = Arc::clone(&self.core);
        let diagnostics = Arc::clone(&self.diagnostics);
        let live_windows = self.host.live_window_labels();
        let wakeups = self.event_wakeups;
        let processed = self.events_processed;
        let initial_dir = core.paths.local_dir.clone();
        let _ = std::fs::create_dir_all(&initial_dir);

        let picker = crate::host::dialog::save_file_async(SaveFileRequest {
            title: "导出 NeoSerial 脱敏诊断文件".into(),
            initial_dir: Some(initial_dir),
            default_name: Some(default_diagnostics_filename()),
            default_ext: Some("json".into()),
            filters: vec![
                FileFilter::new("JSON 诊断文件 (*.json)", "*.json"),
                FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        });

        cx.spawn(async move |this, cx| {
            let picked = picker.recv().await.ok().and_then(|r| r.ok()).flatten();
            let Some(mut dest) = picked else {
                return;
            };
            if dest.extension().is_none() {
                dest.set_extension("json");
            }
            let dest_for_work = dest.clone();
            let core_work = Arc::clone(&core);
            let res = core
                .runtime
                .spawn_blocking(move || {
                    diagnostics.export_bundle(
                        &dest_for_work,
                        &core_work,
                        &env_info,
                        &live_windows,
                        wakeups,
                        processed,
                    )
                })
                .await
                .map_err(|e| format!("导出诊断任务异常: {e}"))
                .and_then(|r| r);

            if notify_os {
                let _ = this.update(cx, |hub, cx| match res {
                    Ok(()) => {
                        let name = dest
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| "diagnostics.json".into());
                        hub.notify_system(
                            "diag-export",
                            "诊断文件已导出",
                            &format!("已保存脱敏诊断报告：{name}"),
                            cx,
                        );
                    }
                    Err(err) => {
                        hub.notify_system("diag-export", "导出诊断文件失败", &err, cx);
                    }
                });
            }
        })
        .detach();
    }

    // -----------------------------------------------------------------------
    // GPUI 独立更新客户端控制方法
    // -----------------------------------------------------------------------

    fn schedule_automatic_update_check(&mut self, cx: &mut Context<Self>) {
        self._updater_auto_task = None;
        if !self.core.policy.updates_enabled {
            return;
        }
        let current = env!("CARGO_PKG_VERSION");
        if !updater::check_due(&self.settings.updater, current, updater::now_ms()) {
            return;
        }
        let epoch = self.updater_epoch;
        self._updater_auto_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(5))
                .await;
            let _ = this.update(cx, |hub, cx| {
                if hub.updater_epoch != epoch || !hub.core.policy.updates_enabled {
                    return;
                }
                hub.run_automatic_update_check(cx);
            });
        }));
    }

    fn run_automatic_update_check(&mut self, cx: &mut Context<Self>) {
        if !self.core.policy.updates_enabled
            || matches!(
                self.updater_state,
                UpdaterUiState::Checking
                    | UpdaterUiState::Downloading { .. }
                    | UpdaterUiState::Installing
            )
        {
            return;
        }
        let current = env!("CARGO_PKG_VERSION").to_string();
        let now = updater::now_ms();
        if !updater::check_due(&self.settings.updater, &current, now) {
            return;
        }
        let attempt_patch = updater::automatic_attempt_patch(&self.settings.updater, &current, now);
        let cfg = self.updater_config.clone();
        let core = Arc::clone(&self.core);
        let epoch = self.updater_epoch;
        self.diagnostics
            .record("info", "updater", "updater.auto_check_started", json!({}));

        cx.spawn(async move |this, cx| {
            let _ = core
                .runtime
                .spawn(neoserial_core::services::config::patch_settings(
                    Arc::clone(&core),
                    attempt_patch,
                ))
                .await;
            let checked = core
                .runtime
                .spawn(async move { updater::check_gpui_update(&cfg, &current).await })
                .await
                .ok()
                .and_then(|r| r.ok());
            let Some(resolved) = checked else {
                // 自动检查网络错误保持静默（与原 UpdateReminder 一致）
                return;
            };
            let still_valid = this
                .read_with(cx, |hub, _| {
                    hub.updater_epoch == epoch && hub.settings.updater.auto_check
                })
                .unwrap_or(false);
            if !still_valid {
                return;
            }
            let info = resolved.as_ref().map(ResolvedGpuiUpdate::info);
            let patch = updater::result_patch(
                env!("CARGO_PKG_VERSION"),
                updater::now_ms(),
                info.as_ref(),
            );
            let _ = core
                .runtime
                .spawn(neoserial_core::services::config::patch_settings(
                    Arc::clone(&core),
                    patch,
                ))
                .await;
            let _ = this.update(cx, |hub, cx| {
                if hub.updater_epoch != epoch || !hub.settings.updater.auto_check {
                    return;
                }
                hub.updater_resolved = resolved.clone();
                if let Some(u) = resolved {
                    hub.updater_release_notes = u.notes;
                    hub.updater_state = UpdaterUiState::Available { version: u.version };
                }
                cx.emit(HubNotification::UpdaterChanged);
                cx.notify();
            });
        })
        .detach();
    }

    /// 手动检查更新（来自设置 → 关于页）。
    pub fn check_for_updates_manual(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.updater_state,
            UpdaterUiState::Checking
                | UpdaterUiState::Downloading { .. }
                | UpdaterUiState::Installing
        ) {
            return;
        }
        if !self.core.policy.updates_enabled {
            self.updater_state =
                UpdaterUiState::Error("开发隔离版默认禁用自动更新检查".into());
            cx.emit(HubNotification::UpdaterChanged);
            cx.notify();
            return;
        }
        self.updater_epoch += 1;
        let epoch = self.updater_epoch;
        self.updater_manual_override = true;
        self._updater_flash_task = None;
        self.updater_state = UpdaterUiState::Checking;
        cx.emit(HubNotification::UpdaterChanged);
        cx.notify();

        let cfg = self.updater_config.clone();
        let core = Arc::clone(&self.core);
        let current = env!("CARGO_PKG_VERSION").to_string();
        self.diagnostics
            .record("info", "updater", "updater.manual_check", json!({}));

        cx.spawn(async move |this, cx| {
            let res = core
                .runtime
                .spawn(async move { updater::check_gpui_update(&cfg, &current).await })
                .await
                .map_err(|e| format!("更新检查任务异常: {e}"))
                .and_then(|r| r);

            match res {
                Ok(resolved) => {
                    let info = resolved.as_ref().map(ResolvedGpuiUpdate::info);
                    let patch = updater::result_patch(
                        env!("CARGO_PKG_VERSION"),
                        updater::now_ms(),
                        info.as_ref(),
                    );
                    let _ = core
                        .runtime
                        .spawn(neoserial_core::services::config::patch_settings(
                            Arc::clone(&core),
                            patch,
                        ))
                        .await;
                    let _ = this.update(cx, |hub, cx| {
                        if hub.updater_epoch != epoch {
                            return;
                        }
                        hub.updater_resolved = resolved.clone();
                        match resolved {
                            Some(u) => {
                                hub.updater_release_notes = u.notes;
                                hub.updater_state =
                                    UpdaterUiState::Available { version: u.version };
                            }
                            None => {
                                hub.updater_release_notes.clear();
                                hub.flash_updater_latest(cx);
                            }
                        }
                        cx.emit(HubNotification::UpdaterChanged);
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |hub, cx| {
                        if hub.updater_epoch != epoch {
                            return;
                        }
                        hub.diagnostics.record(
                            "warn",
                            "updater",
                            "updater.check_failed",
                            json!({ "error": err }),
                        );
                        hub.updater_state = UpdaterUiState::Error(err);
                        cx.emit(HubNotification::UpdaterChanged);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// 下载、验签（Minisign + SHA-256）并安装已发现的 GPUI 更新包（失败自动回滚）。
    pub fn download_and_install_update(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.updater_state, UpdaterUiState::Available { .. }) {
            return;
        }
        if !self.core.policy.updates_enabled {
            self.updater_state = UpdaterUiState::Error("开发隔离版禁止执行更新安装".into());
            cx.emit(HubNotification::UpdaterChanged);
            cx.notify();
            return;
        }
        self.updater_epoch += 1;
        let epoch = self.updater_epoch;
        self.updater_manual_override = true;
        self.updater_state = UpdaterUiState::Checking;
        cx.emit(HubNotification::UpdaterChanged);
        cx.notify();

        let cfg = self.updater_config.clone();
        let core = Arc::clone(&self.core);
        let staging_dir = core.paths.updater_staging_dir();
        let current = env!("CARGO_PKG_VERSION").to_string();

        cx.spawn(async move |this, cx| {
            let cfg_check = cfg.clone();
            let resolved = match core
                .runtime
                .spawn(async move { updater::check_gpui_update(&cfg_check, &current).await })
                .await
                .map_err(|e| format!("检查更新失败: {e}"))
                .and_then(|r| r)
            {
                Ok(Some(u)) => u,
                Ok(None) => {
                    let _ = this.update(cx, |hub, cx| {
                        if hub.updater_epoch == epoch {
                            hub.flash_updater_latest(cx);
                            cx.emit(HubNotification::UpdaterChanged);
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(err) => {
                    let _ = this.update(cx, |hub, cx| {
                        if hub.updater_epoch == epoch {
                            hub.updater_state = UpdaterUiState::Error(err);
                            cx.emit(HubNotification::UpdaterChanged);
                            cx.notify();
                        }
                    });
                    return;
                }
            };

            let (prog_tx, prog_rx) = async_channel::bounded::<DownloadProgress>(32);
            let prog_task = cx.spawn({
                let this_prog = this.clone();
                async move |cx| {
                    while let Ok(p) = prog_rx.recv().await {
                        let ok = this_prog.update(cx, |hub, cx| {
                            if hub.updater_epoch != epoch {
                                return;
                            }
                            match p {
                                DownloadProgress::Started { total_bytes } => {
                                    hub.updater_state = UpdaterUiState::Downloading {
                                        downloaded: 0,
                                        total: total_bytes,
                                    };
                                }
                                DownloadProgress::Chunk {
                                    downloaded,
                                    total_bytes,
                                } => {
                                    hub.updater_state = UpdaterUiState::Downloading {
                                        downloaded,
                                        total: total_bytes,
                                    };
                                }
                                DownloadProgress::Finished { total_bytes } => {
                                    hub.updater_state = UpdaterUiState::Downloading {
                                        downloaded: total_bytes,
                                        total: total_bytes,
                                    };
                                }
                            }
                            cx.emit(HubNotification::UpdaterChanged);
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

            let verified = core
                .runtime
                .spawn(async move {
                    updater::download_and_verify_update(&cfg, &resolved, &staging_dir, |p| {
                        let _ = prog_tx.try_send(p);
                    })
                    .await
                })
                .await
                .map_err(|e| format!("下载更新任务异常: {e}"))
                .and_then(|r| r);
            drop(prog_task);

            let verified = match verified {
                Ok(v) => v,
                Err(err) => {
                    let _ = this.update(cx, |hub, cx| {
                        if hub.updater_epoch == epoch {
                            hub.diagnostics.record(
                                "error",
                                "updater",
                                "updater.verify_or_download_failed",
                                json!({ "error": err }),
                            );
                            hub.updater_state = UpdaterUiState::Error(err);
                            cx.emit(HubNotification::UpdaterChanged);
                            cx.notify();
                        }
                    });
                    return;
                }
            };

            let _ = this.update(cx, |hub, cx| {
                hub.updater_state = UpdaterUiState::Installing;
                cx.emit(HubNotification::UpdaterChanged);
                cx.notify();
            });

            let install_res: Result<PathBuf, String> = core
                .runtime
                .spawn_blocking(move || match verified.kind {
                    UpdateAssetKind::PortableExe => {
                        let current_exe = std::env::current_exe()
                            .map_err(|e| format!("无法定位当前可执行文件: {e}"))?;
                        let applied =
                            updater::apply_portable_exe_update(&current_exe, &verified.path)?;
                        Ok(applied.target_exe)
                    }
                    UpdateAssetKind::Installer => {
                        std::process::Command::new(&verified.path)
                            .spawn()
                            .map_err(|e| format!("启动已验签安装程序失败: {e}"))?;
                        Ok(verified.path)
                    }
                })
                .await
                .map_err(|e| format!("安装更新任务异常: {e}"))
                .and_then(|r| r);

            match install_res {
                Ok(relaunch_exe) => {
                    let _ = this.update(cx, |hub, cx| {
                        hub.diagnostics.record(
                            "info",
                            "updater",
                            "updater.installed_relaunching",
                            json!({ "kind": format!("{:?}", verified.kind) }),
                        );
                        hub.quit_requested = true;
                        hub.shutdown();
                        if verified.kind == UpdateAssetKind::PortableExe {
                            spawn_relaunch_after_exit(&relaunch_exe);
                        }
                        cx.quit();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |hub, cx| {
                        hub.diagnostics.record(
                            "error",
                            "updater",
                            "updater.install_failed",
                            json!({ "error": err }),
                        );
                        hub.updater_state = UpdaterUiState::Error(err);
                        cx.emit(HubNotification::UpdaterChanged);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// 持久化更新偏好（自动检查 / 忽略版本 / 7 天暂缓提醒），失败回滚并报告错误。
    pub fn update_updater_preferences(
        &mut self,
        patch: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.updater_saving_pref {
            return;
        }
        self.updater_saving_pref = true;
        self.updater_pref_error = None;
        self.updater_epoch += 1;
        cx.emit(HubNotification::UpdaterChanged);
        cx.notify();

        let core = Arc::clone(&self.core);
        cx.spawn(async move |this, cx| {
            let res = core
                .runtime
                .spawn(neoserial_core::services::config::patch_settings(
                    Arc::clone(&core),
                    patch,
                ))
                .await
                .map_err(|e| format!("保存更新设置异常: {e}"))
                .and_then(|r| r);
            let _ = this.update(cx, |hub, cx| {
                hub.updater_saving_pref = false;
                match res {
                    Ok(_) => {
                        hub.refresh_settings(cx);
                        hub.updater_pref_error = None;
                        hub.schedule_automatic_update_check(cx);
                    }
                    Err(err) => {
                        hub.updater_pref_error = Some(format!("保存更新设置失败: {err}"));
                    }
                }
                cx.emit(HubNotification::UpdaterChanged);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn snooze_update_version(&mut self, version: &str, cx: &mut Context<Self>) {
        self.update_updater_preferences(updater::snooze_patch(version, updater::now_ms()), cx);
    }

    pub fn ignore_update_version(&mut self, version: &str, cx: &mut Context<Self>) {
        self.update_updater_preferences(updater::ignore_patch(version), cx);
    }

    pub fn set_update_auto_check(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.update_updater_preferences(updater::auto_check_patch(enabled), cx);
    }

    fn flash_updater_latest(&mut self, cx: &mut Context<Self>) {
        self.updater_state = UpdaterUiState::Idle { latest: true };
        self._updater_flash_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |hub, cx| {
                if hub.updater_state == (UpdaterUiState::Idle { latest: true }) {
                    hub.updater_state = UpdaterUiState::Idle { latest: false };
                    cx.emit(HubNotification::UpdaterChanged);
                    cx.notify();
                }
            });
        }));
    }

    fn load_manuals(&mut self, cx: &mut Context<Self>) {
        let cfg = &self.settings.command_index;
        self.manual_load = None;
        self.manual_error = None;
        // 即使关闭 suggest_enabled 也保留缓存文档列表，方便设置页查看与管理已缓存手册
        let disabled = cfg.disabled_doc_ids.clone();
        let file = self.core.paths.command_index_file();
        let job = self.core.runtime.spawn_blocking(move || {
            let cache = neoserial_core::config::command_index::CommandIndexCache::load_from(&file);
            ManualIndex::build(cache, &disabled)
        });
        self.manual_load = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |hub, cx| {
                match result {
                    Ok(index) => hub.manuals = index,
                    Err(err) => hub.manual_error = Some(format!("加载指令库失败：{err}")),
                }
                cx.emit(HubNotification::ManualReady);
            });
        }));
    }

    pub fn next_window_label(&self) -> String {
        let n = self.next_win_seq.fetch_add(1, Ordering::SeqCst);
        format!("win-{n}")
    }

    pub fn display_ui(&self) -> &UiSettings {
        self.preview_ui.as_ref().unwrap_or(&self.settings.ui)
    }

    pub fn previewing_encoding(&self) -> bool {
        self.preview["ui"].get("text_encoding").is_some()
    }

    pub fn preview_settings(&mut self, patch: serde_json::Value, cx: &mut Context<Self>) {
        if self.preview == patch {
            return;
        }
        let notify = self.preview["ui"] != patch["ui"];
        self.preview = patch;
        self.resolve_appearance(cx);
        if notify {
            cx.emit(HubNotification::AppearanceChanged);
        }
    }

    pub fn preview_palette(&mut self, palette: Option<CustomThemePalette>, cx: &mut Context<Self>) {
        self.editor_palette = palette;
        self.resolve_appearance(cx);
    }

    fn resolve_appearance(&mut self, cx: &mut Context<Self>) {
        let overlay = self.settings.apply_patch(&self.preview).ok();
        self.preview_ui = overlay
            .as_ref()
            .filter(|_| self.preview.get("ui").is_some())
            .map(|s| s.ui.clone());
        let presets = &overlay.as_ref().unwrap_or(&self.settings).presets;
        let (key, colors) = if let Some(custom) = &self.editor_palette {
            ("custom", custom.to_vars_map())
        } else {
            (
                presets.theme.as_str(),
                presets.custom_theme.clone().into_iter().collect(),
            )
        };
        let shown = crate::theme::NeoThemeState::global(cx);
        if shown.active_key != key || shown.custom_vars != colors {
            crate::theme::apply_neo_theme(key, Some(&colors), cx);
        }
    }

    /// 以锁内的最新配置为准，避免更晚返回的旧后台任务覆盖其他窗口刚提交的字段。
    pub fn refresh_settings(&mut self, cx: &mut Context<Self>) {
        if let Ok(next) = neoserial_core::services::config::get_settings(&self.core) {
            let reload = next.command_index.disabled_doc_ids
                != self.settings.command_index.disabled_doc_ids
                || next.command_index.suggest_enabled
                    != self.settings.command_index.suggest_enabled;
            let prev_bg = self.last_background_mode;
            let next_bg = next.ui.background_mode;
            self.last_background_mode = next_bg;
            self.settings = next;
            if reload {
                self.load_manuals(cx);
            }
            if !self.updater_manual_override {
                self.updater_state = derive_updater_state_from_settings(
                    &self.settings.updater,
                    env!("CARGO_PKG_VERSION"),
                );
                self.updater_release_notes =
                    if matches!(self.updater_state, UpdaterUiState::Available { .. }) {
                        self.settings.updater.release_notes.clone()
                    } else {
                        String::new()
                    };
                cx.emit(HubNotification::UpdaterChanged);
            }
            self.resolve_appearance(cx);
            self.sync_tray_snapshot();
            // 后台模式在零串口窗口状态下被关闭（如经 MCP patch_settings）：
            // 托盘移除后若不补窗会变成隐身进程，自动拉起一个空白串口窗口（对齐原版 tray.rs）。
            if prev_bg && !next_bg && self.tray.is_some() && self.serial_windows.is_empty() {
                self.diagnostics.record(
                    "info",
                    "tray",
                    "tray.disabled_with_zero_windows_reopening",
                    json!({}),
                );
                cx.defer(|cx| focus_any_or_create_serial_window(cx));
            }
        }
    }

    pub fn register_window(&self, label: &str) {
        self.host.register_window(label);
    }

    pub fn unregister_window(&self, label: &str) {
        self.host.unregister_window(label);
    }

    pub fn register_serial_window(&mut self, label: &str, handle: AnyWindowHandle) {
        self.host.register_window(label);
        if is_serial_window_label(label) {
            self.serial_windows.insert(label.to_string(), handle);
            self.diagnostics.record(
                "info",
                "window",
                "window.opened",
                json!({ "label": label, "live_count": self.serial_windows.len() }),
            );
            self.sync_tray_snapshot();
        }
    }

    pub fn unregister_serial_window(&mut self, label: &str) {
        self.host.unregister_window(label);
        if self.serial_windows.remove(label).is_some() {
            self.diagnostics.record(
                "info",
                "window",
                "window.closed",
                json!({ "label": label, "live_count": self.serial_windows.len() }),
            );
            self.sync_tray_snapshot();
        }
    }

    pub fn serial_window_handle(&self, label: &str) -> Option<AnyWindowHandle> {
        self.serial_windows.get(label).copied()
    }

    pub fn preferred_serial_window(&self) -> Option<(String, AnyWindowHandle)> {
        if let Some(&h) = self.serial_windows.get("main") {
            return Some(("main".into(), h));
        }
        let mut keys: Vec<&String> = self.serial_windows.keys().collect();
        keys.sort();
        keys.first()
            .and_then(|k| self.serial_windows.get(*k).map(|&h| ((*k).clone(), h)))
    }

    /// 进程退出时显式移除托盘、停止单实例监听、断开连接、刷完文件日志、注销 registry 并优雅关闭 `tokio` 与诊断线程。
    pub fn shutdown(&mut self) {
        let Some(rt) = self.runtime.take() else {
            return;
        };
        self._pump_task = None;
        self._single_inst_task = None;
        self._tray_task = None;
        self._updater_auto_task = None;
        self._updater_flash_task = None;

        let conn_count = self
            .core
            .connections
            .lock()
            .map(|c| c.len())
            .unwrap_or(0);
        self.diagnostics.record(
            "info",
            "app",
            "app.shutdown",
            json!({
                "remaining_connections": conn_count,
                "remaining_windows": self.serial_windows.len(),
            }),
        );

        if let Some(mut tray) = self.tray.take() {
            tray.shutdown();
        }
        if let Some(mut si) = self.single_instance.take() {
            si.shutdown();
        }
        if let Err(e) = self.scripts.flush(&self.core) {
            eprintln!("退出前保存快捷指令失败：{e}");
        }
        cleanup_and_shutdown(&self.core);
        rt.shutdown_timeout(Duration::from_secs(2));
        self.diagnostics.shutdown();
    }

    fn handle_core_event(&mut self, event: CoreEvent, cx: &mut Context<Self>) {
        match event {
            CoreEvent::Window { label, event } => {
                cx.emit(HubNotification::Window { label, event });
            }
            CoreEvent::Global(global) => {
                match &global {
                    GlobalEvent::SettingsChanged => self.refresh_settings(cx),
                    GlobalEvent::LoggingChanged(status) => {
                        self.logging_status = status.clone();
                    }
                    GlobalEvent::SendHistoryChanged(items) => {
                        // 并发写入的通知可能乱序，以当前进程内已经提交的最新列表为准。
                        self.send_history =
                            neoserial_core::services::command_index::send_history_load(&self.core)
                                .unwrap_or_else(|_| items.clone());
                    }
                    GlobalEvent::McpConnectionsChanged => {
                        if let Ok(list) =
                            neoserial_core::services::connection::get_mcp_only_connections(
                                &self.core,
                            )
                        {
                            self.mcp_only_connections = list;
                        }
                        self.sync_tray_snapshot();
                    }
                    GlobalEvent::McpCall(rec) => {
                        if self.mcp_call_log.len() >= 200 {
                            self.mcp_call_log.remove(0);
                        }
                        self.mcp_call_log.push(rec.clone());
                    }
                    GlobalEvent::McpCallLogCleared => {
                        self.mcp_call_log.clear();
                    }
                    GlobalEvent::McpActivity(state) => {
                        if self.mcp_activity.as_ref().is_some_and(|previous| {
                            previous.running == state.running
                                && previous.activity.revision >= state.activity.revision
                        }) {
                            return;
                        }
                        self.mcp_activity = Some(state.clone());
                    }
                    GlobalEvent::CommandIndexChanged => self.load_manuals(cx),
                    GlobalEvent::SequenceChanged { source } => {
                        if source != "gpui" && !self.scripts.dirty() {
                            self.scripts = ScriptDraft::load(&self.core);
                            cx.emit(HubNotification::ScriptsChanged {
                                source: source.clone(),
                                structure: true,
                            });
                        }
                    }
                }
                cx.emit(HubNotification::Global(global));
            }
        }
    }
}

impl Drop for AppHub {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 等待当前进程退出后按精确路径重启新替换的可执行文件（避免重命名旧 exe 后误启 `.bak`）。
fn spawn_relaunch_after_exit(exe_path: &std::path::Path) {
    let pid = std::process::id();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = r#"
            $p = [int]$env:NEOSERIAL_RELAUNCH_PID
            $exe = $env:NEOSERIAL_RELAUNCH_EXE
            for ($i = 0; $i -lt 200; $i++) {
                if (-not (Get-Process -Id $p -ErrorAction SilentlyContinue)) { break }
                Start-Sleep -Milliseconds 100
            }
            if (Test-Path -LiteralPath $exe) {
                Start-Process -FilePath $exe
            }
        "#;
        let _ = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script])
            .env("NEOSERIAL_RELAUNCH_PID", pid.to_string())
            .env("NEOSERIAL_RELAUNCH_EXE", exe_path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, exe_path);
    }
}

fn derive_updater_state_from_settings(
    settings: &neoserial_core::config::settings::UpdaterSettings,
    current_version: &str,
) -> UpdaterUiState {
    if settings.checked_version == current_version
        && !settings.available_version.is_empty()
        && settings.available_version != current_version
    {
        UpdaterUiState::Available {
            version: settings.available_version.clone(),
        }
    } else {
        UpdaterUiState::Idle { latest: false }
    }
}

/// 托盘左键 / 二次启动唤醒 / 点击系统通知：优先激活 `main` 或首个串口窗口；零窗口时新建空白窗。
pub fn focus_any_or_create_serial_window(cx: &mut App) {
    let Some(global) = cx.try_global::<GlobalAppHub>() else {
        return;
    };
    let hub = global.0.clone();
    if let Some((_label, handle)) = hub.read(cx).preferred_serial_window() {
        if handle.update(cx, |_, w, _| w.activate_window()).is_ok() {
            return;
        }
    }
    let label = if hub.read(cx).serial_window_handle("main").is_none() {
        "main".to_string()
    } else {
        hub.read(cx).next_window_label()
    };
    crate::views::serial_window::open_serial_window(label, cx);
}

/// 托盘端口菜单点击：无窗口连接开新窗接管，已有窗口则切回并置顶该窗口。
pub fn activate_port_from_tray(port: &str, cx: &mut App) {
    let Some(global) = cx.try_global::<GlobalAppHub>() else {
        return;
    };
    let hub = global.0.clone();
    let found = {
        let core = &hub.read(cx).core;
        core.connections.lock().ok().and_then(|conns| {
            conns.get(port).map(|h| {
                (
                    h.baud,
                    h.rx_history.conn_id().map(str::to_owned),
                    h.window_label
                        .read()
                        .map(|l| l.clone())
                        .unwrap_or_default(),
                )
            })
        })
    };
    let Some((baud, conn_id, window_label)) = found else {
        return;
    };
    if is_detached_label(&window_label) {
        let label = if hub.read(cx).serial_window_handle("main").is_none() {
            "main".to_string()
        } else {
            hub.read(cx).next_window_label()
        };
        let target = McpOnlyConn {
            port: port.to_string(),
            baud,
            conn_id: conn_id.unwrap_or_default(),
        };
        crate::views::serial_window::open_serial_window_for_port(label, target, cx);
    } else if let Some(handle) = hub.read(cx).serial_window_handle(&window_label) {
        if handle.update(cx, |_, w, _| w.activate_window()).is_err() {
            focus_any_or_create_serial_window(cx);
        }
    } else {
        focus_any_or_create_serial_window(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoserial_core::buffer::log_line::{Dir, LogLine};

    fn line(seq: u64) -> Arc<LogLine> {
        let mut l = LogLine::new("00:00:00.000".into(), Dir::Rx, b"ok".to_vec(), &[], seq);
        l.seq = seq;
        Arc::new(l)
    }

    #[test]
    fn coalesces_adjacent_rx_lines_for_same_window_without_reordering_others() {
        let input = vec![
            CoreEvent::Window {
                label: "main".into(),
                event: WindowEvent::RxLines(vec![line(1), line(2)]),
            },
            CoreEvent::Window {
                label: "main".into(),
                event: WindowEvent::RxLines(vec![line(3)]),
            },
            CoreEvent::Window {
                label: "win-1".into(),
                event: WindowEvent::RxLines(vec![line(10)]),
            },
            CoreEvent::Global(GlobalEvent::SettingsChanged),
            CoreEvent::Window {
                label: "main".into(),
                event: WindowEvent::RxLines(vec![line(4)]),
            },
        ];

        let out = coalesce_core_events(input);
        assert_eq!(out.len(), 4);
        match &out[0] {
            CoreEvent::Window {
                label,
                event: WindowEvent::RxLines(batch),
            } => {
                assert_eq!(label, "main");
                assert_eq!(batch.len(), 3);
                assert_eq!(batch[2].seq, 3);
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(
            out[2],
            CoreEvent::Global(GlobalEvent::SettingsChanged)
        ));
    }

    #[test]
    fn host_bridge_tracks_window_lifecycle_and_background_mode() {
        let host = GpuiHostBridge::new(false);
        assert!(!host.window_exists("main"));
        host.register_window("main");
        assert!(host.window_exists("main"));
        assert_eq!(host.live_window_count(), 1);
        host.sync_background_mode(true);
        assert!(host.background_mode_flag());
        host.unregister_window("main");
        assert!(!host.window_exists("main"));
    }
}
