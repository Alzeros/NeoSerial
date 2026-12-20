//! 对应原 `McpCallLog.svelte` 的右侧 MCP 日志页。

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::gpui::{
    ClipboardItem, Context, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use neoserial_core::mcp::call_log::McpCallRecord;

use crate::app_hub::GlobalAppHub;
use crate::components::{ContextMenuItem, ContextMenuState, render_context_menu};
use crate::theme::NeoThemeState;

/// 截出 RFC3339 中的 `HH:MM:SS.mmm`，兼容正负 UTC 偏移。
fn short_ts(rfc3339: &str) -> String {
    if let Some((_, rest)) = rfc3339.split_once('T') {
        let time_part = rest.split(['+', '-', 'Z']).next().unwrap_or(rest);
        return time_part.chars().take(12).collect();
    }
    rfc3339.to_string()
}

pub struct McpCallLogView {
    records: Vec<McpCallRecord>,
    copied_idx: Option<usize>,
    _copy_clear_task: Option<Task<()>>,
    context_menu: Option<(ContextMenuState, Option<usize>)>,
    _subs: Vec<Subscription>,
}

impl McpCallLogView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut records = cx.global::<GlobalAppHub>().0.read(cx).mcp_call_log.clone();
        records.reverse();
        Self {
            records,
            copied_idx: None,
            _copy_clear_task: None,
            context_menu: None,
            _subs: Vec::new(),
        }
    }

    pub fn push_record(&mut self, rec: McpCallRecord, cx: &mut Context<Self>) {
        self.records.insert(0, rec);
        self.records.truncate(200);
        self.copied_idx = self
            .copied_idx
            .map(|i| i + 1)
            .filter(|&i| i < self.records.len());
        cx.notify();
    }

    pub fn clear_local(&mut self, cx: &mut Context<Self>) {
        self.records.clear();
        self.copied_idx = None;
        self._copy_clear_task = None;
        self.context_menu = None;
        cx.notify();
    }

    fn copy_record(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(rec) = self.records.get(idx) else {
            return;
        };
        let detail = if !rec.ok && !rec.error.is_empty() {
            rec.error.clone()
        } else {
            rec.args.clone()
        };
        let payload = format!("{} {} ({}ms) {}", rec.ts, rec.tool, rec.duration_ms, detail);
        cx.write_to_clipboard(ClipboardItem::new_string(payload));
        self.copied_idx = Some(idx);
        self._copy_clear_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.copied_idx == Some(idx) {
                    view.copied_idx = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn copy_all(&self, cx: &mut Context<Self>) {
        if self.records.is_empty() {
            return;
        }
        let text = self
            .records
            .iter()
            .map(|r| {
                let detail = if !r.ok && !r.error.is_empty() {
                    r.error.clone()
                } else {
                    r.args.clone()
                };
                format!("{} {} ({}ms) {}", r.ts, r.tool, r.duration_ms, detail)
            })
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn request_clear(&mut self, cx: &mut Context<Self>) {
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let _ = neoserial_core::services::mcp_log::clear_mcp_call_log(&core);
    }
}

impl Render for McpCallLogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let border = p.border;
        let border_subtle = p.border_subtle;
        let fg = p.foreground;
        let muted = p.muted_foreground;
        let primary = p.primary;
        let err = p.error;
        let err_bg = p.danger_overlay;
        let records = self.records.clone();
        let is_empty = records.is_empty();
        let copied_idx = self.copied_idx;
        let menu_snap = self.context_menu.clone();

        div()
            .id("mcp-call-log-view")
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(is_empty, |el| {
                el.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .px_6()
                        .pb_8()
                        .child(
                            div()
                                .mb_3()
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(40.))
                                .h(px(40.))
                                .rounded(px(8.))
                                .bg(fg.alpha(0.05))
                                .child(crate::components::neo_ui::neo_icon(
                                    "icons/activity.svg",
                                    19.,
                                    muted,
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(p.foreground_secondary)
                                .child("暂无 MCP 调用记录"),
                        )
                        .child(
                            div()
                                .mt_1p5()
                                .max_w(px(280.))
                                .text_size(px(12.))
                                .text_color(muted)
                                .child(
                                    "当 AI 客户端通过 MCP 调用串口工具时，将在此实时记录工具名称、参数、结果与耗时。",
                                ),
                        )
                        .child(div().mt_4().child(crate::components::neo_ui::tool_btn(
                            "mcp-open-setup",
                            "查看接入配置",
                            Some("icons/settings-2.svg"),
                            p,
                            false,
                            false,
                            false,
                            false,
                            |_, _, cx| {
                                crate::views::settings::open(
                                    crate::views::settings::Target::Mcp,
                                    cx,
                                )
                            },
                        ))),
                )
            })
            .when(!is_empty, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(border)
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(div().w(px(96.)).flex_shrink_0().child("时间"))
                        .child(div().w(px(168.)).flex_shrink_0().child("工具"))
                        .child(div().flex_1().min_w_0().child("入参"))
                        .child(div().w(px(52.)).flex_shrink_0().child("耗时")),
                )
                .child(
                    div()
                        .id("mcp-log-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(records.into_iter().enumerate().map(|(idx, rec)| {
                            let is_err = !rec.ok;
                            let detail_text = if is_err && !rec.error.is_empty() {
                                rec.error.clone()
                            } else {
                                rec.args.clone()
                            };
                            let was_copied = copied_idx == Some(idx);
                            div()
                                .id(("mcp-rec", idx))
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_start()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .border_b_1()
                                .border_color(border_subtle)
                                .when(is_err, |r| r.bg(err_bg))
                                .font_family("Consolas")
                                .text_size(px(12.))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        this.context_menu = Some((
                                            ContextMenuState {
                                                anchor: ev.position,
                                                items: vec![
                                                    ContextMenuItem::action(
                                                        "copy_row",
                                                        "复制此条记录",
                                                    ),
                                                    ContextMenuItem::action(
                                                        "copy_all",
                                                        "复制全部调用记录",
                                                    ),
                                                    ContextMenuItem::Separator,
                                                    ContextMenuItem::action("clear", "清空记录")
                                                        .danger(),
                                                ],
                                            },
                                            Some(idx),
                                        ));
                                        cx.stop_propagation();
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(96.))
                                        .flex_shrink_0()
                                        .text_color(muted)
                                        .child(short_ts(&rec.ts)),
                                )
                                .child(
                                    div()
                                        .w(px(168.))
                                        .flex_shrink_0()
                                        .text_color(fg)
                                        .child(SharedString::from(rec.tool)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(if is_err { err } else { muted })
                                        .child(SharedString::from(detail_text)),
                                )
                                .child(
                                    div()
                                        .w(px(52.))
                                        .flex_shrink_0()
                                        .text_color(if was_copied { primary } else { muted })
                                        .child(if was_copied {
                                            "✓ 已复制".to_string()
                                        } else {
                                            format!("{}ms", rec.duration_ms)
                                        }),
                                )
                        })),
                )
            })
            .when_some(menu_snap, |el, (state, row_idx)| {
                let entity_sel = cx.entity().clone();
                let entity_dis = cx.entity().clone();
                el.child(render_context_menu(
                    &state,
                    window,
                    cx,
                    move |id, _, cx| {
                        entity_sel.update(cx, |view, cx| {
                            view.context_menu = None;
                            match id.as_str() {
                                "copy_row" => {
                                    if let Some(i) = row_idx {
                                        view.copy_record(i, cx);
                                    }
                                }
                                "copy_all" => view.copy_all(cx),
                                "clear" => view.request_clear(cx),
                                _ => {}
                            }
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        entity_dis.update(cx, |view, cx| {
                            view.context_menu = None;
                            cx.notify();
                        });
                    },
                ))
            })
    }
}
