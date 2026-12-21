//! NeoSerial 统一交互动效原语（时长、阻尼弹簧、缓动、颜色插值与常用进场动画）。
//!
//! 所有动画均基于 GPUI 0.3 原生 `with_animation` / `with_spring` 及自定义 `CollapseReveal`，
//! 自动遵循系统 `reduce_motion` 偏好；工程工具取向以“轻快、跟手、无闪烁、无末帧卡顿”为准。

use std::time::{Duration, Instant};

use gpui_kit::component::Icon;
use gpui_kit::gpui::{
    px, radians, relative, Animation, AnimationExt as _, AnyElement, App, Bounds, ContentMask,
    Display, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId,
    Overflow, Pixels, Point, Rgba, Size, SpringAnimation, SpringConfig, SpringState, Style, Styled,
    Window,
};

/// 微交互反馈时长（芯片、边框、提示）。
pub const DUR_FAST: Duration = Duration::from_millis(120);
/// 密集表单页签（如快捷指令分页）轻过渡时长。
pub const DUR_TAB_FADE: Duration = Duration::from_millis(110);
/// 下拉菜单、气泡与弹出层进场时长。
pub const DUR_POPOVER: Duration = Duration::from_millis(135);
/// 抽屉收放时长。
pub const DUR_COLLAPSE: Duration = Duration::from_millis(165);
/// 页签 / 设置页 / 子页切换进场时长。
pub const DUR_PAGE: Duration = Duration::from_millis(145);
/// 通知卡片、toast 与模态遮罩进场时长。
pub const DUR_TOAST: Duration = Duration::from_millis(165);
/// 串口活跃收发呼吸周期（对齐 Tauri `status-pulse` 1.4s）。
pub const DUR_STATUS_PULSE: Duration = Duration::from_millis(1400);

/// 拨动开关阻尼弹簧（临界阻尼偏紧，约 150ms 稳落，连点保留速度平滑反向）。
pub const SPRING_SWITCH: SpringConfig = SpringConfig::new(560.0, 42.0, 1.0);
/// 箭头旋转阻尼弹簧（临界阻尼，与折叠高度展开同步收尾、无过冲）。
pub const SPRING_CHEVRON: SpringConfig = SpringConfig::new(480.0, 44.0, 1.0);
/// 折叠区动态高度阻尼弹簧（临界阻尼，无回弹、无末帧停顿）。
pub const SPRING_COLLAPSE: SpringConfig = SpringConfig::new(480.0, 44.0, 1.0);
/// 按钮、页签、导航条与复选框状态切换阻尼弹簧。
pub const SPRING_STATE: SpringConfig = SpringConfig::new(480.0, 40.0, 1.0);
/// 进度条与指示条平滑跟随弹簧。
pub const SPRING_SMOOTH: SpringConfig = SpringConfig::new(300.0, 34.0, 1.0);

/// 快启缓落（适合弹出层等短位移）。
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 柔和二次缓落（尾部收得更干脆，避免页签与抽屉末帧拖沓停顿）。
#[inline]
pub fn ease_out_quad(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

/// 标量线性插值。
#[inline]
pub fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// RGBA 空间颜色插值（避免 HSLA 色相环绕导致灰/青/红过渡时出现杂色）。
#[inline]
pub fn lerp_hsla(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let a: Rgba = from.into();
    let b: Rgba = to.into();
    Rgba {
        r: lerp_f32(a.r, b.r, t),
        g: lerp_f32(a.g, b.g, t),
        b: lerp_f32(a.b, b.b, t),
        a: lerp_f32(a.a, b.a, t),
    }
    .into()
}

/// 由父控件 `ElementId` 派生子动画 ID，避免与容器点击热区冲突。
#[inline]
pub fn child_motion_id(parent: &ElementId, scope: &'static str) -> ElementId {
    ElementId::Name(format!("{scope}:{parent:?}").into())
}

/// 弹出层锚定边（确保 `top` / `bottom` 绝不混用产生 Taffy 布局冲突）。
#[derive(Clone, Copy, Debug)]
pub enum PopoverAnchor {
    Top(f32),
    Bottom(f32),
}

/// 弹出层进场：6px 轻滑入 + 淡入。
pub fn with_popover_enter<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    anchor: PopoverAnchor,
) -> impl IntoElement {
    let travel = 6.0f32;
    el.with_animation(
        id,
        Animation::new(DUR_POPOVER).with_easing(ease_out_quad),
        move |el, d| {
            let offset = travel * (1.0 - d);
            let el = el.opacity(lerp_f32(0.18, 1.0, d));
            match anchor {
                PopoverAnchor::Top(base) => el.top(px(base - offset)),
                PopoverAnchor::Bottom(base) => el.bottom(px(base - offset)),
            }
        },
    )
}

/// 右键菜单等已定好 `left`/`top` 的浮层进场：轻微上浮 + 淡入。
pub fn with_menu_enter<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    base_top: f32,
) -> impl IntoElement {
    el.with_animation(
        id,
        Animation::new(DUR_POPOVER).with_easing(ease_out_quad),
        move |el, d| {
            el.top(px(base_top - 5.0 * (1.0 - d)))
                .opacity(lerp_f32(0.2, 1.0, d))
        },
    )
}

