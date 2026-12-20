use super::*;
use gpui_kit::gpui::MouseDownEvent;
use neoserial_core::services::command_index::{send_history_push, send_history_remove};
use neoserial_core::ui_logic::suggest::SuggestAction;

impl BottomPanel {
    pub fn fill_command(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_payload(text, false, window, cx);
    }

    pub fn fill_payload(
        &mut self,
        text: String,
        hex: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_suggestions(cx);
        self.hex_send = hex;
        self.input_state.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn refresh_suggestions(&mut self, cx: &mut Context<Self>) {
        if !self.suggestions.items.is_empty() {
            self.update_suggestions(self.forced_history, cx);
        }
    }

    pub(super) fn update_suggestions(&mut self, forced: bool, cx: &mut Context<Self>) {
        if self.hex_send {
            return self.dismiss_suggestions(cx);
        }
        let hub = cx.global::<GlobalAppHub>().0.read(cx);
        let text = self.input_state.read(cx).value();
        self.suggestions = hub.manuals.suggest(
            &text,
            &hub.send_history,
            &hub.settings.command_index,
            forced,
        );
        self.forced_history = forced;
        self.suggest_scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn dismiss_suggestions(&mut self, cx: &mut Context<Self>) {
        self.suggestions = Suggestions::default();
        self.forced_history = false;
        cx.notify();
    }

    pub(super) fn change_history(&self, text: String, remove: bool, cx: &mut Context<Self>) {
        let core = cx.global::<GlobalAppHub>().0.read(cx).core.clone();
        let job = core.runtime.clone().spawn(async move {
            if remove {
                send_history_remove(core, text).await
            } else {
                send_history_push(core, text).await
            }
        });
        cx.spawn(async move |this, cx| {
            if let Err(detail) = job.await.map_err(|e| e.to_string()).and_then(|r| r) {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(BottomPanelEvent::Error {
                        title: "更新发送历史失败".into(),
                        detail,
                    })
                });
            }
        })
        .detach();
    }

    // 在 GPUI 的输入框动作绑定前处理，只拦截本窗口已聚焦的发送框。
    pub(super) fn suggest_key(
        &mut self,
        key: &str,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.input_state.read(cx);
        let hub = cx.global::<GlobalAppHub>().0.read(cx);
        let can_show = !self.hex_send
            && hub.settings.command_index.suggest_enabled
            && input.value().trim().is_empty()
            && !hub.send_history.is_empty();
        match self
            .suggestions
            .key(key, shift, input.is_composing(), can_show)
        {
            SuggestAction::Pass => return,
            SuggestAction::History => self.update_suggestions(true, cx),
            SuggestAction::Dismiss => self.dismiss_suggestions(cx),
            SuggestAction::Accept(i) => {
                self.fill_command(self.suggestions.items[i].text.clone(), window, cx)
            }
            SuggestAction::Select(i) => {
                self.suggestions.selected = Some(i);
                self.suggest_scroll
                    .scroll_to_item(self.suggestions.items.len() - 1 - i);
                cx.notify();
            }
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    pub(super) fn suggest_popup(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let highlight = p.primary.alpha(0.18);
        let hover = p.primary.alpha(0.09);
        let count = self.suggestions.items.len();
        let hidden = self.suggestions.hidden;
        let selected = self.suggestions.selected;
        let query_lower = self
            .input_state
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let rows = self
            .suggestions
            .items
            .iter()
            .enumerate()
            .rev()
            .map(|(i, entry)| {
                let text = entry.text.clone();
                let fill = text.clone();
                let detail = entry.detail.clone();
                let history = detail.is_none();
                let base_color = if history { p.foreground } else { p.primary };
                let cmd_el = render_highlighted_command(&text, &query_lower, base_color, p.primary);
                let badge = if history { "历史" } else { "手册" };
                div()
                    .id(("candidate", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(28.))
                    .flex_shrink_0()
                    .rounded(px(4.))
                    .text_size(px(12.))
                    .when(selected == Some(i), |r| r.bg(highlight))
                    .hover(move |r| r.bg(hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |panel, _: &MouseDownEvent, window, cx| {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    panel.fill_command(fill.clone(), window, cx);
                                }),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1()
                                    .rounded(px(3.))
                                    .bg(p.background_deep)
                                    .text_size(px(10.5))
                                    .text_color(if history {
                                        p.muted_foreground
                                    } else {
                                        p.primary
                                    })
                                    .child(badge),
                            )
                            .child(cmd_el)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.muted_foreground)
                                    .child(detail.unwrap_or_default()),
                            ),
                    )
                    .when(history, |r| {
                        r.child(
                            div()
                                .px_2()
                                .cursor_pointer()
                                .text_color(p.muted_foreground)
                                .hover({
                                    let err = p.error;
                                    move |s| s.text_color(err)
                                })
                                .child("×")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |panel, _, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                        panel.change_history(text.clone(), true, cx);
                                    }),
                                ),
                        )
                    })
            });
        deferred(with_popover_enter(
            div()
                .absolute()
                .bottom(px(38.))
                .left_0()
                .right(px(78.))
                .flex()
                .flex_col()
                .rounded(px(7.))
                .border_1()
                .border_color(p.border)
                .shadow_md()
                .bg(p.background_elevated)
                .p_1()
                .occlude()
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(11.))
                        .text_color(p.muted_foreground)
                        .child(format!(
                            "↑ ↓ 选择    Tab 填入    Esc 收起{}",
                            if hidden > 0 {
                                format!("    另有 {hidden} 条")
                            } else {
                                String::new()
                            }
                        )),
                )
                .child(
                    div()
                        .id("command-suggestions")
                        .flex()
                        .flex_col()
                        .h(px(28. * count.min(9) as f32))
                        .overflow_y_scroll()
                        .track_scroll(&self.suggest_scroll)
                        .children(rows),
                ),
            "bp-suggest-pop-enter",
            PopoverAnchor::Bottom(38.0),
        ))
    }
}

fn render_highlighted_command(
    text: &str,
    query_lower: &str,
    base_color: gpui_kit::gpui::Hsla,
    accent: gpui_kit::gpui::Hsla,
) -> gpui_kit::gpui::Div {
    let mut container = div()
        .max_w(px(280.))
        .overflow_hidden()
        .flex()
        .items_center()
        .font_family("Consolas")
        .text_color(base_color);
    if query_lower.is_empty() || !text.is_ascii() {
        return container.child(text.to_string());
    }
    let lower = text.to_ascii_lowercase();
    if let Some(pos) = lower.find(query_lower) {
        let end = pos + query_lower.len();
        if pos > 0 {
            container = container.child(text[..pos].to_string());
        }
        container = container.child(
            div()
                .font_weight(gpui_kit::gpui::FontWeight::BOLD)
                .text_color(accent)
                .bg(accent.alpha(0.14))
                .rounded(px(2.))
                .child(text[pos..end].to_string()),
        );
        if end < text.len() {
            container = container.child(text[end..].to_string());
        }
        return container;
    }
    container.child(text.to_string())
}
