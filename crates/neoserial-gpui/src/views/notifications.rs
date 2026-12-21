//! 对应原 `Notifications.svelte` 与 `NotificationCard.svelte`：
//! - 右上角非模态错误浮层栈（最多 3 张、10s 自动消失、悬停/展开暂停计时、收起后重启计时、防遮挡偏移与滚动）；
//! - 右下角单槽位成功提示 toast（2s 自动消失、悬停暂停、自动避让“回到最新”按钮）。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, relative, ClipboardItem, Context, CursorStyle,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use neoserial_core::ui_logic::notifications::{
    add_notification, normalize_error_text, summarize_detail, Notification, NotificationKind,
};

use crate::components::motion::{animated_chevron, with_toast_enter, CollapseReveal};
use crate::theme::NeoThemeState;

const SUCCESS_MS: u64 = 2_000;
const ERROR_MS: u64 = 10_000;

static NEXT_NOTIFICATION_ID: AtomicU64 = AtomicU64::new(1);

/// 窗口局部通知浮层控制器。
pub struct NotificationOverlay {
    items: Vec<Notification>,
    expanded_ids: HashSet<u64>,
    hovered_ids: HashSet<u64>,
    timers_gen: HashMap<u64, u64>,
    deadlines: HashMap<u64, (Instant, u64)>,
    copied_id: Option<u64>,
    top_offset: f32,
    bottom_offset: f32,
}

