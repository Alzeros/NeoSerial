//! 对齐 Tauri v0.3.13 设置页的共享视觉原语（`SettingsGroup`、`Collapsible`、`SettingsHelp`、开关行、胶囊与按钮）。

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use crate::components::motion::{
    animated_chevron, child_motion_id, lerp_hsla, state_spring, with_menu_enter, CollapseReveal,
};
use crate::components::neo_icon;
use crate::theme::NeoPalette;
use gpui_kit::component::{
    input::{Input, InputState},
    Sizable as _,
};
use gpui_kit::gpui::{
    anchored, canvas, deferred, div, img, point, prelude::FluentBuilder as _, px, white, Anchor,
    AnimationExt as _, AnyElement, App, Bounds, CursorStyle, Div, ElementId, Entity, FontWeight,
    Image, ImageFormat, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};

pub(super) const LATIN_FONT_PRESETS: &[(&str, &str)] = &[
    ("default", "默认"),
    ("Consolas", "Consolas"),
    ("Cascadia Code", "Cascadia Code"),
    ("JetBrains Mono", "JetBrains Mono"),
    ("Courier New", "Courier New"),
];

pub(super) const CJK_FONT_PRESETS: &[(&str, &str)] = &[
    ("default", "跟随英文"),
    ("Microsoft YaHei", "微软雅黑"),
    ("DengXian", "等线"),
    ("SimSun", "宋体"),
    ("KaiTi", "楷体"),
    ("Sarasa Mono SC", "更纱黑体"),
];

pub(super) const SMS_VALIDITY_PRESETS: &[(Option<u8>, &str)] = &[
    (None, "不指定"),
    (Some(11), "1 小时"),
    (Some(71), "6 小时"),
    (Some(143), "12 小时"),
    (Some(167), "1 天"),
    (Some(168), "2 天"),
    (Some(170), "4 天"),
    (Some(173), "7 天"),
    (Some(196), "30 天"),
];

pub(super) fn normalize_font_key(presets: &[(&str, &str)], raw: &str) -> String {
    let cleaned = raw
        .split(',')
        .next()
        .unwrap_or(raw)
        .trim()
        .trim_matches('"')
        .trim_matches('\'');
    presets
        .iter()
        .find(|(v, _)| v.eq_ignore_ascii_case(cleaned) || (*v == "default" && cleaned.is_empty()))
        .map(|(v, _)| (*v).to_string())
        .unwrap_or_else(|| {
            if cleaned.is_empty() {
                "default".to_string()
            } else {
                cleaned.to_string()
            }
        })
}

/// 按当前 DPI 物理像素重采样 NeoSerial 应用图标，避免 GPUI 单级纹理缩小时出现条纹和透明黑边。
pub(super) fn app_icon_element(size_px: f32, scale_factor: f32) -> impl IntoElement {
    let target_px = (size_px * scale_factor.max(1.0)).round().clamp(16.0, 256.0) as u32;
    static ICONS: OnceLock<Mutex<HashMap<u32, Arc<Image>>>> = OnceLock::new();
    let image = {
        let mut cache = ICONS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache
            .entry(target_px)
            .or_insert_with(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    build_app_icon_png(target_px),
                ))
            })
            .clone()
    };
    img(image).w(px(size_px)).h(px(size_px)).rounded(px(8.0))
}

fn build_app_icon_png(target_px: u32) -> Vec<u8> {
    use image::imageops::{crop_imm, resize, FilterType};
    use image::{ExtendedColorType, ImageEncoder as _, RgbaImage};

    const MASTER_PNG: &[u8] = include_bytes!("../../../../../assets/neoserial_icon_512.png");
    const BG: [u8; 3] = [244, 241, 232];
    const INSET: u32 = 24;

    let decoded = image::load_from_memory_with_format(MASTER_PNG, image::ImageFormat::Png)
        .expect("embedded NeoSerial 512px icon must be valid PNG")
        .into_rgba8();
    let cropped = crop_imm(
        &decoded,
        INSET,
        INSET,
        decoded.width() - INSET * 2,
        decoded.height() - INSET * 2,
    )
    .to_image();
    // 合成到图标自身暖米色底色，彻底去除透明边缘在直线 alpha 双线性插值下的灰边。
    let mut opaque = RgbaImage::new(cropped.width(), cropped.height());
    for (dst, src) in opaque.pixels_mut().zip(cropped.pixels()) {
        let a = src[3] as u32;
        let inv = 255 - a;
        dst[0] = ((src[0] as u32 * a + BG[0] as u32 * inv + 127) / 255) as u8;
        dst[1] = ((src[1] as u32 * a + BG[1] as u32 * inv + 127) / 255) as u8;
        dst[2] = ((src[2] as u32 * a + BG[2] as u32 * inv + 127) / 255) as u8;
        dst[3] = 255;
    }
    let resized = resize(&opaque, target_px, target_px, FilterType::Lanczos3);
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            resized.as_raw(),
            target_px,
            target_px,
            ExtendedColorType::Rgba8,
        )
        .expect("encoding resized NeoSerial icon PNG must succeed");
    out
}

