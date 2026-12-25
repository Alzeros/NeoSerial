use super::controls::{dp_soft_action_btn, dp_tool_btn, dp_white_area, dp_white_input, ENCODINGS};
use super::*;
use crate::components::{neo_icon, neo_ui::tab_chip};
use crate::theme::NeoPalette;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::gpui::{deferred, CursorStyle, FontWeight, HighlightStyle, MouseButton, StyledText};
use neoserial_core::dataproc::{
    frame::SegmentKind,
    sms_pdu::{Assembly, Batch, Message},
};

fn numbers(nums: &[u8]) -> String {
    if nums.is_empty() {
        "无".into()
    } else {
        nums.iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn group_report(g: &Assembly) -> String {
    let body = if g.complete {
        g.text
            .as_ref()
            .or(g.data_hex.as_ref())
            .cloned()
            .unwrap_or_default()
    } else {
        format!(
            "缺段：{}；冲突段：{}",
            numbers(&g.missing),
            numbers(&g.conflicts)
        )
    };
    format!(
        "长短信 {} · 参考号 {} · {}/{} 段\n{}",
        g.peer, g.reference, g.received, g.total, body
    )
}

fn message_report(m: &Message, i: usize) -> String {
    format!(
        "第 {} 条 · {}\n号码：{}\n短信中心：{}\n时间：{}\n编码：{}\n{}\nPDU：{}",
        i + 1,
        m.kind,
        m.peer,
        if m.smsc.is_empty() {
            "使用模组设置"
        } else {
            &m.smsc
        },
        m.timestamp.as_deref().unwrap_or("无"),
        m.encoding.label(),
        m.text.as_ref().unwrap_or(&m.data_hex),
        m.pdu
    )
}

fn report(batch: &Batch) -> String {
    batch
        .groups
        .iter()
        .map(group_report)
        .chain(
            batch
                .messages
                .iter()
                .enumerate()
                .map(|(i, m)| message_report(m, i)),
        )
        .chain(batch.errors.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn show_sms(batch: &Batch, index: usize) -> String {
    if let Some(g) = batch.groups.get(index) {
        return group_report(g);
    }
    let i = index - batch.groups.len();
    let Some(m) = batch.messages.get(i) else {
        return batch.errors.join("\n");
    };
    let mut lines = vec![
        message_report(m, i),
        format!(
            "TPDU {} 字节 · 首字节 0x{:02X} · PID 0x{:02X} · DCS 0x{:02X} · UDL {}",
            m.tpdu_length, m.first_octet, m.pid, m.dcs, m.udl
        ),
    ];
    if let Some(n) = m.message_reference {
        lines.push(format!("TP-MR：{n}"));
    }
    if let Some(v) = &m.validity {
        lines.push(format!("有效期：{v}"));
    }
    if let Some(c) = &m.concat {
        lines.push(format!(
            "长短信 · {} 位参考号 {} · {}/{} 段",
            c.bits, c.reference, c.sequence, c.total
        ));
    }
    for h in &m.udh {
        lines.push(format!("UDH 0x{:02X}：{}", h.id, h.data_hex));
    }
    lines.join("\n")
}

fn tool_chip_label(kind: Tool) -> &'static str {
    match kind {
        Tool::Frame => "帧构造器",
        Tool::Codec => "编解码",
        Tool::Sms => "短信",
    }
}

impl Snapshot {
    fn display(
        &self,
        text: bool,
        expanded: bool,
        frame_compact_hex: bool,
        codec_compact_hex: bool,
    ) -> String {
        match &self.result {
            Err(_) => String::new(),
            Ok(ResultData::Frame(frame)) if text => {
                frame.data_text(if expanded { usize::MAX } else { 128 }).0
            }
            Ok(ResultData::Frame(frame)) => {
                let raw = if expanded || frame.total_len <= 64 {
                    frame.hex.as_str()
                } else {
                    &frame.hex[..64 * 3 - 1]
                };
                ui_model::format_hex_display(raw, frame_compact_hex)
            }
            Ok(ResultData::Codec(r)) if r.format == "hex" => {
                ui_model::format_hex_display(&r.value, codec_compact_hex)
            }
            Ok(ResultData::Codec(r)) => r.value.clone(),
            Ok(ResultData::Parsed(batch)) => show_sms(batch, self.index),
            Ok(ResultData::Generated(g)) => {
                let part = &g.parts[self.index];
                format!(
                    "{} · 第 {}/{} 段 · TPDU {} 字节\nAT+CMGS={}\n{}\n\n{}",
                    g.encoding.label(),
                    part.sequence,
                    part.total,
                    part.tpdu_length,
                    part.tpdu_length,
                    part.pdu,
                    part.text
                )
            }
        }
    }
}

impl DataPanel {
    pub(super) fn update_preview(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .results
            .get(&self.slot(cx))
            .map(|s| {
                s.display(
                    self.data_text,
                    self.expanded,
                    self.frame_compact_hex,
                    self.codec_compact_hex,
                )
            })
            .unwrap_or_default();
        self.output
            .update(cx, |out, cx| out.set_value(text, window, cx));
    }

    pub(super) fn copy_text(&self, all: bool, cx: &App) -> Option<String> {
        let result = self.current_result(cx)?;
        let i = self.results[&self.slot(cx)].index;
        let text = match result {
            ResultData::Frame(f) if self.data_text => f.data_text(usize::MAX).0,
            ResultData::Frame(f) => ui_model::format_hex_display(&f.hex, self.frame_compact_hex),
            ResultData::Codec(c) if c.format == "hex" => {
                ui_model::format_hex_display(&c.value, self.codec_compact_hex)
            }
            ResultData::Codec(c) => c.value.clone(),
            ResultData::Generated(g) if all => g
                .parts
                .iter()
                .map(|p| p.pdu.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            ResultData::Generated(g) => g.parts[i].pdu.clone(),
            ResultData::Parsed(b) if all => report(b),
            ResultData::Parsed(b) => {
                if let Some(g) = b.groups.get(i) {
                    if !g.complete {
                        return None;
                    }
                    g.text
                        .clone()
                        .or_else(|| g.data_hex.clone())
                        .unwrap_or_default()
                } else {
                    let m = b.messages.get(i - b.groups.len())?;
                    m.text.as_ref().unwrap_or(&m.data_hex).clone()
                }
            }
        };
        Some(text)
    }

    fn copy(&mut self, all: bool, key: &'static str, cx: &mut Context<Self>) {
        let Some(text) = self.copy_text(all, cx) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.mark_copied(key, cx);
    }

    fn frame_preview_band(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let slot = Slot::Frame;
        let active_err = self.active_error(cx).cloned();
        let snap = self.results.get(&slot);
        let cfg = self.cfg(cx);
        let stale = snap.is_some_and(|s| !slot.matches(cfg, &s.config));
        let built = snap.and_then(|s| match &s.result {
            Ok(ResultData::Frame(f)) => Some(f),
            _ => None,
        });
        let can_copy = built.is_some() && !stale && active_err.is_none();
        let is_copied = can_copy && self.copied_key.as_deref() == Some("frame-copy");

        let mut truncated = false;
        let mut total_bytes = 0usize;
        let mut data_len = 0usize;
        let mut band = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .min_h_0()
            .when(self.expanded, |el| el.flex_1())
            .when(!self.expanded, |el| el.flex_shrink_0())
            .border_t_1()
            .border_color(p.border)
            .bg(p.background)
            .px(px(8.))
            .pt(px(4.))
            .pb(px(6.));

        if let Some(err) = active_err.as_ref() {
            band = band.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .mb(px(4.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.error.alpha(0.4))
                    .bg(p.danger_overlay)
                    .text_size(px(12.))
                    .text_color(p.error)
                    .child(neo_icon("icons/triangle-alert.svg", 13.0, p.error))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(err.message.clone()),
                    ),
            );
        }

        if let Some(f) = built {
            total_bytes = f.total_len;
            for seg in &f.breakdown {
                if seg.kind == SegmentKind::Data {
                    data_len = seg.len;
                }
            }
            let preview_body = if self.data_text {
                let limit = if self.expanded { usize::MAX } else { 128 };
                let (mut txt, data_total) = f.data_text(limit);
                let cut = data_total > limit;
                truncated = cut;
                let mut highlights = Vec::new();
                if cut {
                    if !txt.is_empty() {
                        txt.push(' ');
                    }
                    let start = txt.len();
                    txt.push('…');
                    highlights.push((
                        start..txt.len(),
                        HighlightStyle {
                            color: Some(p.primary),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        },
                    ));
                }
                div()
                    .w_full()
                    .min_w_0()
                    .pr(px(10.))
                    .font_family("Consolas")
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(p.foreground)
                    .child(StyledText::new(txt).with_highlights(highlights))
            } else {
                let limit = if self.expanded {
                    total_bytes
                } else {
                    total_bytes.min(64)
                };
                truncated = total_bytes > limit;
                let mut text = String::new();
                let mut highlights = Vec::new();
                for seg in &f.breakdown {
                    let a = seg.offset.min(limit);
                    let b = (seg.offset + seg.len).min(limit);
                    if b <= a {
                        continue;
                    }
                    let color = match seg.kind {
                        SegmentKind::Header => p.primary,
                        SegmentKind::Length => p.warning,
                        SegmentKind::Data => p.foreground,
                        SegmentKind::Checksum => p.rx,
                    };
                    let start = (a * 3).min(f.hex.len());
                    let end = (b * 3).saturating_sub(1).min(f.hex.len());
                    if start < end {
                        if !self.frame_compact_hex && !text.is_empty() {
                            text.push(' ');
                        }
                        let hl_start = text.len();
                        let slice = &f.hex[start..end];
                        if self.frame_compact_hex {
                            text.extend(slice.chars().filter(|&c| c != ' '));
                        } else {
                            text.push_str(slice);
                        }
                        highlights.push((
                            hl_start..text.len(),
                            HighlightStyle {
                                color: Some(color),
                                ..Default::default()
                            },
                        ));
                    }
                }
                if truncated {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    let hl_start = text.len();
                    text.push('…');
                    highlights.push((
                        hl_start..text.len(),
                        HighlightStyle {
                            color: Some(p.primary),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        },
                    ));
                }
                div()
                    .w_full()
                    .min_w_0()
                    .pr(px(10.))
                    .font_family("Consolas")
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(p.foreground)
                    .child(StyledText::new(text).with_highlights(highlights))
            };

            band = band.child(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .when(self.expanded, |el| el.flex_1().min_h_0())
                    .when(!self.expanded, |el| el.h(px(64.)))
                    .child(
                        div()
                            .id("frame-preview-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.frame_preview_scroll)
                            .when(stale || active_err.is_some(), |el| el.opacity(0.4))
                            .child(preview_body),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(px(10.0))
                            .child(Scrollbar::vertical(&self.frame_preview_scroll)),
                    ),
            );
        } else if active_err.is_none() {
            band = band.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted_foreground)
                    .child("调好设置后点「生成」,这里显示构好的帧"),
            );
        }

        let summary_text = if stale {
            Some((p.warning, "已过期 · 配置已改,请重新生成".to_string()))
        } else if built.is_some() {
            let shown_limit = if self.data_text { 128 } else { 64 };
            let shown_total = if self.data_text {
                data_len
            } else {
                total_bytes
            };
            let txt = if truncated {
                format!("仅预览 {shown_limit} / {shown_total} 字节")
            } else if self.data_text {
                format!("数据域 {data_len} 字节（整帧 {total_bytes} 字节）")
            } else {
                format!("整帧 {total_bytes} 字节")
            };
            Some((p.muted_foreground, txt))
        } else {
            None
        };

        let mode_btn = |id: &'static str, label: &'static str, text_mode: bool| {
            let active = self.data_text == text_mode;
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .h(px(24.))
                .px(px(10.))
                .rounded(px(p.radius_sm))
                .bg(if active {
                    p.primary.alpha(0.14)
                } else {
                    p.foreground.alpha(0.06)
                })
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active {
                    p.primary
                } else {
                    p.muted_foreground
                })
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, _, w, cx| {
                        s.data_text = text_mode;
                        s.frame_preview_scroll.set_offset(Default::default());
                        s.update_preview(w, cx);
                        cx.notify();
                    }),
                )
                .child(label)
        };

        band.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .mt(px(4.))
                .flex_shrink_0()
                .child(dp_tool_btn(
                    "dp-copy",
                    if is_copied { "已复制" } else { "复制" },
                    Some(if is_copied {
                        "icons/check.svg"
                    } else {
                        "icons/copy.svg"
                    }),
                    24.,
                    9.,
                    is_copied,
                    false,
                    !can_copy,
                    p,
                    cx.listener(|s, _, _, cx| s.copy(false, "frame-copy", cx)),
                ))
                .when(self.expanded || truncated, |el| {
                    el.child(
                        div()
                            .id("expand-preview")
                            .text_size(px(12.))
                            .text_color(p.primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.underline())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|s, _, w, cx| {
                                    s.expanded = !s.expanded;
                                    s.frame_preview_scroll.set_offset(Default::default());
                                    s.update_preview(w, cx);
                                    cx.notify();
                                }),
                            )
                            .child(if self.expanded {
                                "收起预览"
                            } else {
                                "展开全部"
                            }),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .when_some(summary_text, |el, (col, txt)| el.text_color(col).child(txt)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.))
                        .flex_shrink_0()
                        .when(!self.data_text, |el| {
                            let active = self.frame_compact_hex;
                            el.child(
                                div()
                                    .id("frame-hex-compact")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(24.))
                                    .px(px(8.))
                                    .rounded(px(p.radius_sm))
                                    .bg(if active {
                                        p.primary.alpha(0.14)
                                    } else {
                                        p.foreground.alpha(0.06)
                                    })
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if active {
                                        p.primary
                                    } else {
                                        p.muted_foreground
                                    })
                                    .cursor(CursorStyle::PointingHand)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|s, _, w, cx| {
                                            s.frame_compact_hex = !s.frame_compact_hex;
                                            if s.copied_key.as_deref() == Some("frame-copy") {
                                                s.copied_key = None;
                                            }
                                            s.update_preview(w, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child("无空格"),
                            )
                            .child(div().mx(px(2.)).w(px(1.)).h(px(14.)).bg(p.border))
                        })
                        .child(mode_btn("frame-mode-hex", "Hex", false))
                        .child(mode_btn("frame-mode-text", "数据文本", true)),
                ),
        )
    }

    fn frame_bottom_bar(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let busy = self.work.is_some();
        let can_use = matches!(self.current_result(cx), Some(ResultData::Frame(_)));
        let save_open = self.save_open;
        let tpl_input = self.template_name.read(cx).value().trim().to_string();
        let name_exists = !tpl_input.is_empty()
            && self.tool(cx)["templates"].as_array().is_some_and(|list| {
                list.iter()
                    .any(|t| t["name"].as_str().map(str::trim) == Some(tpl_input.as_str()))
            });

        let revision = self.hub.read(cx).scripts.revision;
        let templates = self.tool(cx)["templates"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        // 前置 flex_1 占位：模板较少时右对齐，超宽时从左侧起完整滚动，避免被左侧裁切。
        let mut strip = div()
            .id("frame-tpl-strip")
            .flex()
            .flex_1()
            .min_w_0()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .overflow_x_scroll()
            .track_scroll(&self.tpl_strip_scroll)
            .py(px(4.))
            .child(div().flex_1().min_w(px(0.)));

        if templates.is_empty() {
            strip = strip.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(p.muted_foreground)
                    .child("暂无模板"),
            );
        } else {
            for (i, t) in templates.into_iter().enumerate() {
                let name = t["name"].as_str().unwrap_or("未命名").to_owned();
                let confirming = self.deleting == Some((i, revision));
                if confirming {
                    strip = strip.child(
                        div()
                            .id(("tpl-confirm-del", i))
                            .flex_shrink_0()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .bg(p.error)
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui_kit::gpui::white())
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, _, _, cx| {
                                    cx.stop_propagation();
                                    if s.deleting == Some((i, revision))
                                        && revision == s.hub.read(cx).scripts.revision
                                    {
                                        s.hub.update(cx, |h, cx| {
                                            h.change_tool(
                                                Tool::Frame,
                                                false,
                                                |tool| {
                                                    if let Some(items) = tool["templates"]
                                                        .as_array_mut()
                                                        .filter(|v| i < v.len())
                                                    {
                                                        items.remove(i);
                                                    }
                                                },
                                                cx,
                                            )
                                        });
                                    }
                                    s.deleting = None;
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                                s.deleting = None;
                                cx.notify();
                            }))
                            .child("确认删除"),
                    );
                } else {
                    strip = strip.child(
                        div()
                            .group(SharedString::from(format!("tpl-{i}")))
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(2.))
                            .rounded(px(p.radius_sm))
                            .bg(p.foreground.alpha(0.06))
                            .pl(px(10.))
                            .pr(px(4.))
                            .h(px(28.))
                            .child(
                                div()
                                    .id(("load-tpl", i))
                                    .max_w(px(116.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.muted_foreground)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.text_color(p.foreground))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |s, _, w, cx| {
                                            cx.stop_propagation();
                                            s.load_template(i, w, cx);
                                        }),
                                    )
                                    .child(name),
                            )
                            .child(
                                div()
                                    .id(("del-tpl", i))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(16.))
                                    .h(px(16.))
                                    .rounded(px(8.))
                                    .opacity(0.)
                                    .group_hover(SharedString::from(format!("tpl-{i}")), |s| {
                                        s.opacity(1.)
                                    })
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.error).text_color(gpui_kit::gpui::white()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |s, _, _, cx| {
                                            cx.stop_propagation();
                                            s.deleting = Some((i, revision));
                                            cx.notify();
                                        }),
                                    )
                                    .child(neo_icon("icons/x.svg", 10.0, p.muted_foreground)),
                            ),
                    );
                }
            }
        }

        let save_popover = div()
            .relative()
            .flex_shrink_0()
            .child(dp_tool_btn(
                "open-save-tpl",
                "存为模板",
                Some("icons/bookmark-plus.svg"),
                32.,
                10.,
                save_open,
                false,
                false,
                p,
                cx.listener(|s, _, _, cx| {
                    s.save_open = !s.save_open;
                    if s.save_open {
                        s.notice = None;
                    }
                    cx.notify();
                }),
            ))
            .when(save_open, |el| {
                el.child(deferred(
                    div()
                        .id("save-tpl-popover")
                        .absolute()
                        .bottom(px(38.))
                        .right_0()
                        .w(px(224.))
                        .p(px(10.))
                        .rounded(px(p.radius_sm))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.background_elevated)
                        .shadow_lg()
                        .occlude()
                        .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                            s.save_open = false;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .child(self.wrap_input_ctx(
                                    &self.template_name,
                                    dp_white_input(&self.template_name, false, false, p).w_full(),
                                    cx,
                                ))
                                .when(name_exists, |col| {
                                    col.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(p.warning)
                                            .child("同名模板将被覆盖"),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_end()
                                        .gap(px(6.))
                                        .child(dp_tool_btn(
                                            "save-tpl-cancel",
                                            "取消",
                                            None,
                                            26.,
                                            10.,
                                            false,
                                            false,
                                            false,
                                            p,
                                            cx.listener(|s, _, _, cx| {
                                                s.save_open = false;
                                                cx.notify();
                                            }),
                                        ))
                                        .child(dp_soft_action_btn(
                                            "save-tpl-confirm",
                                            if name_exists { "覆盖" } else { "保存" },
                                            None,
                                            26.,
                                            10.,
                                            tpl_input.is_empty(),
                                            p,
                                            cx.listener(|s, _, _, cx| {
                                                s.save_template(cx);
                                                if s.notice.as_ref().is_some_and(Result::is_ok) {
                                                    s.save_open = false;
                                                    cx.notify();
                                                }
                                            }),
                                        )),
                                ),
                        ),
                ))
            });

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .h(px(57.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(p.border)
            .bg(p.background_deep)
            .px(px(8.))
            .child(dp_soft_action_btn(
                "dp-run",
                if busy { "生成中…" } else { "生成" },
                Some(84.),
                36.,
                0.,
                busy,
                p,
                cx.listener(|s, _, w, cx| s.run(w, cx)),
            ))
            .child(dp_tool_btn(
                "dp-fill",
                "填入发送框",
                Some("icons/arrow-down-to-line.svg"),
                32.,
                10.,
                false,
                false,
                !can_use,
                p,
                cx.listener(|s, _, w, cx| s.fill(w, cx)),
            ))
            .child(save_popover)
            .child(strip)
    }

    pub(super) fn codec_result_section(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let cfg = self.cfg(cx);
        let op = cfg["operation"].as_str().unwrap_or("text_to_hex");
        let fmt = cfg["format"].as_str().unwrap_or("text");
        let enc = cfg["encoding"].as_str().unwrap_or("utf8");
        let enc_label = ENCODINGS
            .iter()
            .find(|(v, _)| *v == enc)
            .map(|(_, l)| *l)
            .unwrap_or("UTF-8");
        let default_out_fmt = match op {
            "base64_encode" => "Base64".to_string(),
            "hex_to_escaped" => "转义文本".to_string(),
            "text_to_hex" | "escaped_to_hex" => "Hex".to_string(),
            "base64_decode" if fmt == "hex" => "Hex".to_string(),
            _ => format!("文本（{enc_label}）"),
        };
        let slot = Slot::Codec;
        let snap = self.results.get(&slot);
        let stale = snap.is_some_and(|s| !slot.matches(cfg, &s.config));
        let codec_res = snap.and_then(|s| match &s.result {
            Ok(ResultData::Codec(c)) => Some(c),
            _ => None,
        });
        let out_empty = self.output.read(cx).value().is_empty();
        let action_hint = match op {
            "base64_encode" => "编码",
            "base64_decode" => "解码",
            _ => "转换",
        };
        let result_format = match codec_res {
            Some(r) => match r.format {
                "text" => {
                    let l = r
                        .encoding
                        .map(neoserial_core::dataproc::codec_tool::encoding_label)
                        .unwrap_or("UTF-8");
                    format!("文本（{l}）")
                }
                "hex" => "Hex".to_string(),
                "escaped" => "转义文本".to_string(),
                _ => "Base64".to_string(),
            },
            None => default_out_fmt,
        };

        let is_hex_output = result_format == "Hex";
        let compact_active = self.codec_compact_hex;

        div()
            .flex()
            .flex_1()
            .min_h(px(120.))
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.foreground)
                            .child(format!("结果 · {result_format}")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .when(is_hex_output, |el| {
                                el.child(
                                    div()
                                        .id("codec-hex-compact")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(22.))
                                        .px(px(8.))
                                        .rounded(px(p.radius_sm))
                                        .bg(if compact_active {
                                            p.primary.alpha(0.14)
                                        } else {
                                            p.foreground.alpha(0.06)
                                        })
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if compact_active {
                                            p.primary
                                        } else {
                                            p.muted_foreground
                                        })
                                        .cursor(CursorStyle::PointingHand)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|s, _, w, cx| {
                                                s.codec_compact_hex = !s.codec_compact_hex;
                                                if s.copied_key.as_deref() == Some("codec-copy") {
                                                    s.copied_key = None;
                                                }
                                                s.update_preview(w, cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child("无空格"),
                                )
                            })
                            .when_some(codec_res, |el, r| {
                                el.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(p.muted_foreground)
                                        .child(format!("{} 字节", r.byte_length)),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(70.))
                    .when(stale, |el| el.opacity(0.5))
                    .child(
                        self.wrap_area_ctx(
                            &self.output,
                            dp_white_area(&self.output, None, false, true, p)
                                .font_family("Consolas"),
                            cx,
                        )
                        .size_full(),
                    )
                    .when(out_empty, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(9.))
                                .left(px(11.))
                                .text_size(px(13.))
                                .text_color(p.muted_foreground.alpha(0.7))
                                .child(if codec_res.is_some() {
                                    "结果为空（0 字节）".to_string()
                                } else {
                                    format!("点击“{action_hint}”后显示结果")
                                }),
                        )
                    }),
            )
    }

    fn codec_bottom_bar(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let usable = match self.current_result(cx) {
            Some(ResultData::Codec(c)) => Some(c),
            _ => None,
        };
        let can_copy = usable.is_some();
        let can_fill = usable.is_some_and(|c| !c.value.is_empty());
        let is_copied = can_copy && self.copied_key.as_deref() == Some("codec-copy");
        let hex_note = usable.and_then(|r| {
            if (r.format == "text" || r.format == "escaped") && r.send_payload().hex {
                if r.format == "escaped" {
                    Some("复制保留转义写法；填入发送框时使用对应的原始 Hex 字节。".to_string())
                } else {
                    let lbl = r
                        .encoding
                        .map(neoserial_core::dataproc::codec_tool::encoding_label)
                        .unwrap_or("UTF-8");
                    Some(format!(
                        "填入发送框时使用原始 {lbl} Hex 字节，保留编码与控制字符。"
                    ))
                }
            } else {
                None
            }
        });
        let feedback = self.notice.as_ref().and_then(|r| r.as_ref().ok()).cloned();

        div()
            .flex()
            .flex_col()
            .justify_center()
            .min_h(px(57.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(p.border)
            .bg(p.background_deep)
            .px(px(16.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(dp_tool_btn(
                        "dp-copy",
                        if is_copied {
                            "已复制"
                        } else {
                            "复制结果"
                        },
                        Some(if is_copied {
                            "icons/check.svg"
                        } else {
                            "icons/copy.svg"
                        }),
                        28.,
                        10.,
                        is_copied,
                        false,
                        !can_copy,
                        p,
                        cx.listener(|s, _, _, cx| s.copy(false, "codec-copy", cx)),
                    ))
                    .child(dp_tool_btn(
                        "dp-fill",
                        "填入发送框",
                        Some("icons/arrow-down-to-line.svg"),
                        28.,
                        10.,
                        false,
                        false,
                        !can_fill,
                        p,
                        cx.listener(|s, _, w, cx| s.fill(w, cx)),
                    ))
                    .when_some(feedback, |el, msg| {
                        el.child(div().text_size(px(12.)).text_color(p.primary).child(msg))
                    }),
            )
            .when_some(hex_note, |el, note| {
                el.child(
                    div()
                        .mt(px(4.))
                        .text_size(px(11.))
                        .text_color(p.muted_foreground)
                        .child(note),
                )
            })
    }

    fn sms_results_section(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let cfg = self.cfg(cx);
        let slot = self.slot(cx);
        let is_parse = slot == Slot::Parse;
        let snap = self.results.get(&slot);
        let stale = snap.is_some_and(|s| !slot.matches(cfg, &s.config));
        let can_copy = snap.is_some()
            && !stale
            && self.active_error(cx).is_none()
            && match snap.and_then(|s| s.result.as_ref().ok()) {
                Some(ResultData::Parsed(b)) => !b.messages.is_empty(),
                Some(ResultData::Generated(_)) => true,
                _ => false,
            };

        let mut area = div().flex().flex_col().gap(px(10.)).min_w_0();

        if is_parse {
            let Some(Ok(ResultData::Parsed(batch))) = snap.map(|s| &s.result) else {
                return area.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted_foreground)
                        .child("点击“解析”后显示短信正文和协议详情。"),
                );
            };
            for err in &batch.errors {
                area = area.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.error)
                        .child(err.clone()),
                );
            }
            let mut list = div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .when(stale, |el| el.opacity(0.5));
            for (gi, g) in batch.groups.iter().enumerate() {
                let copy_val = g
                    .text
                    .clone()
                    .or_else(|| g.data_hex.clone())
                    .unwrap_or_default();
                let copy_key = format!("sms-g-{gi}");
                let is_copied = self.copied_key.as_deref() == Some(copy_key.as_str());
                list = list.child(
                    div()
                        .p(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.background_data)
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.foreground)
                                        .child(format!(
                                            "长短信 · {} · {}/{} 段",
                                            if g.complete { "已合并" } else { "未合并" },
                                            g.received,
                                            g.total
                                        )),
                                )
                                .child(dp_tool_btn(
                                    ("sms-g-cp", gi),
                                    if is_copied {
                                        "已复制"
                                    } else {
                                        "复制完整正文"
                                    },
                                    Some(if is_copied {
                                        "icons/check.svg"
                                    } else {
                                        "icons/copy.svg"
                                    }),
                                    24.,
                                    8.,
                                    is_copied,
                                    false,
                                    !can_copy || !g.complete,
                                    p,
                                    cx.listener(move |s, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_val.clone(),
                                        ));
                                        s.mark_copied(copy_key.clone(), cx);
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted_foreground)
                                .child(format!("{} · 参考号 {}", g.peer, g.reference)),
                        )
                        .child(if g.complete {
                            div()
                                .p(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.background_input)
                                .font_family("Consolas")
                                .text_size(px(12.))
                                .text_color(p.foreground)
                                .child(
                                    g.text
                                        .clone()
                                        .or_else(|| g.data_hex.clone())
                                        .unwrap_or_default(),
                                )
                        } else {
                            div()
                                .text_size(px(12.))
                                .text_color(p.warning)
                                .child(format!(
                                    "缺少第 {} 段；冲突段 {}",
                                    numbers(&g.missing),
                                    numbers(&g.conflicts)
                                ))
                        }),
                );
            }
            for (mi, m) in batch.messages.iter().enumerate() {
                let dkey = format!("m-{mi}");
                let det_open = self.sms_details_open.contains(&dkey);
                let body = m.text.as_ref().unwrap_or(&m.data_hex).clone();
                let copy_key = format!("sms-m-{mi}");
                let is_copied = self.copied_key.as_deref() == Some(copy_key.as_str());
                let seq_tag = m
                    .concat
                    .as_ref()
                    .map(|c| format!(" · {}/{} 段", c.sequence, c.total))
                    .unwrap_or_default();
                let kind_cn = if m.kind == "SMS-DELIVER" {
                    "接收短信"
                } else {
                    "发送短信"
                };
                list = list.child(
                    div()
                        .p(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.background_data)
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.foreground)
                                        .child(format!("第 {} 条 · {kind_cn}{seq_tag}", mi + 1)),
                                )
                                .child(dp_tool_btn(
                                    ("sms-m-cp", mi),
                                    if is_copied {
                                        "已复制"
                                    } else if m.text.is_none() {
                                        "复制Hex"
                                    } else {
                                        "复制正文"
                                    },
                                    Some(if is_copied {
                                        "icons/check.svg"
                                    } else {
                                        "icons/copy.svg"
                                    }),
                                    24.,
                                    8.,
                                    is_copied,
                                    false,
                                    !can_copy,
                                    p,
                                    cx.listener(move |s, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            body.clone(),
                                        ));
                                        s.mark_copied(copy_key.clone(), cx);
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted_foreground)
                                .child(format!("{} · {}", m.peer, m.encoding.label())),
                        )
                        .child(
                            div()
                                .p(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.background_input)
                                .font_family("Consolas")
                                .text_size(px(12.))
                                .text_color(p.foreground)
                                .child(m.text.as_ref().unwrap_or(&m.data_hex).clone()),
                        )
                        .child(
                            div()
                                .id(("sms-m-det", mi))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.))
                                .self_start()
                                .text_size(px(12.))
                                .text_color(p.muted_foreground)
                                .cursor(CursorStyle::PointingHand)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |s, _, _, cx| {
                                        if !s.sms_details_open.remove(&dkey) {
                                            s.sms_details_open.insert(dkey.clone());
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(neo_icon(
                                    if det_open {
                                        "icons/chevron-down.svg"
                                    } else {
                                        "icons/chevron-right.svg"
                                    },
                                    12.0,
                                    p.muted_foreground,
                                ))
                                .child("协议详情"),
                        )
                        .when(det_open, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .text_size(px(12.))
                                    .text_color(p.muted_foreground)
                                    .child(format!(
                                        "类型: {}  ·  短信中心: {}",
                                        m.kind,
                                        if m.smsc.is_empty() {
                                            "未指定"
                                        } else {
                                            &m.smsc
                                        }
                                    ))
                                    .child(format!(
                                        "首字节 / PID / DCS: 0x{:02X} / 0x{:02X} / 0x{:02X}",
                                        m.first_octet, m.pid, m.dcs
                                    ))
                                    .child(format!(
                                        "UDL: {}  ·  TPDU 长度: {} 字节",
                                        m.udl, m.tpdu_length
                                    ))
                                    .child(
                                        div()
                                            .mt(px(4.))
                                            .p(px(6.))
                                            .rounded(px(4.))
                                            .border_1()
                                            .border_color(p.border)
                                            .bg(p.background_input)
                                            .font_family("Consolas")
                                            .text_size(px(11.5))
                                            .text_color(p.foreground)
                                            .child(m.pdu.clone()),
                                    ),
                            )
                        }),
                );
            }
            return area.child(list);
        }

        // Generate mode
        if let Some(err) = self.active_error(cx) {
            area = area.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.error)
                    .child(err.message.clone()),
            );
        }
        let Some(Ok(ResultData::Generated(g))) = snap.map(|s| &s.result) else {
            return if self.active_error(cx).is_some() {
                area
            } else {
                area.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted_foreground)
                        .child("填写号码和正文，点击“生成”。"),
                )
            };
        };

        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(stale, |el| el.opacity(0.5))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted_foreground)
                    .child(format!(
                        "{} · 共 {} 段 · SMS-SUBMIT",
                        g.encoding.label(),
                        g.parts.len()
                    )),
            );
        for (pi, part) in g.parts.iter().enumerate() {
            let pdu = part.pdu.clone();
            let copy_key = format!("sms-p-{pi}");
            let is_copied = self.copied_key.as_deref() == Some(copy_key.as_str());
            let dkey = format!("p-{pi}");
            let text_open = self.sms_details_open.contains(&dkey);
            list = list.child(
                div()
                    .p(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.background_data)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.foreground)
                                    .child(format!("第 {}/{} 段", part.sequence, part.total)),
                            )
                            .child(dp_tool_btn(
                                ("sms-p-cp", pi),
                                if is_copied { "已复制" } else { "复制 PDU" },
                                Some(if is_copied {
                                    "icons/check.svg"
                                } else {
                                    "icons/copy.svg"
                                }),
                                24.,
                                8.,
                                is_copied,
                                false,
                                !can_copy,
                                p,
                                cx.listener(move |s, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(pdu.clone()));
                                    s.mark_copied(copy_key.clone(), cx);
                                }),
                            )),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(12.))
                            .text_color(p.foreground)
                            .child(format!("AT+CMGS={}", part.tpdu_length)),
                    )
                    .child(
                        div()
                            .p(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(p.border)
                            .bg(p.background_input)
                            .font_family("Consolas")
                            .text_size(px(12.))
                            .text_color(p.foreground)
                            .child(part.pdu.clone()),
                    )
                    .child(
                        div()
                            .id(("sms-p-txt", pi))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.))
                            .self_start()
                            .text_size(px(12.))
                            .text_color(p.muted_foreground)
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, _, _, cx| {
                                    if !s.sms_details_open.remove(&dkey) {
                                        s.sms_details_open.insert(dkey.clone());
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(neo_icon(
                                if text_open {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                },
                                12.0,
                                p.muted_foreground,
                            ))
                            .child("本段正文"),
                    )
                    .when(text_open, |el| {
                        el.child(
                            div()
                                .p(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.background_input)
                                .font_family("Consolas")
                                .text_size(px(12.))
                                .text_color(p.foreground)
                                .child(part.text.clone()),
                        )
                    }),
            );
        }
        list = list.child(
            div()
                .text_size(px(11.))
                .text_color(p.muted_foreground)
                .child("CMGS 长度不含短信中心地址部分。PDU 在模组输入提示符后以文本字符输入。"),
        );
        area.child(list)
    }

    fn sms_bottom_bar(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let slot = self.slot(cx);
        let is_parse = slot == Slot::Parse;
        let can_copy = match self.current_result(cx) {
            Some(ResultData::Parsed(b)) => !b.messages.is_empty(),
            Some(ResultData::Generated(_)) => true,
            _ => false,
        };
        let copy_key: &'static str = if is_parse { "sms-report" } else { "sms-all" };
        let is_copied = can_copy && self.copied_key.as_deref() == Some(copy_key);
        let feedback = self.notice.as_ref().and_then(|r| r.as_ref().ok()).cloned();

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .h(px(57.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(p.border)
            .bg(p.background_deep)
            .px(px(16.))
            .child(dp_tool_btn(
                "dp-all",
                if is_copied {
                    "已复制"
                } else if is_parse {
                    "复制解析结果"
                } else {
                    "复制全部 PDU"
                },
                Some(if is_copied {
                    "icons/check.svg"
                } else {
                    "icons/copy.svg"
                }),
                28.,
                10.,
                is_copied,
                false,
                !can_copy,
                p,
                cx.listener(move |s, _, _, cx| s.copy(true, copy_key, cx)),
            ))
            .when_some(feedback, |el, msg| {
                el.child(div().text_size(px(12.)).text_color(p.primary).child(msg))
            })
    }
}

impl Render for DataPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let ui = &hub.settings.ui;
        let visible_tools: Vec<Tool> = Tool::ALL.into_iter().filter(|t| t.visible(ui)).collect();
        let visible = self.current.visible(ui);
        let p = NeoThemeState::global(cx).palette.clone();
        let menu_snap = self.context_menu.clone();

        let chips = visible_tools.iter().copied().map(|kind| {
            tab_chip(
                kind.key(),
                tool_chip_label(kind),
                &p,
                !self.manage && self.current == kind,
                cx.listener(move |s, _, w, cx| {
                    s.manage = false;
                    s.activate(kind, w, cx);
                }),
            )
        });

        let mut shell = div()
            .id("data-processing")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .text_color(p.foreground)
            .capture_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key == "escape"
                    && (s.expanded || s.deleting.is_some() || s.save_open)
                {
                    s.expanded = false;
                    s.deleting = None;
                    s.save_open = false;
                    s.update_preview(w, cx);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            // 41px 子工具栏（与快捷指令 Page 栏完全一致，无多余「管理」按钮）
            .child(
                div()
                    .h(px(41.))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(p.border)
                    .bg(p.background_elevated)
                    .child(
                        div()
                            .h(px(36.))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .children(chips),
                    ),
            );

        if self.manage {
            return shell.child(
                div()
                    .id("data-manage-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(12.))
                    .child(self.preferences(cx)),
            );
        }

        if visible_tools.is_empty() || !visible {
            return shell.child(
                div()
                    .p(px(16.))
                    .text_size(px(13.))
                    .text_color(p.muted_foreground)
                    .child("尚未启用数据处理工具。")
                    .child(
                        div()
                            .id("open-data-settings")
                            .mt(px(8.))
                            .text_color(p.primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.underline())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                crate::views::settings::open(
                                    crate::views::settings::Target::Data,
                                    cx,
                                );
                            })
                            .child("打开扩展设置"),
                    ),
            );
        }

        let body = match self.current {
            Tool::Frame => div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .child(self.frame_section_bar(&p, cx))
                .when(!self.expanded, |el| {
                    el.child(
                        div()
                            .id("frame-form-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(self.frame_form(&p, cx)),
                    )
                })
                .child(self.frame_preview_band(&p, cx))
                .child(self.frame_bottom_bar(&p, cx)),
            Tool::Codec => div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("codec-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .px(px(16.))
                        .py(px(12.))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_h(px(330.))
                                .flex_col()
                                .child(self.codec_form(&p, cx)),
                        ),
                )
                .child(self.codec_bottom_bar(&p, cx)),
            Tool::Sms => div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("sms-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .px(px(16.))
                        .py(px(12.))
                        .gap(px(12.))
                        .child(self.sms_form(&p, cx))
                        .child(self.sms_results_section(&p, cx)),
                )
                .child(self.sms_bottom_bar(&p, cx)),
        };

        shell = shell.child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(crate::components::motion::with_page_enter(
                    body,
                    ("dp-tool-enter", self.tool_epoch),
                    self.tool_dir,
                    0.0,
                )),
        );

        if let Some(err) = hub.scripts.error.clone() {
            shell = shell.child(
                div()
                    .px(px(12.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .text_color(p.error)
                    .child(err),
            );
        }
        if let Some((state, target)) = menu_snap {
            let entity_sel = cx.entity().clone();
            let entity_dis = cx.entity().clone();
            shell = shell.child(render_context_menu(
                &state,
                window,
                cx,
                move |id, w, cx| {
                    entity_sel.update(cx, |s, cx| {
                        s.context_menu = None;
                        cx.notify();
                    });
                    exec_edit_menu_action(&target, &id, w, cx);
                },
                move |_, cx| {
                    entity_dis.update(cx, |s, cx| {
                        s.context_menu = None;
                        cx.notify();
                    });
                },
            ));
        }
        shell
    }
}
