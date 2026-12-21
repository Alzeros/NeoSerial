//! P03 五大风险验证 + M02 主题切换与基础控件交互预览工作台。

use std::sync::{Arc, Mutex};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Sizable as _};
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, AppContext as _, Context, Entity,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render,
    Styled as _, Subscription, Task, Window,
};
use neoserial_core::ui_logic::theme::ThemePreset;

use crate::components::{
    render_context_menu, CollapsibleSection, ConnectionButton, ConnectionButtonAction,
    ConnectionVisualState, ContextMenuItem, ContextMenuState, CopyButton, HelpPopover, NeoSelect,
    NeoSelectEvent, NeoSelectOption, NeoTitleBar, SettingsGroup,
};
use crate::theme::{apply_preset, NeoThemeState};

use super::bridge::{drain_coalesced, CoalesceStats, StreamRate, TokioBridge};
use super::ime_input::{ImeSuggestBar, SpikeSendEvent};
use super::log_viewport::{DisplayMode, LogViewport};

/// P03/M02 综合开发工作台视图。
pub struct SpikeWorkbench {
    bridge: Arc<Mutex<TokioBridge>>,
    viewport: Entity<LogViewport>,
    ime_bar: Entity<ImeSuggestBar>,
    coalesce_stats: CoalesceStats,
    // M02 控件预览态
    controls_open: bool,
    port_select: Entity<NeoSelect>,
    baud_select: Entity<NeoSelect>,
    conn_button: Entity<ConnectionButton>,
    help_popover: Entity<HelpPopover>,
    copy_button: Entity<CopyButton>,
    context_menu: Option<ContextMenuState>,
    control_event_status: String,
    _pump_task: Task<()>,
    _subs: Vec<Subscription>,
}

