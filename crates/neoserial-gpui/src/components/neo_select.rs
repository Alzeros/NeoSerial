//! 对应原 `CustomSelect.svelte`：带悬停设备友好名提示、视口自动向上翻转与可选页脚动作的下拉框。

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::gpui::{
    anchored, canvas, deferred, div, point, prelude::FluentBuilder as _, px, Anchor, Bounds,
    Context, CursorStyle, ElementId, EventEmitter, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};

use crate::theme::NeoThemeState;

/// 下拉选项（`hint` 用于 COM 串口的 SetupAPI 设备友好名悬停提示）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeoSelectOption {
    pub value: String,
    pub label: String,
    pub hint: Option<String>,
}

impl NeoSelectOption {
    pub fn simple(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            hint: None,
        }
    }

    pub fn with_hint(
        value: impl Into<String>,
        label: impl Into<String>,
        hint: Option<String>,
    ) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            hint,
        }
    }
}

/// 下拉框事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeoSelectEvent {
    Selected(String),
    FooterClicked,
}

/// 可选向上翻转计算的纯函数（便于单测覆盖视口底部越界逻辑）。
pub fn should_flip_upward(
    trigger_bottom_px: f32,
    viewport_height_px: f32,
    menu_height_px: f32,
) -> bool {
    let space_below = viewport_height_px - trigger_bottom_px;
    space_below < menu_height_px + 8.0 && trigger_bottom_px > menu_height_px + 8.0
}

pub struct NeoSelect {
    id: ElementId,
    focus_handle: Option<FocusHandle>,
    options: Vec<NeoSelectOption>,
    selected: String,
    placeholder: String,
    disabled: bool,
    open: bool,
    dismissed_in_capture: bool,
    open_upward: bool,
    hovered_idx: Option<usize>,
    footer_action: Option<String>,
    min_width: Pixels,
    fill_width: bool,
    max_menu_height: Pixels,
    scroll_handle: ScrollHandle,
    menu_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl EventEmitter<NeoSelectEvent> for NeoSelect {}

impl NeoSelect {
    pub fn new(
        id: impl Into<ElementId>,
        options: Vec<NeoSelectOption>,
        selected: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            focus_handle: None,
            options,
            selected: selected.into(),
            placeholder: "请选择".to_string(),
            disabled: false,
            open: false,
            dismissed_in_capture: false,
            open_upward: false,
            hovered_idx: None,
            footer_action: None,
            min_width: px(120.0),
            fill_width: false,
            max_menu_height: px(240.0),
            scroll_handle: ScrollHandle::new(),
            menu_bounds: Rc::new(Cell::new(None)),
        }
    }

    /// 让下拉框撑满父容器宽度（用于设置页表单行）。
    pub fn fill_width(mut self) -> Self {
        self.fill_width = true;
        self
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    pub fn min_width(mut self, w: Pixels) -> Self {
        self.min_width = w;
        self
    }

    pub fn footer_action(mut self, label: impl Into<String>) -> Self {
        self.footer_action = Some(label.into());
        self
    }

    pub fn set_options(&mut self, options: Vec<NeoSelectOption>, cx: &mut Context<Self>) {
        self.options = options;
        cx.notify();
    }

    pub fn set_selected(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.selected = value.into();
        cx.notify();
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        if disabled {
            self.open = false;
        }
        cx.notify();
    }

    pub fn selected(&self) -> &str {
        &self.selected
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            self.hovered_idx = None;
            cx.notify();
        }
    }

    fn current_display(&self) -> (String, Option<String>) {
        if let Some(opt) = self.options.iter().find(|o| o.value == self.selected) {
            (opt.label.clone(), opt.hint.clone())
        } else if !self.selected.is_empty() {
            (self.selected.clone(), None)
        } else {
            (self.placeholder.clone(), None)
        }
    }
}

impl Render for NeoSelect {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let bg_input = p.background_input;
        let bg_popover = p.background_elevated;
        let bg_deep = p.background_deep;
        let border = p.border;
        let border_strong = p.border_strong;
        let fg = p.foreground;
        let muted = p.muted_foreground;
        let primary = p.primary;
        let accent = p.overlay_hover;
        let radius_sm = px(p.radius_sm);
        let radius = px(p.radius);

        let (label, _selected_hint) = self.current_display();
        let disabled = self.disabled;
        let open = self.open && !disabled;
        let open_upward = self.open_upward;
        let hovered_tip = self.hovered_idx.and_then(|i| {
            self.options
                .get(i)
                .and_then(|o| o.hint.clone())
                .map(|h| (i, h))
        });
        let vp_w = f32::from(window.viewport_size().width);
        let vp_h = f32::from(window.viewport_size().height);
        let est_menu_h = ((self.options.len().max(1) as f32) * 30.0
            + if self.footer_action.is_some() {
                39.0
            } else {
                0.0
            }
            + 8.0)
            .min(f32::from(self.max_menu_height));
        let fh = self
            .focus_handle
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let fh_click = fh.clone();

