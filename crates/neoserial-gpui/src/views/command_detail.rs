//! 指令查询页。查询只读本地缓存，填入操作只回填当前窗口的发送框。

use crate::{
    app_hub::{AppHub, GlobalAppHub},
    components::{
        exec_input_edit_action, input_edit_menu_items, neo_icon, render_context_menu, tool_btn,
        ContextMenuState,
    },
    theme::NeoThemeState,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, uniform_list, AppContext as _, Context, Entity,
    EventEmitter, Focusable as _, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollStrategy, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, Window,
};
use neoserial_core::ui_logic::suggest::{display_name, example_command, short_title, split_syntax};
use std::{collections::HashSet, ops::Range};

pub struct FillCommand(pub String);

pub struct CommandDetail {
    hub: Entity<AppHub>,
    pub(super) query: Entity<InputState>,
    results: Vec<usize>,
    selected: usize,
    source: usize,
    scroll: UniformListScrollHandle,
    context_menu: Option<ContextMenuState>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FillCommand> for CommandDetail {}

impl CommandDetail {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("搜索指令、功能或关键词（如 AT+CSQ、MQTT、信号）")
        });
        let input = cx.subscribe(&query, |panel, field, ev: &InputEvent, cx| {
            if field.read(cx).is_composing() {
                return;
            }
            match ev {
                InputEvent::Change => panel.reload(cx),
                InputEvent::PressEnter { .. } => panel.fill_selected(cx),
                _ => {}
            }
        });
        let focus = query.read(cx).focus_handle(cx);
        let weak = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |ev, w, cx| {
            let k = &ev.keystroke;
            if !focus.is_focused(w)
                || k.modifiers.control
                || k.modifiers.alt
                || !matches!(k.key.as_str(), "up" | "down")
            {
                return;
            }
            let _ = weak.update(cx, |s, cx| {
                if s.query.read(cx).is_composing() || s.results.is_empty() {
                    return;
                }
                s.selected = if k.key == "up" {
                    s.selected.saturating_sub(1)
                } else {
                    (s.selected + 1).min(s.results.len() - 1)
                };
                s.source = 0;
                s.scroll.scroll_to_item(s.selected, ScrollStrategy::Center);
                cx.notify();
                cx.stop_propagation();
                w.prevent_default();
            });
        });
        Self {
            hub,
            query,
            results: vec![],
            selected: 0,
            source: 0,
            scroll: UniformListScrollHandle::new(),
            context_menu: None,
            _subs: vec![input, keys],
        }
    }

    pub fn focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |input, cx| input.focus(w, cx));
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.results = self
            .hub
            .read(cx)
            .manuals
            .search(&self.query.read(cx).value());
        self.source = 0;
        self.selected = 0;
        if !self.results.is_empty() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn fill_selected(&self, cx: &mut Context<Self>) {
        if let Some(entry) = self
            .results
            .get(self.selected)
            .and_then(|i| self.hub.read(cx).manuals.entries.get(*i))
        {
            cx.emit(FillCommand(entry.key.clone()));
        }
    }

    fn details(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let index = &self.hub.read(cx).manuals;
        let Some(entry) = self
            .results
            .get(self.selected)
            .and_then(|i| index.entries.get(*i))
        else {
            return div().id(("manual-detail-empty", self.selected));
        };
        let record = entry.records.get(self.source).unwrap_or(&entry.records[0]);
        let syntax_lines: Vec<String> = split_syntax(&record.syntax).map(str::to_owned).collect();

        let parameters = record.parameters.iter().map(|param| {
            div()
                .flex()
                .items_start()
                .gap_2()
                .py(px(2.))
                .border_t_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_color(p.foreground)
                        .child(format!(
                            "{}{}",
                            param.name,
                            if param.required { " *" } else { "" }
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(p.muted_foreground)
                        .child(param.description.clone()),
                )
        });

        let examples = record
            .example
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .enumerate()
            .map(|(i, line)| {
                if let Some((prefix, at)) = example_command(line) {
                    let command = at.to_owned();
                    let fill_command = command.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(!prefix.is_empty(), |el| {
                            el.child(
                                div()
                                    .px(px(6.))
                                    .font_family("Consolas")
                                    .text_color(p.muted_foreground)
                                    .child(prefix.to_owned()),
                            )
                        })
                        .child(
                            div()
                                .id(("manual-example", i))
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .font_family("Consolas")
                                .bg(p.border_subtle)
                                .text_color(p.foreground)
                                .cursor_pointer()
                                .hover(|el| el.bg(p.overlay_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(FillCommand(fill_command.clone()));
                                    }),
                                )
                                .child(command),
                        )
                } else {
                    div()
                        .px(px(6.))
                        .font_family("Consolas")
                        .text_color(p.muted_foreground)
                        .child(line.to_owned())
                }
            });

        let source_links = entry
            .records
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.source)
            .map(|(i, record)| {
                let title = index.title(record.document_id);
                div()
                    .id(("manual-source", i))
                    .text_color(p.primary)
                    .cursor_pointer()
                    .hover(|el| el.opacity(0.8))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            s.source = i;
                            cx.notify();
                        }),
                    )
                    .child(title)
            });

        let detail_key = self.selected.saturating_mul(100) + self.source;
        div()
            .id(("manual-detail", self.selected))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .overflow_y_scroll()
            .border_t_1()
            .border_color(p.border)
            .child(crate::components::motion::with_page_enter(
                div()
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_3()
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.foreground)
                                    .child(record.command.trim().to_owned()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.muted_foreground)
                                    .child(display_name(record)),
                            ),
                    )
                    .when(!syntax_lines.is_empty(), |el| {
                        el.child(div().mt_2().text_color(p.muted_foreground).child("语法"))
                            .children(syntax_lines.iter().cloned().map(|line| {
                                div()
                                    .font_family("Consolas")
                                    .text_color(p.foreground)
                                    .child(line)
                            }))
                    })
                    .when(!record.parameters.is_empty(), |el| {
                        el.child(
                            div()
                                .mt_2()
                                .text_color(p.muted_foreground)
                                .child("参数（* 必选）"),
                        )
                        .child(
                            div()
                                .id(("manual-parameters", self.selected))
                                .max_h(px(240.))
                                .overflow_y_scroll()
                                .children(parameters),
                        )
                    })
                    .when(!record.example.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .mt_2()
                                .text_color(p.muted_foreground)
                                .child("示例（点击指令填入发送框）"),
                        )
                        .child(div().flex().flex_col().gap(px(2.)).children(examples))
                    })
                    .when(!record.summary.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .mt_2()
                                .text_color(p.muted_foreground)
                                .child(record.summary.clone()),
                        )
                    })
                    .child(
                        div()
                            .mt_2()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .text_color(p.muted_foreground)
                            .child(format!(
                                "来源：{}{}",
                                index.title(record.document_id),
                                record
                                    .page_no
                                    .map(|n| format!(" · 第 {n} 页"))
                                    .unwrap_or_default()
                            ))
                            .when(entry.records.len() > 1, |el| {
                                el.child("也见于：").children(source_links)
                            }),
                    ),
                ("manual-detail-enter", detail_key),
                0.0,
                6.0,
            ))
    }

    fn empty_state(&self, cx: &Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let p = NeoThemeState::global(cx).palette.clone();
        let query = self.query.read(cx).value();
        let index = &hub.manuals;
        let enabled_doc_count = index
            .entries
            .iter()
            .filter_map(|entry| entry.records.first().map(|r| r.document_id))
            .collect::<HashSet<_>>()
            .len();
        let (icon, title, description, action) = if index.command_count == 0 {
            (
                "icons/book-open.svg",
                "尚未加载指令库",
                "配置知识库地址并刷新后，可在此检索 AT 指令语法与示例。".to_owned(),
                Some("配置指令库"),
            )
        } else if index.entries.is_empty() {
            (
                "icons/book-open.svg",
                "未启用任何指令手册",
                "请在设置中勾选需要参与检索的手册。".to_owned(),
                Some("选择手册"),
            )
        } else if !query.trim().is_empty() {
            (
                "icons/search.svg",
                "未找到匹配的指令",
                "请尝试缩短关键词或更换更通用的描述。".to_owned(),
                None,
            )
        } else {
            (
                "icons/book-open.svg",
                "检索 AT 指令手册",
                format!(
                    "已载入 {} 本手册 · 共 {} 条指令，按 Enter 可将选中指令填入发送框。",
                    enabled_doc_count,
                    index.entries.len()
                ),
                None,
            )
        };
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .items_center()
            .justify_center()
            .px_6()
            .pb_8()
            .text_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .mb_3()
                    .w(px(40.))
                    .h(px(40.))
                    .rounded(px(8.))
                    .bg(p.foreground.alpha(0.05))
                    .child(neo_icon(icon, 19., p.muted_foreground)),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.foreground_secondary)
                    .child(title),
            )
            .child(
                div()
                    .mt_1p5()
                    .max_w(px(280.))
                    .text_size(px(12.))
                    .text_color(p.muted_foreground)
                    .child(description),
            )
            .when_some(action, |el, label| {
                el.child(tool_btn(
                    "manual-open-settings",
                    label,
                    Some("icons/settings-2.svg"),
                    &p,
                    false,
                    false,
                    false,
                    false,
                    |_, _, cx| {
                        crate::views::settings::open(crate::views::settings::Target::Manual, cx);
                    },
                ))
            })
    }
}

