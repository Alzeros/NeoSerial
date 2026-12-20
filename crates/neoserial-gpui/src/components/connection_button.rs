//! 对应原 `ConnectionButton.svelte`：连接 / 断开 + 自动重连分裂按钮。

use gpui_kit::gpui::{
    AnimationExt as _, Context, CursorStyle, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, deferred, div,
    prelude::FluentBuilder as _, px,
};

use super::motion::{
    PopoverAnchor, animated_chevron, lerp_hsla, state_spring, with_popover_enter,
};
use crate::theme::NeoThemeState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionVisualState {
    Disconnected,
    Connecting,
    Connected,
    /// 已开启自动重连且当前正在等待/重连目标串口。
    AutoReconnecting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionButtonAction {
    /// 点击主按钮：断开态→连接；已连/重连中→断开/取消。
    PrimaryClicked,
    /// 下拉菜单勾选/取消“断线后自动重连”。
    ToggleAutoReconnect(bool),
}

pub struct ConnectionButton {
    focus_handle: Option<FocusHandle>,
    state: ConnectionVisualState,
    auto_reconnect: bool,
    disabled: bool,
    menu_open: bool,
    dismissed_in_capture: bool,
}

impl EventEmitter<ConnectionButtonAction> for ConnectionButton {}

impl ConnectionButton {
    pub fn new() -> Self {
        Self {
            focus_handle: None,
            state: ConnectionVisualState::Disconnected,
            auto_reconnect: false,
            disabled: false,
            menu_open: false,
            dismissed_in_capture: false,
        }
    }

    pub fn set_state(
        &mut self,
        state: ConnectionVisualState,
        auto_reconnect: bool,
        cx: &mut Context<Self>,
    ) {
        self.state = state;
        self.auto_reconnect = auto_reconnect;
        cx.notify();
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        if disabled {
            self.menu_open = false;
        }
        cx.notify();
    }

    pub fn state(&self) -> ConnectionVisualState {
        self.state
    }

    pub fn auto_reconnect(&self) -> bool {
        self.auto_reconnect
    }
}

impl Default for ConnectionButton {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for ConnectionButton {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let radius_sm = px(p.radius_sm);
        let radius = px(p.radius);

        let is_connected = matches!(
            self.state,
            ConnectionVisualState::Connected | ConnectionVisualState::AutoReconnecting
        );
        let (off_bg, off_border, off_fg) = if self.state == ConnectionVisualState::Connecting {
            (p.primary_hover, p.primary_hover, p.primary_foreground)
        } else {
            (p.primary, p.primary, p.primary_foreground)
        };
        let (on_bg, on_border, on_fg) = (p.danger_overlay, p.error, p.error);
        let (hover_bg, fg, label) = match self.state {
            ConnectionVisualState::Disconnected | ConnectionVisualState::Connecting => {
                (p.primary_hover, p.primary_foreground, "连接")
            }
            ConnectionVisualState::Connected | ConnectionVisualState::AutoReconnecting => {
                (p.danger_overlay_hover, p.error, "断开")
            }
        };

        let border = p.border;
        let popover = p.background_elevated;
        let text_fg = p.foreground;
        let primary = p.primary;
        let row_hover = p.overlay_hover;
        let disabled = self.disabled;
        let menu_open = self.menu_open && !disabled;
        let auto_reconnect = self.auto_reconnect;
        let fh = self
            .focus_handle
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let fh_primary = fh.clone();
        let fh_chev = fh.clone();

        div()
            .id("neo-conn-split-btn")
            .track_focus(&fh)
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .w(px(96.0))
            .h(px(36.0))
            .rounded(radius_sm)
            .border_1()
            .text_size(px(13.0))
            .when(disabled, |el| el.opacity(0.45))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if this.disabled {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "escape" | "tab" if this.menu_open => {
                        this.menu_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "down" if !this.menu_open => {
                        this.menu_open = true;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "enter" | "space" => {
                        if this.menu_open {
                            let next = !this.auto_reconnect;
                            this.auto_reconnect = next;
                            cx.emit(ConnectionButtonAction::ToggleAutoReconnect(next));
                        } else {
                            cx.emit(ConnectionButtonAction::PrimaryClicked);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            // 左侧主操作区（72px）
            .child(
                div()
                    .id("neo-conn-primary")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .h_full()
                    .w(px(71.0))
                    .rounded_l(radius_sm)
                    .when(!disabled, |el| {
                        el.cursor(CursorStyle::PointingHand)
                            .hover(move |s| s.bg(hover_bg))
                            .active(|s| s.opacity(0.84))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            if this.disabled {
                                return;
                            }
                            w.focus(&fh_primary, cx);
                            this.menu_open = false;
                            cx.emit(ConnectionButtonAction::PrimaryClicked);
                            cx.notify();
                        }),
                    )
                    .when(auto_reconnect, |el| {
                        el.child(crate::components::neo_ui::neo_icon(
                            "icons/repeat-2.svg",
                            13.0,
                            fg,
                        ))
                    })
                    .child(label),
            )
            // 分隔细线
            .child(
                div()
                    .w(px(1.0))
                    .h(px(16.0))
                    .flex_shrink_0()
                    .bg(fg.alpha(0.30)),
            )
            // 右侧自动重连下拉箭头（24px）
            .child(
                div()
                    .id("neo-conn-chevron")
                    .flex()
                    .items_center()
                    .justify_center()
                    .h_full()
                    .w(px(23.0))
                    .rounded_r(radius_sm)
                    .when(!disabled, |el| {
                        el.cursor(CursorStyle::PointingHand)
                            .hover(move |s| s.bg(hover_bg))
                            .active(|s| s.opacity(0.84))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            if this.disabled {
                                return;
                            }
                            if std::mem::take(&mut this.dismissed_in_capture) {
                                cx.stop_propagation();
                                return;
                            }
                            w.focus(&fh_chev, cx);
                            this.menu_open = !this.menu_open;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(animated_chevron(
                        "neo-conn-chev-rot",
                        "icons/chevron-down.svg",
                        13.0,
                        fg,
                        if menu_open { 180.0 } else { 0.0 },
                    )),
            )
            // 分裂下拉菜单
            .when(menu_open, |el| {
                let self_entity = cx.entity().clone();
                el.child(deferred(with_popover_enter(
                    div()
                        .id("neo-conn-menu")
                        .absolute()
                        .top(px(40.0))
                        .right_0()
                        .w(px(96.0))
                        .py_1()
                        .rounded(radius)
                        .border_1()
                        .border_color(border)
                        .bg(popover)
                        .shadow_lg()
                        .occlude()
                        .on_mouse_down_out(cx.listener(move |this, _, window, cx| {
                            this.menu_open = false;
                            this.dismissed_in_capture = true;
                            let entity = self_entity.clone();
                            window.defer(cx, move |_, cx| {
                                entity.update(cx, |s, _| s.dismissed_in_capture = false);
                            });
                            cx.notify();
                        }))
                        .child(
                            div()
                                .id("neo-conn-toggle-auto")
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .h(px(30.0))
                                .px_1p5()
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(row_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        let next = !this.auto_reconnect;
                                        this.auto_reconnect = next;
                                        cx.emit(ConnectionButtonAction::ToggleAutoReconnect(next));
                                        cx.notify();
                                    }),
                                )
                                .child(crate::components::neo_ui::neo_checkbox(
                                    "neo-conn-auto-cb",
                                    auto_reconnect,
                                    false,
                                    p,
                                    cx.listener(|this, _, _, cx| {
                                        let next = !this.auto_reconnect;
                                        this.auto_reconnect = next;
                                        cx.emit(ConnectionButtonAction::ToggleAutoReconnect(next));
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(if auto_reconnect { primary } else { text_fg })
                                        .child("自动重连"),
                                ),
                        ),
                    "neo-conn-menu-enter",
                    PopoverAnchor::Top(40.0),
                )))
            })
            .with_spring(
                "neo-conn-state-spring",
                state_spring(is_connected),
                move |el, t| {
                    el.bg(lerp_hsla(off_bg, on_bg, t))
                        .border_color(lerp_hsla(off_border, on_border, t))
                        .text_color(lerp_hsla(off_fg, on_fg, t))
                },
            )
    }
}
