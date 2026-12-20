//! 对应原 `StatusBar.svelte` + `McpActivityStatus.svelte`：
//! 连接状态 + 收发脉动指示点 + CTS/DSR 指示灯 + Tx/Rx 统计清零 + AI/MCP 实时活动摘要。

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::gpui::{
    Animation, AnimationExt as _, Context, CursorStyle, EventEmitter, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, SharedString, Styled as _, Task, Window,
    div, prelude::FluentBuilder as _, pulsating_between, px,
};
use neoserial_core::mcp::activity::{McpActivitySnapshot, McpActivityState};
use neoserial_core::ui_logic::mcp_activity::{
    accept_activity_snapshot, activity_port, activity_summary, ActivityTone,
};

use crate::app_hub::GlobalAppHub;
use crate::components::motion::{DUR_STATUS_PULSE, lerp_hsla, state_spring};
use crate::theme::NeoThemeState;

#[derive(Clone, Copy, Debug)]
pub enum StatusBarEvent {
    OpenMcpLog,
}

pub fn format_bytes(n: u64) -> String {
    if n < 1024 {
        n.to_string()
    } else if n < 1024 * 1024 {
        format!("{:.1}K", n as f64 / 1024.0)
    } else {
        format!("{:.1}M", n as f64 / (1024.0 * 1024.0))
    }
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub struct StatusBar {
    connected: bool,
    target: Option<neoserial_core::services::connection::WindowPort>,
    port: Option<String>,
    selected_port: String,
    auto_target_port: Option<String>,
    auto_connecting: bool,
    auto_error: String,
    tx_bytes: u64,
    rx_bytes: u64,
    io_active: bool,
    cts: Option<bool>,
    dsr: Option<bool>,
    dir_label_full: bool,
    // M04 AI/MCP 活动状态镜像
    mcp_running: bool,
    mcp_snapshot: Option<McpActivitySnapshot>,
    _pulse_task: Option<Task<()>>,
    _clock_task: Task<()>,
}

impl EventEmitter<StatusBarEvent> for StatusBar {}

impl StatusBar {
    pub fn new(dir_label_full: bool, cx: &mut Context<Self>) -> Self {
        let initial_mcp = cx.global::<GlobalAppHub>().0.read(cx).mcp_activity.clone();
        let (mcp_running, mcp_snapshot) = match initial_mcp {
            Some(st) => (st.running, Some(st.activity)),
            None => (false, None),
        };

        // 每秒驱动一次轻量时钟刷新（仅在 MCP 运行且有活跃/近期调用时重绘）
        let clock_task = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let keep_going = this.update(cx, |bar, cx| {
                if bar.mcp_running
                    && bar
                        .mcp_snapshot
                        .as_ref()
                        .is_some_and(|s| !s.active.is_empty() || !s.recent.is_empty())
                {
                    cx.notify();
                }
            });
            if keep_going.is_err() {
                break;
            }
        });

        Self {
            connected: false,
            target: None,
            port: None,
            selected_port: String::new(),
            auto_target_port: None,
            auto_connecting: false,
            auto_error: String::new(),
            tx_bytes: 0,
            rx_bytes: 0,
            io_active: false,
            cts: None,
            dsr: None,
            dir_label_full,
            mcp_running,
            mcp_snapshot,
            _pulse_task: None,
            _clock_task: clock_task,
        }
    }

    pub fn set_selected_port(&mut self, port: String, cx: &mut Context<Self>) {
        if self.selected_port != port {
            self.selected_port = port;
            cx.notify();
        }
    }

    pub fn set_mcp_activity(&mut self, state: McpActivityState, cx: &mut Context<Self>) {
        self.mcp_running = state.running;
        self.mcp_snapshot = Some(accept_activity_snapshot(
            self.mcp_snapshot.take(),
            state.activity,
        ));
        cx.notify();
    }

    pub fn set_connection(
        &mut self,
        connected: bool,
        target: Option<neoserial_core::services::connection::WindowPort>,
        cx: &mut Context<Self>,
    ) {
        self.connected = connected;
        self.target = target;
        let port = self.target.as_ref().map(|t| t.port.clone());
        self.port = port.clone();
        if !connected {
            self.io_active = false;
            self.cts = None;
            self.dsr = None;
            self._pulse_task = None;
        } else if let Some(p) = port {
            let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
            if let Ok(m) = neoserial_core::services::connection::get_modem_status(&core, &p) {
                if m.connected {
                    self.cts = Some(m.cts);
                    self.dsr = Some(m.dsr);
                } else {
                    self.cts = None;
                    self.dsr = None;
                }
            }
        }
        cx.notify();
    }

    pub fn set_auto_status(
        &mut self,
        port: Option<String>,
        connecting: bool,
        error: String,
        cx: &mut Context<Self>,
    ) {
        self.auto_target_port = port;
        self.auto_connecting = connecting;
        self.auto_error = error;
        cx.notify();
    }

    pub fn set_bytes(&mut self, tx: u64, rx: u64, cx: &mut Context<Self>) {
        let grew = tx > self.tx_bytes || rx > self.rx_bytes;
        self.tx_bytes = tx;
        self.rx_bytes = rx;
        if self.connected && grew {
            self.io_active = true;
            self._pulse_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let _ = this.update(cx, |bar, cx| {
                    bar.io_active = false;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub fn set_modem_status(&mut self, port: &str, cts: bool, dsr: bool, cx: &mut Context<Self>) {
        if self.connected && self.port.as_deref() == Some(port) {
            self.cts = Some(cts);
            self.dsr = Some(dsr);
            cx.notify();
        }
    }

    pub fn set_dir_label_full(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.dir_label_full != full {
            self.dir_label_full = full;
            cx.notify();
        }
    }

    fn handle_reset_stats(&mut self, cx: &mut Context<Self>) {
        if let Some(port) = &self.target {
            let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
            if neoserial_core::services::connection::reset_stats(&core, port).is_err() {
                return;
            }
        }
        self.tx_bytes = 0;
        self.rx_bytes = 0;
        cx.notify();
    }
}

impl Render for StatusBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let bg_elev = p.background_elevated;
        let border = p.border;
        let muted = p.muted_foreground;
        let rx_color = p.rx;
        let warn_color = p.warning;
        let err_color = p.error;

        let tx_label = if self.dir_label_full { "发送" } else { "Tx" };
        let rx_label = if self.dir_label_full { "接收" } else { "Rx" };

        let status_text = if self.connected {
            format!("已连接 {}", self.port.as_deref().unwrap_or(""))
        } else if let Some(ref target) = self.auto_target_port {
            if !self.auto_error.is_empty() {
                format!("重连 {} ({})", target, self.auto_error)
            } else if self.auto_connecting {
                format!("正在连接 {target}")
            } else {
                format!("等待 {target}")
            }
        } else {
            "未连接".to_string()
        };

        let dot_color = if self.connected {
            if self.io_active {
                rx_color
            } else {
                rx_color.alpha(0.75)
            }
        } else if self.auto_target_port.is_some() {
            warn_color
        } else {
            muted
        };

        // 计算右侧 AI/MCP 活动摘要
        let scope_port = activity_port(
            self.connected,
            self.port.as_deref(),
            self.auto_target_port.as_deref(),
            &self.selected_port,
        );
        let show_mcp_status = cx
            .global::<GlobalAppHub>()
            .0
            .read(cx)
            .settings
            .mcp
            .auto_start;
        let (mcp_text, mcp_color, mcp_detail) = if !self.mcp_running {
            ("AI/MCP：未启用".to_string(), muted, String::new())
        } else if let Some(ref snap) = self.mcp_snapshot {
            let sum = activity_summary(snap, scope_port, now_epoch_ms());
            let col = match sum.tone {
                ActivityTone::Active => rx_color,
                ActivityTone::Error => err_color,
                ActivityTone::Idle => muted,
            };
            (format!("AI/MCP：{}", sum.text), col, sum.detail)
        } else {
            ("AI/MCP：就绪".to_string(), muted, String::new())
        };
        let _ = mcp_detail;

        div()
            .id("serial-status-bar")
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .px_4()
            .py_1p5()
            .border_t_1()
            .border_color(border)
            .bg(bg_elev)
            .text_size(px(13.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child({
                                let dot = div()
                                    .flex_shrink_0()
                                    .w(px(if self.io_active { 9.0 } else { 8.0 }))
                                    .h(px(if self.io_active { 9.0 } else { 8.0 }))
                                    .rounded(px(5.0))
                                    .bg(dot_color);
                                if self.io_active {
                                    dot.with_animation(
                                        "sb-io-pulse",
                                        Animation::new(DUR_STATUS_PULSE)
                                            .repeat()
                                            .with_easing(pulsating_between(0.42, 1.0)),
                                        |el, a| el.opacity(a),
                                    )
                                    .into_any_element()
                                } else {
                                    dot.into_any_element()
                                }
                            })
                            .child(
                                div()
                                    .max_w(px(260.0))
                                    .truncate()
                                    .text_color(muted)
                                    .child(SharedString::from(status_text)),
                            ),
                    )
                    .child(div().w(px(1.0)).h(px(14.0)).flex_shrink_0().bg(border))
                    .when(self.connected && self.cts.is_some(), |el| {
                        let cts_hi = self.cts.unwrap_or(false);
                        let dsr_hi = self.dsr.unwrap_or(false);
                        el.child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .font_family("Consolas")
                                .text_color(muted)
                                .child(
                                    div()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded(px(4.0))
                                        .with_spring(
                                            "sb-cts-dot",
                                            state_spring(cts_hi),
                                            move |el, t| {
                                                el.bg(lerp_hsla(muted.alpha(0.35), rx_color, t))
                                            },
                                        ),
                                )
                                .child("CTS"),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .font_family("Consolas")
                                .text_color(muted)
                                .child(
                                    div()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded(px(4.0))
                                        .with_spring(
                                            "sb-dsr-dot",
                                            state_spring(dsr_hi),
                                            move |el, t| {
                                                el.bg(lerp_hsla(muted.alpha(0.35), rx_color, t))
                                            },
                                        ),
                                )
                                .child("DSR"),
                        )
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("Consolas")
                            .text_color(muted)
                            .child(format!("{tx_label}: {}", format_bytes(self.tx_bytes))),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("Consolas")
                            .text_color(rx_color)
                            .child(format!("{rx_label}: {}", format_bytes(self.rx_bytes))),
                    )
                    .child(
                        div()
                            .id("sb-reset-stats")
                            .flex_shrink_0()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(muted)
                            .hover(move |s| s.text_color(err_color))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.handle_reset_stats(cx);
                                }),
                            )
                            .child("清空"),
                    ),
            )
            // 右侧 AI/MCP 活动摘要按钮（mcp.auto_start 关闭时隐藏，对齐 StatusBar.svelte）
            .when(show_mcp_status, |el| {
                el.child(
                    div()
                        .id("sb-mcp-activity")
                        .max_w(px(260.0))
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .cursor(CursorStyle::PointingHand)
                        .text_size(px(12.0))
                        .text_color(mcp_color)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.emit(StatusBarEvent::OpenMcpLog);
                            }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded(px(3.0))
                                .bg(mcp_color),
                        )
                        .child(div().truncate().child(SharedString::from(mcp_text))),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_byte_counts_like_status_bar() {
        assert_eq!(format_bytes(0), "0");
        assert_eq!(format_bytes(999), "999");
        assert_eq!(format_bytes(1024), "1.0K");
        assert_eq!(format_bytes(1536), "1.5K");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.0M");
    }
}
