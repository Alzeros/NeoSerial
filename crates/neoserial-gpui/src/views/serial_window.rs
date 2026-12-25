//! 串口主窗口：连接、日志、发送区、业务侧栏与辅助窗口入口。
//! - 32px 无边框自定义 `TitleBar`（标题、版本、已连端口、右侧栏开关、`+` 新建多窗与 MCP 连接接管菜单、原生窗口控制）
//! - `ConnectionBar` + `SerialLogView`（含搜索栏/筛选诊断工具条/AI 引用） + `NotificationOverlay` + `BottomPanel` + 右侧 `McpCallLogView` + `StatusBar`
//! - 订阅 `AppHub` 强类型事件，驱动 `WindowLogBackfill` 历史回填、200ms 防抖差异 `patch_settings`、跨窗口防回声同步与 MCP 实时活动摘要。

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::Sizable as _;
use gpui_kit::gpui::{
    deferred, div, prelude::FluentBuilder as _, px, size, Animation, AnimationExt as _, App,
    AppContext as _, Bounds, Context, CursorStyle, Entity, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, TaskExt as _,
    Window, WindowBounds, WindowOptions,
};
use gpui_kit::open_window;
use neoserial_core::buffer::log_line::Dir;
use neoserial_core::config::settings::{DisplayMode, LineEnding, Settings, StopBits, TextEncoding};
use neoserial_core::connection::SerialErrorSource;
use neoserial_core::policy::tray::ConnPolicy;
use neoserial_core::services::connection::{attach_mcp_connection, McpOnlyConn};
use neoserial_core::ui_logic::log_retention::RetainedLogLine;
use neoserial_core::{GlobalEvent, WindowEvent};

use crate::app_hub::{GlobalAppHub, HubNotification};
use crate::components::motion::{
    ease_out_quad, lerp_f32, lerp_hsla, state_spring, with_page_enter, with_popover_enter,
    PopoverAnchor, DUR_COLLAPSE, DUR_TOAST,
};
use crate::components::neo_ui::neo_icon;
use crate::components::NeoTitleBar;
use crate::theme::NeoThemeState;

use super::bottom_panel::{BottomPanel, BottomPanelEvent};
use super::command_detail::{CommandDetail, FillCommand};
use super::connection_bar::{ConnectionBar, ConnectionBarEvent};
use super::data_processing::DataPanel;
use super::log_view::{LogRenderOptions, LogViewEvent, SerialLogView};
use super::mcp_call_log::McpCallLogView;
use super::notifications::NotificationOverlay;
use super::quick_commands::QuickCommands;
use super::settings::{self, Target};
use super::status_bar::{StatusBar, StatusBarEvent};

#[cfg(not(feature = "gpui-release"))]
use crate::dev_profile::DEV_PRODUCT_NAME as WINDOW_PRODUCT_NAME;
#[cfg(feature = "gpui-release")]
use crate::dev_profile::GPUI_PRODUCT_NAME as WINDOW_PRODUCT_NAME;

const TAKEOVER_DISMISS_DELAY: Duration = Duration::from_millis(250);

/// 主界面上直接拨动的开关快照（用于 200ms 防抖差异回写与跨窗口防回声）。
#[derive(Clone, Debug, PartialEq, Eq)]
struct OwnedToggles {
    display_mode: DisplayMode,
    line_ending: LineEnding,
    show_timestamp: bool,
    show_line_index: bool,
    log_send: bool,
    text_encoding: TextEncoding,
}

impl OwnedToggles {
    fn from_settings(s: &Settings) -> Self {
        Self {
            display_mode: s.ui.display_mode,
            line_ending: s.ui.line_ending,
            show_timestamp: s.ui.show_timestamp,
            show_line_index: s.ui.show_line_index,
            log_send: s.ui.log_send,
            text_encoding: s.ui.text_encoding,
        }
    }

    fn diff_patch(&self, base: &Self) -> Option<serde_json::Value> {
        let mut ui = serde_json::Map::new();
        if self.display_mode != base.display_mode {
            ui.insert(
                "display_mode".into(),
                serde_json::to_value(self.display_mode).unwrap_or_default(),
            );
        }
        if self.line_ending != base.line_ending {
            ui.insert(
                "line_ending".into(),
                serde_json::to_value(self.line_ending).unwrap_or_default(),
            );
        }
        if self.show_timestamp != base.show_timestamp {
            ui.insert(
                "show_timestamp".into(),
                serde_json::Value::Bool(self.show_timestamp),
            );
        }
        if self.show_line_index != base.show_line_index {
            ui.insert(
                "show_line_index".into(),
                serde_json::Value::Bool(self.show_line_index),
            );
        }
        if self.log_send != base.log_send {
            ui.insert("log_send".into(), serde_json::Value::Bool(self.log_send));
        }
        if self.text_encoding != base.text_encoding {
            ui.insert(
                "text_encoding".into(),
                serde_json::to_value(self.text_encoding).unwrap_or_default(),
            );
        }
        if ui.is_empty() {
            None
        } else {
            Some(serde_json::json!({ "ui": ui }))
        }
    }
}

/// 打开一个新的串口主窗口（用于主启动 `main` 及标题栏 `+` 新建多窗）。
pub fn open_serial_window(label: String, cx: &mut App) {
    open_serial_window_with_target(label, None, cx);
}

/// 打开新串口主窗口并直接接管指定后台/MCP 串口连接（供托盘端口菜单复用）。
pub fn open_serial_window_for_port(label: String, target: McpOnlyConn, cx: &mut App) {
    open_serial_window_with_target(label, Some(target), cx);
}

fn open_serial_window_with_target(label: String, target: Option<McpOnlyConn>, cx: &mut App) {
    let mut titlebar = NeoTitleBar::title_bar_options();
    titlebar.title = Some(if label == "main" {
        WINDOW_PRODUCT_NAME.into()
    } else {
        format!("{WINDOW_PRODUCT_NAME} ({label})").into()
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1240.0), px(780.0)),
            cx,
        ))),
        window_min_size: Some(size(px(1216.0), px(600.0))),
        titlebar: Some(titlebar),
        ..NeoTitleBar::window_options()
    };
    open_window(options, cx, move |window, cx| {
        cx.new(|cx| SerialWindow::new(label, target, window, cx))
    })
    .detach_and_log_err(cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Quick,
    Data,
    Manual,
    Mcp,
}

impl SidebarTab {
    fn index(self) -> usize {
        match self {
            Self::Quick => 0,
            Self::Data => 1,
            Self::Manual => 2,
            Self::Mcp => 3,
        }
    }
}

#[cfg(all(test, windows))]
mod m05_test;
#[cfg(all(test, windows))]
mod mcp_close_test;
#[cfg(all(test, windows))]
mod shared_test;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExitPrompt {
    agents: Vec<String>,
    unsaved: bool,
    first_mcp_close: bool,
}

