//! 对应原 `SettingsHelp.svelte`：紧凑 `?` 帮助图标与点击钉选气泡（外点关闭）。

use gpui_kit::gpui::{
    deferred, div, prelude::FluentBuilder as _, px, Context, CursorStyle, ElementId,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window,
};

use crate::theme::NeoThemeState;

pub struct HelpPopover {
    id: ElementId,
    title: SharedString,
    body: SharedString,
    pinned: bool,
    hovered: bool,
    dismissed_in_capture: bool,
}

impl HelpPopover {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            body: body.into(),
            pinned: false,
            hovered: false,
            dismissed_in_capture: false,
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.pinned || self.hovered {
            self.pinned = false;
            self.hovered = false;
            cx.notify();
        }
    }
}

impl Render for HelpPopover {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let show = self.pinned || self.hovered;
        let pinned = self.pinned;

        div()
            .id(self.id.clone())
            .relative()
            .child(
                div()
                    .id("help-trigger")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(if pinned { p.primary } else { p.border_strong })
                    .bg(if pinned {
                        p.primary.alpha(0.14)
                    } else {
                        p.background_deep
                    })
                    .text_size(px(11.0))
                    .text_color(if pinned {
                        p.primary
                    } else {
                        p.foreground_secondary
                    })
                    .cursor(CursorStyle::PointingHand)
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.hovered = *hovered;
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if std::mem::take(&mut this.dismissed_in_capture) {
                                return;
                            }
                            this.pinned = !this.pinned;
                            cx.notify();
                        }),
                    )
                    .child("?"),
            )
            .when(show, |el| {
                let title = self.title.clone();
                let body = self.body.clone();
                let self_entity = cx.entity().clone();
                el.child(deferred(
                    div()
                        .id("help-popover-card")
                        .absolute()
                        .top(px(24.0))
                        .left_0()
                        .w(px(260.0))
                        .p_2p5()
                        .rounded(px(p.radius_sm))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.background_elevated)
                        .shadow_md()
                        .occlude()
                        .on_mouse_down_out(cx.listener(move |this, _, window, cx| {
                            let was_pinned = this.pinned;
                            this.close(cx);
                            if was_pinned {
                                this.dismissed_in_capture = true;
                                let entity = self_entity.clone();
                                window.defer(cx, move |_, cx| {
                                    entity.update(cx, |s, _| s.dismissed_in_capture = false);
                                });
                            }
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .mb_1()
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(p.foreground)
                                        .child(title),
                                )
                                .when(pinned, |h| {
                                    h.child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(p.primary)
                                            .child("已钉选"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.foreground_secondary)
                                .child(body),
                        ),
                ))
            })
    }
}