/// 对应 `Input` 在亮色模式下显式纯白底色。
pub(super) fn white_input(state: &Entity<InputState>, p: &NeoPalette) -> Input {
    Input::new(state)
        .small()
        .bg(p.background_input)
        .border_color(p.border)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupVariant {
    Rows,
    Padded,
    Bare,
}

/// 对应 `SettingsGroup.svelte`：组名在框外（12px semibold muted），框内支持 `Rows` / `Padded` / `Bare`。
pub(super) fn settings_group(
    label: impl Into<SharedString>,
    first: bool,
    variant: GroupVariant,
    help: Option<AnyElement>,
    description: Option<AnyElement>,
    children: Vec<AnyElement>,
    p: &NeoPalette,
) -> Div {
    let mut wrap = div()
        .flex()
        .flex_col()
        .min_w_0()
        .when(!first, |el| el.mt(px(12.0)));

    wrap = wrap.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .mx(px(2.0))
            .mb(px(6.0))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.muted_foreground)
            .child(label.into())
            .when_some(help, |el, h| el.child(h)),
    );

    if let Some(desc) = description {
        wrap = wrap.child(
            div()
                .mt(px(-2.0))
                .mx(px(2.0))
                .mb(px(6.0))
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(p.muted_foreground)
                .child(desc),
        );
    }

    match variant {
        GroupVariant::Bare => wrap.children(children),
        GroupVariant::Padded => wrap.child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .border_1()
                .border_color(p.border)
                .rounded(px(p.radius))
                .px(px(12.0))
                .py(px(14.0))
                .children(children),
        ),
        GroupVariant::Rows => {
            let mut box_el = div()
                .flex()
                .flex_col()
                .min_w_0()
                .border_1()
                .border_color(p.border)
                .rounded(px(p.radius));
            for (idx, child) in children.into_iter().enumerate() {
                if idx > 0 {
                    box_el = box_el.child(div().h(px(1.0)).w_full().bg(p.border));
                }
                box_el = box_el.child(child);
            }
            wrap.child(box_el)
        }
    }
}

/// 对应 `Collapsible.svelte`（`variant="row"`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn collapsible_row(
    id: &'static str,
    title: &'static str,
    summary: String,
    open: bool,
    help: Option<AnyElement>,
    p: &NeoPalette,
    on_toggle: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    body: Option<AnyElement>,
) -> Div {
    let hover_bg = p.overlay_hover;
    let chev_id = SharedString::from(format!("collapse-chev-{id}"));
    let body_anim_id = SharedString::from(format!("collapse-body-{id}"));
    let mut header = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .pr(px(10.0))
        .hover(move |s| s.bg(hover_bg))
        .child(
            div()
                .id(SharedString::from(format!("collapse-{id}")))
                .flex()
                .flex_1()
                .min_w_0()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pl(px(12.0))
                .py(px(6.0))
                .cursor(CursorStyle::PointingHand)
                .active(|s| s.opacity(0.84))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_toggle(ev, w, cx);
                })
                .child(animated_chevron(
                    chev_id,
                    "icons/chevron-right.svg",
                    13.0,
                    p.muted_foreground,
                    if open { 90.0 } else { 0.0 },
                ))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.foreground)
                        .child(title),
                )
                .when(!open && !summary.is_empty(), |el| {
                    el.child(
                        div()
                            .ml_auto()
                            .pl(px(8.0))
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(p.muted_foreground)
                            .child(summary),
                    )
                }),
        );
    if let Some(h) = help {
        header = header.child(h);
    }

    let mut container = div().flex().flex_col().min_w_0().child(header);
    if let Some(content) = body {
        container = container.child(CollapseReveal::new(
            body_anim_id,
            open,
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .py(px(6.0))
                .pl(px(31.0))
                .pr(px(12.0))
                .child(content),
        ));
    }
    container
}