impl NotificationOverlay {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            expanded_ids: HashSet::new(),
            hovered_ids: HashSet::new(),
            timers_gen: HashMap::new(),
            deadlines: HashMap::new(),
            copied_id: None,
            top_offset: 10.0,
            bottom_offset: 12.0,
        }
    }

    /// 供父窗口同步搜索栏/诊断条高度与“回到最新”按钮显隐，防止浮层遮挡。
    pub fn set_offsets(&mut self, top: f32, bottom: f32) {
        self.top_offset = top;
        self.bottom_offset = bottom;
    }

    pub fn notify_error(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let id = NEXT_NOTIFICATION_ID.fetch_add(1, Ordering::Relaxed);
        let detail = normalize_error_text(Some(&detail.into()));
        self.items = add_notification(&self.items, id, NotificationKind::Error, title, detail);
        if let Some(item) = self
            .items
            .iter()
            .find(|i| i.kind == NotificationKind::Error)
        {
            let target_id = item.id;
            self.restart_timer(target_id, ERROR_MS, cx);
        }
        cx.notify();
    }

    pub fn notify_success(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let id = NEXT_NOTIFICATION_ID.fetch_add(1, Ordering::Relaxed);
        self.items = add_notification(&self.items, id, NotificationKind::Success, title, detail);
        self.restart_timer(id, SUCCESS_MS, cx);
        cx.notify();
    }

    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        self.items.retain(|i| i.id != id);
        self.expanded_ids.remove(&id);
        self.hovered_ids.remove(&id);
        self.timers_gen.remove(&id);
        self.deadlines.remove(&id);
        if self.copied_id == Some(id) {
            self.copied_id = None;
        }
        cx.notify();
    }

    fn restart_timer(&mut self, id: u64, delay_ms: u64, cx: &mut Context<Self>) {
        let next_gen = self.timers_gen.get(&id).copied().unwrap_or(0) + 1;
        self.timers_gen.insert(id, next_gen);
        self.deadlines.insert(id, (Instant::now(), delay_ms));

        cx.spawn(async move |this, cx| {
            let is_error = delay_ms >= ERROR_MS;
            if is_error {
                // 250ms 刷新一次剩余进度条，直到期满或暂停
                let mut elapsed = 0u64;
                while elapsed < delay_ms {
                    let step = 250u64.min(delay_ms - elapsed);
                    cx.background_executor()
                        .timer(Duration::from_millis(step))
                        .await;
                    elapsed += step;
                    let keep_going = this
                        .update(cx, |overlay, cx| {
                            if overlay.timers_gen.get(&id) != Some(&next_gen) {
                                return false;
                            }
                            if overlay.expanded_ids.contains(&id)
                                || overlay.hovered_ids.contains(&id)
                            {
                                return false;
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        return;
                    }
                }
            } else {
                cx.background_executor()
                    .timer(Duration::from_millis(delay_ms))
                    .await;
            }
            let _ = this.update(cx, |overlay, cx| {
                if overlay.timers_gen.get(&id) != Some(&next_gen) {
                    return;
                }
                if overlay.expanded_ids.contains(&id) || overlay.hovered_ids.contains(&id) {
                    return;
                }
                overlay.dismiss(id, cx);
            });
        })
        .detach();
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl Default for NotificationOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for NotificationOverlay {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.items.is_empty() {
            return div().id("notif-overlay-empty");
        }
        let p = &NeoThemeState::global(cx).palette;
        let bg = p.background_elevated;
        let border = p.border;
        let fg = p.foreground;
        let muted = p.muted_foreground;
        let rx = p.rx;
        let err = p.error;
        let bg_deep = p.background_deep;
        let radius_sm = px(p.radius_sm);

        let errors: Vec<Notification> = self
            .items
            .iter()
            .filter(|i| i.kind == NotificationKind::Error)
            .cloned()
            .collect();
        let success = self
            .items
            .iter()
            .find(|i| i.kind == NotificationKind::Success)
            .cloned();
        let expanded_ids = self.expanded_ids.clone();
        let hovered_ids = self.hovered_ids.clone();
        let copied_id = self.copied_id;
        let now = Instant::now();

        div()
            .id("notif-overlay-layer")
            .absolute()
            .inset_0()
            // 右上角：错误浮层栈（自动避让搜索栏与筛选诊断工具条，带滚动上限）
            .when(!errors.is_empty(), |layer| {
                layer.child(
                    div()
                        .id("notif-error-stack")
                        .absolute()
                        .top(px(self.top_offset))
                        .right(px(16.0))
                        .max_w(px(380.0))
                        .max_h(px(360.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap_1p5()
                        .children(errors.into_iter().map(|item| {
                            let id = item.id;
                            let expanded = expanded_ids.contains(&id);
                            let hovered = hovered_ids.contains(&id);
                            let is_copied = copied_id == Some(id);
                            let summary = summarize_detail(&item.detail);
                            let copy_text = format!("{}\n{}", item.title, item.detail);
                            let remain_ratio = if expanded || hovered {
                                1.0f32
                            } else if let Some(&(start, total)) = self.deadlines.get(&id) {
                                let spent = now.saturating_duration_since(start).as_millis() as f32;
                                (1.0 - spent / total.max(1) as f32).clamp(0.0, 1.0)
                            } else {
                                1.0
                            };

                            with_toast_enter(
                                div()
                                    .id(("notif-card", id))
                                    .w(px(360.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .rounded(radius_sm)
                                    .border_1()
                                    .border_color(err.alpha(0.55))
                                    .bg(bg)
                                    .shadow_md()
                                    .occlude()
                                    .overflow_hidden()
                                    .on_hover(cx.listener(move |this, is_hovered, _, cx| {
                                        if *is_hovered {
                                            this.hovered_ids.insert(id);
                                        } else {
                                            this.hovered_ids.remove(&id);
                                            if !this.expanded_ids.contains(&id) {
                                                this.restart_timer(id, ERROR_MS, cx);
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    // 顶部倒计时进度条
                                    .child(
                                        div().h(px(2.5)).w_full().bg(err.alpha(0.18)).child(
                                            div().h_full().w(relative(remain_ratio)).bg(err),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .px_2p5()
                                            .py_1p5()
                                            .child(
                                                div()
                                                    .id(("notif-toggle", id))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .cursor(CursorStyle::PointingHand)
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, _, cx| {
                                                            if this.expanded_ids.remove(&id) {
                                                                // 收起详情后重启 10s 自动消失计时，避免永久滞留
                                                                if !this.hovered_ids.contains(&id) {
                                                                    this.restart_timer(
                                                                        id, ERROR_MS, cx,
                                                                    );
                                                                }
                                                            } else {
                                                                this.expanded_ids.insert(id);
                                                            }
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(12.0))
                                                            .text_color(err)
                                                            .child(SharedString::from(item.title)),
                                                    )
                                                    .when(!summary.is_empty(), |el| {
                                                        el.child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(px(11.5))
                                                                .text_color(muted)
                                                                .child(SharedString::from(summary)),
                                                        )
                                                    })
                                                    .when(item.count > 1, |el| {
                                                        el.child(
                                                            div()
                                                                .px_1()
                                                                .rounded(px(4.0))
                                                                .bg(err.alpha(0.14))
                                                                .text_size(px(10.5))
                                                                .text_color(err)
                                                                .child(format!("×{}", item.count)),
                                                        )
                                                    })
                                                    .child(animated_chevron(
                                                        ("notif-chev", id),
                                                        "icons/chevron-right.svg",
                                                        11.0,
                                                        muted,
                                                        if expanded { 90.0 } else { 0.0 },
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id(("notif-close", id))
                                                    .px_1()
                                                    .cursor(CursorStyle::PointingHand)
                                                    .text_size(px(13.0))
                                                    .text_color(muted)
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.dismiss(id, cx);
                                                        }),
                                                    )
                                                    .child("×"),
                                            ),
                                    )
                                    .child(CollapseReveal::new(
                                        ("notif-detail-enter", id),
                                        expanded,
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .px_2p5()
                                            .pb_2()
                                            .pt_1()
                                            .border_t_1()
                                            .border_color(border)
                                            .child(
                                                div()
                                                    .id(("notif-detail-scroll", id))
                                                    .max_h(px(160.0))
                                                    .overflow_y_scroll()
                                                    .p_1p5()
                                                    .rounded(px(4.0))
                                                    .bg(bg_deep)
                                                    .text_size(px(11.0))
                                                    .text_color(fg)
                                                    .child(SharedString::from(item.detail)),
                                            )
                                            .child(
                                                div().flex().justify_end().child(
                                                    div()
                                                        .id(("notif-copy", id))
                                                        .px_2()
                                                        .py_0p5()
                                                        .rounded(px(4.0))
                                                        .border_1()
                                                        .border_color(border)
                                                        .cursor(CursorStyle::PointingHand)
                                                        .active(|s| s.opacity(0.8))
                                                        .text_size(px(11.0))
                                                        .text_color(if is_copied { rx } else { fg })
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(move |this, _, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        copy_text.clone(),
                                                                    ),
                                                                );
                                                                this.copied_id = Some(id);
                                                                cx.notify();
                                                            }),
                                                        )
                                                        .child(if is_copied {
                                                            "✓ 已复制详情"
                                                        } else {
                                                            "复制详情"
                                                        }),
                                                ),
                                            ),
                                    )),
                                ("notif-card-enter", id),
                                16.0,
                                0.0,
                            )
                        })),
                )
            })
            // 右下角：成功提示 toast（自动避让“回到最新”按钮，悬停暂停消失）
            .when_some(success, |layer, item| {
                let id = item.id;
                layer.child(
                    div()
                        .absolute()
                        .bottom(px(self.bottom_offset))
                        .right(px(20.0))
                        .child(with_toast_enter(
                            div()
                                .id(("notif-toast", id))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1p5()
                                .px_3()
                                .py_1p5()
                                .rounded(radius_sm)
                                .border_1()
                                .border_color(rx.alpha(0.5))
                                .bg(bg)
                                .shadow_md()
                                .occlude()
                                .text_size(px(12.0))
                                .text_color(fg)
                                .on_hover(cx.listener(move |this, is_hovered, _, cx| {
                                    if *is_hovered {
                                        this.hovered_ids.insert(id);
                                    } else {
                                        this.hovered_ids.remove(&id);
                                        this.restart_timer(id, SUCCESS_MS, cx);
                                    }
                                    cx.notify();
                                }))
                                .child(div().text_color(rx).child("✓"))
                                .child(SharedString::from(item.title))
                                .when(!item.detail.is_empty(), |el| {
                                    el.child(div().text_color(muted).child("·")).child(
                                        div()
                                            .max_w(px(220.0))
                                            .truncate()
                                            .text_color(muted)
                                            .child(SharedString::from(item.detail)),
                                    )
                                }),
                            ("notif-toast-enter", id),
                            0.0,
                            8.0,
                        )),
                )
            })
    }
}
