//! 对应原 `BottomPanel.svelte`：
//! - 工具行：清空日志 / 暂停继续 / Ctrl-Z / 选项弹层（行号、时间戳、HEX显示、HEX发送、回车换行、记录发送、编码）
//! - 输入行：内嵌 `HEX` / `CRLF` 芯片 + IME 兼容回车发送 + 30ms 节流与防重入
//! - 可折叠文件分块发送（原生文件选择 + 内嵌进度条）与全局日志存盘（新建/续写/停止/错误展示）

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::gpui::{
    deferred, div, prelude::FluentBuilder as _, px, relative, Animation, AnimationExt as _,
    AppContext as _, Context, CursorStyle, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, SharedString, SpringAnimation,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
};
use neoserial_core::config::settings::{DisplayMode, LineEnding, TextEncoding, UiSettings};
use neoserial_core::services::logging::LoggingStatus;
use neoserial_core::services::send::FileSendProgress;

use crate::app_hub::GlobalAppHub;
use crate::components::motion::{
    animated_chevron, ease_out_quad, lerp_hsla, state_spring, with_popover_enter, PopoverAnchor,
    DUR_COLLAPSE, SPRING_SMOOTH,
};
use crate::components::neo_ui::{
    neo_switch_track, primary_solid_btn, send_mode_chip, tool_btn, tool_sep,
};
use crate::components::{
    exec_input_edit_action, input_edit_menu_items, render_context_menu, ContextMenuState,
};
use crate::theme::{NeoPalette, NeoThemeState};
use gpui_kit::gpui::{Focusable as _, ScrollHandle};
use neoserial_core::ui_logic::suggest::Suggestions;
mod suggestions;

/// 底部栏交互产生的 UI 开关与操作事件（由父窗口同步到 `SerialLogView` 并防抖持久化）。
#[derive(Clone, Debug)]
pub enum BottomPanelEvent {
    ClearLogs,
    TogglePaused(bool),
    OpenSearch,
    ToggleLogTools,
    ToggleDisplayMode(DisplayMode),
    ToggleShowTimestamp(bool),
    ToggleShowLineIndex(bool),
    ToggleLogSend(bool),
    ToggleLineEnding(LineEnding),
    CycleTextEncoding(TextEncoding),
    Error { title: String, detail: String },
    Success { title: String, detail: String },
}

pub struct BottomPanel {
    pub(super) input_state: Entity<InputState>,
    connected: bool,
    current_port: Option<neoserial_core::services::connection::WindowPort>,
    paused: bool,
    display_mode: DisplayMode,
    pub(super) hex_send: bool,
    line_ending: LineEnding,
    show_timestamp: bool,
    show_line_index: bool,
    log_send: bool,
    text_encoding: TextEncoding,
    options_open: bool,
    options_dismissed_in_capture: bool,
    context_menu: Option<ContextMenuState>,
    extra_open: bool,
    extra_closing: bool,
    extra_animate_open: bool,
    _extra_close_task: Option<Task<()>>,
    show_file_log_panel: bool,
    pending_send: bool,
    last_send_at: Option<Instant>,
    // 文件分块发送
    file_send_path: Option<String>,
    file_send_busy: bool,
    file_send_progress: f32,
    file_send_error: Option<String>,
    // 全局日志存盘镜像
    logging_active: bool,
    logging_path: Option<String>,
    logging_started: bool,
    logging_error: Option<String>,
    pub(super) suggestions: Suggestions,
    forced_history: bool,
    suggest_scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<BottomPanelEvent> for BottomPanel {}

impl BottomPanel {
    pub fn new(
        ui: &UiSettings,
        logging: &LoggingStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input_state = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("输入要发送的内容...")
        });