impl Render for CommandDetail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let p = NeoThemeState::global(cx).palette.clone();
        let n = self.results.len();
        let search_icon = neo_icon("icons/search.svg", 14., p.muted_foreground);
        let menu_snap = self.context_menu.clone();

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_2()
                    .py_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(
                                    |this, ev: &gpui_kit::gpui::MouseDownEvent, window, cx| {
                                        let fh = this.query.read(cx).focus_handle(cx);
                                        window.focus(&fh, cx);
                                        this.context_menu = Some(ContextMenuState {
                                            anchor: ev.position,
                                            items: input_edit_menu_items(&this.query, cx),
                                        });
                                        cx.stop_propagation();
                                        cx.notify();
                                    },
                                ),
                            )
                            .child(Input::new(&self.query).prefix(search_icon).cleanable(true)),
                    ),
            )
            .when(n == 0, |el| el.child(self.empty_state(cx)))
            .when(n > 0, |el| {
                let results_height = 30. * n.min(10) as f32;
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div().py_1().flex_shrink_0().child(
                                uniform_list(
                                    "manual-results",
                                    n,
                                    cx.processor(|panel, range: Range<usize>, _, cx| {
                                        let index = &panel.hub.read(cx).manuals;
                                        let p = &NeoThemeState::global(cx).palette;
                                        let hover = p.overlay_hover;
                                        range
                                            .filter_map(|i| {
                                                let e =
                                                    index.entries.get(*panel.results.get(i)?)?;
                                                let source = short_title(
                                                    &index.title(e.records[0].document_id),
                                                );
                                                Some(
                                                    div()
                                                        .id(("result", i))
                                                        .flex()
                                                        .items_center()
                                                        .h(px(30.))
                                                        .w_full()
                                                        .px_2()
                                                        .gap_2()
                                                        .cursor_pointer()
                                                        .when(panel.selected == i, |r| {
                                                            r.bg(p.overlay_hover)
                                                                .border_l_2()
                                                                .border_color(p.primary)
                                                        })
                                                        .hover(move |s| s.bg(hover))
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(move |s, _, _, cx| {
                                                                cx.stop_propagation();
                                                                s.selected = i;
                                                                s.source = 0;
                                                                cx.notify();
                                                            }),
                                                        )
                                                        .child(
                                                            div()
                                                                .max_w(px(72.))
                                                                .flex_shrink_0()
                                                                .truncate()
                                                                .px(px(6.))
                                                                .py(px(1.))
                                                                .rounded(px(3.))
                                                                .bg(p.border_subtle)
                                                                .text_size(px(10.))
                                                                .text_color(p.muted_foreground)
                                                                .child(source),
                                                        )
                                                        .when(e.records.len() > 1, |el| {
                                                            el.child(
                                                                div()
                                                                    .text_size(px(10.))
                                                                    .text_color(p.muted_foreground)
                                                                    .child(format!(
                                                                        "+{}",
                                                                        e.records.len() - 1
                                                                    )),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .flex_shrink_0()
                                                                .w(px(112.))
                                                                .truncate()
                                                                .font_family("Consolas")
                                                                .text_color(p.foreground)
                                                                .child(e.key.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_color(p.muted_foreground)
                                                                .child(display_name(&e.records[0])),
                                                        ),
                                                )
                                            })
                                            .collect()
                                    }),
                                )
                                .track_scroll(&self.scroll)
                                .h(px(results_height)),
                            ),
                        )
                        .child(self.details(cx)),
                )
            })
            .when_some(hub.manual_error.clone(), |el, error| {
                el.child(
                    div()
                        .absolute()
                        .top(px(42.))
                        .left(px(10.))
                        .right(px(10.))
                        .text_color(p.error)
                        .child(error),
                )
            })
            .when_some(menu_snap, |el, state| {
                let entity_sel = cx.entity().clone();
                let entity_dis = cx.entity().clone();
                el.child(render_context_menu(
                    &state,
                    window,
                    cx,
                    move |id, w, cx| {
                        let input = entity_sel.update(cx, |panel, cx| {
                            panel.context_menu = None;
                            cx.notify();
                            panel.query.clone()
                        });
                        exec_input_edit_action(&input, &id, w, cx);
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

pub(crate) fn localize_cmd_status(status: &str) -> &'static str {
    match status {
        "done" => "已提取",
        "running" | "pending" => "提取中",
        "failed" => "提取失败",
        _ => "未提取",
    }
}