/// 对应 `Collapsible.svelte`（`variant="inline"`，用于 `McpSetup`）。
pub(super) fn collapsible_inline(
    id: &'static str,
    title: &'static str,
    open: bool,
    p: &NeoPalette,
    on_toggle: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    body: Option<AnyElement>,
) -> Div {
    let hover_bg = p.overlay_hover;
    let chev_id = SharedString::from(format!("collapse-in-chev-{id}"));
    let body_anim_id = SharedString::from(format!("collapse-in-body-{id}"));
    let mut wrap = div()
        .flex()
        .flex_col()
        .min_w_0()
        .mb(px(2.0))
        .border_b_1()
        .border_color(p.border_subtle)
        .child(
            div()
                .id(SharedString::from(format!("collapse-in-{id}")))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(4.0))
                .py(px(8.0))
                .rounded(px(4.0))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .active(|s| s.opacity(0.84))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_toggle(ev, w, cx);
                })
                .child(animated_chevron(
                    chev_id,
                    "icons/chevron-right.svg",
                    13.0,
                    p.muted_foreground,
                    if open { 90.0 } else { 0.0 },
                ))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.foreground)
                        .child(title),
                ),
        );
    if let Some(content) = body {
        wrap = wrap.child(CollapseReveal::new(
            body_anim_id,
            open,
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .px(px(4.0))
                .pt(px(8.0))
                .pb(px(12.0))
                .child(content),
        ));
    }
    wrap
}

/// 对应 `.switch-row`：标签在左、34×20 拨动轨道贴右，可选 `SettingsHelp` 紧跟轨道右侧。
pub(super) fn switch_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    help: Option<AnyElement>,
    p: &NeoPalette,
    on_toggle: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let id = id.into();
    let sw_id = child_motion_id(&id, "set-sw");
    let label_el = div()
        .id(id)
        .flex()
        .flex_1()
        .min_w_0()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .when(disabled, |el| el.opacity(0.55).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .active(|s| s.opacity(0.84))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_toggle(ev, w, cx);
                })
        })
        .child(
            div()
                .text_size(px(13.0))
                .text_color(p.foreground)
                .child(label.into()),
        )
        .child(crate::components::neo_switch_track(sw_id, checked, p));

    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .child(label_el)
        .when_some(help, |el, h| el.child(h))
}

/// 对应 `SettingsHelp.svelte`：紧凑 `Info` / `CircleAlert` 图标按钮 + 窗口内自动避让的浮层说明气泡。
#[allow(clippy::too_many_arguments)]
pub(super) fn help_icon(
    id: &'static str,
    is_alert: bool,
    open: bool,
    bounds_slot: Rc<Cell<Option<Bounds<Pixels>>>>,
    title: &'static str,
    body: &'static str,
    p: &NeoPalette,
    on_toggle: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let icon_path = if is_alert {
        "icons/circle-alert.svg"
    } else {
        "icons/info.svg"
    };
    let fg = if open { p.primary } else { p.muted_foreground };
    let hover_bg = p.overlay_hover;
    let hover_fg = p.foreground;
    let target_bounds = if open { bounds_slot.get() } else { None };
    let bounds_capture = bounds_slot;
    div()
        .relative()
        .flex_shrink_0()
        .child(
            div()
                .id(SharedString::from(format!("help-{id}")))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(9.0))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_toggle(ev, w, cx);
                })
                .when(open, |el| {
                    el.child(
                        canvas(
                            move |bounds, _, _| {
                                bounds_capture.set(Some(bounds));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                })
                .child(neo_icon(icon_path, 13.0, fg)),
        )
        .when_some(target_bounds, |el, target| {
            let pop_anim_id = SharedString::from(format!("help-pop-anim-{id}"));
            el.child(deferred(
                anchored()
                    .attach(target, Anchor::BottomLeft)
                    .anchor(Anchor::TopLeft)
                    .offset(point(px(0.0), px(4.0)))
                    .snap_to_window_with_margin(px(8.0))
                    .child(with_menu_enter(
                        div()
                            .id(SharedString::from(format!("help-pop-{id}")))
                            .relative()
                            .w(px(260.0))
                            .p(px(10.0))
                            .rounded(px(p.radius_sm))
                            .border_1()
                            .border_color(p.border)
                            .bg(p.background_elevated)
                            .shadow_md()
                            .occlude()
                            .on_mouse_down_out(move |ev, w, cx| {
                                on_close(ev, w, cx);
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.foreground)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .line_height(px(18.0))
                                            .text_color(p.muted_foreground)
                                            .child(body),
                                    ),
                            ),
                        pop_anim_id,
                        0.0,
                    )),
            ))
        })
        .into_any_element()
}

