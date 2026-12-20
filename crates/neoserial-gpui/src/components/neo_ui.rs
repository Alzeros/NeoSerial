//! 对齐 Tauri v0.3.13 `src/app.css` 的通用视觉原语（工具胶囊、页签胶囊、拨动开关、复选框、SVG 图标）。

use gpui_kit::component::Icon;
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, App, CursorStyle, ElementId, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString,
    Styled as _, Window,
};

use crate::theme::NeoPalette;

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Activity,
        ArrowDownToLine,
        BookOpen,
        BookmarkPlus,
        Check,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        ChevronUp,
        CircleAlert,
        CircleArrowUp,
        Code,
        Copy,
        Download,
        ExternalLink,
        Eye,
        EyeOff,
        FolderOpen,
        Funnel,
        Github,
        Info,
        PanelRight,
        PanelRightClose,
        Pause,
        Pin,
        PinOff,
        Play,
        Plug,
        Plus,
        RefreshCw,
        Repeat2,
        Rocket,
        RotateCcw,
        Save,
        Search,
        Send,
        Settings,
        Settings2,
        SlidersHorizontal,
        Trash,
        TriangleAlert,
        WholeWord,
        X,
    ]
);

/// 组合图标源：仅内嵌 NeoSerial 实际用到的 Lucide 图标，其余回退到 `gpui_kit::assets::Assets`（避免引入全部 1,500+ SVG）。
#[derive(Clone, Copy, Debug, Default)]
pub struct NeoAppAssets;

impl gpui_kit::gpui::AssetSource for NeoAppAssets {
    fn load(
        &self,
        path: &str,
    ) -> gpui_kit::gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(data) = ExtraIcons.load(path)? {
            return Ok(Some(data));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::gpui::Result<Vec<SharedString>> {
        let mut out = ExtraIcons.list(path)?;
        out.extend(gpui_kit::assets::Assets.list(path)?);
        out.sort();
        out.dedup();
        Ok(out)
    }
}

/// 从 `gpui-kit-assets` 加载标准 Lucide SVG 图标（路径形如 `"icons/plus.svg"`）。
#[inline]
pub fn neo_icon(path: &'static str, size_px: f32, color: Hsla) -> impl IntoElement {
    Icon::default()
        .path(path)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .text_color(color)
}

/// 对应 `.tool-btn`（28px 高无描边浅底胶囊，含可选 13px Lucide 图标）。
/// 传 `compact = true` 对应 `.tool-btn-sm`（24px 高）。
#[allow(clippy::too_many_arguments)]
pub fn tool_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon_path: Option<&'static str>,
    p: &NeoPalette,
    active: bool,
    danger_hover: bool,
    disabled: bool,
    compact: bool,
    on_click: impl Fn(&gpui_kit::gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let h = if compact { 24.0 } else { 28.0 };
    let px_pad = if compact { 9.0 } else { 10.0 };
    let radius = if compact { 5.0 } else { p.radius_sm };

    let bg = if active {
        p.primary.alpha(0.14)
    } else {
        p.foreground.alpha(0.06)
    };
    let fg = if active {
        p.primary
    } else {
        p.foreground_secondary
    };
    let hover_bg = if active {
        p.primary.alpha(0.18)
    } else if danger_hover {
        p.danger_overlay
    } else {
        p.foreground.alpha(0.10)
    };
    let hover_fg = if active {
        p.primary
    } else if danger_hover {
        p.error
    } else {
        p.foreground
    };

    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(h))
        .px(px(px_pad))
        .flex_shrink_0()
        .rounded(px(radius))
        .bg(bg)
        .text_size(px(12.0))
        .text_color(fg)
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    on_click(ev, window, cx);
                })
        })
        .when_some(icon_path, |el, path| el.child(neo_icon(path, 13.0, fg)))
        .child(label.into())
}

/// 对应 `.tool-sep`（1×14px 竖向细分隔线）。
#[inline]
pub fn tool_sep(p: &NeoPalette) -> impl IntoElement {
    div()
        .w(px(1.0))
        .h(px(14.0))
        .mx(px(2.0))
        .flex_shrink_0()
        .bg(p.border)
}

