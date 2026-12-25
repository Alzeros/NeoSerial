use super::*;
use crate::components::neo_ui::{
    danger_solid_btn, neo_checkbox, neo_icon, neo_switch_track, primary_soft_btn, tab_chip,
    tool_btn, tool_sep,
};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::gpui::{CursorStyle, Focusable as _};

fn short_note(note: &str) -> String {
    let trimmed = note.trim();
    if trimmed.is_empty() {
        return "发送".to_string();
    }
    let count = trimmed.chars().count();
    if count > 6 {
        let head: String = trimmed.chars().take(5).collect();
        format!("{head}…")
    } else {
        trimmed.to_string()
    }
}

impl QuickCommands {
    fn render_row(
        &self,
        i: usize,
        row: &Row,
        fields: &Fields,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let primary = p.primary;
        let hover = p.overlay_hover;
        let hub = self.hub.read(cx);
        let page = self.page;
        let running = self.running.is_some();
        let order_mode = self.order_mode && !running;
        let inputs_disabled = order_mode;
        let active = self.running.as_ref().is_some_and(|run| {
            run.page == page && run.progress.as_ref().is_some_and(|s| s.row == i + 1)
        });
        let drag = DragRow {
            source: self.label.clone(),
            revision: hub.scripts.revision,
            page,
            index: i,
            preview: format!("{}   {}", i + 1, row.command),
        };
        let ui = hub.display_ui();
        let h = px(ui.qc_input_height.clamp(22, 46) as f32);
        let gap_y = px(ui.qc_row_gap.min(16) as f32);
        let can_send = self.port.is_some() && !row.command.trim().is_empty();
        let btn_label = short_note(&row.note);
        let row_bg_hover = hover;
        let btn_hover_bg = primary;
        let btn_hover_fg = p.primary_foreground;

        div()
            .id(("qc-row", i))
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .py(gap_y)
            .border_t_1()
            .border_color(p.border_subtle)
            .text_size(px(ui.qc_font_size.clamp(10, 20) as f32))
            .when(
                ui.qc_font_family != "default" && !ui.qc_font_family.is_empty(),
                |el| el.font_family(ui.qc_font_family.clone()),
            )
            .hover(move |s| s.bg(row_bg_hover))
            .when(active, |el| el.bg(primary.alpha(0.14)))
            .when(order_mode, |el| {
                el.drag_over::<DragRow>(move |s, _, _, _| s.bg(primary.alpha(0.22)))
                    .on_drop(cx.listener(move |panel, drag: &DragRow, _, cx| {
                        if drag.source == panel.label
                            && drag.page == page
                            && drag.revision == panel.hub.read(cx).scripts.revision
                            && drag.index != i
                        {
                            panel.edit(true, |b| b.pages[page].move_row(drag.index, i), cx);
                        }
                    }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |panel, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let row_locked = panel.running.is_some();
                    let can_del = panel.fields.len() > 1 && !row_locked;
                    panel.context_menu = Some((
                        ContextMenuState {
                            anchor: ev.position,
                            items: vec![
                                ContextMenuItem::action("insert_below", "下方新增一行")
                                    .disabled(row_locked),
                                ContextMenuItem::action("edit_note", "编辑注释")
                                    .disabled(row_locked),
                                ContextMenuItem::Separator,
                                ContextMenuItem::action("delete_row", "删除此行")
                                    .danger()
                                    .disabled(!can_del),
                            ],
                        },
                        QcMenuTarget::Row(i),
                    ));
                    cx.notify();
                }),
            )
            // 列 1 (#)：32px — 调整顺序模式下为 ☰ 拖动手柄，常规模式为行号勾选按钮
            .child(
                div()
                    .w(px(32.0))
                    .pl_2()
                    .pr_1()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if order_mode {
                        div()
                            .id(("grip", i))
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(primary)
                            .bg(primary.alpha(0.10))
                            .text_size(px(11.0))
                            .text_color(primary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::OpenHand)
                            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                            .child("☰")
                            .into_any_element()
                    } else {
                        let enabled = row.enabled;
                        div()
                            .id(("select", i))
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(if enabled { primary } else { p.border })
                            .bg(if enabled { primary } else { p.overlay_hover })
                            .text_size(px(10.0))
                            .text_color(if enabled {
                                p.primary_foreground
                            } else {
                                p.muted_foreground
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!running, |el| {
                                el.cursor(CursorStyle::PointingHand).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |panel, _, _, cx| {
                                        cx.stop_propagation();
                                        panel.edit_row(i, |r| r.enabled = !r.enabled, cx);
                                    }),
                                )
                            })
                            .child((i + 1).to_string())
                            .into_any_element()
                    }),
            )
            // 列 2 (命令)：弹性撑满（使用统一编辑右键菜单，阻止冒泡避免双菜单）
            .child({
                let cmd_state = fields.command.clone();
                div()
                    .flex_1()
                    .min_w_0()
                    .px_1()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |panel, ev: &MouseDownEvent, window, cx| {
                            let fh = cmd_state.read(cx).focus_handle(cx);
                            window.focus(&fh, cx);
                            panel.context_menu = Some((
                                ContextMenuState {
                                    anchor: ev.position,
                                    items: input_edit_menu_items(&cmd_state, cx),
                                },
                                QcMenuTarget::Input(cmd_state.clone()),
                            ));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        Input::new(&fields.command)
                            .small()
                            .h(h)
                            .w_full()
                            .bg(p.background_input)
                            .border_color(p.border)
                            .disabled(inputs_disabled),
                    )
            })
            // 列 3 (Hex)：34px 复选框
            .child(
                div()
                    .w(px(34.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(neo_checkbox(
                        ("hex", self.page_epoch.wrapping_mul(10_000) + i as u64),
                        row.hex,
                        inputs_disabled,
                        &p,
                        cx.listener(move |panel, _, _, cx| {
                            panel.edit_row(i, |r| r.hex = !r.hex, cx);
                        }),
                    )),
            )
            // 列 4 (↩)：26px 复选框
            .child(
                div()
                    .w(px(26.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(neo_checkbox(
                        ("crlf", self.page_epoch.wrapping_mul(10_000) + i as u64),
                        row.enter,
                        inputs_disabled,
                        &p,
                        cx.listener(move |panel, _, _, cx| {
                            panel.edit_row(i, |r| r.enter = !r.enter, cx);
                        }),
                    )),
            )
            // 列 5 (Delay)：42px 居中数字输入（同上，统一编辑右键菜单）
            .child({
                let delay_state = fields.delay.clone();
                div()
                    .w(px(42.0))
                    .flex_shrink_0()
                    .px_0p5()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |panel, ev: &MouseDownEvent, window, cx| {
                            let fh = delay_state.read(cx).focus_handle(cx);
                            window.focus(&fh, cx);
                            panel.context_menu = Some((
                                ContextMenuState {
                                    anchor: ev.position,
                                    items: input_edit_menu_items(&delay_state, cx),
                                },
                                QcMenuTarget::Input(delay_state.clone()),
                            ));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        Input::new(&fields.delay)
                            .small()
                            .h(h)
                            .w_full()
                            .bg(p.background_input)
                            .border_color(p.border)
                            .disabled(inputs_disabled),
                    )
            })
            // 列 6 (注释/发送)：96px 单按钮
            .child(
                div().w(px(96.0)).flex_shrink_0().px_1().child(
                    div()
                        .id(("send", i))
                        .w_full()
                        .h(h)
                        .px_1()
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(if can_send { p.border } else { p.border_subtle })
                        .bg(if can_send {
                            p.overlay_hover
                        } else {
                            gpui_kit::gpui::transparent_black()
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.5))
                        .text_color(if can_send {
                            p.foreground
                        } else {
                            p.muted_foreground
                        })
                        .when(!can_send, |el| el.opacity(0.45))
                        .when(can_send, |el| {
                            el.cursor(CursorStyle::PointingHand)
                                .hover(move |s| {
                                    s.bg(btn_hover_bg)
                                        .border_color(btn_hover_bg)
                                        .text_color(btn_hover_fg)
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |panel, _, _, cx| {
                                        cx.stop_propagation();
                                        panel.send_one(i, cx);
                                    }),
                                )
                        })
                        .child(div().truncate().child(btn_label)),
                ),
            )
    }

    fn page_tabs_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let draft = &self.hub.read(cx).scripts;
        let pages = &draft.book.pages;
        let hover_bg = p.overlay_hover;
        let fg = p.foreground;

        // 1:1 对齐 QuickCommands.svelte：41px 高（36px 页签行 + 5px 滚动条槽），tab-chip + 26×26 '+'。
        // 页签与 '+' 必须作为 #quick-tabs 的直接 flex 子项，GPUI 才会计算真实横向内容宽度并支持滚轮/滚动条。
        div()
            .relative()
            .w_full()
            .h(px(41.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(p.border)
            .bg(p.background_elevated)
            .child(
                div()
                    .id("quick-tabs")
                    .w_full()
                    .h(px(41.0))
                    .pb(px(5.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_2()
                    .gap_1()
                    .overflow_x_scroll()
                    .track_scroll(&self.tabs)
                    .on_scroll(cx.listener(|s, _, _, cx| {
                        if s.context_menu.is_some() {
                            s.context_menu = None;
                            cx.notify();
                        }
                    }))
                    .children(pages.iter().enumerate().map(|(i, t)| {
                        div()
                            .id(("page-wrap", i))
                            .flex_shrink_0()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |s, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    let tab_locked = s.running.is_some();
                                    let can_del =
                                        s.hub.read(cx).scripts.book.pages.len() > 1 && !tab_locked;
                                    s.context_menu = Some((
                                        ContextMenuState {
                                            anchor: ev.position,
                                            items: vec![
                                                ContextMenuItem::action("rename_tab", "重命名页签")
                                                    .disabled(tab_locked),
                                                ContextMenuItem::action("delete_tab", "删除页签")
                                                    .danger()
                                                    .disabled(!can_del),
                                            ],
                                        },
                                        QcMenuTarget::Tab(i),
                                    ));
                                    cx.notify();
                                }),
                            )
                            .child(tab_chip(
                                ("page", i),
                                t.name.clone(),
                                &p,
                                i == self.page,
                                cx.listener(move |s, _, w, cx| {
                                    s.select_page(i, w, cx);
                                }),
                            ))
                    }))
                    .child(
                        div()
                            .id("new-page")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex_shrink_0()
                            .rounded(px(p.radius_sm))
                            .text_color(p.muted_foreground)
                            .cursor(CursorStyle::PointingHand)
                            .hover(move |s| s.bg(hover_bg).text_color(fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|s, _, _, cx| {
                                    cx.stop_propagation();
                                    let i = s.hub.read(cx).scripts.book.pages.len();
                                    s.page = i;
                                    s.edit(true, |b| b.pages.push(Page::new(i)), cx);
                                    s.tabs.scroll_to_item(i);
                                }),
                            )
                            .child(neo_icon("icons/plus.svg", 14.0, p.muted_foreground)),
                    )
                    .child(div().w(px(4.0)).h_px().flex_shrink_0()),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(8.0))
                    .child(
                        Scrollbar::horizontal(&self.tabs)
                            .mode(ScrollbarMode::Always)
                            .styles(|s| {
                                s.track(|t| t.width(px(7.0)))
                                    .thumb(|t| t.width(px(4.0)).inset(px(1.5)))
                                    .thumb_hover(|t| t.width(px(5.0)).inset(px(1.0)))
                                    .thumb_active(|t| t.width(px(5.0)).inset(px(1.0)))
                            }),
                    ),
            )
    }
}

impl Render for QuickCommands {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let draft = &self.hub.read(cx).scripts;
        let current = self.page.min(draft.book.pages.len() - 1);
        let page = &draft.book.pages[current];
        let all_enabled = !page.commands.is_empty() && page.commands.iter().all(|r| r.enabled);
        let all_hex = !page.commands.is_empty() && page.commands.iter().all(|r| r.hex);
        let all_enter = !page.commands.is_empty() && page.commands.iter().all(|r| r.enter);
        let run_count_val = self.count.read(cx).value().parse::<u32>().unwrap_or(1);
        let running = self.running.is_some();
        let order_mode = self.order_mode && !running;
        let interval_disabled = running || run_count_val <= 1;

        let populated = page
            .commands
            .iter()
            .filter(|r| !r.command.trim().is_empty())
            .count();
        let runnable_count = page
            .commands
            .iter()
            .filter(|r| r.enabled && !r.command.trim().is_empty())
            .count();
        let delay_sum: u64 = page
            .commands
            .iter()
            .filter(|r| r.enabled && !r.command.trim().is_empty())
            .map(|r| r.delay_ms as u64)
            .sum();
        let delay_sec = ((delay_sum as f64 / 100.0).round()) / 10.0;

        let progress = self.running.as_ref().and_then(|r| r.progress.as_ref());
        let status_text = if let Some(s) = progress {
            let per_round = if s.rounds > 0 {
                s.planned / s.rounds as u64
            } else {
                0
            };
            let in_round = if per_round > 0 {
                ((s.sent.saturating_sub(1)) % per_round) + 1
            } else {
                s.sent
            };
            if s.rounds <= 1 {
                format!("{in_round}/{per_round}条")
            } else {
                format!("第{}/{}轮 · {in_round}/{per_round}条", s.round, s.rounds)
            }
        } else if running {
            "序列运行中".into()
        } else if populated == 0 {
            "暂无指令".into()
        } else if runnable_count == 0 {
            "未勾选指令".into()
        } else {
            let base = if runnable_count == populated {
                format!("待发送 {runnable_count} 条")
            } else {
                format!("待发送 {runnable_count}/{populated} 条")
            };
            if delay_sec > 0.0 {
                format!("{base} · 约{delay_sec:.1}s/轮")
            } else {
                base
            }
        };

        let rows = page
            .commands
            .iter()
            .zip(&self.fields)
            .enumerate()
            .map(|(i, (r, f))| self.render_row(i, r, f, cx));
        let menu_snapshot = self.context_menu.clone();
        let primary = p.primary;
        let muted = p.muted_foreground;
        let hover_bg = p.overlay_hover;
        let can_run = self.port.is_some() && runnable_count > 0 && !running;
        let add_row_hover_bg = primary.alpha(0.08);
        let add_row_border = p.border;
        let add_row_primary = primary;

        div()
            .id("quick-commands")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .bg(p.background_elevated)
            .text_size(px(13.0))
            .text_color(p.foreground)
            .capture_key_down(cx.listener(|s, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    if s.context_menu.is_some() {
                        s.context_menu = None;
                        cx.stop_propagation();
                        cx.notify();
                    } else if s.prompt.is_some() {
                        s.prompt = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }))
            // 1. 页签栏（41px）
            .child(self.page_tabs_bar(cx))
            // 2. 粘性 6 列表头（36px）：# | 命令 | Hex | ↩ | Delay | 注释/发送
            .child(
                div()
                    .h(px(36.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .bg(p.background_elevated)
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(
                        div()
                            .w(px(32.0))
                            .pl_2()
                            .pr_1()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .id("col-all-en")
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(5.0))
                                    .bg(if all_enabled {
                                        primary
                                    } else {
                                        gpui_kit::gpui::transparent_black()
                                    })
                                    .text_color(if all_enabled {
                                        p.primary_foreground
                                    } else {
                                        muted
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(!running, |el| {
                                        el.cursor(CursorStyle::PointingHand)
                                            .hover(move |s| {
                                                if !all_enabled {
                                                    s.bg(hover_bg)
                                                } else {
                                                    s
                                                }
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |s, _, _, cx| {
                                                    cx.stop_propagation();
                                                    let next = !all_enabled;
                                                    s.edit(
                                                        false,
                                                        move |b| {
                                                            for r in &mut b.pages[current].commands {
                                                                r.enabled = next;
                                                            }
                                                        },
                                                        cx,
                                                    );
                                                }),
                                            )
                                    })
                                    .child("#"),
                            ),
                    )
                    .child(div().flex_1().text_center().child("命令"))
                    .child(
                        div().w(px(34.0)).flex_shrink_0().px_0p5().child(
                            div()
                                .id("col-all-hex")
                                .w_full()
                                .py_0p5()
                                .rounded(px(5.0))
                                .bg(if all_hex {
                                    primary
                                } else {
                                    gpui_kit::gpui::transparent_black()
                                })
                                .text_color(if all_hex {
                                    p.primary_foreground
                                } else {
                                    muted
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(!running, |el| {
                                    el.cursor(CursorStyle::PointingHand).on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |s, _, _, cx| {
                                            cx.stop_propagation();
                                            let next = !all_hex;
                                            s.edit(
                                                false,
                                                move |b| {
                                                    for r in &mut b.pages[current].commands {
                                                        r.hex = next;
                                                    }
                                                },
                                                cx,
                                            );
                                        }),
                                    )
                                })
                                .child("Hex"),
                        ),
                    )
                    .child(
                        div().w(px(26.0)).flex_shrink_0().px_0p5().child(
                            div()
                                .id("col-all-enter")
                                .w_full()
                                .py_0p5()
                                .rounded(px(5.0))
                                .bg(if all_enter {
                                    primary
                                } else {
                                    gpui_kit::gpui::transparent_black()
                                })
                                .text_color(if all_enter {
                                    p.primary_foreground
                                } else {
                                    muted
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(!running, |el| {
                                    el.cursor(CursorStyle::PointingHand).on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |s, _, _, cx| {
                                            cx.stop_propagation();
                                            let next = !all_enter;
                                            s.edit(
                                                false,
                                                move |b| {
                                                    for r in &mut b.pages[current].commands {
                                                        r.enter = next;
                                                    }
                                                },
                                                cx,
                                            );
                                        }),
                                    )
                                })
                                .child("↩"),
                        ),
                    )
                    .child(
                        div()
                            .w(px(42.0))
                            .flex_shrink_0()
                            .text_center()
                            .child("Delay"),
                    )
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child("注释")
                            .child(div().opacity(0.6).child("/发送")),
                    ),
            )
            // 3. 独立滚动命令列表 + 底部虚线「+ 新增一行」
            .child(
                div()
                    .id("quick-rows")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(crate::components::motion::with_tab_fade(
                        div()
                            .flex()
                            .flex_col()
                            .children(rows)
                            .child(
                                div().px_2().py_1p5().child(
                                    div()
                                        .id("add-row")
                                        .w_full()
                                        .py_1()
                                        .rounded(px(p.radius_sm))
                                        .border_1()
                                        .border_dashed()
                                        .border_color(add_row_border)
                                        .text_size(px(13.0))
                                        .text_color(muted)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(!running, |el| {
                                            el.cursor(CursorStyle::PointingHand)
                                                .hover(move |s| {
                                                    s.bg(add_row_hover_bg)
                                                        .border_color(add_row_primary)
                                                        .text_color(add_row_primary)
                                                })
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |s, _, _, cx| {
                                                        cx.stop_propagation();
                                                        s.edit(
                                                            true,
                                                            |b| {
                                                                b.pages[current]
                                                                    .commands
                                                                    .push(Row::default())
                                                            },
                                                            cx,
                                                        );
                                                        s.scroll.scroll_to_bottom();
                                                    }),
                                                )
                                        })
                                        .child("+ 新增一行"),
                                ),
                            ),
                        ("qc-page-enter", self.page_epoch),
                    )),
            )
            // 状态/错误提示条（仅在出错或刚完成时出现）
            .when_some(draft.error.clone(), |el, e| {
                el.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(12.0))
                        .text_color(p.error)
                        .child(e),
                )
            })
            .when_some(self.status.clone(), |el, value| {
                el.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(12.0))
                        .text_color(if value.is_err() { p.error } else { primary })
                        .child(value.unwrap_or_else(|e| e)),
                )
            })
            // 4. 底部第一层：次级操作（另存为 / 加载 | 清空 + 调整顺序拨动开关）
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_2()
                    .border_t_1()
                    .border_color(p.border)
                    .bg(p.background_elevated)
                    .child(tool_btn(
                        "qc-save",
                        "另存为",
                        Some("icons/save.svg"),
                        &p,
                        false,
                        false,
                        false,
                        false,
                        cx.listener(|s, _, _, cx| {
                            s.export(false, cx);
                        }),
                    ))
                    .child(tool_btn(
                        "qc-load",
                        "加载",
                        Some("icons/folder-open.svg"),
                        &p,
                        false,
                        false,
                        running,
                        false,
                        cx.listener(|s, _, _, cx| {
                            s.import(None, cx);
                        }),
                    ))
                    .when(self.legacy_file.is_some() && populated == 0 && draft.book.command_count() == 0, |el| {
                        el.child(tool_btn(
                            "qc-import-tauri",
                            "从旧版导入",
                            None,
                            &p,
                            true,
                            false,
                            running,
                            false,
                            cx.listener(|s, _, _, cx| {
                                s.import(s.legacy_file.clone(), cx);
                            }),
                        ))
                    })
                    .child(tool_sep(&p))
                    .child(tool_btn(
                        "clear",
                        "清空",
                        Some("icons/trash.svg"),
                        &p,
                        false,
                        true,
                        running,
                        false,
                        cx.listener(|s, _, _, cx| {
                            s.prompt = Some(Prompt::Clear);
                            cx.notify();
                        }),
                    ))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("qc-order-mode")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .when(running, |el| el.opacity(0.5))
                            .when(!running, |el| {
                                el.cursor(CursorStyle::PointingHand).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|s, _, _, cx| {
                                        cx.stop_propagation();
                                        s.order_mode = !s.order_mode;
                                        cx.notify();
                                    }),
                                )
                            })
                            .child(neo_switch_track("qc-order-sw-track", order_mode, &p))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(p.foreground_secondary)
                                    .child("调整顺序"),
                            ),
                    ),
            )
            // 5. 底部第二层：主操作（57px 高，底座色 --background-deep）
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_2p5()
                    .h(px(57.0))
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(p.border)
                    .bg(p.background_deep)
                    .child(if running {
                        danger_solid_btn(
                            "qc-run",
                            "停止",
                            84.0,
                            36.0,
                            &p,
                            cx.listener(|s, _, _, cx| {
                                s.stop(cx);
                                cx.notify();
                            }),
                        )
                        .into_any_element()
                    } else {
                        primary_soft_btn(
                            "qc-run",
                            "运行",
                            84.0,
                            36.0,
                            !can_run,
                            &p,
                            cx.listener(|s, _, _, cx| {
                                if let Err(e) = s.run(cx) {
                                    s.status = Some(Err(e));
                                }
                                cx.notify();
                            }),
                        )
                        .into_any_element()
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .flex_shrink_0()
                                    .rounded(px(4.0))
                                    .bg(if running { p.rx } else { muted }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(muted)
                                    .child(status_text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(muted)
                                            .child("次数"),
                                    )
                                    .child({
                                        let st = self.count.clone();
                                        div()
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(
                                                    move |panel,
                                                          ev: &MouseDownEvent,
                                                          window,
                                                          cx| {
                                                        let fh = st.read(cx).focus_handle(cx);
                                                        window.focus(&fh, cx);
                                                        panel.context_menu = Some((
                                                            ContextMenuState {
                                                                anchor: ev.position,
                                                                items: input_edit_menu_items(
                                                                    &st, cx,
                                                                ),
                                                            },
                                                            QcMenuTarget::Input(st.clone()),
                                                        ));
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    },
                                                ),
                                            )
                                            .child(
                                                Input::new(&self.count)
                                                    .small()
                                                    .w(px(52.0))
                                                    .h(px(32.0))
                                                    .bg(p.background_input)
                                                    .border_color(p.border)
                                                    .disabled(running),
                                            )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(muted)
                                            .child("次"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(muted)
                                            .child("间隔"),
                                    )
                                    .child({
                                        let st = self.interval.clone();
                                        div()
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(
                                                    move |panel,
                                                          ev: &MouseDownEvent,
                                                          window,
                                                          cx| {
                                                        let fh = st.read(cx).focus_handle(cx);
                                                        window.focus(&fh, cx);
                                                        panel.context_menu = Some((
                                                            ContextMenuState {
                                                                anchor: ev.position,
                                                                items: input_edit_menu_items(
                                                                    &st, cx,
                                                                ),
                                                            },
                                                            QcMenuTarget::Input(st.clone()),
                                                        ));
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    },
                                                ),
                                            )
                                            .child(
                                                Input::new(&self.interval)
                                                    .small()
                                                    .w(px(60.0))
                                                    .h(px(32.0))
                                                    .bg(p.background_input)
                                                    .border_color(p.border)
                                                    .disabled(interval_disabled),
                                            )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(muted)
                                            .child("ms"),
                                    ),
                            ),
                    )
                    .when_some(progress, |el, s| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(2.0))
                                .bg(p.overlay_hover)
                                .child(
                                    div()
                                        .h_full()
                                        .bg(primary)
                                        .w(relative(s.sent as f32 / s.planned.max(1) as f32)),
                                ),
                        )
                    }),
            )
            // 模态弹窗（重命名页签 / 编辑注释 / 删除页签 / 清空指令）
            .when_some(self.prompt, |el, kind| {
                let (title, body, ok_label, is_danger, input_el) = match kind {
                    Prompt::Rename(_) => ("重命名页签", None, "确定", false, Some(&self.name)),
                    Prompt::EditNote(_) => {
                        ("编辑注释", None, "确定", false, Some(&self.note_input))
                    }
                    Prompt::Delete(_) => (
                        "删除页签",
                        Some("确定删除此页签？该页签内的所有命令将被清除。"),
                        "删除",
                        true,
                        None,
                    ),
                    Prompt::Clear => (
                        "清空指令",
                        Some("确定清空当前页签的所有指令？所有命令内容将被重置为空。"),
                        "清空",
                        true,
                        None,
                    ),
                };
                el.child(
                    div()
                        .id("qc-modal-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(p.overlay_mask)
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .id("qc-modal-card")
                                .w(px(300.0))
                                .rounded(px(p.radius))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.background_elevated)
                                .shadow_lg()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .px_5()
                                        .py_4()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(14.0))
                                                .text_color(p.foreground)
                                                .child(title),
                                        )
                                        .when_some(body, |c, text| {
                                            c.child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .text_color(muted)
                                                    .child(text),
                                            )
                                        })
                                        .when_some(input_el, |c, state| {
                                            let st = state.clone();
                                            c.child(
                                                div()
                                                    .w_full()
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        cx.listener(
                                                            move |panel,
                                                                  ev: &MouseDownEvent,
                                                                  window,
                                                                  cx| {
                                                                let fh =
                                                                    st.read(cx).focus_handle(cx);
                                                                window.focus(&fh, cx);
                                                                panel.context_menu = Some((
                                                                    ContextMenuState {
                                                                        anchor: ev.position,
                                                                        items: input_edit_menu_items(
                                                                            &st, cx,
                                                                        ),
                                                                    },
                                                                    QcMenuTarget::Input(st.clone()),
                                                                ));
                                                                cx.stop_propagation();
                                                                cx.notify();
                                                            },
                                                        ),
                                                    )
                                                    .child(Input::new(state).small().w_full()),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_end()
                                        .gap_2()
                                        .px_4()
                                        .pb_4()
                                        .child(
                                            Button::new("qc-cancel")
                                                .small()
                                                .label("取消")
                                                .on_click(cx.listener(|s, _, _, cx| {
                                                    s.prompt = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("qc-confirm")
                                                .small()
                                                .when(!is_danger, |b| b.primary())
                                                .when(is_danger, |b| b.danger())
                                                .label(ok_label)
                                                .on_click(cx.listener(|s, _, _, cx| s.confirm(cx))),
                                        ),
                                ),
                        ),
                )
            })
            .when_some(menu_snapshot, |el, (state, target)| {
                let entity_sel = cx.entity().clone();
                let entity_dis = cx.entity().clone();
                el.child(render_context_menu(
                    &state,
                    window,
                    cx,
                    move |id, w, cx| {
                        entity_sel.update(cx, |panel, cx| {
                            panel.context_menu = None;
                            match (target.clone(), id.as_str()) {
                                (QcMenuTarget::Input(input_state), action_id) => {
                                    exec_input_edit_action(&input_state, action_id, w, cx);
                                }
                                (QcMenuTarget::Row(row_idx), "insert_below") => {
                                    panel.insert_row_below(row_idx, cx);
                                }
                                (QcMenuTarget::Row(row_idx), "edit_note") => {
                                    panel.start_edit_note(row_idx, w, cx);
                                }
                                (QcMenuTarget::Row(row_idx), "delete_row") => {
                                    let p = panel.page;
                                    panel.edit(
                                        true,
                                        move |b| {
                                            if b.pages[p].commands.len() > 1
                                                && row_idx < b.pages[p].commands.len()
                                            {
                                                b.pages[p].commands.remove(row_idx);
                                            }
                                        },
                                        cx,
                                    );
                                }
                                (QcMenuTarget::Tab(tab_idx), "rename_tab") => {
                                    panel.start_rename_page(tab_idx, w, cx);
                                }
                                (QcMenuTarget::Tab(tab_idx), "delete_tab") => {
                                    panel.prompt = Some(Prompt::Delete(tab_idx));
                                }
                                _ => {}
                            }
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        entity_dis.update(cx, |panel, cx| {
                            panel.context_menu = None;
                            cx.notify();
                        });
                    },
                ))
            })
    }
}
