//! 手册查询与知识库管理。回填只发给本窗发送框，永远不直接发送。
use crate::{
    app_hub::{AppHub, GlobalAppHub},
    theme::NeoThemeState,
};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    Disableable as _, Sizable as _,
};
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, uniform_list, AppContext as _, Context, Entity,
    EventEmitter, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollStrategy, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window,
};
use neoserial_core::services::{command_index, config};
use neoserial_core::ui_logic::suggest::{display_name, example_command, short_title, split_syntax};
use std::ops::Range;

pub struct FillCommand(pub String);
pub struct CommandDetail {
    hub: Entity<AppHub>,
    pub(super) query: Entity<InputState>,
    url: Entity<InputState>,
    key: Entity<InputState>,
    results: Vec<usize>,
    selected: usize,
    source: usize,
    scroll: UniformListScrollHandle,
    manage: bool,
    busy: bool,
    status: Option<Result<String, String>>,
    _subs: Vec<Subscription>,
}
impl EventEmitter<FillCommand> for CommandDetail {}

impl CommandDetail {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let query = cx
            .new(|cx| InputState::new(window, cx).placeholder("指令、功能或关键词，如 MQTT 连接"));
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("临时知识库地址"));
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("临时 API Key")
                .masked(true)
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
            url,
            key,
            results: vec![],
            selected: 0,
            source: 0,
            scroll: UniformListScrollHandle::new(),
            manage: false,
            busy: false,
            status: None,
            _subs: vec![input, keys],
        }
    }

    pub fn focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.manage {
            self.query.update(cx, |input, cx| input.focus(w, cx));
        }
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

    fn start(
        &mut self,
        work: impl std::future::Future<Output = Result<String, String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.status = None;
        cx.notify();
        let job = self.hub.read(cx).core.runtime.spawn(work);
        cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.status = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        let core = self.hub.read(cx).core.clone();
        let url = self.url.read(cx).value().trim().to_owned();
        let key = self.key.read(cx).value().trim().to_owned();
        // 不向临时地址自动发送已有凭据。
        if url.is_empty() != key.is_empty() {
            self.status = Some(Err(
                "临时地址和密钥必须一起填写，或全部留空使用已配置的知识库".into(),
            ));
            self.manage = true;
            cx.notify();
            return;
        }
        self.start(
            async move {
                if let Some(id) = id {
                    let r = command_index::command_index_refresh_doc(core, url, key, id).await?;
                    Ok(format!(
                        "{} · {} · {} 条指令",
                        r.title, r.cmd_status, r.cmd_count
                    ))
                } else {
                    let r = command_index::command_index_refresh(core, url, key).await?;
                    if !r.failed.is_empty() {
                        return Err(format!(
                            "刷新 {} 本，失败 {} 本：{}",
                            r.refreshed,
                            r.failed.len(),
                            r.failed.join("、")
                        ));
                    }
                    Ok(format!(
                        "已刷新 {} 本，沿用 {} 本，共 {} 条指令",
                        r.refreshed, r.skipped, r.cmd_count
                    ))
                }
            },
            cx,
        );
    }

    fn toggle_doc(&mut self, id: i64, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let core = hub.core.clone();
        let mut ids = hub.settings.command_index.disabled_doc_ids.clone();
        if ids.contains(&id) {
            ids.retain(|&d| d != id);
        } else {
            ids.push(id);
        }
        self.start(
            async move {
                config::patch_settings(
                    core,
                    serde_json::json!({"command_index":{"disabled_doc_ids":ids}}),
                )
                .await?;
                Ok("手册范围已更新".into())
            },
            cx,
        );
    }

    fn manage_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let hub = self.hub.read(cx);
        let disabled = &hub.settings.command_index.disabled_doc_ids;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .text_color(p.muted_foreground)
                    .child("留空使用已有配置。临时地址和密钥仅本窗口使用，不保存。"),
            )
            .child(Input::new(&self.url).small().disabled(self.busy))
            .child(Input::new(&self.key).small().disabled(self.busy))
            .child(div().text_color(p.muted_foreground).child(format!(
                "缓存更新时间  {}",
                hub.manuals.fetched_at.as_deref().unwrap_or("尚未刷新")
            )))
            .child(
                div()
                    .id("kb-docs")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .children(hub.manuals.documents.iter().enumerate().map(|(i, doc)| {
                        let id = doc.id;
                        let enabled = !disabled.contains(&id);
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .py_1()
                            .gap_2()
                            .border_b_1()
                            .border_color(p.border_subtle)
                            .child(
                                Button::new(("doc-toggle", i))
                                    .xsmall()
                                    .disabled(self.busy)
                                    .when(enabled, |b| b.primary())
                                    .label(if enabled { "已启用" } else { "已排除" })
                                    .on_click(cx.listener(move |s, _, _, cx| s.toggle_doc(id, cx))),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(doc.title.clone()))
                            .child(
                                div()
                                    .text_color(p.muted_foreground)
                                    .child(format!(
                                        "{} · {} 条",
                                        localize_cmd_status(&doc.cmd_status),
                                        doc.cmd_count
                                    )),
                            )
                            .child(
                                Button::new(("refresh-doc", i))
                                    .xsmall()
                                    .label("刷新")
                                    .disabled(self.busy)
                                    .on_click(
                                        cx.listener(move |s, _, _, cx| s.refresh(Some(id), cx)),
                                    ),
                            )
                    })),
            )
    }

    fn details(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let index = &self.hub.read(cx).manuals;
        let Some(entry) = self
            .results
            .get(self.selected)
            .and_then(|i| index.entries.get(*i))
        else {
            return div();
        };
        let record = entry.records.get(self.source).unwrap_or(&entry.records[0]);
        let syntax_lines: Vec<String> = split_syntax(&record.syntax).map(str::to_owned).collect();
        let syntax = (!syntax_lines.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.muted_foreground)
                        .child("语法"),
                )
                .child(
                    div()
                        .p_1p5()
                        .rounded(px(p.radius_sm))
                        .bg(p.background_data)
                        .font_family("Consolas")
                        .text_color(p.primary)
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .children(syntax_lines.iter().cloned()),
                )
        });
        let has_params = !record.parameters.is_empty();
        let parameters = record.parameters.iter().map(|param| {
            div()
                .flex()
                .items_start()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .w(px(108.))
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_color(if param.required { p.primary } else { p.foreground })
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
                        .text_color(p.foreground)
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
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .font_family("Consolas")
                        .when(!prefix.is_empty(), |r| {
                            r.child(div().text_color(p.muted_foreground).child(prefix.to_owned()))
                        })
                        .child(
                            div()
                                .id(("example", i))
                                .cursor_pointer()
                                .text_color(p.primary)
                                .child(command.clone())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(FillCommand(command.clone()))
                                })),
                        )
                } else {
                    div()
                        .font_family("Consolas")
                        .text_color(p.muted_foreground)
                        .child(line.to_owned())
                }
            });
        let copy_all_detail = {
            let mut buf = format!("{}\n{}", entry.key, display_name(record));
            if !syntax_lines.is_empty() {
                buf.push_str("\n\n语法:\n");
                buf.push_str(&syntax_lines.join("\n"));
            }
            if !record.parameters.is_empty() {
                buf.push_str("\n\n参数:");
                for pr in &record.parameters {
                    buf.push_str(&format!(
                        "\n- {}{}: {}",
                        pr.name,
                        if pr.required { " *" } else { "" },
                        pr.description
                    ));
                }
            }
            if !record.example.trim().is_empty() {
                buf.push_str("\n\n示例:\n");
                buf.push_str(record.example.trim());
            }
            if !record.summary.trim().is_empty() {
                buf.push_str("\n\n说明:\n");
                buf.push_str(record.summary.trim());
            }
            buf
        };
        let multi_sources = entry.records.len() > 1;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(p.border)
            .pt_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .font_family("Consolas")
                            .text_size(px(13.))
                            .text_color(p.primary)
                            .child(entry.key.clone()),
                    )
                    .child(
                        Button::new("copy-manual-detail")
                            .xsmall()
                            .label("复制详情")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                cx.write_to_clipboard(gpui_kit::gpui::ClipboardItem::new_string(
                                    copy_all_detail.clone(),
                                ));
                                s.status = Some(Ok("已复制指令详情".into()));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("fill-command")
                            .small()
                            .primary()
                            .label("填入发送框")
                            .on_click(cx.listener(|s, _, _, cx| s.fill_selected(cx))),
                    ),
            )
            .child(
                div()
                    .id(("manual-detail", self.selected))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(multi_sources, |el| {
                                el.child(div().flex().flex_wrap().gap_1().children(
                                    entry.records.iter().enumerate().map(|(i, r)| {
                                        Button::new(("manual-source", i))
                                            .xsmall()
                                            .when(i == self.source, |b| b.primary())
                                            .label(short_title(&index.title(r.document_id)))
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.source = i;
                                                cx.notify();
                                            }))
                                    }),
                                ))
                            })
                            .child(div().text_color(p.muted_foreground).child(format!(
                                "{}  {}",
                                index.title(record.document_id),
                                record
                                    .page_no
                                    .map(|n| format!("第 {n} 页"))
                                    .unwrap_or_default()
                            )))
                            .child(display_name(record))
                            .children(syntax)
                            .when(has_params, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(p.muted_foreground)
                                                .child("参数（* 必选）"),
                                        )
                                        .children(parameters),
                                )
                            })
                            .when(!record.example.trim().is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(p.muted_foreground)
                                        .child("示例 · 点击指令填入"),
                                )
                                .child(
                                    div()
                                        .p_1p5()
                                        .rounded(px(p.radius_sm))
                                        .bg(p.background_data)
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .children(examples),
                                )
                            })
                            .when(!record.summary.trim().is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_color(p.foreground)
                                        .child(record.summary.clone()),
                                )
                            }),
                    ),
            )
    }
}

