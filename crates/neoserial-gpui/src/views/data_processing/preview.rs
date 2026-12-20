use super::*;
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

impl Snapshot {
    fn count(&self) -> usize {
        match &self.result {
            Ok(ResultData::Parsed(b)) => b.groups.len() + b.messages.len(),
            Ok(ResultData::Generated(g)) => g.parts.len(),
            _ => 1,
        }
    }

    fn display(&self, text: bool, expanded: bool) -> String {
        match &self.result {
            Err(_) => String::new(),
            Ok(ResultData::Frame(frame)) if text => {
                frame.data_text(if expanded { usize::MAX } else { 128 }).0
            }
            Ok(ResultData::Frame(frame)) => {
                if expanded || frame.total_len <= 64 {
                    frame.hex.clone()
                } else {
                    frame.hex[..64 * 3 - 1].to_owned()
                }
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
            .map(|s| s.display(self.data_text, self.expanded))
            .unwrap_or_default();
        self.output
            .update(cx, |out, cx| out.set_value(text, window, cx));
    }

    fn copy(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(result) = self.current_result(cx) else {
            return;
        };
        let i = self.results[&self.slot(cx)].index;
        let text = match result {
            ResultData::Frame(f) if self.data_text => f.data_text(usize::MAX).0,
            ResultData::Frame(f) => f.hex.clone(),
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
                        return;
                    }
                    g.text
                        .clone()
                        .or_else(|| g.data_hex.clone())
                        .unwrap_or_default()
                } else if let Some(m) = b.messages.get(i - b.groups.len()) {
                    m.text.as_ref().unwrap_or(&m.data_hex).clone()
                } else {
                    return;
                }
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.notice = Some(Ok("已复制".into()));
        cx.notify();
    }

    fn preview(&self, h: f32, cx: &Context<Self>) -> Div {
        let p = NeoThemeState::global(cx).palette.clone();
        let slot = self.slot(cx);
        let active_err = self.active_error(cx).cloned();
        let Some(snapshot) = self.results.get(&slot) else {
            return div().when_some(active_err, |el, err| {
                el.p_2()
                    .rounded(px(p.radius_sm))
                    .border_1()
                    .border_color(p.error.alpha(0.5))
                    .bg(p.danger_overlay)
                    .text_size(px(12.))
                    .text_color(p.error)
                    .child(err.message)
            });
        };
        let stale = !slot.matches(self.cfg(cx), &snapshot.config);
        let Ok(result) = &snapshot.result else {
            return div().when(!stale, |el| {
                el.text_color(p.error)
                    .child(snapshot.result.as_ref().unwrap_err().clone())
            });
        };
        let dimmed = active_err.is_some() || stale;
        let n = snapshot.count();
        let i = snapshot.index;
        let mut bar = div().flex().items_center().flex_wrap().gap_1();
        let mut view = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .min_w_0()
            .text_size(px(12.));
        if let Some(err) = active_err.as_ref() {
            view = view.child(
                div()
                    .p_2()
                    .rounded(px(p.radius_sm))
                    .border_1()
                    .border_color(p.error.alpha(0.55))
                    .bg(p.danger_overlay)
                    .text_color(p.error)
                    .child(err.message.clone()),
            );
        }
        let mut show_expand = false;
        let mut custom_cards: Option<gpui_kit::gpui::AnyElement> = None;

        match result {
            ResultData::Frame(f) => {
                let mut legend = div().flex().items_center().gap_2().flex_wrap();
                let mut colored_hex = div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .p_1p5()
                    .rounded(px(p.radius_sm))
                    .bg(p.background_data)
                    .border_1()
                    .border_color(p.border_subtle)
                    .font_family("Consolas")
                    .text_size(px(11.5));
                let mut data_len = 0;
                for segment in &f.breakdown {
                    let (title, color) = match segment.kind {
                        SegmentKind::Header => ("帧头", p.primary),
                        SegmentKind::Length => ("长度", p.warning),
                        SegmentKind::Data => {
                            data_len = segment.len;
                            ("数据", p.foreground)
                        }
                        SegmentKind::Checksum => ("校验", p.rx),
                    };
                    legend = legend.child(
                        div()
                            .text_color(color)
                            .child(format!("{title} {} B", segment.len)),
                    );
                    if !self.data_text && segment.len > 0 {
                        let start = (segment.offset * 3).min(f.hex.len());
                        let end = (segment.offset + segment.len)
                            .saturating_mul(3)
                            .saturating_sub(1)
                            .min(f.hex.len());
                        if start < end {
                            let seg_hex = &f.hex[start..end];
                            let snippet = if !self.expanded && seg_hex.len() > 96 {
                                format!("{}…", &seg_hex[..96])
                            } else {
                                seg_hex.to_string()
                            };
                            colored_hex = colored_hex.child(div().text_color(color).child(snippet));
                        }
                    }
                }
                view = view.child(legend);
                if !self.data_text {
                    view = view.child(colored_hex);
                }
                let (len, limit) = if self.data_text {
                    (data_len, 128)
                } else {
                    (f.total_len, 64)
                };
                show_expand = len > limit;
                let caption = if !self.expanded && len > limit {
                    format!("仅预览 {limit} / {len} B …")
                } else {
                    format!("整帧 {} B", f.total_len)
                };
                bar = bar.child(div().flex_1().child(caption)).children(
                    [(false, "整帧 HEX"), (true, "数据文本")]
                        .into_iter()
                        .map(|(mode, label)| {
                            Button::new(label)
                                .xsmall()
                                .when(self.data_text == mode, |b| b.primary())
                                .label(label)
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.data_text = mode;
                                    s.notice = None;
                                    s.update_preview(w, cx);
                                    cx.notify();
                                }))
                        }),
                );
            }
            ResultData::Codec(c) => {
                show_expand = c.value.len() > 240;
                let format = match c.format {
                    "text" => c
                        .encoding
                        .map(neoserial_core::dataproc::codec_tool::encoding_label)
                        .unwrap_or("文本"),
                    "base64" => "Base64",
                    "escaped" => "转义文本",
                    _ => "HEX",
                };
                let fill_hex_note = c.send_payload().hex && c.format != "hex";
                bar = bar.child(
                    div()
                        .flex_1()
                        .child(format!("{format} · {} 字节", c.byte_length)),
                );
                if fill_hex_note {
                    view = view.child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.muted_foreground)
                            .child("含非 ASCII/二进制字节，点击“填入发送框”将自动切换为 HEX 发送。"),
                    );
                }
            }
            ResultData::Parsed(batch) => {
                bar = bar.child(div().flex_1().child(format!(
                    "{} 条短信 · {} 组长短信",
                    batch.messages.len(),
                    batch.groups.len()
                )));
                if !batch.errors.is_empty() {
                    view = view.child(
                        div()
                            .id("sms-errors")
                            .max_h(px(110.))
                            .overflow_y_scroll()
                            .p_1p5()
                            .rounded(px(p.radius_sm))
                            .border_1()
                            .border_color(p.error.alpha(0.5))
                            .bg(p.danger_overlay)
                            .text_color(p.error)
                            .children(batch.errors.iter().map(|e| div().child(e.clone()))),
                    );
                }
                if n > 0 {
                    let mut cards = div()
                        .id("sms-parsed-cards")
                        .max_h(px(if self.expanded { h + 140. } else { 240. }))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_2();
                    for (gi, g) in batch.groups.iter().enumerate() {
                        let key = format!("g-{gi}");
                        let detail_open = self.sms_details_open.contains(&key);
                        let copy_text = g
                            .text
                            .clone()
                            .or_else(|| g.data_hex.clone())
                            .unwrap_or_default();
                        let status_tag = if g.complete {
                            format!("长短信已重组 ({} 段)", g.total)
                        } else {
                            format!("长短信不完整 · 缺段 {:?}", g.missing)
                        };
                        cards = cards.child(
                            div()
                                .p_2()
                                .rounded(px(p.radius_sm))
                                .border_1()
                                .border_color(if g.complete { p.border } else { p.warning })
                                .bg(p.background_data)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_color(if g.complete { p.rx } else { p.warning })
                                                .child(format!("{} · {status_tag}", g.peer)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(
                                                    Button::new(("sms-g-det", gi))
                                                        .xsmall()
                                                        .label(if detail_open {
                                                            "收起详情"
                                                        } else {
                                                            "协议详情"
                                                        })
                                                        .on_click(cx.listener({
                                                            let k = key.clone();
                                                            move |s, _, _, cx| {
                                                                if !s.sms_details_open.remove(&k) {
                                                                    s.sms_details_open
                                                                        .insert(k.clone());
                                                                }
                                                                cx.notify();
                                                            }
                                                        })),
                                                )
                                                .when(g.complete && !copy_text.is_empty(), |r| {
                                                    r.child(
                                                        Button::new(("sms-g-copy", gi))
                                                            .xsmall()
                                                            .label("复制")
                                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        copy_text.clone(),
                                                                    ),
                                                                );
                                                                s.notice = Some(Ok("已复制".into()));
                                                                cx.notify();
                                                            })),
                                                    )
                                                }),
                                        ),
                                )
                                .when_some(g.text.clone().or_else(|| g.data_hex.clone()), |el, t| {
                                    el.child(div().text_color(p.foreground).child(t))
                                })
                                .when(detail_open, |el| {
                                    el.child(
                                        div()
                                            .pt_1()
                                            .border_t_1()
                                            .border_color(p.border_subtle)
                                            .text_size(px(11.))
                                            .text_color(p.muted_foreground)
                                            .child(format!(
                                                "参考号 {} · 编码 {} · 冲突 {:?}",
                                                g.reference,
                                                g.encoding.label(),
                                                g.conflicts
                                            )),
                                    )
                                }),
                        );
                    }
                    for (mi, m) in batch.messages.iter().enumerate() {
                        let key = format!("m-{mi}");
                        let detail_open = self.sms_details_open.contains(&key);
                        let body = m.text.as_ref().unwrap_or(&m.data_hex).clone();
                        cards = cards.child(
                            div()
                                .p_2()
                                .rounded(px(p.radius_sm))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.background_data)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_color(p.primary)
                                                .child(format!(
                                                    "第 {} 条 · {} · {}",
                                                    mi + 1,
                                                    m.peer,
                                                    m.timestamp.as_deref().unwrap_or("无时间")
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(
                                                    Button::new(("sms-m-det", mi))
                                                        .xsmall()
                                                        .label(if detail_open {
                                                            "收起详情"
                                                        } else {
                                                            "协议详情"
                                                        })
                                                        .on_click(cx.listener({
                                                            let k = key.clone();
                                                            move |s, _, _, cx| {
                                                                if !s.sms_details_open.remove(&k) {
                                                                    s.sms_details_open
                                                                        .insert(k.clone());
                                                                }
                                                                cx.notify();
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    Button::new(("sms-m-copy", mi))
                                                        .xsmall()
                                                        .label("复制")
                                                        .on_click(cx.listener({
                                                            let copy_b = body.clone();
                                                            move |s, _, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        copy_b.clone(),
                                                                    ),
                                                                );
                                                                s.notice = Some(Ok("已复制".into()));
                                                                cx.notify();
                                                            }
                                                        })),
                                                ),
                                        ),
                                )
                                .child(div().text_color(p.foreground).child(body))
                                .when(detail_open, |el| {
                                    el.child(
                                        div()
                                            .pt_1()
                                            .border_t_1()
                                            .border_color(p.border_subtle)
                                            .text_size(px(11.))
                                            .text_color(p.muted_foreground)
                                            .child(format!(
                                                "SMSC {} · 编码 {} · TPDU {} B",
                                                if m.smsc.is_empty() {
                                                    "使用模组设置"
                                                } else {
                                                    &m.smsc
                                                },
                                                m.encoding.label(),
                                                m.tpdu_length
                                            )),
                                    )
                                }),
                        );
                    }
                    custom_cards = Some(cards.into_any_element());
                    show_expand = true;
                }
            }
            ResultData::Generated(g) => {
                bar = bar.child(div().flex_1().child(format!(
                    "{} · 共 {} 段",
                    g.encoding.label(),
                    n
                )));
                let mut cards = div()
                    .id("sms-gen-cards")
                    .max_h(px(if self.expanded { h + 140. } else { 240. }))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_2();
                for (pi, part) in g.parts.iter().enumerate() {
                    let pdu = part.pdu.clone();
                    let pdu_fill = part.pdu.clone();
                    cards = cards.child(
                        div()
                            .p_2()
                            .rounded(px(p.radius_sm))
                            .border_1()
                            .border_color(if pi == i { p.primary } else { p.border })
                            .bg(p.background_data)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_color(p.primary)
                                            .child(format!(
                                                "第 {}/{} 段 · AT+CMGS={}",
                                                pi + 1,
                                                g.parts.len(),
                                                part.tpdu_length
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .child(
                                                Button::new(("sms-p-copy", pi))
                                                    .xsmall()
                                                    .label("复制 PDU")
                                                    .on_click(cx.listener(move |s, _, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(pdu.clone()),
                                                        );
                                                        s.notice = Some(Ok("已复制".into()));
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new(("sms-p-fill", pi))
                                                    .xsmall()
                                                    .label("填入")
                                                    .on_click(cx.listener(move |s, _, w, cx| {
                                                        s.bottom.update(cx, |bp, cx| {
                                                            bp.fill_payload(
                                                                pdu_fill.clone(),
                                                                false,
                                                                w,
                                                                cx,
                                                            )
                                                        });
                                                        s.notice =
                                                            Some(Ok("已按文本填入".into()));
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(11.5))
                                    .text_color(p.foreground)
                                    .child(part.pdu.clone()),
                            ),
                    );
                }
                custom_cards = Some(cards.into_any_element());
                show_expand = n > 1;
            }
        }
        if show_expand {
            bar = bar.child(
                Button::new("expand-preview")
                    .xsmall()
                    .label(if self.expanded { "收起" } else { "展开" })
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.expanded = !s.expanded;
                        s.update_preview(w, cx);
                        cx.notify();
                    })),
            );
        }
        let body = if let Some(cards) = custom_cards {
            div().child(cards)
        } else if matches!(result, ResultData::Parsed(b) if b.messages.is_empty() && b.groups.is_empty())
        {
            div()
        } else {
            div().child(Textarea::new(&self.output).small().readonly(true).h(px(h)))
        };
        view.when(stale && active_err.is_none(), |el| {
            el.child(
                div()
                    .text_color(p.warning)
                    .child("参数已修改，请重新生成后再复制或填入（以下为上次结果）。"),
            )
        })
        .child(bar)
        .child(div().when(dimmed, |el| el.opacity(0.55)).child(body))
    }

    fn actions(&self, cx: &Context<Self>) -> Div {
        let slot = self.slot(cx);
        let busy = self.work.is_some();
        let usable = self.current_result(cx);
        let index = self.results.get(&slot).map_or(0, |s| s.index);
        let codec_action = match self.cfg(cx)["operation"].as_str().unwrap_or("") {
            "text_to_hex" | "base64_encode" | "escaped_to_hex" => "编码",
            "hex_to_text" | "base64_decode" | "hex_to_escaped" => "解码",
            _ => "转换",
        };
        let (action, copy) = match slot {
            Slot::Frame => ("生成帧", "复制完整预览"),
            Slot::Codec => (codec_action, "复制结果"),
            Slot::Parse => ("解析", "复制正文 / HEX"),
            Slot::Generate => ("生成 PDU", "复制本段 PDU"),
        };
        let can_copy = match usable {
            Some(ResultData::Parsed(b)) => {
                !b.messages.is_empty() && b.groups.get(index).is_none_or(|g| g.complete)
            }
            Some(_) => true,
            None => false,
        };
        let can_fill = match usable {
            Some(ResultData::Codec(c)) => !c.value.is_empty(),
            Some(ResultData::Frame(_) | ResultData::Generated(_)) => true,
            _ => false,
        };
        let all = match usable {
            Some(ResultData::Parsed(b)) => !b.messages.is_empty(),
            Some(ResultData::Generated(_)) => true,
            _ => false,
        };
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .child(
                Button::new("dp-run")
                    .small()
                    .primary()
                    .disabled(busy)
                    .label(if busy { "处理中…" } else { action })
                    .on_click(cx.listener(|s, _, w, cx| s.run(w, cx))),
            )
            .child(
                Button::new("dp-copy")
                    .small()
                    .disabled(!can_copy)
                    .label(copy)
                    .on_click(cx.listener(|s, _, _, cx| s.copy(false, cx))),
            )
            .when(matches!(slot, Slot::Generate | Slot::Parse), |el| {
                el.child(
                    Button::new("dp-all")
                        .small()
                        .disabled(!all)
                        .label(if slot == Slot::Parse {
                            "复制解析结果"
                        } else {
                            "复制全部 PDU"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.copy(true, cx))),
                )
            })
            .when(slot != Slot::Parse, |el| {
                el.child(
                    Button::new("dp-fill")
                        .small()
                        .disabled(!can_fill)
                        .label(if slot == Slot::Generate {
                            "填入本段"
                        } else {
                            "填入发送框"
                        })
                        .on_click(cx.listener(|s, _, w, cx| s.fill(w, cx))),
                )
            })
    }
}