        let sub = cx.subscribe_in(
            &input_state,
            window,
            |this, state, ev: &InputEvent, _w, cx| match ev {
                InputEvent::Change if !state.read(cx).is_composing() => {
                    this.update_suggestions(false, cx)
                }
                InputEvent::PressEnter { shift: false, .. } if !state.read(cx).is_composing() => {
                    this.handle_send(cx)
                }
                InputEvent::Blur | InputEvent::Change => this.dismiss_suggestions(cx),
                _ => {}
            },
        );
        let focus = input_state.read(cx).focus_handle(cx);
        let weak = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            if !focus.is_focused(window)
                || key.modifiers.control
                || key.modifiers.alt
                || key.modifiers.platform
            {
                return;
            }
            if matches!(key.key.as_str(), "up" | "down" | "enter" | "tab" | "escape") {
                let _ = weak.update(cx, |panel, cx| {
                    panel.suggest_key(&key.key, key.modifiers.shift, window, cx)
                });
            }
        });

        Self {
            input_state,
            connected: false,
            current_port: None,
            paused: false,
            display_mode: ui.display_mode,
            hex_send: false,
            line_ending: ui.line_ending,
            show_timestamp: ui.show_timestamp,
            show_line_index: ui.show_line_index,
            log_send: ui.log_send,
            text_encoding: ui.text_encoding,
            options_open: false,
            options_dismissed_in_capture: false,
            context_menu: None,
            extra_open: false,
            extra_closing: false,
            extra_animate_open: false,
            _extra_close_task: None,
            show_file_log_panel: ui.show_file_log_panel,
            pending_send: false,
            last_send_at: None,
            file_send_path: None,
            file_send_busy: false,
            file_send_progress: 0.0,
            file_send_error: None,
            logging_active: logging.active,
            logging_path: logging.path.clone(),
            logging_started: logging.path.is_some(),
            logging_error: logging.error.clone(),
            _subs: vec![sub, keys],
            suggestions: Suggestions::default(),
            forced_history: false,
            suggest_scroll: ScrollHandle::new(),
        }
    }

    pub fn sync_connection(
        &mut self,
        connected: bool,
        port: Option<neoserial_core::services::connection::WindowPort>,
        cx: &mut Context<Self>,
    ) {
        self.connected = connected;
        self.current_port = port;
        if !connected {
            self.paused = false;
            self.file_send_busy = false;
            self.file_send_progress = 0.0;
        }
        cx.notify();
    }

    pub fn set_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.paused = paused;
        cx.notify();
    }

    pub fn is_options_open(&self) -> bool {
        self.options_open
    }

    pub fn close_options(&mut self, cx: &mut Context<Self>) {
        if self.options_open {
            self.options_open = false;
            cx.notify();
        }
    }

    pub fn sync_global_toggles(
        &mut self,
        show_timestamp: bool,
        show_line_index: bool,
        log_send: bool,
        text_encoding: TextEncoding,
        show_file_log_panel: bool,
        cx: &mut Context<Self>,
    ) {
        self.show_timestamp = show_timestamp;
        self.show_line_index = show_line_index;
        self.log_send = log_send;
        self.text_encoding = text_encoding;
        self.show_file_log_panel = show_file_log_panel;
        if !show_file_log_panel {
            self.extra_open = false;
        }
        cx.notify();
    }

    pub fn sync_logging_status(&mut self, status: &LoggingStatus, cx: &mut Context<Self>) {
        self.logging_active = status.active;
        if let Some(p) = &status.path {
            if status.active || self.logging_path.is_none() {
                self.logging_path = Some(p.clone());
                self.logging_started = true;
            }
        }
        if status.active {
            self.logging_error = None;
        }
        if let Some(err) = &status.error {
            self.logging_error = Some(err.clone());
        }
        cx.notify();
    }

    pub fn sync_file_send_progress(&mut self, progress: &FileSendProgress, cx: &mut Context<Self>) {
        // 仅响应本窗口手动触发的文件发送进度，忽略同端口 MCP send_file 推来的进度事件
        if !self.file_send_busy {
            return;
        }
        if progress.total > 0 {
            self.file_send_progress =
                ((progress.sent as f32 / progress.total as f32) * 100.0).clamp(0.0, 100.0);
            cx.notify();
        }
    }

    fn handle_send(&mut self, cx: &mut Context<Self>) {
        if !self.connected || self.pending_send {
            return;
        }
        // 30ms 节流保护（防连按或键重复风暴）
        if let Some(last) = self.last_send_at {
            if last.elapsed() < Duration::from_millis(30) {
                return;
            }
        }
        let text = self.input_state.read(cx).value().to_string();
        if text.trim().is_empty() || self.input_state.read(cx).is_composing() {
            return;
        }
        let Some(port) = self.current_port.clone() else {
            return;
        };
        let is_hex = self.hex_send;
        let ending = match self.line_ending {
            LineEnding::None => "None",
            LineEnding::Cr => "Cr",
            LineEnding::Lf => "Lf",
            LineEnding::Crlf => "Crlf",
        };
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);

        self.pending_send = true;
        self.last_send_at = Some(Instant::now());
        match neoserial_core::services::send::send(&core, text.clone(), ending, is_hex, &port) {
            Ok(_) => {
                self.dismiss_suggestions(cx);
                if !is_hex {
                    self.change_history(text, false, cx);
                }
            }
            Err(err) => {
                cx.emit(BottomPanelEvent::Error {
                    title: "发送失败".into(),
                    detail: err,
                });
            }
        }
        self.pending_send = false;
        cx.notify();
    }

    fn handle_ctrl_z(&mut self, cx: &mut Context<Self>) {
        let Some(port) = self.current_port.as_ref() else {
            return;
        };
        if !self.connected {
            return;
        }
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        if let Err(err) =
            neoserial_core::services::send::send(&core, "1A".to_string(), "None", true, port)
        {
            cx.emit(BottomPanelEvent::Error {
                title: "发送 Ctrl-Z 失败".into(),
                detail: err,
            });
        }
    }

    fn handle_pick_send_file(&mut self, cx: &mut Context<Self>) {
        let rx = crate::host::dialog::open_file_async(crate::host::dialog::OpenFileRequest {
            title: "选择要发送的文件".into(),
            initial_dir: None,
            filters: vec![crate::host::dialog::FileFilter::new(
                "所有文件 (*.*)",
                "*.*",
            )],
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.recv().await {
                let _ = this.update(cx, |panel, cx| {
                    panel.file_send_path = Some(path.to_string_lossy().to_string());
                    panel.file_send_progress = 0.0;
                    panel.file_send_error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn handle_send_file(&mut self, cx: &mut Context<Self>) {
        let Some(port) = self.current_port.clone() else {
            return;
        };
        let Some(path) = self.file_send_path.clone() else {
            return;
        };
        if !self.connected || self.file_send_busy {
            return;
        }
        self.file_send_busy = true;
        self.file_send_progress = 0.0;
        self.file_send_error = None;
        cx.notify();

        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        cx.spawn(async move |this, cx| {
            let res = core
                .runtime
                .spawn(neoserial_core::services::send::send_file(
                    Arc::clone(&core),
                    path,
                    port,
                ))
                .await
                .unwrap_or_else(|e| Err(format!("文件发送任务异常: {e}")));
            let _ = this.update(cx, |panel, cx| {
                panel.file_send_busy = false;
                match res {
                    Ok(bytes) => {
                        panel.file_send_progress = 100.0;
                        cx.emit(BottomPanelEvent::Success {
                            title: "文件发送完成".into(),
                            detail: format!("{bytes} 字节"),
                        });
                    }
                    Err(err) => {
                        panel.file_send_error = Some(err.clone());
                        panel.file_send_progress = 0.0;
                        cx.emit(BottomPanelEvent::Error {
                            title: "文件发送失败".into(),
                            detail: err,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_pick_log_path(&mut self, cx: &mut Context<Self>) {
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let default_dir = core.paths.default_logs_dir();
        let _ = std::fs::create_dir_all(&default_dir);
        let suggested = format!(
            "neoserial_{}.log",
            neoserial_core::util::time_fmt::now_local_compact()
        );
        let rx = crate::host::dialog::save_file_async(crate::host::dialog::SaveFileRequest {
            title: "选择串口日志保存位置".into(),
            initial_dir: Some(default_dir),
            default_name: Some(suggested),
            default_ext: Some("log".into()),
            filters: vec![
                crate::host::dialog::FileFilter::new("日志文件 (*.log;*.txt)", "*.log;*.txt"),
                crate::host::dialog::FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.recv().await {
                let path_str = path.to_string_lossy().to_string();
                let was_active = this.read_with(cx, |p, _| p.logging_active).unwrap_or(false);
                if was_active {
                    let _ = core
                        .runtime
                        .spawn(neoserial_core::services::logging::stop_logging(Arc::clone(
                            &core,
                        )))
                        .await;
                }
                let _ = this.update(cx, |panel, cx| {
                    panel.logging_path = Some(path_str);
                    panel.logging_active = false;
                    panel.logging_started = false;
                    panel.logging_error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn handle_toggle_logging(&mut self, cx: &mut Context<Self>) {
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        if self.logging_active {
            cx.spawn(async move |this, cx| {
                let res = core
                    .runtime
                    .spawn(neoserial_core::services::logging::stop_logging(Arc::clone(
                        &core,
                    )))
                    .await
                    .unwrap_or_else(|e| Err(format!("停止存盘异常: {e}")));
                let _ = this.update(cx, |panel, cx| {
                    if let Err(err) = res {
                        cx.emit(BottomPanelEvent::Error {
                            title: "停止存盘失败".into(),
                            detail: err,
                        });
                    } else {
                        panel.logging_active = false;
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        let target = if self.logging_started {
            None
        } else {
            self.logging_path.clone()
        };
        cx.spawn(async move |this, cx| {
            let res = core
                .runtime
                .spawn(neoserial_core::services::logging::start_logging(
                    Arc::clone(&core),
                    target,
                ))
                .await
                .unwrap_or_else(|e| Err(format!("启动存盘异常: {e}")));
            let _ = this.update(cx, |panel, cx| {
                match res {
                    Ok(actual_path) => {
                        panel.logging_path = Some(actual_path);
                        panel.logging_active = true;
                        panel.logging_started = true;
                        panel.logging_error = None;
                    }
                    Err(err) => {
                        panel.logging_error = Some(err.clone());
                        cx.emit(BottomPanelEvent::Error {
                            title: "启动日志存盘失败".into(),
                            detail: err,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn short_file_name(path: &str) -> String {
    PathBuf::from(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

impl Render for BottomPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let bg_elev = p.background_elevated;
        let bg_input = p.background_input;
        let border = p.border;
        let border_subtle = p.border_subtle;
        let fg = p.foreground;
        let muted = p.muted_foreground;
        let primary = p.primary;
        let err_color = p.error;
        let radius = px(p.radius);
        let radius_sm = px(p.radius_sm);

        let connected = self.connected;
        let paused = self.paused;
        let hex_display = self.display_mode == DisplayMode::Hex;
        let hex_send = self.hex_send;
        let crlf_on = self.line_ending == LineEnding::Crlf;
        let show_ts = self.show_timestamp;
        let show_idx = self.show_line_index;
        let log_send = self.log_send;
        let options_open = self.options_open;
        let extra_open = self.extra_open && self.show_file_log_panel;
        let menu_snap = self.context_menu.clone();

        div()
            .id("serial-bottom-panel")
            .relative()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(border)
            .bg(bg_elev)
            // 选项行 + 输入行共用 px-4 水平留白（1:1 对齐 BottomPanel.svelte）
            .child(
                div()
                    .px_4()
                    .flex()
                    .flex_col()
                    .child(
                        // 操作行：左 清空日志 / 暂停，右 发送 Ctrl-Z | 选项
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .py_2()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1p5()
                                    .child(tool_btn(
                                        "bp-clear",
                                        "清空日志",
                                        Some("icons/trash.svg"),
                                        &p,
                                        false,
                                        true,
                                        false,
                                        false,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(BottomPanelEvent::ClearLogs);
                                        }),
                                    ))
                                    .child(tool_btn(
                                        "bp-pause",
                                        if paused { "继续" } else { "暂停" },
                                        Some(if paused {
                                            "icons/play.svg"
                                        } else {
                                            "icons/pause.svg"
                                        }),
                                        &p,
                                        paused,
                                        false,
                                        !connected && !paused,
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.paused = !this.paused;
                                            cx.emit(BottomPanelEvent::TogglePaused(this.paused));
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1p5()
                                    .child(tool_btn(
                                        "bp-ctrl-z",
                                        "发送 Ctrl-Z",
                                        Some("icons/send.svg"),
                                        &p,
                                        false,
                                        false,
                                        !connected,
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.handle_ctrl_z(cx);
                                        }),
                                    ))
                                    .child(tool_sep(&p))
                                    .child(tool_btn(
                                        "bp-options",
                                        "选项",
                                        Some("icons/sliders-horizontal.svg"),
                                        &p,
                                        options_open,
                                        false,
                                        false,
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            if std::mem::take(
                                                &mut this.options_dismissed_in_capture,
                                            ) {
                                                return;
                                            }
                                            this.options_open = !this.options_open;
                                            cx.notify();
                                        }),
                                    ))
                                    // 选项弹出层（320px 宽，含 34×20 拨动开关与说明）
                                    .when(options_open, |el| {
                                        let self_entity = cx.entity().clone();
                                        el.child(deferred(with_popover_enter(
                                            div()
                                                .id("bp-options-popover")
                                                .absolute()
                                                .bottom(px(34.0))
                                                .right_0()
                                                .w(px(320.0))
                                                .p_2()
                                                .rounded(radius)
                                                .border_1()
                                                .border_color(border)
                                                .bg(bg_elev)
                                                .shadow_lg()
                                                .occlude()
                                                .flex()
                                                .flex_col()
                                                .on_mouse_down_out(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.options_open = false;
                                                        this.options_dismissed_in_capture = true;
                                                        let entity = self_entity.clone();
                                                        window.defer(cx, move |_, cx| {
                                                            entity.update(cx, |s, _| {
                                                                s.options_dismissed_in_capture =
                                                                    false;
                                                            });
                                                        });
                                                        cx.notify();
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .pt_1()
                                                        .pb_0p5()
                                                        .text_size(px(11.0))
                                                        .text_color(muted)
                                                        .child("显示"),
                                                )
                                                .child(option_switch_row(
                                                    "opt-idx",
                                                    "行号",
                                                    "日志行前显示序号",
                                                    show_idx,
                                                    &p,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.show_line_index =
                                                            !this.show_line_index;
                                                        cx.emit(
                                                            BottomPanelEvent::ToggleShowLineIndex(
                                                                this.show_line_index,
                                                            ),
                                                        );
                                                        cx.notify();
                                                    }),
                                                ))
                                                .child(option_switch_row(
                                                    "opt-ts",
                                                    "时间戳",
                                                    "每行显示到达时间",
                                                    show_ts,
                                                    &p,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.show_timestamp = !this.show_timestamp;
                                                        cx.emit(
                                                            BottomPanelEvent::ToggleShowTimestamp(
                                                                this.show_timestamp,
                                                            ),
                                                        );
                                                        cx.notify();
                                                    }),
                                                ))
                                                .child(option_switch_row(
                                                    "opt-hex-disp",
                                                    "HEX显示",
                                                    "日志以十六进制显示",
                                                    hex_display,
                                                    &p,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.display_mode = if this.display_mode
                                                            == DisplayMode::Hex
                                                        {
                                                            DisplayMode::Ascii
                                                        } else {
                                                            DisplayMode::Hex
                                                        };
                                                        cx.emit(
                                                            BottomPanelEvent::ToggleDisplayMode(
                                                                this.display_mode,
                                                            ),
                                                        );
                                                        cx.notify();
                                                    }),
                                                ))
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .pt_2()
                                                        .pb_0p5()
                                                        .text_size(px(11.0))
                                                        .text_color(muted)
                                                        .child("发送"),
                                                )
                                                .child(option_switch_row(
                                                    "opt-hex-send",
                                                    "HEX发送",
                                                    "输入框内容按十六进制发送",
                                                    hex_send,
                                                    &p,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.hex_send = !this.hex_send;
                                                        this.dismiss_suggestions(cx);
                                                        cx.notify();
                                                    }),
                                                ))
                                                .child(option_switch_row(
                                                    "opt-crlf",
                                                    "回车换行",
                                                    "发送后追加 CR LF",
                                                    crlf_on,
                                                    &p,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.line_ending = if this.line_ending
                                                            == LineEnding::Crlf
                                                        {
                                                            LineEnding::None
                                                        } else {
                                                            LineEnding::Crlf
                                                        };
                                                        cx.emit(
                                                            BottomPanelEvent::ToggleLineEnding(
                                                                this.line_ending,
                                                            ),
                                                        );
                                                        cx.notify();
                                                    }),
                                                ))
                                                .child(option_switch_row(
                                                    "opt-log-send",
                                                    "记录发送",
                                                    "把发送的内容写进日志",
                                                    log_send,
                                                    &p,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.log_send = !this.log_send;
                                                        cx.emit(BottomPanelEvent::ToggleLogSend(
                                                            this.log_send,
                                                        ));
                                                        cx.notify();
                                                    }),
                                                )),
                                            "bp-options-pop-enter",
                                            PopoverAnchor::Bottom(34.0),
                                        )))
                                    }),
                            ),
                    )
                    // 输入行：36px 高输入框（内嵌 HEX / CRLF 芯片）+ 96×36px 发送按钮
                    .child(
                        div()
                            .relative()
                            .pb_2()
                            .when(!self.suggestions.items.is_empty(), |el| {
                                el.child(self.suggest_popup(cx))
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(
                                            |this,
                                             ev: &gpui_kit::gpui::MouseDownEvent,
                                             window,
                                             cx| {
                                                let fh = this.input_state.read(cx).focus_handle(cx);
                                                window.focus(&fh, cx);
                                                this.context_menu = Some(ContextMenuState {
                                                    anchor: ev.position,
                                                    items: input_edit_menu_items(
                                                        &this.input_state,
                                                        cx,
                                                    ),
                                                });
                                                cx.stop_propagation();
                                                cx.notify();
                                            },
                                        ),
                                    )
                                    .child(
                                        Input::new(&self.input_state)
                                            .h(px(36.0))
                                            .w_full()
                                            .bg(bg_input)
                                            .border_color(border)
                                            .suffix(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(send_mode_chip(
                                                        "bp-chip-hex",
                                                        "HEX",
                                                        hex_send,
                                                        &p,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.hex_send = !this.hex_send;
                                                            this.dismiss_suggestions(cx);
                                                            cx.notify();
                                                        }),
                                                    ))
                                                    .child(send_mode_chip(
                                                        "bp-chip-crlf",
                                                        "CRLF",
                                                        crlf_on,
                                                        &p,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.line_ending = if this.line_ending
                                                                == LineEnding::Crlf
                                                            {
                                                                LineEnding::None
                                                            } else {
                                                                LineEnding::Crlf
                                                            };
                                                            cx.emit(
                                                                BottomPanelEvent::ToggleLineEnding(
                                                                    this.line_ending,
                                                                ),
                                                            );
                                                            cx.notify();
                                                        }),
                                                    )),
                                            ),
                                    ),
                            )
                            .child(primary_solid_btn(
                                "bp-send",
                                if self.pending_send { "..." } else { "发送" },
                                96.0,
                                36.0,
                                !connected || self.pending_send,
                                &p,
                                cx.listener(|this, _, _, cx| {
                                    this.handle_send(cx);
                                }),
                            )),
                    ),
            )
            // 第三、四排（文件发送 + 日志保存）向上展开，底栏全宽折叠条带 3px 左侧主色条
            .when(self.show_file_log_panel, |root| {
                let send_path_label = self
                    .file_send_path
                    .as_deref()
                    .map(short_file_name)
                    .unwrap_or_else(|| "点击选择发送文件路径".to_string());
                let log_path_label = self
                    .logging_path
                    .as_deref()
                    .map(short_file_name)
                    .unwrap_or_else(|| "点击选择日志保存路径".to_string());
                let send_pct = self.file_send_progress;
                let log_btn_label = if self.logging_error.is_some() && !self.logging_active {
                    "记录失败"
                } else if self.logging_active {
                    "停止"
                } else if self.logging_started {
                    "继续记录"
                } else {
                    "开始记录"
                };

                root.child({
                    // 与 Tauri `flex-col-reverse` 保持一致。展开时折叠标题固定在新增区域上方，
                    // 文件发送和日志保存内容从标题下方依次展开（附带高度与透明度平滑收放）。
                    let extra_closing = !extra_open && self.extra_closing;
                    let extra_animate_open = extra_open && self.extra_animate_open;
                    let extra_mounted = extra_open || extra_closing;
                    let accent_off = primary.alpha(0.22);
                    let accent_on = primary.alpha(0.85);
                    div()
                        .w_full()
                        .flex()
                        .flex_col_reverse()
                        .when(extra_mounted, |el| {
                            let rows = div()
                                .flex()
                                .flex_col()
                                .px_4()
                                .pb_3()
                                .gap_3()
                                // 文件发送行（96×36px 按钮内嵌进度条）
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div()
                                                .id("bp-file-path")
                                                .flex_1()
                                                .min_w_0()
                                                .h(px(36.0))
                                                .px_3()
                                                .rounded(radius_sm)
                                                .border_1()
                                                .border_color(border)
                                                .bg(bg_input)
                                                .flex()
                                                .items_center()
                                                .cursor(CursorStyle::PointingHand)
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.handle_pick_send_file(cx);
                                                    }),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(13.0))
                                                        .text_color(muted)
                                                        .child(SharedString::from(send_path_label)),
                                                ),
                                        )
                                        .child({
                                            let btn_disabled =
                                                !connected || self.file_send_path.is_none();
                                            let btn_err = self.file_send_error.is_some();
                                            div()
                                                .id("bp-send-file")
                                                .relative()
                                                .overflow_hidden()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .w(px(96.0))
                                                .h(px(36.0))
                                                .flex_shrink_0()
                                                .rounded(radius_sm)
                                                .border_1()
                                                .border_color(if btn_err {
                                                    err_color
                                                } else {
                                                    p.border_strong
                                                })
                                                .bg(if btn_err {
                                                    p.danger_overlay
                                                } else {
                                                    bg_elev
                                                })
                                                .text_size(px(13.0))
                                                .text_color(if btn_err { err_color } else { fg })
                                                .when(btn_disabled && !self.file_send_busy, |b| {
                                                    b.opacity(0.45)
                                                })
                                                .when(!btn_disabled && !self.file_send_busy, |b| {
                                                    b.cursor(CursorStyle::PointingHand)
                                                        .active(|s| s.opacity(0.84))
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(|this, _, _, cx| {
                                                                this.handle_send_file(cx);
                                                            }),
                                                        )
                                                })
                                                .when(send_pct > 0.0, |b| {
                                                    b.child(
                                                        div()
                                                            .absolute()
                                                            .top_0()
                                                            .bottom_0()
                                                            .left_0()
                                                            .bg(primary.alpha(0.18))
                                                            .with_spring(
                                                                "bp-file-progress-bar",
                                                                SpringAnimation::new(SPRING_SMOOTH)
                                                                    .to(send_pct / 100.0)
                                                                    .with_epsilon(0.002),
                                                                |el, r| {
                                                                    el.w(relative(
                                                                        r.clamp(0.0, 1.0),
                                                                    ))
                                                                },
                                                            ),
                                                    )
                                                })
                                                .child(if self.file_send_busy {
                                                    format!("发送中 {:.0}%", send_pct)
                                                } else if btn_err {
                                                    "发送失败".into()
                                                } else {
                                                    "发送文件".into()
                                                })
                                        }),
                                )
                                // 日志保存行
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div()
                                                .id("bp-log-path")
                                                .flex_1()
                                                .min_w_0()
                                                .h(px(36.0))
                                                .px_3()
                                                .rounded(radius_sm)
                                                .border_1()
                                                .border_color(if self.logging_error.is_some() {
                                                    err_color
                                                } else {
                                                    border
                                                })
                                                .bg(bg_input)
                                                .flex()
                                                .items_center()
                                                .cursor(CursorStyle::PointingHand)
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.handle_pick_log_path(cx);
                                                    }),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(13.0))
                                                        .text_color(muted)
                                                        .child(SharedString::from(log_path_label)),
                                                ),
                                        )
                                        .child({
                                            let log_err = self.logging_error.is_some()
                                                && !self.logging_active;
                                            div()
                                                .id("bp-log-toggle")
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .w(px(96.0))
                                                .h(px(36.0))
                                                .flex_shrink_0()
                                                .rounded(radius_sm)
                                                .border_1()
                                                .border_color(if log_err {
                                                    err_color
                                                } else {
                                                    p.border_strong
                                                })
                                                .bg(if log_err {
                                                    p.danger_overlay
                                                } else {
                                                    bg_elev
                                                })
                                                .text_size(px(13.0))
                                                .text_color(if log_err { err_color } else { fg })
                                                .cursor(CursorStyle::PointingHand)
                                                .active(|s| s.opacity(0.84))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.handle_toggle_logging(cx);
                                                    }),
                                                )
                                                .child(log_btn_label)
                                        }),
                                );
                            let drawer = div().w_full().overflow_hidden().child(rows);
                            if extra_closing || extra_animate_open {
                                el.child(drawer.with_animation(
                                    if extra_closing {
                                        "bp-extra-drawer-close"
                                    } else {
                                        "bp-extra-drawer-open"
                                    },
                                    Animation::new(DUR_COLLAPSE).with_easing(ease_out_quad),
                                    move |el, d| {
                                        let ratio = if extra_closing { 1.0 - d } else { d };
                                        el.h(px((96.0 * ratio).round()))
                                    },
                                ))
                            } else {
                                el.child(drawer)
                            }
                        })
                        .child(
                            // 全宽折叠标题条（左侧 3px 主色条，点击在标题下方展开）
                            div()
                                .id("bp-extra-toggle")
                                .relative()
                                .w_full()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1p5()
                                .px_4()
                                .py_1p5()
                                .border_t_1()
                                .border_color(border_subtle)
                                .bg(bg_elev)
                                .text_size(px(12.0))
                                .text_color(muted)
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(p.overlay_hover).text_color(fg))
                                .active(|s| s.opacity(0.84))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        if this.extra_open {
                                            this.extra_open = false;
                                            this.extra_closing = true;
                                            this._extra_close_task =
                                                Some(cx.spawn(async move |this, cx| {
                                                    cx.background_executor()
                                                        .timer(DUR_COLLAPSE)
                                                        .await;
                                                    let _ = this.update(cx, |s, cx| {
                                                        if !s.extra_open {
                                                            s.extra_closing = false;
                                                            cx.notify();
                                                        }
                                                    });
                                                }));
                                        } else {
                                            this.extra_open = true;
                                            this.extra_closing = false;
                                            this.extra_animate_open = true;
                                            this._extra_close_task = None;
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(px(3.0))
                                        .with_spring(
                                            "bp-extra-accent-spring",
                                            state_spring(extra_open),
                                            move |el, t| el.bg(lerp_hsla(accent_off, accent_on, t)),
                                        ),
                                )
                                .child(animated_chevron(
                                    "bp-extra-chev",
                                    "icons/chevron-down.svg",
                                    11.0,
                                    muted,
                                    if extra_open { 180.0 } else { 0.0 },
                                ))
                                .child("文件发送 / 日志保存"),
                        )
                })
            })
            .when_some(menu_snap, |el, state| {
                let entity_sel = cx.entity().clone();
                let entity_dis = cx.entity().clone();
                el.child(render_context_menu(
                    &state,
                    _window,
                    cx,
                    move |id, w, cx| {
                        let input = entity_sel.update(cx, |panel, cx| {
                            panel.context_menu = None;
                            cx.notify();
                            panel.input_state.clone()
                        });
                        exec_input_edit_action(&input, &id, w, cx);
                    },
                    move |_, cx| {
                        entity_dis.update(cx, |panel, cx| {
                            panel.context_menu = None;
                            cx.notify();
                        });
                    },
                ))
            })
    }
}

fn option_switch_row(
    id: &'static str,
    label: &'static str,
    desc: &'static str,
    checked: bool,
    p: &NeoPalette,
    on_click: impl Fn(&gpui_kit::gpui::MouseDownEvent, &mut Window, &mut gpui_kit::gpui::App) + 'static,
) -> impl IntoElement {
    let hover_bg = p.overlay_hover;
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(px(32.0))
        .px_2()
        .rounded(px(4.0))
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(
            div()
                .w(px(64.0))
                .flex_shrink_0()
                .text_size(px(13.0))
                .text_color(p.foreground_secondary)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(p.muted_foreground)
                .child(desc),
        )
        .child(neo_switch_track(
            SharedString::from(format!("bp-opt-sw-{id}")),
            checked,
            p,
        ))
}