impl Render for CommandDetail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let p = NeoThemeState::global(cx).palette.clone();
        let index = &hub.manuals;
        let empty = if index.command_count == 0 {
            "暂无指令库，打开“管理手册”配置并刷新"
        } else if index.entries.is_empty() {
            "没有启用的手册，请检查手册范围和提取状态"
        } else if self.query.read(cx).value().trim().is_empty() {
            "输入指令或功能关键词。↑ ↓ 选中，Enter 填入发送框"
        } else {
            "没有匹配项，试试更短的关键词"
        };
        let n = self.results.len();
        div()
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .text_size(px(12.))
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_color(p.muted_foreground).child(format!(
                        "{} 本手册  ·  {} 条指令",
                        index.documents.len(),
                        index.entries.len()
                    )))
                    .child(
                        Button::new("kb-manage")
                            .small()
                            .label(if self.manage {
                                "返回查询"
                            } else {
                                "管理手册"
                            })
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.manage = !s.manage;
                                s.focus(w, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("kb-refresh")
                            .small()
                            .label(if self.busy {
                                "处理中…"
                            } else {
                                "全部刷新"
                            })
                            .disabled(self.busy)
                            .on_click(cx.listener(|s, _, _, cx| s.refresh(None, cx))),
                    ),
            )
            .when_some(hub.manual_error.clone(), |el, err| {
                el.child(div().text_color(p.error).child(err))
            })
            .when_some(self.status.clone(), |el, r| {
                el.child(
                    div()
                        .text_color(if r.is_ok() { p.rx } else { p.error })
                        .child(r.unwrap_or_else(|e| e)),
                )
            })
            .when(self.manage, |el| el.child(self.manage_view(cx)))
            .when(!self.manage, |el| {
                el.child(Input::new(&self.query).small().cleanable(true))
                    .when(n == 0, |el| {
                        el.child(
                            div()
                                .pt_4()
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap_2()
                                .child(div().text_color(p.muted_foreground).child(empty))
                                .when(index.command_count == 0 || index.entries.is_empty(), |box_el| {
                                    box_el.child(
                                        Button::new("kb-open-settings")
                                            .small()
                                            .primary()
                                            .label("前往设置配置指令库")
                                            .on_click(|_, _, cx| {
                                                crate::views::settings::open(
                                                    crate::views::settings::Target::Manual,
                                                    cx,
                                                )
                                            }),
                                    )
                                }),
                        )
                    })
                    .when(n > 0, |el| {
                        el.child(div().text_color(p.muted_foreground).child(format!(
                            "{} / {n}    ↑ ↓ 选择    Enter 填入",
                            self.selected + 1
                        )))
                        .child(
                            uniform_list(
                                "manual-results",
                                n,
                                cx.processor(|panel, range: Range<usize>, _, cx| {
                                    let index = &panel.hub.read(cx).manuals;
                                    let p = &NeoThemeState::global(cx).palette;
                                    let hover = p.overlay_hover;
                                    range
                                        .filter_map(|i| {
                                            let e = index.entries.get(*panel.results.get(i)?)?;
                                            Some(
                                                div()
                                                    .id(("result", i))
                                                    .flex()
                                                    .items_center()
                                                    .h(px(28.))
                                                    .px_2()
                                                    .gap_2()
                                                    .rounded(px(4.))
                                                    .cursor_pointer()
                                                    .when(panel.selected == i, |r| {
                                                        r.bg(p.primary.alpha(0.18))
                                                    })
                                                    .hover(move |s| s.bg(hover))
                                                    .on_click(cx.listener(move |s, _, _, cx| {
                                                        s.selected = i;
                                                        s.source = 0;
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        div()
                                                            .w(px(145.))
                                                            .truncate()
                                                            .font_family("Consolas")
                                                            .text_color(p.primary)
                                                            .child(e.key.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .child(display_name(&e.records[0])),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .text_color(p.muted_foreground)
                                                            .child(short_title(
                                                                &index.title(
                                                                    e.records[0].document_id,
                                                                ),
                                                            ))
                                                            .when(e.records.len() > 1, |el| {
                                                                el.child(
                                                                    div()
                                                                        .px_1()
                                                                        .rounded(px(3.))
                                                                        .bg(p.background_deep)
                                                                        .text_size(px(10.5))
                                                                        .text_color(p.primary)
                                                                        .child(format!(
                                                                            "+{}",
                                                                            e.records.len() - 1
                                                                        )),
                                                                )
                                                            }),
                                                    ),
                                            )
                                        })
                                        .collect()
                                }),
                            )
                            .track_scroll(&self.scroll)
                            .h(px(28. * n.min(6) as f32)),
                        )
                        .child(self.details(cx))
                    })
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
