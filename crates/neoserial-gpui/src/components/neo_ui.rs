//! 对齐 Tauri v0.3.13 `src/app.css` 的通用视觉原语（工具胶囊、页签胶囊、拨动开关、复选框、SVG 图标）。

use gpui_kit::component::Icon;
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, Animation, AnimationExt as _, App, CursorStyle,
    ElementId, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, SpringAnimation, StatefulInteractiveElement as _, Styled as _, Window,
};

use super::motion::{
    child_motion_id, ease_out_cubic, lerp_f32, lerp_hsla, state_spring, DUR_FAST, SPRING_SWITCH,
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

/// `gpui-kit-assets` 自带的 `github.svg` 是实心图标；覆盖为与 Tauri `lucide-svelte` 一致的线性描边版。
const LUCIDE_GITHUB_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 22v-4a4.8 4.8 0 0 0-1-3.5c3 0 6-2 6-5.5.08-1.25-.27-2.48-1-3.5.28-1.15.28-2.35 0-3.5 0 0-1 0-3 1.5-2.64-.5-5.36-.5-8 0C6 2 5 2 5 2c-.3 1.15-.3 2.35 0 3.5A5.403 5.403 0 0 0 4 9c0 3.5 3 5.5 6 5.5-.39.49-.68 1.05-.85 1.65-.17.6-.22 1.23-.15 1.85v4" /><path d="M9 18c-4.51 2-5-2-7-2" /></svg>"#;

/// 组合图标源：仅内嵌 NeoSerial 实际用到的 Lucide 图标，其余回退到 `gpui_kit::assets::Assets`（避免引入全部 1,500+ SVG）。
#[derive(Clone, Copy, Debug, Default)]
pub struct NeoAppAssets;

impl gpui_kit::gpui::AssetSource for NeoAppAssets {
    fn load(&self, path: &str) -> gpui_kit::gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == "icons/github.svg" {
            return Ok(Some(std::borrow::Cow::Borrowed(LUCIDE_GITHUB_SVG)));
        }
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

    let id = id.into();
    let motion_id = child_motion_id(&id, "tool-btn");
    let off_bg = p.foreground.alpha(0.06);
    let on_bg = p.primary.alpha(0.14);
    let off_fg = p.foreground_secondary;
    let on_fg = p.primary;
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
        .text_size(px(12.0))
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .active(|s| s.opacity(0.82))
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    on_click(ev, window, cx);
                })
        })
        .when_some(icon_path, |el, path| {
            el.child(neo_icon(path, 13.0, if active { on_fg } else { off_fg }))
        })
        .child(label.into())
        .with_spring(motion_id, state_spring(active), move |el, t| {
            el.bg(lerp_hsla(off_bg, on_bg, t))
                .text_color(lerp_hsla(off_fg, on_fg, t))
        })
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
    let id = id.into();
    let motion_id = child_motion_id(&id, "tab-chip");
    let off_bg = p.foreground.alpha(0.06);
    let on_bg = p.primary.alpha(0.14);
    let off_fg = p.muted_foreground;
    let on_fg = p.primary;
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
        .text_size(px(12.0))
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .active(|s| s.opacity(0.82))
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(label.into())
        .with_spring(motion_id, state_spring(active), move |el, t| {
            el.bg(lerp_hsla(off_bg, on_bg, t))
                .text_color(lerp_hsla(off_fg, on_fg, t))
        })
}

/// 对应 `.switch`（34×20px 圆角拨动开关 + 16×16 白色滑块，阻尼弹簧驱动滑块位移与轨道色过渡）。
pub fn neo_switch_track(
    id: impl Into<ElementId>,
    checked: bool,
    p: &NeoPalette,
) -> impl IntoElement {
    let base_id = id.into();
    let track_id = child_motion_id(&base_id, "sw-track");
    let thumb_id = child_motion_id(&base_id, "sw-thumb");
    let off_bg = p.overlay_track;
    let on_bg = p.primary;
    let target = if checked { 1.0f32 } else { 0.0f32 };

    div()
        .relative()
        .w(px(34.0))
        .h(px(20.0))
        .flex_shrink_0()
        .rounded(px(10.0))
        .with_spring(
            track_id,
            SpringAnimation::new(SPRING_SWITCH)
                .to(target)
                .with_epsilon(0.004),
            move |el, t| el.bg(lerp_hsla(off_bg, on_bg, t)),
        )
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(gpui_kit::gpui::white())
                .shadow_sm()
                .with_spring(
                    thumb_id,
                    SpringAnimation::new(SPRING_SWITCH)
                        .to(target)
                        .with_epsilon(0.004),
                    |el, t| el.left(px(lerp_f32(2.0, 16.0, t))),
                ),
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
    let id = id.into();
    let box_id = child_motion_id(&id, "cb-box");
    let check_id = child_motion_id(&id, "cb-mark");
    let off_border = p.border_strong;
    let on_border = p.primary;
    let off_bg = p.background_input;
    let on_bg = p.primary;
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
        .when(disabled, |el| el.opacity(0.5))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .active(|s| s.opacity(0.8))
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    on_toggle(ev, window, cx);
                })
        })
        .when(checked, |el| {
            el.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(neo_icon("icons/check.svg", 10.0, p.primary_foreground))
                    .with_animation(
                        check_id,
                        Animation::new(DUR_FAST).with_easing(ease_out_cubic),
                        |el, d| el.opacity(d),
                    ),
            )
        })
        .with_spring(box_id, state_spring(checked), move |el, t| {
            el.border_color(lerp_hsla(off_border, on_border, t))
                .bg(lerp_hsla(off_bg, on_bg, t))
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
    let id = id.into();
    let motion_id = child_motion_id(&id, "send-chip");
    let off_bg = p.foreground.alpha(0.0);
    let on_bg = p.primary.alpha(0.14);
    let off_fg = p.muted_foreground.opacity(0.65);
    let on_fg = p.primary;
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
        .font_family("Consolas")
        .text_size(px(11.0))
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .active(|s| s.opacity(0.78))
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(label)
        .with_spring(motion_id, state_spring(active), move |el, t| {
            el.bg(lerp_hsla(off_bg, on_bg, t))
                .text_color(lerp_hsla(off_fg, on_fg, t))
        })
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
                .active(|s| s.opacity(0.86))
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
                .active(|s| s.opacity(0.82))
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
        .active(|s| s.opacity(0.86))
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(label.into())
}

#[cfg(test)]
mod tests {
    use super::NeoAppAssets;
    use gpui_kit::gpui::AssetSource;

    #[test]
    fn github_icon_uses_outline_lucide_svg() {
        let bytes = NeoAppAssets
            .load("icons/github.svg")
            .unwrap()
            .expect("github.svg should exist");
        let svg = std::str::from_utf8(&bytes).unwrap();
        assert!(svg.contains(r#"fill="none""#));
        assert!(svg.contains(r#"stroke="currentColor""#));
        assert!(NeoAppAssets
            .list("icons/")
            .unwrap()
            .iter()
            .any(|p| p == "icons/github.svg"));
    }
}