        let fill_width = self.fill_width;
        div()
            .id(self.id.clone())
            .track_focus(&fh)
            .relative()
            .when(fill_width, |el| el.w_full().min_w(self.min_width))
            .when(!fill_width, |el| el.w(self.min_width))
            .on_key_down(cx.listener(|this: &mut Self, ev: &KeyDownEvent, _, cx| {
                if this.disabled {
                    return;
                }
                let total = this.options.len() + usize::from(this.footer_action.is_some());
                match ev.keystroke.key.as_str() {
                    "escape" | "tab" if this.open => {
                        this.close(cx);
                        cx.stop_propagation();
                    }
                    "down" => {
                        if !this.open {
                            this.open = true;
                            this.hovered_idx = this
                                .options
                                .iter()
                                .position(|o| o.value == this.selected)
                                .or_else(|| (total > 0).then_some(0));
                        } else if total > 0 {
                            this.hovered_idx =
                                Some(this.hovered_idx.map_or(0, |i| (i + 1) % total));
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "up" => {
                        if !this.open {
                            this.open = true;
                            this.hovered_idx = this
                                .options
                                .iter()
                                .position(|o| o.value == this.selected)
                                .or_else(|| total.checked_sub(1));
                        } else if total > 0 {
                            this.hovered_idx = Some(
                                this.hovered_idx
                                    .map_or(total - 1, |i| (i + total - 1) % total),
                            );
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "enter" | "space" => {
                        if !this.open {
                            this.open = true;
                            this.hovered_idx = this
                                .options
                                .iter()
                                .position(|o| o.value == this.selected)
                                .or_else(|| (total > 0).then_some(0));
                        } else if let Some(idx) = this.hovered_idx {
                            if let Some(opt) = this.options.get(idx) {
                                let val = opt.value.clone();
                                this.selected = val.clone();
                                this.open = false;
                                this.hovered_idx = None;
                                cx.emit(NeoSelectEvent::Selected(val));
                            } else if idx == this.options.len() && this.footer_action.is_some() {
                                this.open = false;
                                this.hovered_idx = None;
                                cx.emit(NeoSelectEvent::FooterClicked);
                            }
                        } else {
                            this.open = false;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("neo-select-trigger")
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .h(px(32.0))
                    .pl(px(10.0))
                    .pr(px(24.0))
                    .rounded(radius_sm)
                    .border_1()
                    .border_color(if open { primary } else { border_strong })
                    .bg(if disabled { bg_deep } else { bg_input })
                    .text_color(if disabled { muted } else { fg })
                    .text_size(px(13.0))
                    .shadow_sm()
                    .when(disabled, |el| el.opacity(0.6))
                    .when(!disabled, |el| {
                        el.cursor(CursorStyle::PointingHand)
                            .hover(move |s| s.border_color(primary))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Self, ev: &gpui_kit::gpui::MouseDownEvent, w, cx| {
                                if this.disabled {
                                    return;
                                }
                                if std::mem::take(&mut this.dismissed_in_capture) {
                                    cx.stop_propagation();
                                    return;
                                }
                                w.focus(&fh_click, cx);
                                this.open = !this.open;
                                if this.open {
                                    this.open_upward = should_flip_upward(
                                        f32::from(ev.position.y) + 16.0,
                                        vp_h,
                                        est_menu_h,
                                    );
                                    this.hovered_idx =
                                        this.options.iter().position(|o| o.value == this.selected);
                                } else {
                                    this.hovered_idx = None;
                                }
                                cx.stop_propagation();
                                cx.notify();
                            },
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .truncate()
                            .child(SharedString::from(label)),
                    )
                    .child(div().absolute().right(px(8.0)).flex().items_center().child(
                        crate::components::motion::animated_chevron(
                            crate::components::motion::child_motion_id(&self.id, "sel-chev"),
                            "icons/chevron-down.svg",
                            12.0,
                            muted,
                            if open { 180.0 } else { 0.0 },
                        ),
                    )),
            )
            .when(open, |el| {
                let options = self.options.clone();
                let selected_val = self.selected.clone();
                let hovered_idx = self.hovered_idx;
                let footer = self.footer_action.clone();
                let max_h = self.max_menu_height;
                let menu_anim_id = crate::components::motion::child_motion_id(&self.id, "sel-menu");
                let menu_anchor = if open_upward {
                    crate::components::motion::PopoverAnchor::Bottom(36.0)
                } else {
                    crate::components::motion::PopoverAnchor::Top(36.0)
                };

                let self_entity = cx.entity().clone();
                let menu_bounds_slot = self.menu_bounds.clone();
                el.child(deferred(crate::components::motion::with_popover_enter(
                    div()
                        .id("neo-select-menu")
                        .absolute()
                        .left_0()
                        .w_full()
                        .when(!open_upward, |m| m.top(px(36.0)))
                        .when(open_upward, |m| m.bottom(px(36.0)))
                        .flex()
                        .flex_col()
                        .py_1()
                        .rounded(radius)
                        .border_1()
                        .border_color(border)
                        .bg(bg_popover)
                        .shadow_lg()
                        .occlude()
                        .on_mouse_down_out(cx.listener(move |this: &mut Self, _, window, cx| {
                            this.close(cx);
                            this.dismissed_in_capture = true;
                            let entity = self_entity.clone();
                            window.defer(cx, move |_, cx| {
                                entity.update(cx, |s, _| s.dismissed_in_capture = false);
                            });
                        }))
                        .child(
                            canvas(
                                move |b, _, _| {
                                    menu_bounds_slot.set(Some(b));
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(
                            div()
                                .id("neo-select-scroll")
                                .max_h(max_h)
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll_handle)
                                .flex()
                                .flex_col()
                                .when(options.is_empty(), |list| {
                                    list.child(
                                        div()
                                            .h(px(30.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .px_3()
                                            .text_size(px(12.0))
                                            .text_color(muted)
                                            .child("暂无可选项"),
                                    )
                                })
                                .children(options.into_iter().enumerate().map(|(idx, opt)| {
                                    let is_sel = opt.value == selected_val;
                                    let is_hov = hovered_idx == Some(idx);
                                    let val_clone = opt.value.clone();
                                    div()
                                        .id(("neo-select-item", idx))
                                        .h(px(30.0))
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .px_3()
                                        .cursor(CursorStyle::PointingHand)
                                        .when(is_hov, |row| row.bg(accent))
                                        .text_size(px(13.0))
                                        .font_weight(if is_sel {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if is_sel { primary } else { fg })
                                        .on_hover(cx.listener(
                                            move |this, hovered: &bool, _, cx| {
                                                if *hovered {
                                                    this.hovered_idx = Some(idx);
                                                } else if this.hovered_idx == Some(idx) {
                                                    this.hovered_idx = None;
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.selected = val_clone.clone();
                                                this.open = false;
                                                this.hovered_idx = None;
                                                cx.emit(NeoSelectEvent::Selected(
                                                    val_clone.clone(),
                                                ));
                                                cx.notify();
                                            }),
                                        )
                                        .child(
                                            div().truncate().child(SharedString::from(opt.label)),
                                        )
                                })),
                        )
                        // 可选页脚动作（如波特率 "+ 添加…"）
                        .when_some(footer, |menu, action_label| {
                            let footer_hov = hovered_idx == Some(self.options.len());
                            menu.child(div().my_1().h(px(1.0)).w_full().bg(border))
                                .child(
                                    div()
                                        .id("neo-select-footer")
                                        .h(px(30.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .px_2()
                                        .when(footer_hov, |r| r.bg(accent))
                                        .cursor(CursorStyle::PointingHand)
                                        .text_size(px(13.0))
                                        .text_color(primary)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.open = false;
                                                cx.emit(NeoSelectEvent::FooterClicked);
                                                cx.notify();
                                            }),
                                        )
                                        .child(SharedString::from(action_label)),
                                )
                        }),
                    menu_anim_id,
                    menu_anchor,
                )))
                // 悬停设备友好名独立气泡提示（渲染在菜单滚动容器外侧，1:1 对齐 CustomSelect.svelte）
                .when_some(
                    hovered_tip.zip(self.menu_bounds.get()),
                    |el, ((idx, hint), mb)| {
                        let right_space = vp_w - f32::from(mb.right()) - 8.0;
                        let left_space = f32::from(mb.left()) - 8.0;
                        let side_right = right_space >= 248.0 || right_space >= left_space;
                        let space = if side_right { right_space } else { left_space };
                        let max_w = space.clamp(80.0, 240.0);
                        let tip_x = if side_right {
                            f32::from(mb.right()) + 8.0
                        } else {
                            f32::from(mb.left()) - 8.0
                        };
                        let scroll_y = f32::from(self.scroll_handle.offset().y);
                        let tip_y = (f32::from(mb.top()) + 4.0 + (idx as f32) * 30.0 + scroll_y)
                            .clamp(4.0, (vp_h - 72.0).max(4.0));
                        el.child(deferred(
                            anchored()
                                .anchor(if side_right {
                                    Anchor::TopLeft
                                } else {
                                    Anchor::TopRight
                                })
                                .position(point(px(tip_x), px(tip_y)))
                                .snap_to_window_with_margin(px(8.0))
                                .child(
                                    div()
                                        .max_w(px(max_w))
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(radius_sm)
                                        .border_1()
                                        .border_color(border)
                                        .bg(bg_popover)
                                        .shadow_lg()
                                        .text_size(px(12.0))
                                        .line_height(px(18.0))
                                        .text_color(fg)
                                        .child(SharedString::from(hint)),
                                ),
                        ))
                    },
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flips_upward_only_when_bottom_space_insufficient_and_top_fits() {
        // 靠底部，上方空间充足 → 向上翻转
        assert!(should_flip_upward(700.0, 760.0, 200.0));
        // 靠顶部，下方充足 → 向下展开
        assert!(!should_flip_upward(80.0, 760.0, 200.0));
        // 极矮窗口上下都不够 → 保持向下不超出顶边
        assert!(!should_flip_upward(100.0, 220.0, 200.0));
    }
}