pub struct SerialWindow {
    window_label: String,
    current_port: Option<String>,
    connection_bar: Entity<ConnectionBar>,
    pub(super) log_view: Entity<SerialLogView>,
    pub(super) bottom_panel: Entity<BottomPanel>,
    status_bar: Entity<StatusBar>,
    notifications: Entity<NotificationOverlay>,
    mcp_call_log: Entity<McpCallLogView>,
    pub(super) quick: Entity<QuickCommands>,
    data: Option<Entity<DataPanel>>,
    manual: Entity<CommandDetail>,
    sidebar_tab: SidebarTab,
    sidebar_tab_epoch: u64,
    sidebar_tab_dir: f32,
    sidebar_open: bool,
    sidebar_closing: bool,
    sidebar_animate_open: bool,
    _sidebar_close_task: Option<Task<()>>,
    sidebar_width: f32,
    resizing_sidebar: bool,
    always_on_top: bool,
    shared_mode_warning: Option<String>,
    _shared_warn_task: Option<Task<()>>,
    takeover_menu_open: bool,
    takeover_trigger_hovered: bool,
    takeover_menu_hovered: bool,
    takeover_dismiss_task: Option<Task<()>>,
    exit_prompt: Option<ExitPrompt>,
    released: bool,
    toggles: OwnedToggles,
    last_persisted: OwnedToggles,
    _flush_toggles_task: Option<Task<()>>,
    _notice_clock_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl SerialWindow {
    fn dismiss_takeover_menu(&mut self) {
        self.takeover_menu_open = false;
        self.takeover_menu_hovered = false;
        self.takeover_dismiss_task = None;
    }

    fn update_takeover_dismiss(&mut self, cx: &mut Context<Self>) {
        if self.takeover_trigger_hovered || self.takeover_menu_hovered || !self.takeover_menu_open {
            self.takeover_dismiss_task = None;
        } else if self.takeover_dismiss_task.is_none() {
            // 浮层有独立热区，指针可以在进入菜单前短暂离开「＋」。
            self.takeover_dismiss_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TAKEOVER_DISMISS_DELAY).await;
                let _ = this.update(cx, |this, cx| {
                    this.dismiss_takeover_menu();
                    cx.notify();
                });
            }));
        }
    }

    #[cfg(all(test, windows))]
    pub(super) fn test_data_window(
        label: &str,
        w: &mut Window,
        cx: &mut App,
    ) -> (Entity<Self>, Entity<DataPanel>) {
        let view = cx.new(|cx| SerialWindow::new(label.into(), None, w, cx));
        view.update(cx, |s, cx| s.show_data(w, cx));
        let panel = view.read(cx).data.clone().unwrap();
        (view, panel)
    }

    pub(super) fn new(
        window_label: String,
        target: Option<McpOnlyConn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hub_entity = cx.global::<GlobalAppHub>().0.clone();
        let win_handle = window.window_handle();
        let (settings, core) = {
            hub_entity.update(cx, |hub, _| {
                hub.register_serial_window(&window_label, win_handle);
            });
            let hub = hub_entity.read(cx);
            (hub.settings.clone(), Arc::clone(&hub.core))
        };

        let toggles = OwnedToggles::from_settings(&settings);
        let connection_bar = cx.new(|cx| ConnectionBar::new(window_label.clone(), &settings, cx));
        let log_view = cx.new(|cx| SerialLogView::new(&settings.ui, window, cx));
        let bottom_panel =
            cx.new(|cx| BottomPanel::new(&settings.ui, window_label.clone(), window, cx));
        let status_bar = cx.new(|cx| StatusBar::new(settings.ui.log_dir_label == "full", cx));
        let notifications = cx.new(|_| NotificationOverlay::new());
        let mcp_call_log = cx.new(McpCallLogView::new);
        let quick = cx.new(|cx| QuickCommands::new(window_label.clone(), window, cx));
        let manual = cx.new(|cx| CommandDetail::new(window, cx));

        // 同步初始选中端口与参数摘要给状态栏与诊断工具条
        {
            let params = connection_bar.read(cx).current_params(cx);
            let summary = format_serial_summary(&params);
            log_view.update(cx, |lv, _| lv.set_settings_summary(&params.port, summary));
            bottom_panel.update(cx, |bp, cx| bp.select_logging_port(&params.port, cx));
            status_bar.update(cx, |sb, cx| sb.set_selected_port(params.port, cx));
        }

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &manual,
            window,
            |this, _, fill: &FillCommand, window, cx| {
                this.bottom_panel
                    .update(cx, |bp, cx| bp.fill_command(fill.0.clone(), window, cx));
            },
        ));

        // 1. 订阅进程级 AppHub 领域事件
        subs.push(cx.subscribe(
            &hub_entity,
            |this, _hub, note: &HubNotification, cx| match note {
                HubNotification::Window { label, event } if label == &this.window_label => {
                    this.handle_window_event(event.clone(), cx);
                }
                HubNotification::Global(global) => {
                    this.handle_global_event(global.clone(), cx);
                }
                HubNotification::ManualReady => {
                    this.manual.update(cx, |m, cx| m.reload(cx));
                    this.bottom_panel
                        .update(cx, |bp, cx| bp.refresh_suggestions(cx));
                }
                HubNotification::AppearanceChanged => this.sync_appearance(cx),
                HubNotification::UpdaterChanged => cx.notify(),
                _ => {}
            },
        ));

        // 2. 订阅连接栏事件
        subs.push(cx.subscribe(
            &connection_bar,
            |this, _, ev: &ConnectionBarEvent, cx| match ev {
                ConnectionBarEvent::Error { title, detail } => {
                    this.notifications.update(cx, |n, cx| {
                        n.notify_error(title.clone(), detail.clone(), cx)
                    });
                }
                ConnectionBarEvent::Notice(msg) => {
                    this.notifications
                        .update(cx, |n, cx| n.notify_success(msg.clone(), "", cx));
                }
                ConnectionBarEvent::BaudAddRequested => {
                    settings::open(Target::Baud, cx);
                }
                ConnectionBarEvent::ParamsChanged => {
                    this.sync_params_to_children(cx);
                }
                ConnectionBarEvent::AutoStatusChanged {
                    target,
                    connecting,
                    error,
                } => {
                    this.status_bar.update(cx, |sb, cx| {
                        sb.set_auto_status(target.clone(), *connecting, error.clone(), cx);
                    });
                }
            },
        ));

        // 3. 订阅日志视口事件
        subs.push(
            cx.subscribe(&log_view, |this, _, ev: &LogViewEvent, cx| match ev {
                LogViewEvent::Copied { lines, bytes } => {
                    this.notifications.update(cx, |n, cx| {
                        n.notify_success("日志已复制", format!("{lines} 行 · {bytes} 字节"), cx);
                    });
                }
                LogViewEvent::Success { title, detail } => {
                    this.notifications.update(cx, |n, cx| {
                        n.notify_success(title.clone(), detail.clone(), cx);
                    });
                }
                LogViewEvent::Error { title, detail } => {
                    this.notifications.update(cx, |n, cx| {
                        n.notify_error(title.clone(), detail.clone(), cx);
                    });
                }
                LogViewEvent::TogglePaused(paused) => {
                    this.bottom_panel
                        .update(cx, |bp, cx| bp.set_paused(*paused, cx));
                }
                LogViewEvent::Cleared => {}
            }),
        );

        // 4. 订阅底部发送与开关面板事件
        subs.push(cx.subscribe_in(
            &bottom_panel,
            window,
            |this, _, ev: &BottomPanelEvent, window, cx| match ev {
                BottomPanelEvent::ClearLogs => {
                    this.log_view.update(cx, |v, cx| v.clear(cx));
                }
                BottomPanelEvent::TogglePaused(paused) => {
                    this.log_view.update(cx, |v, cx| v.set_paused(*paused, cx));
                }
                BottomPanelEvent::OpenSearch => {
                    this.log_view.update(cx, |v, cx| v.open_search(window, cx));
                }
                BottomPanelEvent::ToggleLogTools => {
                    this.log_view.update(cx, |v, cx| v.toggle_tools(cx));
                }
                BottomPanelEvent::ToggleDisplayMode(mode) => {
                    this.toggles.display_mode = *mode;
                    this.sync_log_options_from_toggles(cx);
                    this.schedule_toggles_flush(cx);
                }
                BottomPanelEvent::ToggleShowTimestamp(v) => {
                    this.toggles.show_timestamp = *v;
                    this.sync_log_options_from_toggles(cx);
                    this.schedule_toggles_flush(cx);
                }
                BottomPanelEvent::ToggleShowLineIndex(v) => {
                    this.toggles.show_line_index = *v;
                    this.sync_log_options_from_toggles(cx);
                    this.schedule_toggles_flush(cx);
                }
                BottomPanelEvent::ToggleLogSend(v) => {
                    this.toggles.log_send = *v;
                    this.sync_log_options_from_toggles(cx);
                    this.schedule_toggles_flush(cx);
                }
                BottomPanelEvent::ToggleLineEnding(le) => {
                    this.toggles.line_ending = *le;
                    this.schedule_toggles_flush(cx);
                }
                BottomPanelEvent::CycleTextEncoding(enc) => {
                    this.toggles.text_encoding = *enc;
                    this.sync_log_options_from_toggles(cx);
                    this.schedule_toggles_flush(cx);
                }
                BottomPanelEvent::Error { title, detail } => {
                    this.notifications.update(cx, |n, cx| {
                        n.notify_error(title.clone(), detail.clone(), cx)
                    });
                }
                BottomPanelEvent::Success { title, detail } => {
                    this.notifications.update(cx, |n, cx| {
                        n.notify_success(title.clone(), detail.clone(), cx)
                    });
                }
            },
        ));

        // 4.5 订阅状态栏事件（按 mcp.auto_start && show_mcp_tab 路由到 MCP 日志或设置 → MCP）
        subs.push(
            cx.subscribe(&status_bar, |this, _, ev: &StatusBarEvent, cx| match ev {
                StatusBarEvent::OpenMcpLog => {
                    let s = &cx.global::<GlobalAppHub>().0.read(cx).settings;
                    if cx
                        .global::<GlobalAppHub>()
                        .0
                        .read(cx)
                        .core
                        .mcp
                        .port()
                        .is_some()
                        && s.ui.show_mcp_tab
                    {
                        this.sidebar_open = true;
                        this.sidebar_tab = SidebarTab::Mcp;
                        cx.notify();
                    } else {
                        settings::open(Target::Mcp, cx);
                    }
                }
            }),
        );

        // 5. 挂载时同步窗口已有连接（如后台模式恢复或 MCP 接管）
        let init_label = window_label.clone();
        let init_core = Arc::clone(&core);
        cx.spawn(async move |this, cx| {
            // 仅在新窗口仍存在时交接，失败时保持空窗并展示原因。
            if let Some(target) = target {
                let _ = this.update(cx, |win, cx| {
                    if let Err(err) = attach_mcp_connection(&init_core, &init_label, &target) {
                        win.notifications.update(cx, |n, cx| {
                            n.notify_error("接管 MCP 串口失败", err, cx);
                        });
                    }
                });
            }
            if let Ok(state) =
                neoserial_core::services::connection::get_window_conn_state(&init_core, &init_label)
            {
                let _ = this.update(cx, |win, cx| {
                    let token = win.log_view.read(cx).backfill.begin_initialize();
                    if let Some(tok) = token {
                        let paused = win.log_view.read(cx).paused;
                        let limits = win.log_view.read(cx).options.limits;
                        let req = win.log_view.update(cx, |lv, cx| {
                            let req =
                                lv.backfill
                                    .apply_initialize(tok, state.clone(), paused, limits);
                            lv.sync_after_backfill(cx);
                            req
                        });
                        if state.connected {
                            win.apply_connected_ui(true, state.port.clone(), state.baud, false, cx);
                        }
                        if let Some(req) = req {
                            win.run_history_backfill(req, cx);
                        }
                    }
                });
            }
        })
        .detach();

        // 6. 关窗时按策略释放本窗口连接并注销窗口记录
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |s, cx| s.request_close(false, w, cx))
                .unwrap_or(true)
        });
        // 代码主动 remove_window 时不会经过系统关闭回调。
        subs.push(cx.on_release(|s, cx| {
            if !s.released {
                if let Some(global) = cx.try_global::<GlobalAppHub>() {
                    let hub_entity = global.0.clone();
                    let (core, policy) = {
                        let hub = hub_entity.read(cx);
                        let policy = if hub.core.background_mode() {
                            ConnPolicy::DetachAll
                        } else {
                            ConnPolicy::ReleaseGuiKeepAgent
                        };
                        (Arc::clone(&hub.core), policy)
                    };
                    hub_entity.update(cx, |h, _| h.unregister_serial_window(&s.window_label));
                    neoserial_core::services::connection::release_window_connections(
                        &core,
                        &s.window_label,
                        policy,
                    );
                }
            }
        }));

        // 主窗口每 60s 刷新一次标题栏更新提醒（7 天暂缓期满无需重启即可重新出现）
        let notice_clock = if window_label == "main" {
            Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }))
        } else {
            None
        };

        let mut serial = Self {
            window_label,
            current_port: None,
            connection_bar,
            log_view,
            bottom_panel,
            status_bar,
            notifications,
            mcp_call_log,
            quick,
            data: None,
            manual,
            sidebar_tab: SidebarTab::Quick,
            sidebar_tab_epoch: 0,
            sidebar_tab_dir: 0.0,
            sidebar_open: true,
            sidebar_closing: false,
            sidebar_animate_open: false,
            _sidebar_close_task: None,
            sidebar_width: 510.0,
            resizing_sidebar: false,
            always_on_top: false,
            shared_mode_warning: None,
            _shared_warn_task: None,
            takeover_menu_open: false,
            takeover_trigger_hovered: false,
            takeover_menu_hovered: false,
            takeover_dismiss_task: None,
            exit_prompt: None,
            released: false,
            last_persisted: toggles.clone(),
            toggles,
            _flush_toggles_task: None,
            _notice_clock_task: notice_clock,
            _subs: subs,
        };
        serial.sync_appearance(cx);
        if let Some(error) = core
            .mcp
            .status()
            .error
            .filter(|_| !hub_entity.read(cx).switch_pending())
        {
            serial
                .notifications
                .update(cx, |n, cx| n.notify_error("MCP 未启动", error, cx));
        }
        cx.defer(|cx| {
            let hub = cx.global::<GlobalAppHub>().0.clone();
            hub.update(cx, |h, _| h.interface_ready());
        });
        serial
    }

    pub(super) fn request_close(
        &mut self,
        confirm: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.released {
            return true;
        }
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let core = hub.read(cx).core.clone();
        let last = hub.read(cx).host.live_window_count() == 1;
        let tray_active = hub.read(cx).tray_active();
        let agents = neoserial_core::services::connection::agent_connected_ports(&core);
        let background = core.background_mode();
        // 自动启动是下次启动的偏好，关窗影响取决于本次 MCP 是否真正监听。
        let first_mcp_close = last
            && !background
            && neoserial_core::get_mcp_status(&core).is_ok_and(|s| s.running)
            && core
                .settings
                .lock()
                .is_ok_and(|s| !s.mcp.background_prompt_answered);
        let plan = neoserial_core::policy::tray::close_plan(
            background,
            last,
            !agents.is_empty() || first_mcp_close,
        );
        if plan.tray_hint && !tray_active {
            // 无托盘宿主（如测试环境或托盘初始化失败）时保留最小化兜底，绝不留下无入口的隐身进程。
            self.exit_prompt = None;
            w.minimize_window();
            return false;
        }
        if last {
            if settings::saving(cx) {
                self.notifications.update(cx, |n, cx| {
                    n.notify_error("正在保存设置", "保存完成后再关闭窗口", cx)
                });
                return false;
            }
            if !plan.tray_hint {
                let reasons = ExitPrompt {
                    agents,
                    unsaved: settings::unsaved(cx),
                    first_mcp_close,
                };
                if (plan.confirm_exit || reasons.unsaved)
                    && !(confirm && self.exit_prompt.as_ref() == Some(&reasons))
                {
                    self.exit_prompt = Some(reasons);
                    cx.notify();
                    return false;
                }
            }
        }
        if last && hub.read(cx).scripts.dirty() {
            if let Err(error) = hub.update(cx, |h, _| h.scripts.flush(&core)) {
                self.notifications
                    .update(cx, |n, cx| n.notify_error("快捷指令尚未同步", error, cx));
                return false;
            }
        }
        self._flush_toggles_task = None;
        if let Some(patch) = self.toggles.diff_patch(&self.last_persisted) {
            if let Err(e) = neoserial_core::services::config::patch_settings_impl(&core, &patch) {
                self.notifications.update(cx, |n, cx| {
                    n.notify_error("保存窗口设置失败，再次关闭将放弃本次修改", e, cx)
                });
                self.last_persisted = self.toggles.clone();
                return false;
            }
            core.emit_global(GlobalEvent::SettingsChanged);
        }
        if confirm && first_mcp_close {
            // 只读配置目录下仍允许主动退出，下次启动会再次询问。
            if let Err(error) =
                neoserial_core::services::config::save_mcp_close_choice(&core, false)
            {
                hub.read(cx)
                    .diagnostics
                    .record_error("mcp.close_choice_failed", &error);
            }
        }
        self.released = true;
        self._subs.clear();
        self.log_view.update(cx, |lv, _| lv.backfill.dispose());
        hub.update(cx, |h, _| h.unregister_serial_window(&self.window_label));
        neoserial_core::services::connection::release_window_connections(
            &core,
            &self.window_label,
            plan.connections,
        );
        if last && !plan.tray_hint {
            settings::close_auxiliary(cx);
        }
        if plan.tray_hint && tray_active {
            hub.update(cx, |h, cx| h.maybe_send_tray_hint(cx));
        }
        true
    }

    fn keep_running_and_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let core = Arc::clone(&hub.read(cx).core);
        if let Err(error) = neoserial_core::services::config::save_mcp_close_choice(&core, true) {
            self.notifications.update(cx, |n, cx| {
                n.notify_error("开启后台运行失败", error, cx);
            });
            self.exit_prompt = None;
            cx.notify();
            return;
        }
        // 关窗前同步激活托盘，不等待异步设置事件，否则会走最小化兜底。
        hub.update(cx, |h, cx| h.refresh_settings(cx));
        self.exit_prompt = None;
        if self.request_close(false, w, cx) {
            w.remove_window();
        }
    }

    fn sync_appearance(&mut self, cx: &mut Context<Self>) {
        let hub = cx.global::<GlobalAppHub>().0.read(cx);
        let ui = hub.display_ui();
        let mut opts = LogRenderOptions::from_ui(ui);
        let files = ui.show_file_log_panel;
        opts.display_mode = self.toggles.display_mode;
        opts.show_timestamp = self.toggles.show_timestamp;
        opts.show_line_index = self.toggles.show_line_index;
        opts.show_dir_tag = self.toggles.log_send;
        if !hub.previewing_encoding() {
            opts.text_encoding = self.toggles.text_encoding;
        }
        self.status_bar
            .update(cx, |sb, cx| sb.set_dir_label_full(opts.dir_label_full, cx));
        self.bottom_panel.update(cx, |bp, cx| {
            bp.sync_global_toggles(
                opts.show_timestamp,
                opts.show_line_index,
                self.toggles.log_send,
                opts.text_encoding,
                files,
                cx,
            )
        });
        self.quick.update(cx, |_, cx| cx.notify());
        self.log_view
            .update(cx, |lv, cx| lv.apply_options(opts, cx));
        cx.notify();
    }

    fn sync_params_to_children(&self, cx: &mut Context<Self>) {
        let params = self.connection_bar.read(cx).current_params(cx);
        let summary = format_serial_summary(&params);
        self.log_view
            .update(cx, |lv, _| lv.set_settings_summary(&params.port, summary));
        let log_port = self
            .current_port
            .as_deref()
            .or_else(|| self.connection_bar.read(cx).auto_binding_port())
            .unwrap_or(&params.port)
            .to_owned();
        self.bottom_panel
            .update(cx, |bp, cx| bp.select_logging_port(&log_port, cx));
        self.status_bar
            .update(cx, |sb, cx| sb.set_selected_port(params.port, cx));
    }

    fn handle_window_event(&mut self, event: WindowEvent, cx: &mut Context<Self>) {
        match event {
            WindowEvent::LoggingChanged(status) => {
                let accepted = self
                    .bottom_panel
                    .update(cx, |bp, cx| bp.sync_logging_status(&status, cx));
                if let Some(err) = status.error.filter(|_| accepted) {
                    self.notifications.update(cx, |n, cx| {
                        n.notify_error("日志写入失败", err, cx);
                    });
                }
            }
            WindowEvent::RxLines(batch) => {
                let rows = batch.into_iter().map(RetainedLogLine::from_arc).collect();
                self.log_view.update(cx, |v, cx| v.receive_lines(rows, cx));
            }
            WindowEvent::TxLine(line) => {
                self.log_view.update(cx, |v, cx| {
                    v.receive_lines(vec![RetainedLogLine::from_arc(line)], cx)
                });
            }
            WindowEvent::ConnectionState(state) => {
                let paused = self.log_view.read(cx).paused;
                let limits = self.log_view.read(cx).options.limits;
                let (accepted, req) = self.log_view.update(cx, |v, cx| {
                    let before = v.backfill.version();
                    let req = v
                        .backfill
                        .on_connection_change(state.clone(), false, paused, limits);
                    let accepted = before != v.backfill.version();
                    if accepted {
                        v.sync_after_backfill(cx);
                    }
                    (accepted, req)
                });
                if !accepted {
                    return;
                }
                self.apply_connected_ui(
                    state.connected,
                    state.port.clone(),
                    state.baud_rate,
                    state.connected,
                    cx,
                );
                if let Some(req) = req {
                    self.run_history_backfill(req, cx);
                }
            }
            WindowEvent::AutoConnectChanged(binding) => {
                let target_port = binding.as_ref().map(|b| b.params.port.clone());
                self.connection_bar
                    .update(cx, |cb, cx| cb.sync_auto_connect_binding(binding, cx));
                self.sync_params_to_children(cx);
                let connecting = self.connection_bar.read(cx).is_auto_connecting();
                let err = self.connection_bar.read(cx).auto_error.clone();
                self.status_bar.update(cx, |sb, cx| {
                    sb.set_auto_status(target_port, connecting, err, cx);
                });
            }
            WindowEvent::RxUpdate(u) => {
                let (tx, rx) = self.log_view.update(cx, |lv, _| {
                    lv.backfill.update_bytes(Dir::Rx, &u.port, u.total);
                    (lv.backfill.tx_bytes, lv.backfill.rx_bytes)
                });
                self.status_bar
                    .update(cx, |sb, cx| sb.set_bytes(tx, rx, cx));
            }
            WindowEvent::TxUpdate(u) => {
                let (tx, rx) = self.log_view.update(cx, |lv, _| {
                    lv.backfill.update_bytes(Dir::Tx, &u.port, u.total);
                    (lv.backfill.tx_bytes, lv.backfill.rx_bytes)
                });
                self.status_bar
                    .update(cx, |sb, cx| sb.set_bytes(tx, rx, cx));
            }
            WindowEvent::ModemStatus(m) => {
                self.status_bar
                    .update(cx, |sb, cx| sb.set_modem_status(&m.port, m.cts, m.dsr, cx));
            }
            WindowEvent::FileSendProgress(p) => {
                self.bottom_panel
                    .update(cx, |bp, cx| bp.sync_file_send_progress(&p, cx));
            }
            WindowEvent::Error(err) => {
                // 自动重连期间的读错误静默写进状态栏，不刷屏弹错
                let auto_active = self.connection_bar.read(cx).has_auto_binding();
                if auto_active && matches!(err.source, SerialErrorSource::Read) {
                    let target = self
                        .connection_bar
                        .read(cx)
                        .auto_binding_port()
                        .map(str::to_string);
                    self.connection_bar
                        .update(cx, |cb, cx| cb.set_auto_error(err.message.clone(), cx));
                    self.status_bar.update(cx, |sb, cx| {
                        sb.set_auto_status(target, false, err.message, cx);
                    });
                } else {
                    self.notifications.update(cx, |n, cx| {
                        n.notify_error(format!("串口错误 · {}", err.port), err.message, cx);
                    });
                }
            }
            WindowEvent::SequenceProgress(p) => {
                self.quick.update(cx, |quick, cx| quick.progress(p, cx))
            }
            WindowEvent::SequenceDone(done) => self
                .quick
                .update(cx, |quick, cx| quick.done(done.aborted, cx)),
            WindowEvent::ConnectionMode(m) => {
                if m.mode == "shared" {
                    self.shared_mode_warning =
                        Some("串口克隆失败，已降级为共享端口模式（性能受限）".into());
                    self._shared_warn_task = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(5)).await;
                        let _ = this.update(cx, |win, cx| {
                            win.shared_mode_warning = None;
                            cx.notify();
                        });
                    }));
                } else {
                    self.shared_mode_warning = None;
                    self._shared_warn_task = None;
                }
            }
        }
        cx.notify();
    }

    #[cfg(all(test, windows))]
    pub(super) fn show_quick_for_test(&mut self, cx: &mut Context<Self>) {
        self.sidebar_tab = SidebarTab::Quick;
        cx.notify();
    }

    fn show_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.data.is_none() {
            self.data = Some(cx.new(|cx| DataPanel::new(self.bottom_panel.clone(), window, cx)));
        }
        self.sidebar_tab = SidebarTab::Data;
        cx.notify();
    }

    fn handle_global_event(&mut self, event: GlobalEvent, cx: &mut Context<Self>) {
        match event {
            GlobalEvent::SettingsChanged => {
                let s = cx.global::<GlobalAppHub>().0.read(cx).settings.clone();
                if self.sidebar_tab == SidebarTab::Data && !s.ui.show_data_tab {
                    self.sidebar_tab = SidebarTab::Quick;
                }
                if self.sidebar_tab == SidebarTab::Manual
                    && !(s.command_index.suggest_enabled && s.ui.show_suggest_tab)
                {
                    self.sidebar_tab = SidebarTab::Quick;
                }
                self.bottom_panel
                    .update(cx, |bp, cx| bp.refresh_suggestions(cx));
                self.quick.update(cx, |_, cx| cx.notify());
                self.manual.update(cx, |_, cx| cx.notify());
                // 跨窗口同步 3 个全局开关（防回声：只同步与上次本窗回写不同的字段）
                if s.ui.show_timestamp != self.last_persisted.show_timestamp {
                    self.toggles.show_timestamp = s.ui.show_timestamp;
                    self.last_persisted.show_timestamp = s.ui.show_timestamp;
                }
                if s.ui.show_line_index != self.last_persisted.show_line_index {
                    self.toggles.show_line_index = s.ui.show_line_index;
                    self.last_persisted.show_line_index = s.ui.show_line_index;
                }
                if s.ui.log_send != self.last_persisted.log_send {
                    self.toggles.log_send = s.ui.log_send;
                    self.last_persisted.log_send = s.ui.log_send;
                }
                if s.ui.text_encoding != self.last_persisted.text_encoding {
                    self.toggles.text_encoding = s.ui.text_encoding;
                    self.last_persisted.text_encoding = s.ui.text_encoding;
                }

                self.connection_bar
                    .update(cx, |cb, cx| cb.sync_baud_presets(&s.presets.baud_rates, cx));
                if self.sidebar_tab == SidebarTab::Mcp
                    && !((s.mcp.auto_start
                        || cx
                            .global::<GlobalAppHub>()
                            .0
                            .read(cx)
                            .core
                            .mcp
                            .port()
                            .is_some())
                        && s.ui.show_mcp_tab)
                {
                    self.sidebar_tab = SidebarTab::Quick;
                }
                self.sync_appearance(cx);
            }
            GlobalEvent::McpConnectionsChanged => {
                if cx
                    .global::<GlobalAppHub>()
                    .0
                    .read(cx)
                    .mcp_only_connections
                    .is_empty()
                {
                    self.dismiss_takeover_menu();
                }
            }
            GlobalEvent::McpActivity(state) => {
                self.status_bar
                    .update(cx, |sb, cx| sb.set_mcp_activity(state, cx));
            }
            GlobalEvent::McpCall(rec) => {
                self.mcp_call_log.update(cx, |v, cx| v.push_record(rec, cx));
            }
            GlobalEvent::McpCallLogCleared => {
                self.mcp_call_log.update(cx, |v, cx| v.clear_local(cx));
            }
            GlobalEvent::SendHistoryChanged(_) => self
                .bottom_panel
                .update(cx, |bp, cx| bp.refresh_suggestions(cx)),
            GlobalEvent::SequenceChanged { .. } | GlobalEvent::CommandIndexChanged => {}
        }
        cx.notify();
    }

    fn apply_connected_ui(
        &mut self,
        connected: bool,
        port: Option<String>,
        baud: Option<u32>,
        persist_defaults: bool,
        cx: &mut Context<Self>,
    ) {
        self.current_port = if connected { port.clone() } else { None };
        let target = self.current_port.as_ref().and_then(|port| {
            let state = self.log_view.read(cx).backfill.current_state.as_ref()?;
            Some(neoserial_core::services::connection::WindowPort {
                port: port.clone(),
                label: self.window_label.clone(),
                conn_id: state.conn_id.clone()?,
            })
        });
        self.quick
            .update(cx, |quick, cx| quick.sync_port(target.clone(), cx));
        self.connection_bar.update(cx, |cb, cx| {
            cb.sync_connection_state(connected, port.as_deref(), baud, cx);
        });
        self.log_view
            .update(cx, |lv, cx| lv.set_connected(connected, cx));
        self.bottom_panel.update(cx, |bp, cx| {
            bp.sync_connection(connected, target.clone(), cx);
        });
        self.status_bar.update(cx, |sb, cx| {
            sb.set_connection(connected, target, cx);
        });
        self.sync_params_to_children(cx);
        if persist_defaults {
            if let Some(p) = port {
                let params = self.connection_bar.read(cx).current_params(cx);
                let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
                let patch = serde_json::json!({
                    "last_port": p,
                    "serial_defaults": {
                        "baud_rate": baud.unwrap_or(params.baud_rate),
                        "data_bits": params.data_bits,
                        "parity": params.parity,
                        "stop_bits": if params.stop_bits == 2 { StopBits::Two } else { StopBits::One },
                        "flow_control": params.flow_control,
                    }
                });
                let core_bg = Arc::clone(&core);
                core.runtime.spawn(async move {
                    let _ = neoserial_core::services::config::patch_settings(core_bg, patch).await;
                });
            }
        }
    }

    fn run_history_backfill(
        &mut self,
        req: neoserial_core::ui_logic::log_backfill::BackfillRequest,
        cx: &mut Context<Self>,
    ) {
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let label = self.window_label.clone();
        cx.spawn(async move |this, cx| {
            let port = req.port.clone();
            let cid = req.conn_id.clone();
            let core_h = Arc::clone(&core);
            let hist_res = core
                .runtime
                .spawn_blocking(move || {
                    neoserial_core::services::connection::get_window_history(
                        &core_h,
                        &port,
                        cid.as_deref(),
                    )
                })
                .await
                .unwrap_or_else(|e| Err(format!("历史回填任务异常: {e}")));

            let Ok(lines) = hist_res else {
                return;
            };
            let retained: Vec<RetainedLogLine> =
                lines.into_iter().map(RetainedLogLine::from_arc).collect();

            let sync_token = this
                .update(cx, |win, cx| {
                    win.log_view
                        .update(cx, |lv, cx| lv.apply_history(&req, retained, cx))
                })
                .ok()
                .flatten();

            let Some(sync_token) = sync_token else {
                return;
            };
            if let Ok(counters) =
                neoserial_core::services::connection::get_window_conn_state(&core, &label)
            {
                let _ = this.update(cx, |win, cx| {
                    let (tx, rx) = win.log_view.update(cx, |lv, _| {
                        lv.backfill.apply_counters(sync_token, &counters);
                        (lv.backfill.tx_bytes, lv.backfill.rx_bytes)
                    });
                    win.status_bar.update(cx, |sb, cx| sb.set_bytes(tx, rx, cx));
                });
            }
        })
        .detach();
    }

    fn sync_log_options_from_toggles(&mut self, cx: &mut Context<Self>) {
        let mut opts = self.log_view.read(cx).options.clone();
        opts.display_mode = self.toggles.display_mode;
        opts.show_timestamp = self.toggles.show_timestamp;
        opts.show_line_index = self.toggles.show_line_index;
        opts.show_dir_tag = self.toggles.log_send;
        if !cx.global::<GlobalAppHub>().0.read(cx).previewing_encoding() {
            opts.text_encoding = self.toggles.text_encoding;
        }
        self.log_view
            .update(cx, |lv, cx| lv.apply_options(opts, cx));
    }

    /// 200ms 防抖差异回写本窗口拨动的开关（不覆盖其他窗口刚改的字段）。
    fn schedule_toggles_flush(&mut self, cx: &mut Context<Self>) {
        self._flush_toggles_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let payload = this
                .update(cx, |win, cx| {
                    let patch = win.toggles.diff_patch(&win.last_persisted)?;
                    win.last_persisted = win.toggles.clone();
                    let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
                    Some((core, patch))
                })
                .ok()
                .flatten();
            if let Some((core, patch)) = payload {
                let _ = core
                    .runtime
                    .spawn(neoserial_core::services::config::patch_settings(
                        Arc::clone(&core),
                        patch,
                    ))
                    .await;
            }
        }));
    }
}