/// 对应 `.tab-chip`（26px 页签胶囊，无描边无阴影；选中为淡主色底+主色字）。
pub fn tab_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: &NeoPalette,
    active: bool,
    on_click: impl Fn(&gpui_kit::gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let bg = if active {
        p.primary.alpha(0.14)
    } else {
        p.foreground.alpha(0.06)
    };
    let fg = if active {
        p.primary
    } else {
        p.muted_foreground
    };
    let hover_fg = if active { p.primary } else { p.foreground };
    let hover_bg = if active {
        p.primary.alpha(0.18)
    } else {
        p.foreground.alpha(0.10)
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(26.0))
        .px(px(10.0))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .bg(bg)
        .text_size(px(12.0))
        .text_color(fg)
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(label.into())
}

/// 对应 `.switch`（34×20px 圆角拨动开关 + 16×16 白色滑块）。
pub fn neo_switch_track(checked: bool, p: &NeoPalette) -> impl IntoElement {
    div()
        .relative()
        .w(px(34.0))
        .h(px(20.0))
        .flex_shrink_0()
        .rounded(px(10.0))
        .bg(if checked { p.primary } else { p.overlay_track })
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(if checked { 16.0 } else { 2.0 }))
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(gpui_kit::gpui::white())
                .shadow_sm(),
        )
}

/// 对应表格内小型 `accent-color: var(--primary)` 复选框（14×14px）。
pub fn neo_checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    p: &NeoPalette,
    on_toggle: impl Fn(&gpui_kit::gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let border_col = if checked { p.primary } else { p.border_strong };
    let bg_col = if checked {
        p.primary
    } else {
        p.background_input
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .rounded(px(3.5))
        .border_1()
        .border_color(border_col)
        .bg(bg_col)
        .when(disabled, |el| el.opacity(0.5))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    on_toggle(ev, window, cx);
                })
        })
        .when(checked, |el| {
            el.child(neo_icon("icons/check.svg", 10.0, p.primary_foreground))
        })
}

/// 对应 `.send-mode-chip`（发送框内嵌微型模式切换芯片：`HEX` / `CRLF`）。
pub fn send_mode_chip(
    id: impl Into<ElementId>,
    label: &'static str,
    active: bool,
    p: &NeoPalette,
    on_click: impl Fn(&gpui_kit::gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let bg = if active {
        p.primary.alpha(0.14)
    } else {
        p.foreground.alpha(0.0)
    };
    let fg = if active {
        p.primary
    } else {
        p.muted_foreground.opacity(0.65)
    };
    let hover_bg = if active {
        p.primary.alpha(0.22)
    } else {
        p.overlay_hover
    };
    let hover_fg = if active { p.primary } else { p.foreground };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(22.0))
        .px(px(7.0))
        .flex_shrink_0()
        .rounded(px(4.0))
        .bg(bg)
        .font_family("Consolas")
        .text_size(px(11.0))
        .text_color(fg)
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(label)
}

/// 对应 `.btn-primary`（实心主色按钮，如左侧「发送」）。
pub fn primary_solid_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    w_px: f32,
    h_px: f32,
    disabled: bool,
    p: &NeoPalette,
    on_click: impl Fn(&gpui_kit::gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = p.primary_hover;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(w_px))
        .h(px(h_px))
        .px(px(16.0))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.primary)
        .bg(p.primary)
        .text_size(px(13.0))
        .text_color(p.primary_foreground)
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg).border_color(hover_bg))
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    on_click(ev, window, cx);
                })
        })
        .child(label.into())
}

/// 对应 `.btn-primary-soft`（淡主色底 + 主色描边 + 主色字，如侧栏「运行」按钮）。
pub fn primary_soft_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    w_px: f32,
    h_px: f32,
    disabled: bool,
    p: &NeoPalette,
    on_click: impl Fn(&gpui_kit::gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = p.primary.alpha(0.15);
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(w_px))
        .h(px(h_px))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.primary)
        .bg(p.primary.alpha(0.08))
        .text_size(px(13.0))
        .text_color(p.primary)
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    on_click(ev, window, cx);
                })
        })
        .child(label.into())
}

/// 对应 `.btn-danger-solid`（红底白字，如序列运行中「停止」）。
pub fn danger_solid_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    w_px: f32,
    h_px: f32,
    p: &NeoPalette,
    on_click: impl Fn(&gpui_kit::gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = p.error_hover;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(w_px))
        .h(px(h_px))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.error)
        .bg(p.error)
        .text_size(px(13.0))
        .text_color(gpui_kit::gpui::white())
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg).border_color(hover_bg))
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(label.into())
}