/// 对应 `.btn-secondary`（elevated 底 + `border-strong` 描边）。
#[allow(clippy::too_many_arguments)]
pub(super) fn btn_secondary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon_path: Option<&'static str>,
    text_override: Option<gpui_kit::gpui::Hsla>,
    disabled: bool,
    h_px: f32,
    px_pad: f32,
    font_px: f32,
    danger_hover: bool,
    p: &NeoPalette,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = text_override.unwrap_or(p.foreground);
    let hover_bg = if danger_hover {
        p.danger_overlay
    } else {
        p.overlay_hover
    };
    let hover_border = if danger_hover {
        p.error
    } else {
        p.border_strong
    };
    let hover_fg = if danger_hover { p.error } else { fg };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(h_px))
        .px(px(px_pad))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.border_strong)
        .bg(p.background_elevated)
        .text_size(px(font_px))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| {
                    s.bg(hover_bg)
                        .border_color(hover_border)
                        .text_color(hover_fg)
                })
                .active(|s| s.opacity(0.84))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_click(ev, w, cx);
                })
        })
        .when_some(icon_path, |el, path| el.child(neo_icon(path, 13.0, fg)))
        .child(label.into())
}

/// 对应 `.btn-primary`（实心主色按钮）。
#[allow(clippy::too_many_arguments)]
pub(super) fn btn_primary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon_path: Option<&'static str>,
    disabled: bool,
    h_px: f32,
    px_pad: f32,
    font_px: f32,
    p: &NeoPalette,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = p.primary_foreground;
    let hover_bg = p.primary_hover;
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(h_px))
        .px(px(px_pad))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.primary)
        .bg(p.primary)
        .text_size(px(font_px))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg).border_color(hover_bg))
                .active(|s| s.opacity(0.86))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_click(ev, w, cx);
                })
        })
        .when_some(icon_path, |el, path| el.child(neo_icon(path, 13.0, fg)))
        .child(label.into())
}

/// 对应 `.btn-ghost`（透明无描边按钮）。
#[allow(clippy::too_many_arguments)]
pub(super) fn btn_ghost(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    h_px: f32,
    px_pad: f32,
    font_px: f32,
    p: &NeoPalette,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = p.overlay_hover;
    let fg = p.foreground;
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(h_px))
        .px(px(px_pad))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .text_size(px(font_px))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .active(|s| s.opacity(0.8))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_click(ev, w, cx);
                })
        })
        .child(label.into())
}

/// 对应 `.btn-danger-solid`（实心红底白字）。
#[allow(clippy::too_many_arguments)]
pub(super) fn btn_danger_solid(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    h_px: f32,
    px_pad: f32,
    font_px: f32,
    p: &NeoPalette,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = p.error_hover;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(h_px))
        .px(px(px_pad))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.error)
        .bg(p.error)
        .text_size(px(font_px))
        .font_weight(FontWeight::MEDIUM)
        .text_color(white())
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg).border_color(hover_bg))
                .active(|s| s.opacity(0.86))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_click(ev, w, cx);
                })
        })
        .child(label.into())
}

/// 对应设置页内纯图标 ghost 按钮（测试连通性、显示/隐藏密码、单本刷新）。
#[allow(clippy::too_many_arguments)]
pub(super) fn icon_ghost_btn(
    id: impl Into<ElementId>,
    icon_path: &'static str,
    icon_size: f32,
    w_px: f32,
    h_px: f32,
    disabled: bool,
    p: &NeoPalette,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = p.overlay_hover;
    let fg = p.muted_foreground;
    let hover_fg = p.foreground;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(w_px))
        .h(px(h_px))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .active(|s| s.opacity(0.8))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_click(ev, w, cx);
                })
        })
        .child(neo_icon(icon_path, icon_size, fg))
}

/// 对应 `ASCII / UTF-8 / GBK` 和 `Tx / Rx`、`发送 / 接收` 的分段切换按钮。
pub(super) fn seg_btn(
    id: impl Into<ElementId>,
    label: &'static str,
    active: bool,
    p: &NeoPalette,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    let motion_id = child_motion_id(&id, "seg-btn");
    let off_bg = p.background_elevated.alpha(0.0);
    let on_bg = p.primary;
    let off_fg = p.muted_foreground;
    let on_fg = p.primary_foreground;
    let off_border = p.border;
    let on_border = p.primary;
    let hover_bg = if active { p.primary } else { p.overlay_hover };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .px(px(12.0))
        .py(px(4.0))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .text_size(px(13.0))
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.opacity(0.84))
        .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
            cx.stop_propagation();
            on_click(ev, w, cx);
        })
        .child(label)
        .with_spring(motion_id, state_spring(active), move |el, t| {
            el.bg(lerp_hsla(off_bg, on_bg, t))
                .border_color(lerp_hsla(off_border, on_border, t))
                .text_color(lerp_hsla(off_fg, on_fg, t))
        })
}