impl Render for DataPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let ui = &hub.settings.ui;
        let visible = self.current.visible(ui);
        let p = NeoThemeState::global(cx).palette.clone();
        let h = if self.expanded {
            (f32::from(window.viewport_size().height) - 265.).max(130.)
        } else {
            128.
        };
        let buttons = Tool::ALL.into_iter().filter(|t| t.visible(ui)).map(|kind| {
            crate::components::neo_ui::tab_chip(
                kind.key(),
                kind.title(),
                &p,
                !self.manage && self.current == kind,
                cx.listener(move |s, _, w, cx| {
                    s.manage = false;
                    s.activate(kind, w, cx);
                }),
            )
        });
        let mut content = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .w_full()
            .flex_shrink_0();
        if self.manage {
            content = content.child(self.preferences(cx));
        } else if !visible {
            content = content.child("工具已全部隐藏，请在“管理”中启用。");
        } else {
            if !self.expanded {
                content = content.child(match self.current {
                    Tool::Frame => self.frame_form(cx),
                    Tool::Codec => self.codec_form(cx),
                    Tool::Sms => self.sms_form(cx),
                });
            }
            content = content.child(self.preview(h, cx));
        }
        div()
            .id("data-processing")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .text_size(px(12.))
            .text_color(p.foreground)
            .capture_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key == "escape" && (s.expanded || s.deleting.is_some()) {
                    s.expanded = false;
                    s.deleting = None;
                    s.update_preview(w, cx);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(
                // 41px 工具页签栏（1:1 对齐 DataProcessingPanel.svelte & QuickCommands）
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
                            .items_center()
                            .gap_1()
                            .px_2()
                            .children(buttons)
                            .child(div().flex_1())
                            .child(
                                Button::new("tool-options")
                                    .xsmall()
                                    .when(self.manage, |b| b.primary())
                                    .label(if self.manage { "返回" } else { "管理" })
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.manage = !s.manage;
                                        s.notice = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .id((
                        "data-content",
                        if self.manage {
                            4
                        } else {
                            self.current as usize
                        },
                    ))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
            .when_some(hub.scripts.error.clone(), |el, e| {
                el.child(div().px_3().text_color(p.error).child(e))
            })
            .when_some(self.notice.clone(), |el, r| {
                el.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(if r.is_ok() { p.rx } else { p.error })
                        .child(r.unwrap_or_else(|e| e)),
                )
            })
            .when(visible && !self.manage, |el| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(p.border)
                        .child(self.actions(cx)),
                )
            })
    }
}