impl Render for SerialWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let bg = p.background;
        let bg_elev = p.background_elevated;
        let bg_hover = p.overlay_hover;
        let fg = p.foreground;
        let muted = p.muted_foreground;
        let primary = p.primary;
        let border = p.border;
        let border_subtle = p.border_subtle;
        let border_strong = p.border_strong;
        let err_color = p.error;
        let warn_color = p.warning;
        let radius = px(p.radius);
        let radius_sm = px(p.radius_sm);

        let port_display = self.current_port.clone();
        let mcp_only_conns = cx
            .global::<GlobalAppHub>()
            .0
            .read(cx)
            .mcp_only_connections
            .clone();
        let mcp_only_count = mcp_only_conns.len();
        let sidebar_open = self.sidebar_open;
        let hub_ref = cx.global::<GlobalAppHub>().0.read(cx);
        let settings = &hub_ref.settings;
        let tray_installed = hub_ref.tray_installed();
        let current_ver = env!("CARGO_PKG_VERSION");
        let update_notice = if hub_ref.core.policy.updates_enabled && self.window_label == "main" {
            neoserial_core::ui_logic::updater::notice_version(
                &settings.updater,
                current_ver,
                neoserial_core::ui_logic::updater::now_ms(),
            )
        } else {
            None
        };
        let show_manual = settings.ui.show_suggest_tab && settings.command_index.suggest_enabled;
        let show_data = settings.ui.show_data_tab;
        let show_mcp = ((settings.mcp.auto_start || hub_ref.core.mcp.port().is_some())
            && settings.ui.show_mcp_tab)
            || self.sidebar_tab == SidebarTab::Mcp;
        let updater_saving = hub_ref.updater_saving_pref;
        let updater_pref_err = hub_ref.updater_pref_error.clone();
        let takeover_open = self.takeover_menu_open && mcp_only_count > 0;
        let pinned = self.always_on_top;

        // 同步通知浮层避让高度（右上避让搜索/筛选条，右下避让“回到最新”按钮）
        let top_off = self.log_view.read(cx).top_overlay_offset();
        let bot_off = if self.log_view.read(cx).jump_button_visible() {
            54.0
        } else {
            12.0
        };
        self.notifications
            .update(cx, |n, _| n.set_offsets(top_off, bot_off));

        // 右侧栏宽度受窗口总宽约束，确保左侧串口主区保留至少 700px（对齐 App.svelte）
        let win_w = f32::from(_window.viewport_size().width).max(1216.0);
        let max_side = (win_w - 704.0).clamp(500.0, 600.0);
        let side_w = self.sidebar_width.clamp(500.0, max_side);

        div()
            .id("serial-window-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            // 拖拽分栏分隔条实时调整右侧宽度
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if !this.resizing_sidebar {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.resizing_sidebar = false;
                    return;
                }
                let total_w = f32::from(window.viewport_size().width).max(1216.0);
                let max_w = (total_w - 704.0).clamp(500.0, 600.0);
                let next_w = (total_w - f32::from(ev.position.x)).clamp(500.0, max_w);
                if (next_w - this.sidebar_width).abs() >= 1.0 {
                    this.sidebar_width = next_w;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.resizing_sidebar {
                        this.resizing_sidebar = false;
                        cx.notify();
                    }
                }),
            )
            // 窗口级全局快捷键：Ctrl+, 设置，Ctrl+F 搜索，F3/Shift+F3 跳转，Esc 逐层关闭浮层
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.modifiers.control && ev.keystroke.key == "," {
                    settings::open(Target::About, cx);
                    cx.stop_propagation();
                } else if ev.keystroke.modifiers.control
                    && ev.keystroke.key.eq_ignore_ascii_case("f")
                {
                    this.log_view
                        .update(cx, |lv, cx| lv.open_search(window, cx));
                    cx.stop_propagation();
                } else if ev.keystroke.key.eq_ignore_ascii_case("f3")
                    && this.log_view.read(cx).is_search_open()
                {
                    let delta = if ev.keystroke.modifiers.shift { -1 } else { 1 };
                    this.log_view
                        .update(cx, |lv, cx| lv.step_search_from_window(delta, cx));
                    cx.stop_propagation();
                } else if ev.keystroke.key == "escape" {
                    if this.exit_prompt.is_some() {
                        this.exit_prompt = None;
                        cx.stop_propagation();
                        cx.notify();
                    } else if this.takeover_menu_open {
                        this.dismiss_takeover_menu();
                        cx.stop_propagation();
                        cx.notify();
                    } else if this.bottom_panel.read(cx).is_options_open() {
                        this.bottom_panel.update(cx, |bp, cx| bp.close_options(cx));
                        cx.stop_propagation();
                    } else if this.log_view.read(cx).is_search_open() {
                        this.log_view
                            .update(cx, |lv, cx| lv.close_search(window, cx));
                        cx.stop_propagation();
                    }
                }
            }))
            // 自定义 32px 无边框标题栏（1:1 对齐 TitleBar.svelte：左标题+版本+端口，右纯图标按钮，无主题按钮）
            .child(
                NeoTitleBar::new()
                    .h(px(32.0))
                    .left_drag(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui_kit::gpui::FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child("NeoSerial"),
                            )
                            .when(update_notice.is_none(), |el| {
                                el.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(muted)
                                        .child(format!("v{current_ver}")),
                                )
                            })
                            .when_some(port_display, |el, port| {
                                el.child(div().w(px(1.0)).h(px(12.0)).bg(border_strong))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(fg)
                                            .child(SharedString::from(port)),
                                    )
                            }),
                    )
                    .when_some(update_notice, |bar, next_ver| {
                        let snooze_ver = next_ver.clone();
                        let has_err = updater_pref_err.is_some();
                        let fg_badge = if has_err { err_color } else { primary };
                        bar.left_action(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .rounded(radius_sm)
                                .bg(border_subtle)
                                .text_size(px(12.0))
                                .text_color(fg_badge)
                                .child(
                                    div()
                                        .id("sw-update-open")
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .px_2()
                                        .py_1()
                                        .cursor(CursorStyle::PointingHand)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                            settings::open(Target::About, cx);
                                        })
                                        .child(format!("v{current_ver}"))
                                        .child(neo_icon("icons/circle-arrow-up.svg", 13.0, fg_badge))
                                        .child(if has_err { "请重试" } else { "可更新" }),
                                )
                                .child(
                                    div()
                                        .id("sw-update-snooze")
                                        .p_1()
                                        .mr_1()
                                        .when(updater_saving, |el| el.opacity(0.45))
                                        .when(!updater_saving, |el| {
                                            el.cursor(CursorStyle::PointingHand).on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    let hub =
                                                        cx.global::<GlobalAppHub>().0.clone();
                                                    hub.update(cx, |h, cx| {
                                                        h.snooze_update_version(&snooze_ver, cx)
                                                    });
                                                }),
                                            )
                                        })
                                        .child(neo_icon("icons/x.svg", 12.0, fg_badge)),
                                ),
                        )
                    })
                    .right_action(
                        div()
                            .relative()
                            .flex()
                            .flex_row()
                            .items_center()
                            .h_full()
                            // + 新窗口（有后台/MCP 串口时右上角红点，hover 展开接管菜单）
                            .child(
                                div()
                                    .id("sw-new-window-wrap")
                                    .relative()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                        this.takeover_trigger_hovered = *hovered;
                                        if *hovered
                                            && !this.takeover_menu_open
                                            && !cx.global::<GlobalAppHub>().0.read(cx).mcp_only_connections.is_empty()
                                        {
                                            this.takeover_menu_open = true;
                                            cx.notify();
                                        }
                                        this.update_takeover_dismiss(cx);
                                    }))
                                    .child(
                                        div()
                                            .id("sw-new-window")
                                            .relative()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .h_full()
                                            .px_3()
                                            .cursor(CursorStyle::PointingHand)
                                            .text_color(muted)
                                            .hover(move |s| s.bg(bg_hover).text_color(fg))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.dismiss_takeover_menu();
                                                    let next_label = cx
                                                        .global::<GlobalAppHub>()
                                                        .0
                                                        .read(cx)
                                                        .next_window_label();
                                                    open_serial_window(next_label, cx);
                                                    cx.notify();
                                                }),
                                            )
                                            .child(neo_icon("icons/plus.svg", 15.0, muted))
                                            .when(mcp_only_count > 0, |el| {
                                                el.child(
                                                    div()
                                                        .absolute()
                                                        .top(px(5.0))
                                                        .right(px(6.0))
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .rounded(px(3.0))
                                                        .bg(gpui_kit::gpui::rgb(0xdc2626)),
                                                )
                                            }),
                                    )
                                    .when(takeover_open, |el| {
                                        el.child(deferred(with_popover_enter(
                                            div()
                                                .id("sw-takeover-menu")
                                                .absolute()
                                                .top(px(32.0))
                                                .right_0()
                                                .min_w(px(188.0))
                                                .py_1()
                                                .rounded(radius_sm)
                                                .border_1()
                                                .border_color(border)
                                                .bg(bg_elev)
                                                .shadow_lg()
                                                .occlude()
                                                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                                    this.takeover_menu_hovered = *hovered;
                                                    this.update_takeover_dismiss(cx);
                                                }))
                                                .flex()
                                                .flex_col()
                                                .children(
                                                    mcp_only_conns.into_iter().enumerate().map(
                                                        |(idx, conn)| {
                                                            let target = conn.clone();
                                                            let baud = conn.baud;
                                                            div()
                                                                .id(("sw-takeover-item", idx))
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap_2()
                                                                .px_3()
                                                                .py_1p5()
                                                                .cursor(CursorStyle::PointingHand)
                                                                .text_size(px(13.0))
                                                                .text_color(fg)
                                                                .hover(move |s| s.bg(bg_hover))
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            cx.stop_propagation();
                                                                            this.dismiss_takeover_menu();
                                                                            let next_label = cx
                                                                                .global::<GlobalAppHub>(
                                                                                )
                                                                                .0
                                                                                .read(cx)
                                                                                .next_window_label();
                                                                            open_serial_window_with_target(
                                                                                next_label,
                                                                                Some(target.clone()),
                                                                                cx,
                                                                            );
                                                                            cx.notify();
                                                                        },
                                                                    ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .w(px(6.0))
                                                                        .h(px(6.0))
                                                                        .flex_shrink_0()
                                                                        .rounded(px(3.0))
                                                                        .bg(gpui_kit::gpui::rgb(
                                                                            0xdc2626,
                                                                        )),
                                                                )
                                                                .child(format!(
                                                                    "打开 {}",
                                                                    conn.port
                                                                ))
                                                                .child(div().flex_1())
                                                                .child(
                                                                    div()
                                                                        .text_size(px(11.0))
                                                                        .text_color(muted)
                                                                        .child(format!("@{baud}")),
                                                                )
                                                        },
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .my_1()
                                                        .h(px(1.0))
                                                        .bg(border),
                                                )
                                                .child(
                                                    div()
                                                        .id("sw-takeover-blank")
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap_2()
                                                        .px_3()
                                                        .py_1p5()
                                                        .cursor(CursorStyle::PointingHand)
                                                        .text_size(px(13.0))
                                                        .text_color(fg)
                                                        .hover(move |s| s.bg(bg_hover))
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(|this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.dismiss_takeover_menu();
                                                                let next_label = cx
                                                                    .global::<GlobalAppHub>()
                                                                    .0
                                                                    .read(cx)
                                                                    .next_window_label();
                                                                open_serial_window(next_label, cx);
                                                                cx.notify();
                                                            }),
                                                        )
                                                        .child(neo_icon("icons/plus.svg", 13.0, fg))
                                                        .child("新开空白窗口"),
                                                ),
                                            "sw-takeover-menu-enter",
                                            PopoverAnchor::Top(32.0),
                                        )))
                                    }),
                            )
                            // 窗口置顶（Pin / PinOff）
                            .child(
                                div()
                                    .id("sw-pin")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h_full()
                                    .px_3()
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(if pinned { primary } else { muted })
                                    .hover(move |s| s.bg(bg_hover).text_color(fg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            let next = !this.always_on_top;
                                            if crate::host::sysinfo::set_window_always_on_top(
                                                window, next,
                                            ) {
                                                this.always_on_top = next;
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(neo_icon(
                                        if pinned {
                                            "icons/pin-off.svg"
                                        } else {
                                            "icons/pin.svg"
                                        },
                                        15.0,
                                        if pinned { primary } else { muted },
                                    )),
                            )
                            // 右侧脚本面板折叠按钮（PanelRightClose / PanelRight）
                            .child(
                                div()
                                    .id("sw-sidebar-toggle")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h_full()
                                    .px_3()
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(muted)
                                    .hover(move |s| s.bg(bg_hover).text_color(fg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            if this.sidebar_open {
                                                this.sidebar_open = false;
                                                this.sidebar_closing = true;
                                                this._sidebar_close_task =
                                                    Some(cx.spawn(async move |this, cx| {
                                                        cx.background_executor()
                                                            .timer(DUR_COLLAPSE)
                                                            .await;
                                                        let _ = this.update(cx, |s, cx| {
                                                            if !s.sidebar_open {
                                                                s.sidebar_closing = false;
                                                                cx.notify();
                                                            }
                                                        });
                                                    }));
                                            } else {
                                                this.sidebar_open = true;
                                                this.sidebar_closing = false;
                                                this.sidebar_animate_open = true;
                                                this._sidebar_close_task = None;
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .child(neo_icon(
                                        if sidebar_open {
                                            "icons/panel-right-close.svg"
                                        } else {
                                            "icons/panel-right.svg"
                                        },
                                        16.0,
                                        muted,
                                    )),
                            )
                            // 设置按钮（Settings 齿轮）
                            .child(
                                div()
                                    .id("sw-settings")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h_full()
                                    .px_3()
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(muted)
                                    .hover(move |s| s.bg(bg_hover).text_color(fg))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                        settings::open(Target::About, cx);
                                    })
                                    .child(neo_icon("icons/settings.svg", 15.0, muted)),
                            ),
                    ),
            )
            // 主内容区（左侧完整串口区：连接栏 + 降级提示 + 日志区 + 发送区 + 状态栏；右侧通高可拖拽调宽工具栏）
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(700.0))
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .relative()
                                    .flex_shrink_0()
                                    .child(self.connection_bar.clone()),
                            )
                            .when_some(self.shared_mode_warning.clone(), |el, msg| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .px_3()
                                        .py_1()
                                        .bg(warn_color.alpha(0.16))
                                        .border_b_1()
                                        .border_color(warn_color)
                                        .text_size(px(12.0))
                                        .text_color(warn_color)
                                        .child(SharedString::from(msg)),
                                )
                            })
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .child(self.log_view.clone())
                                    .child(self.notifications.clone()),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex_shrink_0()
                                    .child(self.bottom_panel.clone()),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex_shrink_0()
                                    .child(self.status_bar.clone()),
                            ),
                    )
                    // 可拖拽分栏分隔条（对齐 App.svelte 拖拽调节右栏宽；开关带平滑展开/收起）
                    .when(sidebar_open || self.sidebar_closing, |el| {
                        let resizing = self.resizing_sidebar;
                        let closing = !sidebar_open && self.sidebar_closing;
                        let animate_open = sidebar_open && self.sidebar_animate_open;
                        let tab_epoch = self.sidebar_tab_epoch;
                        let tab_dir = self.sidebar_tab_dir;
                        let sidebar_content = div()
                            .w(px(side_w))
                            .h_full()
                            .flex_shrink_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .bg(bg_elev)
                            // 顶部视图切换（1:1 对齐 ScriptSequencer.svelte：下划线文字页签 + 单枚滑块设置图标）
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_4()
                                    .px_2()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(border)
                                    .bg(bg)
                                    .children(
                                        [
                                            ("qc-tab", "快捷指令", SidebarTab::Quick),
                                            ("data-tab", "数据处理", SidebarTab::Data),
                                            ("manual-tab", "指令查询", SidebarTab::Manual),
                                            ("mcp-tab", "MCP 日志", SidebarTab::Mcp),
                                        ]
                                        .into_iter()
                                        .filter(|(_, _, tab)| {
                                            (show_manual || *tab != SidebarTab::Manual)
                                                && (show_data || *tab != SidebarTab::Data)
                                                && (show_mcp || *tab != SidebarTab::Mcp)
                                        })
                                        .map(|(id, title, tab)| {
                                            let active = self.sidebar_tab == tab;
                                            let off_border = gpui_kit::gpui::transparent_black();
                                            let on_border = primary;
                                            let off_fg = muted;
                                            let on_fg = fg;
                                            div()
                                                .id(id)
                                                .pb_0p5()
                                                .border_b_2()
                                                .text_size(px(13.0))
                                                .cursor(CursorStyle::PointingHand)
                                                .hover(move |s| s.text_color(fg))
                                                .active(|s| s.opacity(0.78))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |s, _, w, cx| {
                                                        cx.stop_propagation();
                                                        if s.sidebar_tab != tab {
                                                            s.sidebar_tab_dir =
                                                                if tab.index()
                                                                    > s.sidebar_tab.index()
                                                                {
                                                                    6.0
                                                                } else {
                                                                    -6.0
                                                                };
                                                            s.sidebar_tab_epoch = s
                                                                .sidebar_tab_epoch
                                                                .wrapping_add(1);
                                                            s.sidebar_tab = tab;
                                                        }
                                                        if tab == SidebarTab::Data {
                                                            s.show_data(w, cx);
                                                        }
                                                        if tab == SidebarTab::Manual {
                                                            s.manual.update(cx, |m, cx| {
                                                                m.focus(w, cx)
                                                            });
                                                        }
                                                        cx.notify();
                                                    }),
                                                )
                                                .child(title)
                                                .with_spring(
                                                    SharedString::from(format!("{id}-anim")),
                                                    state_spring(active),
                                                    move |el, t| {
                                                        el.border_color(lerp_hsla(
                                                            off_border, on_border, t,
                                                        ))
                                                        .text_color(lerp_hsla(off_fg, on_fg, t))
                                                    },
                                                )
                                        }),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .id("module-settings")
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .flex_shrink_0()
                                            .rounded(px(4.0))
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(move |s| s.bg(bg_hover))
                                            .active(|s| s.opacity(0.78))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|s, _, _, cx| {
                                                    cx.stop_propagation();
                                                    settings::open(
                                                        match s.sidebar_tab {
                                                            SidebarTab::Quick => Target::Quick,
                                                            SidebarTab::Data => Target::Data,
                                                            SidebarTab::Manual => Target::Manual,
                                                            SidebarTab::Mcp => Target::Mcp,
                                                        },
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child(neo_icon(
                                                "icons/sliders-horizontal.svg",
                                                14.0,
                                                muted,
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .child(with_page_enter(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .when(self.sidebar_tab == SidebarTab::Quick, |el| {
                                                el.child(self.quick.clone())
                                            })
                                            .when(self.sidebar_tab == SidebarTab::Data, |el| {
                                                el.children(self.data.clone())
                                            })
                                            .when(self.sidebar_tab == SidebarTab::Manual, |el| {
                                                el.child(self.manual.clone())
                                            })
                                            .when(self.sidebar_tab == SidebarTab::Mcp, |el| {
                                                el.child(self.mcp_call_log.clone())
                                            }),
                                        ("sw-sidebar-page-enter", tab_epoch),
                                        tab_dir,
                                        0.0,
                                    )),
                            );

                        el.child(
                            div()
                                .id("sw-sidebar-splitter")
                                .w(px(4.0))
                                .flex_shrink_0()
                                .h_full()
                                .cursor(CursorStyle::ResizeLeftRight)
                                .bg(if resizing {
                                    primary.alpha(0.45)
                                } else {
                                    border
                                })
                                .hover(move |s| s.bg(primary.alpha(0.35)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.resizing_sidebar = true;
                                        cx.notify();
                                    }),
                                ),
                        )
                        .child({
                            let drawer = div()
                                .id("sw-right-sidebar")
                                .relative()
                                .flex_shrink_0()
                                .min_h_0()
                                .overflow_hidden()
                                .flex()
                                .flex_row()
                                .child(sidebar_content);
                            if closing || animate_open {
                                drawer
                                    .with_animation(
                                        if closing {
                                            "sw-sidebar-drawer-close"
                                        } else {
                                            "sw-sidebar-drawer-open"
                                        },
                                        Animation::new(DUR_COLLAPSE).with_easing(ease_out_quad),
                                        move |el, d| {
                                            let ratio = if closing { 1.0 - d } else { d };
                                            el.w(px((side_w * ratio).round()))
                                        },
                                    )
                                    .into_any_element()
                            } else {
                                drawer.w(px(side_w)).into_any_element()
                            }
                        })
                    }),
            )
            // 居中阻塞式模态关窗守卫（含半透明遮罩，Esc 或点击遮罩取消）
            .when_some(self.exit_prompt.clone(), |el, prompt| {
                let has_agents = !prompt.agents.is_empty();
                let offer_background = (has_agents || prompt.first_mcp_close) && tray_installed;
                let mut details = Vec::new();
                if prompt.first_mcp_close {
                    details.push(if tray_installed {
                        "开启托盘常驻后，关闭所有窗口仍可使用 MCP。选择退出会停止服务。应用会记住你的选择，可在设置中更改。".to_owned()
                    } else {
                        "退出会停止 MCP 服务。当前托盘不可用，如需继续使用，请取消并最小化窗口。".to_owned()
                    });
                }
                if has_agents {
                    details.push(format!("退出将断开 AI/MCP 正在使用的串口 {}。", prompt.agents.join("、")));
                }
                if prompt.unsaved {
                    details.push("退出将放弃尚未应用的设置。".into());
                }
                let text = details.join("\n");
                el.child(
                    div()
                        .id("sw-close-guard-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(gpui_kit::gpui::black().alpha(0.45))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, _, cx| {
                                s.exit_prompt = None;
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .id("sw-close-guard-modal")
                                .relative()
                                .w(px(440.0))
                                .p_4()
                                .rounded(radius)
                                .border_1()
                                .border_color(border_strong)
                                .bg(bg_elev)
                                .shadow_lg()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_size(px(15.0))
                                        .text_color(fg)
                                        .child(if prompt.first_mcp_close && tray_installed {
                                            "关闭窗口后保持 MCP 服务运行？"
                                        } else {
                                            "确认退出 NeoSerial？"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(if has_agents || prompt.unsaved { err_color } else { fg })
                                        .child(text),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_end()
                                        .gap_2()
                                        .child(
                                            Button::new("cancel-exit")
                                                .small()
                                                .label("取消")
                                                .on_click(cx.listener(|s, _, _, cx| {
                                                    s.exit_prompt = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .when(offer_background, |bar| {
                                            bar.child(
                                                Button::new("bg-instead-exit")
                                                    .small()
                                                    .primary()
                                                    .label("开启后台运行并收起")
                                                    .on_click(cx.listener(|s, _, w, cx| {
                                                        s.keep_running_and_close(w, cx);
                                                    })),
                                            )
                                        })
                                        .child(
                                            Button::new("confirm-exit")
                                                .small()
                                                .danger()
                                                .label("仍然退出")
                                                .on_click(cx.listener(|s, _, w, cx| {
                                                    if s.request_close(true, w, cx) {
                                                        w.remove_window();
                                                    }
                                                })),
                                        ),
                                )
                                .with_animation(
                                    "sw-close-guard-modal-enter",
                                    Animation::new(DUR_TOAST).with_easing(ease_out_quad),
                                    |el, d| {
                                        el.top(px(8.0 * (1.0 - d)))
                                            .opacity(lerp_f32(0.25, 1.0, d))
                                    },
                                ),
                        )
                        .with_animation(
                            "sw-close-guard-backdrop-enter",
                            Animation::new(DUR_TOAST).with_easing(ease_out_quad),
                            |el, d| el.opacity(d),
                        ),
                )
            })
    }
}

fn format_serial_summary(p: &super::connection_bar::SelectedSerialParams) -> String {
    format!(
        "波特率 {} / 数据位 {:?} / 校验 {:?} / 停止位 {} / 流控 {:?}",
        p.baud_rate, p.data_bits, p.parity, p.stop_bits, p.flow_control
    )
}
