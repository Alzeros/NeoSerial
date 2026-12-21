//! 视口自适应定位的浮动右键菜单（防越界裁切，支持分隔线、禁用态、危险态与快捷键提示）。

use gpui_kit::component::input::{Copy, Cut, InputState, Paste, SelectAll, TextareaState};
use gpui_kit::gpui::{
    anchored, deferred, div, prelude::FluentBuilder as _, px, App, CursorStyle, Entity,
    Focusable as _, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    Point, SharedString, Styled as _, Window,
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

/// 统一编辑右键菜单支持的输入控件目标。
#[derive(Clone)]
pub enum EditMenuTarget {
    Input(Entity<InputState>),
    Textarea(Entity<TextareaState>),
}

/// 为 `InputState` 或 `TextareaState` 构建与应用其余位置风格一致的编辑右键菜单条目。
pub fn edit_menu_items(target: &EditMenuTarget, cx: &App) -> Vec<ContextMenuItem> {
    let (caps, has_text) = match target {
        EditMenuTarget::Input(state) => {
            let input = state.read(cx);
            (input.context_menu_capabilities(), !input.value().is_empty())
        }
        EditMenuTarget::Textarea(state) => {
            let area = state.read(cx);
            (area.context_menu_capabilities(), !area.value().is_empty())
        }
    };
    let enabled = !caps.is_disabled();
    let editable = enabled && !caps.is_readonly();
    let copyable = caps.is_copyable();

    vec![
        ContextMenuItem::action("input_cut", "剪切")
            .with_shortcut("Ctrl+X")
            .disabled(!(editable && copyable)),
        ContextMenuItem::action("input_copy", "复制")
            .with_shortcut("Ctrl+C")
            .disabled(!copyable),
        ContextMenuItem::action("input_paste", "粘贴")
            .with_shortcut("Ctrl+V")
            .disabled(!editable),
        ContextMenuItem::Separator,
        ContextMenuItem::action("input_select_all", "全选")
            .with_shortcut("Ctrl+A")
            .disabled(!has_text),
    ]
}

/// 在目标输入控件上执行统一编辑右键菜单动作。
pub fn exec_edit_menu_action(
    target: &EditMenuTarget,
    action_id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let fh = match target {
        EditMenuTarget::Input(state) => state.read(cx).focus_handle(cx),
        EditMenuTarget::Textarea(state) => state.read(cx).focus_handle(cx),
    };
    window.focus(&fh, cx);
    match action_id {
        "input_cut" => fh.dispatch_action(&Cut, window, cx),
        "input_copy" => fh.dispatch_action(&Copy, window, cx),
        "input_paste" => fh.dispatch_action(&Paste, window, cx),
        "input_select_all" => fh.dispatch_action(&SelectAll, window, cx),
        _ => {}
    }
}

/// 为 `InputState` 构建与应用其余位置风格一致的编辑右键菜单条目。
pub fn input_edit_menu_items(state: &Entity<InputState>, cx: &App) -> Vec<ContextMenuItem> {
    edit_menu_items(&EditMenuTarget::Input(state.clone()), cx)
}

/// 在目标 `InputState` 上执行统一编辑右键菜单动作。
pub fn exec_input_edit_action(
    state: &Entity<InputState>,
    action_id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    exec_edit_menu_action(&EditMenuTarget::Input(state.clone()), action_id, window, cx);
}

/// 渲染视口自适应浮动右键菜单。
pub fn render_context_menu(
    state: &ContextMenuState,
    _window: &Window,
    cx: &App,
    on_select: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let p = &NeoThemeState::global(cx).palette;
    let menu_w = 196.0f32;
    let bg = p.background_elevated;
    let border = p.border;
    let fg = p.foreground;
    let muted = p.muted_foreground;
    let error = p.error;
    let hover = p.overlay_hover;
    let danger_hover = p.danger_overlay;
    let radius_sm = px(p.radius_sm);
    let anchor_key = format!(
        "neo-ctx-enter-{}-{}",
        f32::from(state.anchor.x).round() as i32,
        f32::from(state.anchor.y).round() as i32
    );

    // `ev.position` 为窗口坐标系；使用 `anchored()` 直接按窗口坐标定位，避免在子容器内叠加父偏移。
    deferred(
        anchored()
            .position(state.anchor)
            .snap_to_window_with_margin(px(8.0))
            .child(crate::components::motion::with_menu_enter(
                div()
                    .id("neo-context-menu")
                    .relative()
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
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_select(id.clone(), window, cx);
                                                },
                                            )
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
                SharedString::from(anchor_key),
                0.0,
            )),
    )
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
