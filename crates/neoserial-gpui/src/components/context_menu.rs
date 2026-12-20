//! 视口自适应定位的浮动右键菜单（防越界裁切，支持分隔线、禁用态、危险态与快捷键提示）。

use gpui_kit::gpui::{
    App, CursorStyle, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Pixels, Point, SharedString, Styled as _, Window, deferred, div, prelude::FluentBuilder as _,
    px,
};

use crate::theme::NeoThemeState;

/// 菜单条目定义。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextMenuItem {
    Action {
        id: String,
        label: String,
        shortcut: Option<String>,
        disabled: bool,
        danger: bool,
    },
    Separator,
}

impl ContextMenuItem {
    pub fn action(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Action {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            disabled: false,
            danger: false,
        }
    }

    pub fn with_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        if let Self::Action {
            shortcut: ref mut s,
            ..
        } = self
        {
            *s = Some(shortcut.into());
        }
        self
    }

    pub fn disabled(mut self, is_disabled: bool) -> Self {
        if let Self::Action {
            disabled: ref mut d,
            ..
        } = self
        {
            *d = is_disabled;
        }
        self
    }

    pub fn danger(mut self) -> Self {
        if let Self::Action {
            danger: ref mut d, ..
        } = self
        {
            *d = true;
        }
        self
    }
}

/// 右键菜单打开态快照。
#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub anchor: Point<Pixels>,
    pub items: Vec<ContextMenuItem>,
}

/// 纯函数：将右键菜单坐标夹逼到窗口视口内（防止靠近右边或底边被裁切）。
pub fn clamp_popup_position(
    anchor_x: f32,
    anchor_y: f32,
    menu_w: f32,
    menu_h: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    let margin = 8.0;
    let x = if anchor_x + menu_w + margin > viewport_w {
        (viewport_w - menu_w - margin).max(margin)
    } else {
        anchor_x.max(margin)
    };
    let y = if anchor_y + menu_h + margin > viewport_h {
        (viewport_h - menu_h - margin).max(margin)
    } else {
        anchor_y.max(margin)
    };
    (x, y)
}

/// 渲染视口自适应浮动右键菜单。
pub fn render_context_menu(
    state: &ContextMenuState,
    window: &Window,
    cx: &App,
    on_select: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let p = &NeoThemeState::global(cx).palette;
    let vp = window.viewport_size();
    let menu_w = 196.0f32;
    let menu_h = state
        .items
        .iter()
        .map(|it| match it {
            ContextMenuItem::Separator => 9.0,
            ContextMenuItem::Action { .. } => 28.0,
        })
        .sum::<f32>()
        + 10.0;
    let (left, top) = clamp_popup_position(
        f32::from(state.anchor.x),
        f32::from(state.anchor.y),
        menu_w,
        menu_h,
        f32::from(vp.width),
        f32::from(vp.height),
    );

    let bg = p.background_elevated;
    let border = p.border;
    let fg = p.foreground;
    let muted = p.muted_foreground;
    let error = p.error;
    let hover = p.overlay_hover;
    let danger_hover = p.danger_overlay;
    let radius_sm = px(p.radius_sm);

    deferred(crate::components::motion::with_menu_enter(
        div()
            .id("neo-context-menu")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_w))
            .p_1()
            .rounded(radius_sm)
            .border_1()
            .border_color(border)
            .bg(bg)
            .shadow_lg()
            .occlude()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down_out(move |_, window, cx| {
                on_dismiss(window, cx);
            })
            .children(state.items.iter().cloned().enumerate().map(|(idx, item)| {
                let on_select = on_select.clone();
                match item {
                    ContextMenuItem::Separator => div()
                        .id(("ctx-sep", idx))
                        .my_1()
                        .h(px(1.0))
                        .w_full()
                        .bg(border)
                        .into_any_element(),
                    ContextMenuItem::Action {
                        id,
                        label,
                        shortcut,
                        disabled,
                        danger,
                    } => {
                        let text_color = if disabled {
                            muted
                        } else if danger {
                            error
                        } else {
                            fg
                        };
                        let hover_bg = if danger { danger_hover } else { hover };
                        div()
                            .id(("ctx-item", idx))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .px_2()
                            .py_1()
                            .rounded(px(4.0))
                            .text_size(px(12.5))
                            .text_color(text_color)
                            .when(!disabled, |row| {
                                row.cursor(CursorStyle::PointingHand)
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        cx.stop_propagation();
                                        on_select(id.clone(), window, cx);
                                    })
                            })
                            .child(SharedString::from(label))
                            .when_some(shortcut, |row, sc| {
                                row.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(muted)
                                        .child(SharedString::from(sc)),
                                )
                            })
                            .into_any_element()
                    }
                }
            })),
        "neo-context-menu-enter",
        top,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_right_and_bottom_overflow_into_viewport() {
        let (x, y) = clamp_popup_position(1200.0, 740.0, 196.0, 150.0, 1280.0, 760.0);
        assert_eq!(x, 1280.0 - 196.0 - 8.0);
        assert_eq!(y, 760.0 - 150.0 - 8.0);

        let (x2, y2) = clamp_popup_position(120.0, 100.0, 196.0, 150.0, 1280.0, 760.0);
        assert_eq!((x2, y2), (120.0, 100.0));
    }
}