/// 页签 / 设置页 / 子页切换进场：小幅位移 + 高起点柔和淡入，避免白底页闪烁与末帧拖尾。
pub fn with_page_enter<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    offset_x: f32,
    offset_y: f32,
) -> impl IntoElement {
    el.relative().with_animation(
        id,
        Animation::new(DUR_PAGE).with_easing(ease_out_quad),
        move |el, d| {
            let rem = 1.0 - d;
            el.left(px(offset_x * rem))
                .top(px(offset_y * rem))
                .opacity(lerp_f32(0.68, 1.0, d))
        },
    )
}

/// 密集表单分页切换（如快捷指令 `Page0 ↔ Page1`）：无横向位移，高起点轻淡入，杜绝闪动。
pub fn with_tab_fade<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
) -> impl IntoElement {
    el.with_animation(
        id,
        Animation::new(DUR_TAB_FADE).with_easing(ease_out_quad),
        move |el, d| el.opacity(lerp_f32(0.82, 1.0, d)),
    )
}

/// 通知卡片 / Toast 进场：水平滑入或轻升入 + 淡入。
pub fn with_toast_enter<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    from_x: f32,
    from_y: f32,
) -> impl IntoElement {
    el.relative().with_animation(
        id,
        Animation::new(DUR_TOAST).with_easing(ease_out_quad),
        move |el, d| {
            let rem = 1.0 - d;
            el.left(px(from_x * rem))
                .top(px(from_y * rem))
                .opacity(lerp_f32(0.25, 1.0, d))
        },
    )
}

/// 动态测量高度的平滑折叠/展开容器（基于临界阻尼弹簧与 `ContentMask` 裁剪）。
///
/// - 展开与收起均直接插值真实布局高度，下方条目同步平滑让位；
/// - 动画过程中不偏移内部文字也不切换 `opacity` 合成层，彻底消除 Windows ClearType 末帧跳变与卡顿；
/// - 完全展开稳态直接透传子树（不加裁剪遮罩），不影响内部 `deferred` 下拉与帮助浮层；
/// - 完全收起稳态输出 0×0 布局节点，跳过子树布局与绘制。
pub struct CollapseReveal {
    id: ElementId,
    open: bool,
    child: Option<AnyElement>,
}

impl CollapseReveal {
    pub fn new(id: impl Into<ElementId>, open: bool, child: impl IntoElement + 'static) -> Self {
        Self {
            id: id.into(),
            open,
            child: Some(child.into_any_element()),
        }
    }
}

struct CollapseState {
    spring: SpringState,
    target: f32,
    last_height: f32,
    updated_at: Instant,
}

#[doc(hidden)]
pub enum CollapsePhase {
    Closed,
    SettledOpen {
        child: AnyElement,
        child_layout_id: LayoutId,
    },
    Animating {
        child: AnyElement,
        child_layout_id: LayoutId,
    },
}

