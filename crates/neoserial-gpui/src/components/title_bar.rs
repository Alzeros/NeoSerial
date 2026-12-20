//! Windows 原生无边框自定义标题栏（`NeoTitleBar`，1:1 对齐 `TitleBar.svelte`）。
//!
//! 为何不直接复用 `gpui_component::TitleBar`：
//! `gpui_component::TitleBar` 将 `.window_control_area(WindowControlArea::Drag)` 挂在包裹全部子元素的父容器上。
//! 在 Windows 下，`Button` 既不遮挡父级 hitbox 也不在 `MouseDown` 上 `stop_propagation()`，导致
//! `WM_NCHITTEST` 在标题栏按钮上也返回 `HTCAPTION`，继而 `DefWindowProcW(WM_NCLBUTTONDOWN, HTCAPTION)`
//! 吞掉 `WM_NCLBUTTONUP`，使标题栏内所有按钮完全无法点击。
//!
//! `NeoTitleBar` 对齐原版 `TitleBar.svelte` 的 `data-tauri-drag-region` 语义：
//! - 左侧标题区与中间弹性空白区使用 `--background` 并挂 `WindowControlArea::Drag`（原生拖动/双击最大化/系统菜单）；
//! - 右侧图标按钮槽位使用 `--background-elevated` 且完全位于 `Drag` 区域之外，`WM_NCHITTEST` 恒返回 `HTCLIENT`；
//! - 右端 48px 宽最小化/最大化/关闭按钮挂 `WindowControlArea::Min / Max / Close`，保留 Snap Layout 与关窗守卫。

use gpui_kit::component::{Icon, IconName, Sizable as _, TitleBar};
use gpui_kit::gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, TitlebarOptions, Window, WindowControlArea,
    WindowOptions, div, prelude::FluentBuilder as _, px, white,
};

use crate::theme::NeoThemeState;

#[derive(IntoElement)]
pub struct NeoTitleBar {
    height: Pixels,
    compact_controls: bool,
    left_drag: Vec<AnyElement>,
    left_actions: Vec<AnyElement>,
    right_actions: Vec<AnyElement>,
}

impl NeoTitleBar {
    pub fn new() -> Self {
        Self {
            height: px(32.0),
            compact_controls: false,
            left_drag: Vec::new(),
            left_actions: Vec::new(),
            right_actions: Vec::new(),
        }
    }

    /// 使用紧凑 40px 宽窗口控制按钮（对齐设置窗口 `w-10`）。
    pub fn compact_controls(mut self) -> Self {
        self.compact_controls = true;
        self
    }

    pub fn h(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    /// 左侧可拖动区域（应用名、版本号、已连接端口名等非交互内容）。
    pub fn left_drag(mut self, el: impl IntoElement) -> Self {
        self.left_drag.push(el.into_any_element());
        self
    }

    /// 左侧紧跟标题后的交互按钮区（如可更新提醒徽标），不挂 `WindowControlArea::Drag`。
    pub fn left_action(mut self, el: impl IntoElement) -> Self {
        self.left_actions.push(el.into_any_element());
        self
    }

    /// 右侧交互图标按钮区（+ 新窗、置顶、侧栏切换、设置），不挂 `WindowControlArea::Drag`。
    pub fn right_action(mut self, el: impl IntoElement) -> Self {
        self.right_actions.push(el.into_any_element());
        self
    }

    pub fn title_bar_options() -> TitlebarOptions {
        TitleBar::title_bar_options()
    }

    pub fn window_options() -> WindowOptions {
        TitleBar::window_options()
    }
}

impl Default for NeoTitleBar {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for NeoTitleBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let bg_left = p.background;
        let bg_right = p.background_elevated;
        let ctrl_w = if self.compact_controls { 40.0 } else { 48.0 };
        let border = p.border;
        let fg = p.foreground;
        let muted = p.muted_foreground;
        let hover_bg = p.overlay_hover;
        let active_bg = p.foreground.alpha(0.08);
        let close_hover_bg = p.error;
        let close_active_bg = p.error_hover;
        let is_maximized = window.is_maximized();
        let controls = window.window_controls();
        let is_windows = cfg!(target_os = "windows");
        let has_right_actions = !self.right_actions.is_empty();
        let h = self.height;

        let make_win_btn = |id: &'static str,
                            icon: IconName,
                            area: WindowControlArea,
                            is_close: bool| {
            let hbg = if is_close { close_hover_bg } else { hover_bg };
            let abg = if is_close { close_active_bg } else { active_bg };
            let hfg = if is_close { white() } else { fg };
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(ctrl_w))
                .h_full()
                .flex_shrink_0()
                .text_color(muted)
                .hover(move |s| s.bg(hbg).text_color(hfg))
                .active(move |s| s.bg(abg).text_color(hfg))
                .when(is_windows, |el| el.window_control_area(area))
                .child(Icon::new(icon).small())
        };

        div()
            .id("neo-title-bar")
            .flex_shrink_0()
            .w_full()
            .h(h)
            .flex()
            .flex_row()
            .items_center()
            .bg(bg_right)
            .text_color(fg)
            .border_b_1()
            .border_color(border)
            // 1. 左侧标题与状态（--background 底，可拖动窗口 / 双击最大化）
            .child(
                div()
                    .id("neo-titlebar-left-drag")
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .h_full()
                    .pl_3()
                    .pr_2()
                    .gap_2()
                    .bg(bg_left)
                    .when(is_windows, |el| {
                        el.window_control_area(WindowControlArea::Drag)
                    })
                    .children(self.left_drag),
            )
            // 2. 左侧交互区（如更新徽标，无 Drag，保证可点击）
            .when(!self.left_actions.is_empty(), |bar| {
                bar.child(
                    div()
                        .id("neo-titlebar-left-actions")
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .h_full()
                        .pr_1()
                        .gap_1()
                        .bg(bg_left)
                        .children(self.left_actions),
                )
            })
            // 3. 中间弹性拖动空白区（--background 底，占据剩余空间）
            .child(
                div()
                    .id("neo-titlebar-drag-spacer")
                    .flex_1()
                    .min_w(px(16.0))
                    .h_full()
                    .bg(bg_left)
                    .when(is_windows, |el| {
                        el.window_control_area(WindowControlArea::Drag)
                    }),
            )
            // 4. 右侧交互图标按钮区（--background-elevated 底，无 Drag，保证全部可点击）
            .when(has_right_actions, |bar| {
                bar.child(
                    div()
                        .id("neo-titlebar-right-actions")
                        .relative()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .h_full()
                        .bg(bg_right)
                        .children(self.right_actions),
                )
                .child(div().w(px(1.0)).h(px(16.0)).flex_shrink_0().bg(border))
            })
            // 5. 最右侧 Windows 原生窗口控制按钮（48px × 3）
            .child(
                div()
                    .id("neo-titlebar-win-controls")
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .h_full()
                    .bg(bg_right)
                    .when(controls.minimize, |el| {
                        el.child(make_win_btn(
                            "neo-win-min",
                            IconName::WindowMinimize,
                            WindowControlArea::Min,
                            false,
                        ))
                    })
                    .when(controls.maximize, |el| {
                        el.child(make_win_btn(
                            if is_maximized {
                                "neo-win-restore"
                            } else {
                                "neo-win-max"
                            },
                            if is_maximized {
                                IconName::WindowRestore
                            } else {
                                IconName::WindowMaximize
                            },
                            WindowControlArea::Max,
                            false,
                        ))
                    })
                    .child(make_win_btn(
                        "neo-win-close",
                        IconName::WindowClose,
                        WindowControlArea::Close,
                        true,
                    )),
            )
    }
}
