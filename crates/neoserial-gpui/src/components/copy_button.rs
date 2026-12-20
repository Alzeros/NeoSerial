//! 对应原 `CopyFeedback.svelte`：定宽不抖动的复制到剪贴板按钮（1.5s 勾选反馈自动复原）。

use std::time::Duration;

use gpui_kit::gpui::{
    ClipboardItem, Context, CursorStyle, ElementId, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Render, SharedString, Styled as _, Task, Window, div,
    px,
};

use crate::theme::NeoThemeState;

pub struct CopyButton {
    id: ElementId,
    label: SharedString,
    copied_label: SharedString,
    payload: String,
    min_width: Pixels,
    copied: bool,
    _reset_task: Option<Task<()>>,
}

impl CopyButton {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        payload: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            copied_label: SharedString::from("✓ 已复制"),
            payload: payload.into(),
            min_width: px(76.0),
            copied: false,
            _reset_task: None,
        }
    }

    pub fn min_width(mut self, w: Pixels) -> Self {
        self.min_width = w;
        self
    }

    pub fn set_payload(&mut self, payload: impl Into<String>, cx: &mut Context<Self>) {
        self.payload = payload.into();
        cx.notify();
    }

    pub fn trigger_copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.payload.clone()));
        self.copied = true;
        self._reset_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |btn, cx| {
                btn.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for CopyButton {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let copied = self.copied;

        div()
            .id(self.id.clone())
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.0))
            .min_w(self.min_width)
            .px_2()
            .rounded(px(p.radius_sm))
            .border_1()
            .border_color(if copied { p.rx } else { p.border })
            .bg(if copied {
                p.rx.alpha(0.14)
            } else {
                p.background_input
            })
            .text_size(px(12.0))
            .text_color(if copied { p.rx } else { p.foreground })
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.trigger_copy(cx);
                }),
            )
            .child(if copied {
                self.copied_label.clone()
            } else {
                self.label.clone()
            })
    }
}