impl SpikeWorkbench {
    pub fn new(
        bridge: Arc<Mutex<TokioBridge>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let viewport = cx.new(LogViewport::new);
        let ime_bar = cx.new(|cx| ImeSuggestBar::new(window, cx));

        let port_select = cx.new(|_| {
            NeoSelect::new(
                "m02-port-select",
                vec![
                    NeoSelectOption::with_hint(
                        "COM3",
                        "COM3",
                        Some("USB-SERIAL CH340 (COM3)".into()),
                    ),
                    NeoSelectOption::with_hint(
                        "COM5",
                        "COM5",
                        Some("Silicon Labs CP210x UART Bridge (COM5)".into()),
                    ),
                    NeoSelectOption::with_hint("COM12", "COM12", None),
                ],
                "COM3",
            )
            .min_width(px(130.0))
        });
        let baud_select = cx.new(|_| {
            NeoSelect::new(
                "m02-baud-select",
                vec![
                    NeoSelectOption::simple("9600", "9600"),
                    NeoSelectOption::simple("115200", "115200"),
                    NeoSelectOption::simple("921600", "921600"),
                ],
                "115200",
            )
            .min_width(px(110.0))
            .footer_action("+ 添加自定义波特率…")
        });
        let conn_button = cx.new(|_| ConnectionButton::new());
        let help_popover = cx.new(|_| {
            HelpPopover::new(
                "m02-help-pop",
                "M02 基础控件说明",
                "本抽屉用于实时预览 NeoSerial 自定义控件在 4 套预设主题下的视觉与交互表现（悬停 COM 选项可查看设备名提示，日志区右键可弹出防越界菜单）。",
            )
        });
        let copy_button = cx
            .new(|_| CopyButton::new("m02-copy-btn", "复制示例", "AT+CSQ\r\n").min_width(px(84.0)));

        let mut subs = Vec::new();
        let send_bridge = Arc::clone(&bridge);
        subs.push(
            cx.subscribe(&ime_bar, move |_this, _bar, ev: &SpikeSendEvent, _cx| {
                let prefix = if ev.hex_mode { "[HEX] " } else { "" };
                let suffix = if ev.crlf { " \\r\\n" } else { "" };
                if let Ok(guard) = send_bridge.lock() {
                    guard.push_tx_line(format!("{prefix}{}{suffix}", ev.text));
                }
            }),
        );
        subs.push(
            cx.subscribe(&port_select, |this, _, ev: &NeoSelectEvent, cx| {
                if let NeoSelectEvent::Selected(port) = ev {
                    this.control_event_status = format!("选择端口: {port}");
                    cx.notify();
                }
            }),
        );
        subs.push(
            cx.subscribe(&baud_select, |this, _, ev: &NeoSelectEvent, cx| {
                match ev {
                    NeoSelectEvent::Selected(baud) => {
                        this.control_event_status = format!("选择波特率: {baud}");
                    }
                    NeoSelectEvent::FooterClicked => {
                        this.control_event_status = "触发波特率页脚动作 (+ 添加…)".to_string();
                    }
                }
                cx.notify();
            }),
        );
        subs.push(cx.subscribe(
            &conn_button,
            |this, btn, act: &ConnectionButtonAction, cx| {
                let (cur, auto) = {
                    let b = btn.read(cx);
                    (b.state(), b.auto_reconnect())
                };
                match *act {
                    ConnectionButtonAction::PrimaryClicked => {
                        let next = match cur {
                            ConnectionVisualState::Disconnected => {
                                if auto {
                                    ConnectionVisualState::AutoReconnecting
                                } else {
                                    ConnectionVisualState::Connected
                                }
                            }
                            ConnectionVisualState::Connecting
                            | ConnectionVisualState::Connected
                            | ConnectionVisualState::AutoReconnecting => {
                                ConnectionVisualState::Disconnected
                            }
                        };
                        btn.update(cx, |b, cx| b.set_state(next, auto, cx));
                        this.control_event_status = format!("分裂按钮主操作 → {next:?}");
                    }
                    ConnectionButtonAction::ToggleAutoReconnect(enabled) => {
                        this.control_event_status =
                            format!("自动重连开关 → {}", if enabled { "开启" } else { "关闭" });
                    }
                }
                cx.notify();
            },
        ));

        if let Ok(guard) = bridge.lock() {
            guard.trigger_burst(120);
        }

        let rx = bridge.lock().expect("tokio bridge lock").receiver();
        let vp_for_pump = viewport.clone();
        let pump_task = cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut local_stats = CoalesceStats::default();
                let merged = drain_coalesced(first, &rx, 256, &mut local_stats);
                if merged.is_empty() {
                    continue;
                }
                let updated = this.update(cx, |workbench, cx| {
                    workbench.coalesce_stats.wakeups += local_stats.wakeups;
                    workbench.coalesce_stats.batches_drained += local_stats.batches_drained;
                    workbench.coalesce_stats.lines_drained += local_stats.lines_drained;
                    workbench.coalesce_stats.max_batches_per_wakeup = workbench
                        .coalesce_stats
                        .max_batches_per_wakeup
                        .max(local_stats.max_batches_per_wakeup);
                    workbench.coalesce_stats.max_lines_per_wakeup = workbench
                        .coalesce_stats
                        .max_lines_per_wakeup
                        .max(local_stats.max_lines_per_wakeup);
                    vp_for_pump.update(cx, |vp, cx| {
                        vp.append_lines(merged, cx);
                    });
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });

        Self {
            bridge,
            viewport,
            ime_bar,
            coalesce_stats: CoalesceStats::default(),
            controls_open: false,
            port_select,
            baud_select,
            conn_button,
            help_popover,
            copy_button,
            context_menu: None,
            control_event_status: "提示：点右上角切换 4 套预设主题，或在日志区右键打开菜单".into(),
            _pump_task: pump_task,
            _subs: subs,
        }
    }

    fn set_stream_rate(&mut self, rate: StreamRate, cx: &mut Context<Self>) {
        if let Ok(guard) = self.bridge.lock() {
            guard.set_rate(rate);
        }
        cx.notify();
    }

    fn trigger_burst(&mut self, count: usize) {
        if let Ok(guard) = self.bridge.lock() {
            guard.trigger_burst(count);
        }
    }
}