impl Element for CollapseReveal {
    type RequestLayoutState = CollapsePhase;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    #[allow(clippy::field_reassign_with_default)]
    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let open = self.open;
        let child_opt = self.child.take();
        window.with_element_state(global_id.unwrap(), |state, window| {
            let now = Instant::now();
            let target = if open { 1.0 } else { 0.0 };
            let mut state = state.unwrap_or(CollapseState {
                spring: SpringState {
                    position: target,
                    velocity: 0.0,
                },
                target,
                last_height: 0.0,
                updated_at: now,
            });

            let dt = now
                .duration_since(state.updated_at)
                .as_secs_f32()
                .clamp(0.0, 0.05);
            if cx.reduce_motion() {
                state.spring = SpringState {
                    position: target,
                    velocity: 0.0,
                };
            } else if state.spring.position != state.target || state.spring.velocity != 0.0 {
                state.spring = SPRING_COLLAPSE.step(state.spring, state.target, dt);
            }
            let just_opened_unmeasured = open && state.target == 0.0 && state.last_height <= 1.0;
            state.target = target;
            state.updated_at = now;

            // 按真实像素误差（约 0.5px）收口；刚展开但尚未量过真实高度时必须先让出 1 帧测量。
            let eps = if state.last_height > 1.0 {
                (0.5 / state.last_height).clamp(0.002, 0.02)
            } else {
                0.004
            };
            let settled = cx.reduce_motion()
                || (!just_opened_unmeasured
                    && SPRING_COLLAPSE.is_settled(state.spring, state.target, eps));
            if settled {
                state.spring = SpringState {
                    position: state.target,
                    velocity: 0.0,
                };
            } else {
                window.request_animation_frame();
            }

            let progress = state.spring.position.clamp(0.0, 1.0);
            if settled && !open {
                let mut zero_style = Style::default();
                zero_style.size = Size {
                    width: px(0.0).into(),
                    height: px(0.0).into(),
                };
                let layout_id = window.request_layout(zero_style, [], cx);
                return ((layout_id, CollapsePhase::Closed), state);
            }

            let Some(mut child) = child_opt else {
                let layout_id = window.request_layout(Style::default(), [], cx);
                return ((layout_id, CollapsePhase::Closed), state);
            };

            let child_layout_id = child.request_layout(window, cx);
            if settled && open {
                return (
                    (
                        child_layout_id,
                        CollapsePhase::SettledOpen {
                            child,
                            child_layout_id,
                        },
                    ),
                    state,
                );
            }

            // `Display::Block` 让子树保持自身自然内容高度，仅裁剪容器外框高度并同步推开下方行。
            let mut style = Style::default();
            style.display = Display::Block;
            style.size = Size {
                width: relative(1.0).into(),
                height: px((state.last_height * progress).max(0.0).round()).into(),
            };
            style.overflow = Point {
                x: Overflow::Visible,
                y: Overflow::Hidden,
            };
            let layout_id = window.request_layout(style, [child_layout_id], cx);
            (
                (
                    layout_id,
                    CollapsePhase::Animating {
                        child,
                        child_layout_id,
                    },
                ),
                state,
            )
        })
    }

    #[allow(clippy::field_reassign_with_default)]
    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        phase: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        match phase {
            CollapsePhase::Closed => {}
            CollapsePhase::SettledOpen {
                child,
                child_layout_id,
            } => {
                let natural_h =
                    f32::from(window.layout_bounds(*child_layout_id).size.height).max(0.0);
                if let Some(gid) = global_id {
                    window.with_element_state(gid, |state: Option<CollapseState>, _| {
                        let mut st = state.unwrap_or_else(|| CollapseState {
                            spring: SpringState {
                                position: 1.0,
                                velocity: 0.0,
                            },
                            target: 1.0,
                            last_height: natural_h,
                            updated_at: Instant::now(),
                        });
                        st.last_height = natural_h;
                        ((), st)
                    });
                }
                child.prepaint(window, cx);
            }
            CollapsePhase::Animating {
                child,
                child_layout_id,
            } => {
                let natural_h =
                    f32::from(window.layout_bounds(*child_layout_id).size.height).max(0.0);
                if let Some(gid) = global_id {
                    window.with_element_state(gid, |state: Option<CollapseState>, _| {
                        let mut st = state.unwrap_or_else(|| CollapseState {
                            spring: SpringState {
                                position: 0.0,
                                velocity: 0.0,
                            },
                            target: 1.0,
                            last_height: natural_h,
                            updated_at: Instant::now(),
                        });
                        st.last_height = natural_h;
                        ((), st)
                    });
                }
                let mask = ContentMask { bounds };
                window.with_content_mask(Some(mask), |window| {
                    child.prepaint(window, cx);
                });
            }
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        phase: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        match phase {
            CollapsePhase::Closed => {}
            CollapsePhase::SettledOpen { child, .. } => child.paint(window, cx),
            CollapsePhase::Animating { child, .. } => {
                let mask = ContentMask { bounds };
                window.with_content_mask(Some(mask), |window| {
                    child.paint(window, cx);
                });
            }
        }
    }
}

/// 带弹簧旋转动画的 Lucide SVG 图标（如折叠箭头 `0° ↔ 90°`、下拉箭头 `0° ↔ 180°`）。
pub fn animated_chevron(
    id: impl Into<ElementId>,
    path: &'static str,
    size_px: f32,
    color: Hsla,
    angle_deg: f32,
) -> impl IntoElement {
    let target_rad = angle_deg.to_radians();
    Icon::default()
        .path(path)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .text_color(color)
        .with_spring(
            id,
            SpringAnimation::new(SPRING_CHEVRON)
                .to(target_rad)
                .with_epsilon(0.004),
            |icon, rad| icon.rotate(radians(rad)),
        )
}

/// 阻尼弹簧驱动的颜色/状态过渡（挂载期间首次渲染直接落在目标值，切换时平滑过渡）。
#[inline]
pub fn state_spring(target: bool) -> SpringAnimation<f32> {
    SpringAnimation::new(SPRING_STATE)
        .to(if target { 1.0 } else { 0.0 })
        .with_epsilon(0.005)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::gpui::rgb;

    #[test]
    fn ease_curves_clamp_and_hit_endpoints() {
        assert_eq!(ease_out_cubic(-1.0), 0.0);
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_out_cubic(2.0), 1.0);
        assert!(ease_out_cubic(0.5) > 0.8);

        assert_eq!(ease_out_quad(-1.0), 0.0);
        assert_eq!(ease_out_quad(0.0), 0.0);
        assert_eq!(ease_out_quad(1.0), 1.0);
        assert_eq!(ease_out_quad(2.0), 1.0);
        assert!((ease_out_quad(0.5) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn lerp_hsla_interpolates_rgba_cleanly() {
        let from: Hsla = rgb(0x000000).into();
        let to: Hsla = rgb(0xffffff).into();
        let mid: Rgba = lerp_hsla(from, to, 0.5).into();
        assert!((mid.r - 0.5).abs() < 0.01);
        assert!((mid.g - 0.5).abs() < 0.01);
        assert!((mid.b - 0.5).abs() < 0.01);
        assert!((mid.a - 1.0).abs() < 0.01);
    }
}