/// 对应预设波特率与错误关键词 chip（内置不可删项不显示 `×`）。
pub(super) fn chip_pill(
    id: impl Into<ElementId>,
    label: String,
    removable: bool,
    p: &NeoPalette,
    on_remove: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let err_col = p.error;
    let muted = p.muted_foreground;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.border)
        .bg(p.border_subtle)
        .px(px(8.0))
        .py(px(3.0))
        .text_size(px(13.0))
        .text_color(p.foreground)
        .child(label)
        .when(removable, |el| {
            el.child(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .justify_center()
                    .pl(px(2.0))
                    .text_size(px(13.0))
                    .line_height(px(13.0))
                    .text_color(muted)
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |s| s.text_color(err_col))
                    .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                        cx.stop_propagation();
                        on_remove(ev, w, cx);
                    })
                    .child("×"),
            )
        })
}

/// 对应 `.dir-badge`（日志预览里的 `Rx` / `Tx` / `接收` / `发送` 浅底徽章）。
pub(super) fn dir_badge(is_tx: bool, label: &'static str, p: &NeoPalette) -> Div {
    let col = if is_tx { p.tx } else { p.rx };
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(28.0))
        .px(px(5.0))
        .py(px(0.5))
        .rounded(px(4.0))
        .bg(col.alpha(0.14))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(col)
        .child(label)
}

/// 对应 `label + checkbox` 勾选行（支持 `固定` 灰色标签）。
pub(super) fn check_label_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    fixed: bool,
    checked: bool,
    p: &NeoPalette,
    on_toggle: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if fixed {
        p.muted_foreground
    } else {
        p.foreground
    };
    let check_id = id.into();
    let row_id = SharedString::from(format!("cl-{check_id:?}"));
    let mut wrap = div()
        .id(row_id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w_0()
        .when(!fixed, |el| {
            el.cursor(CursorStyle::PointingHand).on_mouse_down(
                MouseButton::Left,
                move |ev, w, cx| {
                    cx.stop_propagation();
                    on_toggle(ev, w, cx);
                },
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(15.0))
                .h(px(15.0))
                .flex_shrink_0()
                .rounded(px(3.5))
                .border_1()
                .border_color(if checked { p.primary } else { p.border_strong })
                .bg(if checked {
                    p.primary
                } else {
                    p.background_input
                })
                .when(fixed, |el| el.opacity(0.55))
                .when(checked, |el| {
                    el.child(neo_icon("icons/check.svg", 10.0, p.primary_foreground))
                }),
        )
        .child(div().text_size(px(13.0)).text_color(fg).child(label.into()));
    if fixed {
        wrap = wrap.child(
            div()
                .text_size(px(11.0))
                .text_color(p.muted_foreground)
                .child("固定"),
        );
    }
    wrap
}

/// 对应子页的返回栏（`‹ 返回扩展`）和标题行（`15px semibold` + 问号 + 可选右侧标记）。
pub(super) fn ext_subpage_header(
    title: &'static str,
    help: Option<AnyElement>,
    right_badge: Option<&'static str>,
    p: &NeoPalette,
    on_back: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let fg = p.foreground;
    let muted = p.muted_foreground;
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(
            div()
                .id("ext-back-btn")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .mb(px(12.0))
                .self_start()
                .text_size(px(13.0))
                .text_color(muted)
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.text_color(fg))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_back(ev, w, cx);
                })
                .child(neo_icon("icons/chevron-left.svg", 14.0, muted))
                .child("返回扩展"),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .mb(px(4.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(title)
                        .when_some(help, |el, h| el.child(h)),
                )
                .when_some(right_badge, |el, badge| {
                    el.child(
                        div()
                            .ml_auto()
                            .text_size(px(12.0))
                            .text_color(p.primary)
                            .child(badge),
                    )
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::build_app_icon_png;

    #[test]
    fn resampled_app_icon_is_opaque_and_matches_target_size() {
        let png = build_app_icon_png(40);
        let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert_eq!(img.dimensions(), (40, 40));
        assert!(img.pixels().all(|p| p[3] == 255));
        let top = img.get_pixel(20, 0);
        assert!(top[0] >= 240 && top[1] >= 237 && top[2] >= 228, "{top:?}");
    }
}