impl Render for SpikeWorkbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active_theme_key = NeoThemeState::global(cx).active_key.clone();
        let scale = window.scale_factor();
        let vp_bounds = window.viewport_size();
        let logical_w = f32::from(vp_bounds.width).round() as i32;
        let logical_h = f32::from(vp_bounds.height).round() as i32;

        let (current_rate, dropped) = self
            .bridge
            .lock()
            .map(|b| (b.rate(), b.dropped_batches()))
            .unwrap_or((StreamRate::Off, 0));

        let vp_ref = self.viewport.read(cx);
        let metrics = vp_ref.metrics();
        let mode = vp_ref.display_mode();
        let font_label = vp_ref.font_pair().label;
        let has_selection = vp_ref.selection().is_some_and(|s| !s.is_empty());
        let copy_notice = vp_ref.last_copy_notice().map(str::to_string);
        let sel_summary = vp_ref
            .selection()
            .filter(|s| !s.is_empty())
            .map(|s| {
                let (a, b) = s.normalized();
                format!(
                    "选区: L{}:{} → L{}:{}",
                    a.line_idx + 1,
                    a.byte_offset,
                    b.line_idx + 1,
                    b.byte_offset
                )
            })
            .unwrap_or_else(|| self.control_event_status.clone());

        let cs = self.coalesce_stats;
        let controls_open = self.controls_open;
        let workbench_entity = cx.entity().clone();
        let menu_state = self.context_menu.clone();

        div()
            .id("spike-workbench-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            // 顶部 32px 无边框自定义标题栏 + 4 套预设主题即时切换（非 Drag 按钮区，确保可点击）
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
                                Label::new("NeoSerial GPUI Dev — M02 主题与基础控件地基")
                                    .text_size(px(12.5)),
                            )
                            .child(
                                Label::new(format!(
                                    "DPI {:.0}% | {logical_w}×{logical_h}",
                                    scale * 100.0
                                ))
                                .text_size(px(11.0))
                                .text_color(theme.muted_foreground),
                            ),
                    )
                    .right_action(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .children(ThemePreset::ALL.into_iter().enumerate().map(|(idx, preset)| {
                                let is_active = active_theme_key == preset.key();
                                Button::new(("theme-btn", idx))
                                    .xsmall()
                                    .when(is_active, |b| b.primary())
                                    .label(preset.label())
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        apply_preset(preset, cx);
                                    }))
                            })),
                    ),
            )
            // 工具栏
            .child(
                div()
                    .id("spike-toolbar")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(Label::new("模拟流:").text_size(px(12.0)))
                                    .child(
                                        Button::new("rate-off")
                                            .xsmall()
                                            .when(current_rate == StreamRate::Off, |b| b.primary())
                                            .label(StreamRate::Off.label())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_stream_rate(StreamRate::Off, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("rate-200")
                                            .xsmall()
                                            .when(current_rate == StreamRate::Moderate200, |b| {
                                                b.primary()
                                            })
                                            .label(StreamRate::Moderate200.label())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_stream_rate(StreamRate::Moderate200, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("rate-2000")
                                            .xsmall()
                                            .when(current_rate == StreamRate::Stress2000, |b| {
                                                b.primary()
                                            })
                                            .label(StreamRate::Stress2000.label())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_stream_rate(StreamRate::Stress2000, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("burst-10k")
                                            .xsmall()
                                            .label("突增 10,000 行")
                                            .on_click(cx.listener(|this, _, _, _| {
                                                this.trigger_burst(10_000);
                                            })),
                                    )
                                    .child(
                                        Button::new("clear-logs")
                                            .xsmall()
                                            .label("清空")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.viewport.update(cx, |vp, cx| vp.clear(cx));
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Button::new("mode-ascii")
                                            .xsmall()
                                            .when(mode == DisplayMode::Ascii, |b| b.primary())
                                            .label("ASCII")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.viewport.update(cx, |vp, cx| {
                                                    vp.set_display_mode(DisplayMode::Ascii, cx);
                                                });
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("mode-hex")
                                            .xsmall()
                                            .when(mode == DisplayMode::Hex, |b| b.primary())
                                            .label(format!("HEX ({}列)", metrics.hex_cols))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.viewport.update(cx, |vp, cx| {
                                                    vp.set_display_mode(DisplayMode::Hex, cx);
                                                });
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("font-cycle")
                                            .xsmall()
                                            .label(format!("字体: {font_label}"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.viewport
                                                    .update(cx, |vp, cx| vp.cycle_font_pair(cx));
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("copy-sel")
                                            .xsmall()
                                            .label("复制选区 (Ctrl+C)")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.viewport.update(cx, |vp, cx| {
                                                    vp.copy_selection_to_clipboard(cx);
                                                });
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                Label::new(format!(
                                    "行数: {}/10000 (淘汰 {}) | 字宽: {:.2}px | 渲染: {:.2}ms (峰 {:.2}ms) | Tokio合并: {}唤醒/{}批(丢{})",
                                    metrics.total_lines,
                                    metrics.evicted_lines,
                                    metrics.measured_char_w,
                                    metrics.last_render_ms,
                                    metrics.max_render_ms,
                                    cs.wakeups,
                                    cs.batches_drained,
                                    dropped
                                ))
                                .text_size(px(11.0))
                                .text_color(theme.muted_foreground),
                            )
                            .child(
                                Label::new(copy_notice.unwrap_or(sel_summary))
                                    .text_size(px(11.0))
                                    .text_color(theme.primary),
                            ),
                    ),
            )
            // M02 可折叠基础控件预览抽屉
            .child(
                div().px_2().pt_2().child(
                    CollapsibleSection::new("m02-controls-drawer", "M02 基础控件预览（NeoSelect / ConnectionButton / HelpPopover / CopyButton）", controls_open)
                        .badge("6 控件就绪")
                        .on_toggle(move |next_open, _window, cx| {
                            workbench_entity.update(cx, |this, cx| {
                                this.controls_open = next_open;
                                cx.notify();
                            });
                        })
                        .child(
                            SettingsGroup::new("连接栏与通用交互控件")
                                .description("支持随顶部 4 套预设主题即时变色")
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_3()
                                        .child(self.port_select.clone())
                                        .child(self.baud_select.clone())
                                        .child(self.conn_button.clone())
                                        .child(self.copy_button.clone())
                                        .child(self.help_popover.clone()),
                                ),
                        ),
                ),
            )
            // 中部：日志虚拟视口（右键触发 M02 视口防越界右键菜单）
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                            this.context_menu = Some(ContextMenuState {
                                anchor: ev.position,
                                items: vec![
                                    ContextMenuItem::action("copy", "复制选区")
                                        .with_shortcut("Ctrl+C")
                                        .disabled(!has_selection),
                                    ContextMenuItem::action("jump_latest", "滚动到最新")
                                        .with_shortcut("End"),
                                    ContextMenuItem::Separator,
                                    ContextMenuItem::action("clear", "清空日志").danger(),
                                ],
                            });
                            cx.notify();
                        }),
                    )
                    .child(self.viewport.clone()),
            )
            // 底部：IME 与联想输入区
            .child(self.ime_bar.clone())
            // M02 浮动右键菜单层
            .when_some(menu_state, |root, state| {
                let entity_sel = cx.entity().clone();
                let entity_dis = cx.entity().clone();
                root.child(render_context_menu(
                    &state,
                    window,
                    cx,
                    move |id, _window, cx| {
                        entity_sel.update(cx, |this, cx| {
                            this.context_menu = None;
                            match id.as_str() {
                                "copy" => {
                                    this.viewport
                                        .update(cx, |vp, cx| vp.copy_selection_to_clipboard(cx));
                                }
                                "jump_latest" => {
                                    this.viewport.update(cx, |vp, cx| vp.jump_to_latest(cx));
                                }
                                "clear" => {
                                    this.viewport.update(cx, |vp, cx| vp.clear(cx));
                                }
                                _ => {}
                            }
                            cx.notify();
                        });
                    },
                    move |_window, cx| {
                        entity_dis.update(cx, |this, cx| {
                            this.context_menu = None;
                            cx.notify();
                        });
                    },
                ))
            })
    }
}
