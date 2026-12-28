use super::*;
use crate::components::{neo_checkbox, neo_icon};
use crate::theme::NeoPalette;
use gpui_kit::gpui::{CursorStyle, FontWeight, MouseButton, MouseDownEvent};
use neoserial_core::dataproc::codec_tool::CodecConfig;

pub(crate) const SOURCES: &[(&str, &str)] = &[
    ("content", "手动输入"),
    ("random_text", "随机字符"),
    ("random_bytes", "随机字节"),
    ("zeros", "全 00"),
    ("ff", "全 FF"),
    ("increment", "递增"),
    ("custom_loop", "自定义循环"),
];
pub(crate) const CHECKSUM: &[(&str, &str)] = &[
    ("none", "无"),
    ("crc16_modbus", "CRC16 Modbus"),
    ("crc16_ccitt_false", "CRC16 CCITT-FALSE"),
    ("crc16_xmodem", "CRC16 XModem"),
    ("crc16_arc", "CRC16 ARC"),
    ("crc32", "CRC32"),
    ("sum8", "SUM8"),
    ("xor8", "XOR8"),
];
pub(crate) const OPS: &[(&str, &str)] = &[
    ("text_to_hex", "文本 → Hex"),
    ("hex_to_text", "Hex → 文本"),
    ("base64_encode", "Base64 编码"),
    ("base64_decode", "Base64 解码"),
    ("escaped_to_hex", "转义文本 → Hex"),
    ("hex_to_escaped", "Hex → 转义文本"),
];
pub(crate) const ENCODINGS: &[(&str, &str)] = &[
    ("utf8", "UTF-8"),
    ("gbk", "GBK"),
    ("utf16le", "UTF-16 LE"),
    ("utf16be", "UTF-16 BE"),
];
pub(crate) const SMS_ENCODINGS: &[(&str, &str)] = &[
    ("auto", "自动"),
    ("gsm7", "GSM 7-bit"),
    ("ucs2", "UCS-2（中文）"),
];
const FORMAT: &[(&str, &str)] = &[("hex", "Hex"), ("text", "文本")];
const LEN_SIZE: &[(&str, &str)] = &[("none", "不含"), ("one", "1 字节"), ("two", "2 字节")];
const ENDIAN: &[(&str, &str)] = &[("le", "小端 (LE)"), ("be", "大端 (BE)")];
const COVERAGE: &[(&str, &str)] = &[
    ("data", "仅数据域"),
    ("data_plus_checksum", "数据域+校验"),
    ("whole_frame", "整帧"),
];
const SMS_VALIDITY: &[(Option<u8>, &str)] = &[
    (None, "不指定"),
    (Some(11), "1 小时"),
    (Some(71), "6 小时"),
    (Some(143), "12 小时"),
    (Some(167), "1 天"),
    (Some(168), "2 天"),
    (Some(170), "4 天"),
    (Some(173), "7 天"),
    (Some(196), "30 天"),
];

pub(super) fn hidden<'a>(
    path: &str,
    ui: &'a neoserial_core::config::settings::UiSettings,
) -> &'a [String] {
    match path {
        "/data/source" => &ui.hidden_data_fill_patterns,
        "/checksum/algo" => &ui.hidden_checksum_algorithms,
        "/operation" => &ui.hidden_codec_operations,
        "/tools" => &ui.hidden_data_tools,
        _ => &[],
    }
}

fn filtered_options(
    items: &[(&str, &str)],
    hidden_list: &[String],
    current: &str,
) -> Vec<NeoSelectOption> {
    let mut out = Vec::new();
    for &(val, label) in items {
        if ui_model::available(hidden_list, val) {
            out.push(NeoSelectOption::simple(val, label));
        } else if val == current {
            out.push(NeoSelectOption::simple(val, format!("{label}（已隐藏）")));
        }
    }
    if out.is_empty() {
        out.push(NeoSelectOption::simple(current, current));
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dp_tool_btn(
    id: impl Into<gpui_kit::gpui::ElementId>,
    label: impl Into<SharedString>,
    icon_path: Option<&'static str>,
    h_px: f32,
    px_pad: f32,
    active: bool,
    danger_hover: bool,
    disabled: bool,
    p: &NeoPalette,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let bg = if active {
        p.primary.alpha(0.14)
    } else {
        p.foreground.alpha(0.06)
    };
    let fg = if active {
        p.primary
    } else {
        p.foreground_secondary
    };
    let hover_bg = if active {
        p.primary.alpha(0.18)
    } else if danger_hover {
        p.danger_overlay
    } else {
        p.foreground.alpha(0.10)
    };
    let hover_fg = if active {
        p.primary
    } else if danger_hover {
        p.error
    } else {
        p.foreground
    };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(h_px))
        .px(px(px_pad))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .bg(bg)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .active(|s| s.opacity(0.82))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_click(ev, w, cx);
                })
        })
        .when_some(icon_path, |el, path| el.child(neo_icon(path, 12.5, fg)))
        .child(label.into())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dp_soft_action_btn(
    id: impl Into<gpui_kit::gpui::ElementId>,
    label: impl Into<SharedString>,
    w_px: Option<f32>,
    h_px: f32,
    px_pad: f32,
    disabled: bool,
    p: &NeoPalette,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = p.primary.alpha(0.15);
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(h_px))
        .px(px(px_pad))
        .when_some(w_px, |el, w| el.w(px(w)))
        .flex_shrink_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.primary)
        .bg(p.primary.alpha(0.08))
        .text_size(px(if h_px >= 34. { 13.0 } else { 12.0 }))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.primary)
        .when(disabled, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .active(|s| s.opacity(0.82))
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    cx.stop_propagation();
                    on_click(ev, w, cx);
                })
        })
        .child(label.into())
}

pub(super) fn dp_white_input(
    state: &Entity<InputState>,
    has_err: bool,
    disabled: bool,
    p: &NeoPalette,
) -> Input {
    // Medium = 32px 高，对齐 Tauri `.data-input`（`.small()` 只有 24px）。
    Input::new(state)
        .bg(p.background_input)
        .border_color(if has_err { p.error } else { p.border_strong })
        .disabled(disabled)
}

pub(super) fn dp_white_area(
    state: &Entity<TextareaState>,
    h_px: Option<f32>,
    has_err: bool,
    readonly: bool,
    p: &NeoPalette,
) -> Textarea {
    let t = Textarea::new(state)
        .small()
        .bg(p.background_input)
        .border_color(if has_err { p.error } else { p.border })
        .readonly(readonly);
    if let Some(h) = h_px {
        t.h(px(h))
    } else {
        t.h_full()
    }
}

fn dp_check_label(
    id: impl Into<gpui_kit::gpui::ElementId>,
    label: &'static str,
    checked: bool,
    disabled: bool,
    p: &NeoPalette,
    on_toggle: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_toggle_cb = std::rc::Rc::new(on_toggle);
    let cb2 = on_toggle_cb.clone();
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .when(disabled, |el| el.opacity(0.5))
        .when(!disabled, |el| {
            el.cursor(CursorStyle::PointingHand).on_mouse_down(
                MouseButton::Left,
                move |ev, w, cx| {
                    cx.stop_propagation();
                    cb2(ev, w, cx);
                },
            )
        })
        .child(neo_checkbox(
            SharedString::from(format!("dp-cb-{label}")),
            checked,
            disabled,
            p,
            move |ev, w, cx| on_toggle_cb(ev, w, cx),
        ))
        .child(
            div()
                .text_size(px(13.))
                .text_color(if disabled {
                    p.muted_foreground
                } else {
                    p.foreground
                })
                .child(label),
        )
}

fn dp_card(p: &NeoPalette) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.border)
        .bg(p.background_elevated)
        .p(px(12.))
}

fn field_label(text: &'static str, p: &NeoPalette) -> Div {
    div()
        .text_size(px(12.))
        .text_color(p.muted_foreground)
        .child(text)
}

/// 等宽分段 Hex 格式切换 `[AA 55 | AA55]`，供帧构造器与编解码共用。
pub(super) fn hex_format_toggle(
    id_prefix: &'static str,
    compact: bool,
    p: &NeoPalette,
    on_select: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Div {
    let on_select = std::rc::Rc::new(on_select);
    let item = |suffix: &'static str, label: &'static str, value: bool| {
        let active = compact == value;
        let on_select = on_select.clone();
        let hover_fg = p.foreground;
        div()
            .id(SharedString::from(format!("{id_prefix}-{suffix}")))
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .px(px(6.))
            .rounded(px(4.))
            .font_family("Consolas")
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if active {
                p.primary
            } else {
                p.muted_foreground
            })
            .when(active, |el| el.bg(p.background_elevated).shadow_sm())
            .when(!active, |el| el.hover(move |s| s.text_color(hover_fg)))
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                cx.stop_propagation();
                on_select(value, w, cx);
            })
            .child(label)
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(24.))
        .p(px(2.))
        .gap(px(1.))
        .rounded(px(p.radius_sm))
        .border_1()
        .border_color(p.border)
        .bg(p.foreground.alpha(0.05))
        .child(item("spaced", "AA 55", false))
        .child(item("compact", "AA55", true))
}

impl DataPanel {
    pub(super) fn sync_selects(&self, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let ui = hub.settings.ui.clone();
        let cfg = hub.scripts.book.tool(self.current)["config"].clone();
        let set_sel = |key: &'static str,
                       opts: Vec<NeoSelectOption>,
                       selected: String,
                       disabled: bool,
                       cx: &mut Context<Self>| {
            if let Some(sel) = self.selects.get(key) {
                sel.update(cx, |s, cx| {
                    s.set_options(opts, cx);
                    s.set_selected(selected, cx);
                    s.set_disabled(disabled, cx);
                });
            }
        };

        match self.current {
            Tool::Frame => {
                let len_size = cfg["length"]["size"].as_str().unwrap_or("none").to_string();
                let len_endian = cfg["length"]["endian"].as_str().unwrap_or("le").to_string();
                let len_cov = cfg["length"]["coverage"]
                    .as_str()
                    .unwrap_or("data")
                    .to_string();
                let source = if cfg["data"]["mode"] == "content" {
                    "content"
                } else {
                    cfg["data"]["pattern"].as_str().unwrap_or("zeros")
                }
                .to_string();
                let data_fmt = cfg["data"]["format"].as_str().unwrap_or("hex").to_string();
                let custom_fmt = cfg["data"]["custom_format"]
                    .as_str()
                    .unwrap_or("hex")
                    .to_string();
                let ck_algo = cfg["checksum"]["algo"]
                    .as_str()
                    .unwrap_or("none")
                    .to_string();
                let ck_endian = cfg["checksum"]["endian"]
                    .as_str()
                    .unwrap_or("le")
                    .to_string();

                set_sel(
                    "len_size",
                    LEN_SIZE
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    len_size.clone(),
                    false,
                    cx,
                );
                let endian_dis = len_size == "none" || len_size == "one";
                set_sel(
                    "len_endian",
                    ENDIAN
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    len_endian,
                    endian_dis,
                    cx,
                );
                set_sel(
                    "len_cov",
                    COVERAGE
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    len_cov,
                    false,
                    cx,
                );
                set_sel(
                    "data_source",
                    filtered_options(SOURCES, &ui.hidden_data_fill_patterns, &source),
                    source,
                    false,
                    cx,
                );
                set_sel(
                    "data_format",
                    FORMAT
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    data_fmt,
                    false,
                    cx,
                );
                set_sel(
                    "custom_format",
                    FORMAT
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    custom_fmt,
                    false,
                    cx,
                );
                set_sel(
                    "ck_algo",
                    filtered_options(CHECKSUM, &ui.hidden_checksum_algorithms, &ck_algo),
                    ck_algo.clone(),
                    false,
                    cx,
                );
                set_sel(
                    "ck_endian",
                    ENDIAN
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    ck_endian,
                    ck_algo == "none",
                    cx,
                );
            }
            Tool::Codec => {
                let op = cfg["operation"]
                    .as_str()
                    .unwrap_or("text_to_hex")
                    .to_string();
                let fmt = cfg["format"].as_str().unwrap_or("text").to_string();
                let enc = cfg["encoding"].as_str().unwrap_or("utf8").to_string();
                set_sel(
                    "codec_op",
                    filtered_options(OPS, &ui.hidden_codec_operations, &op),
                    op,
                    false,
                    cx,
                );
                set_sel(
                    "codec_fmt",
                    [("text", "文本"), ("hex", "Hex")]
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    fmt,
                    false,
                    cx,
                );
                set_sel(
                    "codec_enc",
                    ENCODINGS
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    enc,
                    false,
                    cx,
                );
            }
            Tool::Sms => {
                let enc = cfg["encoding"].as_str().unwrap_or("auto").to_string();
                let vp = cfg["validity_period"].as_u64();
                let mut vp_opts: Vec<NeoSelectOption> = SMS_VALIDITY
                    .iter()
                    .map(|&(n, l)| {
                        NeoSelectOption::simple(
                            n.map(|v| v.to_string()).unwrap_or_else(|| "none".into()),
                            l,
                        )
                    })
                    .collect();
                if let Some(n) = vp {
                    if !SMS_VALIDITY
                        .iter()
                        .any(|(v, _)| v.map(u64::from) == Some(n))
                    {
                        vp_opts.push(NeoSelectOption::simple(
                            n.to_string(),
                            format!("自定义（{n}）"),
                        ));
                    }
                }
                set_sel(
                    "sms_enc",
                    SMS_ENCODINGS
                        .iter()
                        .map(|&(v, l)| NeoSelectOption::simple(v, l))
                        .collect(),
                    enc,
                    false,
                    cx,
                );
                set_sel(
                    "sms_vp",
                    vp_opts,
                    vp.map(|n| n.to_string()).unwrap_or_else(|| "none".into()),
                    false,
                    cx,
                );
            }
        }
    }

    pub(super) fn frame_section_bar(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let sec = self.sections;
        let cell = |id: &'static str,
                    label: &'static str,
                    checked: bool,
                    disabled: bool,
                    last: bool,
                    key: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_1()
                .h_full()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .when(!last, |el| el.border_r_1().border_color(p.border))
                .when(disabled, |el| el.opacity(0.5))
                .when(!disabled, |el| {
                    el.cursor(CursorStyle::PointingHand).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, _, cx| {
                            let (open, path, off) = match key {
                                "header" => (&mut s.sections.header, "/header_hex", ""),
                                "length" => (&mut s.sections.length, "/length/size", "none"),
                                _ => (&mut s.sections.checksum, "/checksum/algo", "none"),
                            };
                            *open = !*open;
                            if !*open {
                                s.set(path, json!(off), cx);
                            }
                            cx.notify();
                        }),
                    )
                })
                .child(neo_checkbox(
                    SharedString::from(format!("fsec-cb-{key}")),
                    checked,
                    disabled,
                    p,
                    cx.listener(move |s, _, _, cx| {
                        let (open, path, off) = match key {
                            "header" => (&mut s.sections.header, "/header_hex", ""),
                            "length" => (&mut s.sections.length, "/length/size", "none"),
                            _ => (&mut s.sections.checksum, "/checksum/algo", "none"),
                        };
                        *open = !*open;
                        if !*open {
                            s.set(path, json!(off), cx);
                        }
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(if checked {
                            p.foreground
                        } else {
                            p.muted_foreground
                        })
                        .child(label),
                )
        };
        div()
            .flex()
            .flex_row()
            .h(px(36.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(p.border)
            .bg(p.background_elevated)
            .child(cell(
                "fsec-header",
                "帧头",
                sec.header,
                false,
                false,
                "header",
            ))
            .child(cell(
                "fsec-length",
                "长度",
                sec.length,
                false,
                false,
                "length",
            ))
            .child(cell("fsec-data", "数据", true, true, false, "data"))
            .child(cell(
                "fsec-checksum",
                "校验",
                sec.checksum,
                false,
                true,
                "checksum",
            ))
    }

    pub(super) fn frame_form(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let cfg = self.cfg(cx);
        let d = &cfg["data"];
        let fill = d["mode"] == "fill";
        let pattern = d["pattern"].as_str().unwrap_or_default();
        let data_fmt = d["format"].as_str().unwrap_or("hex");
        let custom_fmt = d["custom_format"].as_str().unwrap_or("hex");
        let sec = self.sections;
        let err_field = self.active_error(cx).and_then(|e| e.field.as_deref());
        let err_msg = self.active_error(cx).map(|e| e.message.clone());

        let rt_upper = d["random_text"]["upper"] == json!(true);
        let rt_lower = d["random_text"]["lower"] == json!(true);
        let rt_digits = d["random_text"]["digits"] == json!(true);
        let rt_special = d["random_text"]["special"] == json!(true);
        let is_rt = fill && pattern == "random_text";
        let charset_open = self.charset_open || err_field == Some("charset");

        let ck_algo = cfg["checksum"]["algo"].as_str().unwrap_or("none");
        let ck_off = ck_algo == "none";
        let ck_inc_header = cfg["checksum"]["include_header"] == json!(true);
        let ck_inc_length = cfg["checksum"]["include_length"] == json!(true);

        let mut wrap = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(8.))
            .py(px(12.))
            .min_w_0();

        if sec.header {
            wrap = wrap.child(
                dp_card(p)
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.muted_foreground)
                            .child("帧头"),
                    )
                    .child(
                        self.wrap_input_ctx(
                            &self.fields["/header_hex"],
                            dp_white_input(
                                &self.fields["/header_hex"],
                                err_field == Some("header"),
                                false,
                                p,
                            )
                            .w_full()
                            .font_family("Consolas"),
                            cx,
                        ),
                    ),
            );
        }

        if sec.length {
            wrap = wrap.child(
                dp_card(p)
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.muted_foreground)
                            .child("长度域"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(self.selects["len_size"].clone())
                            .child(self.selects["len_endian"].clone())
                            .child(self.selects["len_cov"].clone()),
                    ),
            );
        }

        // 数据域卡片（恒显示，对齐 dp_tauri_frame.png）
        let mut data_card = dp_card(p).child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .h(px(24.))
                .mb(px(12.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.foreground)
                        .child("数据域"),
                )
                .when(is_rt, |el| {
                    el.child(dp_tool_btn(
                        "toggle-charset",
                        "字符设置",
                        Some(if charset_open {
                            "icons/chevron-up.svg"
                        } else {
                            "icons/chevron-down.svg"
                        }),
                        24.,
                        9.,
                        charset_open,
                        false,
                        false,
                        p,
                        cx.listener(|s, _, _, cx| {
                            s.charset_open = !s.charset_open;
                            cx.notify();
                        }),
                    ))
                }),
        );

        let right_col = if fill {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .flex_col()
                .gap(px(6.))
                .child(field_label("数据长度", p))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .child(
                            self.wrap_input_ctx(
                                &self.fields["/data/length"],
                                dp_white_input(
                                    &self.fields["/data/length"],
                                    err_field == Some("length"),
                                    false,
                                    p,
                                )
                                .w_full()
                                .pr(px(40.)),
                                cx,
                            ),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(10.))
                                .top_0()
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .text_color(p.muted_foreground)
                                .child("字节"),
                        ),
                )
        } else {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .flex_col()
                .gap(px(6.))
                .child(field_label("内容格式", p))
                .child(self.selects["data_format"].clone())
        };

        data_card = data_card.child(
            div()
                .flex()
                .flex_row()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .flex_col()
                        .gap(px(6.))
                        .child(field_label("生成方式", p))
                        .child(self.selects["data_source"].clone()),
                )
                .child(right_col),
        );

        if is_rt && charset_open {
            data_card = data_card.child(
                div()
                    .mt(px(12.))
                    .pt(px(12.))
                    .border_t_1()
                    .border_color(p.border)
                    .flex()
                    .flex_col()
                    .child(field_label("包含字符", p))
                    .child(
                        div()
                            .mt(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(12.))
                                    .child(div().flex_1().child(dp_check_label(
                                        "rt-upper",
                                        "大写 A–Z",
                                        rt_upper,
                                        false,
                                        p,
                                        cx.listener(move |s, _, _, cx| {
                                            s.set("/data/random_text/upper", json!(!rt_upper), cx)
                                        }),
                                    )))
                                    .child(div().flex_1().child(dp_check_label(
                                        "rt-lower",
                                        "小写 a–z",
                                        rt_lower,
                                        false,
                                        p,
                                        cx.listener(move |s, _, _, cx| {
                                            s.set("/data/random_text/lower", json!(!rt_lower), cx)
                                        }),
                                    ))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(12.))
                                    .child(div().flex_1().child(dp_check_label(
                                        "rt-digits",
                                        "数字 0–9",
                                        rt_digits,
                                        false,
                                        p,
                                        cx.listener(move |s, _, _, cx| {
                                            s.set("/data/random_text/digits", json!(!rt_digits), cx)
                                        }),
                                    )))
                                    .child(div().flex_1().child(dp_check_label(
                                        "rt-special",
                                        "特殊字符",
                                        rt_special,
                                        false,
                                        p,
                                        cx.listener(move |s, _, _, cx| {
                                            s.set(
                                                "/data/random_text/special",
                                                json!(!rt_special),
                                                cx,
                                            )
                                        }),
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(12.))
                            .flex()
                            .flex_row()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(field_label("特殊字符集合", p))
                                    .child(
                                        self.wrap_input_ctx(
                                            &self.fields["/data/random_text/special_chars"],
                                            dp_white_input(
                                                &self.fields["/data/random_text/special_chars"],
                                                err_field == Some("charset"),
                                                !rt_special,
                                                p,
                                            )
                                            .w_full()
                                            .font_family("Consolas"),
                                            cx,
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .child(field_label("数字最少", p))
                                            .child(
                                                self.wrap_input_ctx(
                                                    &self.fields["/data/random_text/min_digits"],
                                                    dp_white_input(
                                                        &self.fields
                                                            ["/data/random_text/min_digits"],
                                                        false,
                                                        !rt_digits,
                                                        p,
                                                    )
                                                    .w_full(),
                                                    cx,
                                                ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .child(field_label("特殊最少", p))
                                            .child(
                                                self.wrap_input_ctx(
                                                    &self.fields["/data/random_text/min_special"],
                                                    dp_white_input(
                                                        &self.fields
                                                            ["/data/random_text/min_special"],
                                                        false,
                                                        !rt_special,
                                                        p,
                                                    )
                                                    .w_full(),
                                                    cx,
                                                ),
                                            ),
                                    ),
                            ),
                    )
                    .when(err_field == Some("charset"), |el| {
                        el.child(
                            div()
                                .mt(px(8.))
                                .text_size(px(12.))
                                .text_color(p.error)
                                .child(err_msg.clone().unwrap_or_default()),
                        )
                    }),
            );
        }

        if !fill {
            data_card = data_card.child(
                div()
                    .mt(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label("数据内容", p))
                    .child(
                        self.wrap_area_ctx(
                            &self.areas["/data/value"],
                            dp_white_area(
                                &self.areas["/data/value"],
                                Some(32.),
                                err_field == Some("data"),
                                false,
                                p,
                            )
                            .when(data_fmt == "hex", |a| a.font_family("Consolas")),
                            cx,
                        ),
                    ),
            );
        } else if pattern == "increment" {
            data_card = data_card.child(
                div()
                    .mt(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label("起始值（0–255）", p))
                    .child(self.wrap_input_ctx(
                        &self.fields["/data/start"],
                        dp_white_input(&self.fields["/data/start"], false, false, p).w_full(),
                        cx,
                    )),
            );
        } else if pattern == "custom_loop" {
            data_card = data_card.child(
                div()
                    .mt(px(12.))
                    .flex()
                    .flex_row()
                    .gap(px(12.))
                    .child(
                        div()
                            .w(px(96.))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label("循环格式", p))
                            .child(self.selects["custom_format"].clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label("循环内容", p))
                            .child(
                                self.wrap_area_ctx(
                                    &self.areas["/data/custom_value"],
                                    dp_white_area(
                                        &self.areas["/data/custom_value"],
                                        Some(32.),
                                        err_field == Some("custom"),
                                        false,
                                        p,
                                    )
                                    .when(custom_fmt == "hex", |a| a.font_family("Consolas")),
                                    cx,
                                ),
                            ),
                    ),
            );
        }

        wrap = wrap.child(data_card);

        if sec.checksum {
            wrap = wrap.child(
                dp_card(p)
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.muted_foreground)
                            .child("校验"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(self.selects["ck_algo"].clone())
                            .child(self.selects["ck_endian"].clone())
                            .child(dp_check_label(
                                "ck-inc-header",
                                "含帧头",
                                ck_inc_header,
                                ck_off,
                                p,
                                cx.listener(move |s, _, _, cx| {
                                    s.set("/checksum/include_header", json!(!ck_inc_header), cx)
                                }),
                            ))
                            .child(dp_check_label(
                                "ck-inc-length",
                                "含长度",
                                ck_inc_length,
                                ck_off,
                                p,
                                cx.listener(move |s, _, _, cx| {
                                    s.set("/checksum/include_length", json!(!ck_inc_length), cx)
                                }),
                            )),
                    ),
            );
        }

        wrap
    }

    /// 编解码：完整表单（控制行 + 输入 + 转换按钮 + 结果），输入与结果等分剩余高度，对齐 Tauri `CodecTool`。
    pub(super) fn codec_form(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let cfg = self.cfg(cx);
        let op = cfg["operation"].as_str().unwrap_or("text_to_hex");
        let fmt = cfg["format"].as_str().unwrap_or("text");
        let enc = cfg["encoding"].as_str().unwrap_or("utf8");
        let default_enc = match self.hub.read(cx).settings.ui.codec_default_encoding {
            neoserial_core::config::settings::CodecTextEncoding::Utf8 => "utf8",
            neoserial_core::config::settings::CodecTextEncoding::Gbk => "gbk",
            neoserial_core::config::settings::CodecTextEncoding::Utf16le => "utf16le",
            neoserial_core::config::settings::CodecTextEncoding::Utf16be => "utf16be",
        };
        let enc_label = ENCODINGS
            .iter()
            .find(|(v, _)| *v == enc)
            .map(|(_, l)| *l)
            .unwrap_or("UTF-8");
        let is_base64 = op.starts_with("base64_");
        let uses_enc =
            serde_json::from_value::<CodecConfig>(cfg.clone()).is_ok_and(|c| c.uses_encoding());
        let is_escaped_in = op == "escaped_to_hex";
        let input_format = match op {
            "base64_decode" => "Base64".to_string(),
            "escaped_to_hex" => "转义文本".to_string(),
            "hex_to_text" | "hex_to_escaped" => "Hex".to_string(),
            "base64_encode" if fmt == "hex" => "Hex".to_string(),
            _ => format!("文本（{enc_label}）"),
        };
        let action_label = match op {
            "base64_encode" => "编码",
            "base64_decode" => "解码",
            _ => "转换",
        };
        let input_empty = cfg["input"].as_str().unwrap_or_default().is_empty();
        let busy = self.work.is_some();
        let slot = self.slot(cx);
        let stale = self
            .results
            .get(&slot)
            .is_some_and(|sn| !slot.matches(cfg, &sn.config));
        let err = self.active_error(cx).map(|e| e.message.clone());

        let mut col = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child(field_label("处理方式", p))
                            .child(self.selects["codec_op"].clone()),
                    )
                    .when(is_base64, |r| {
                        r.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.))
                                .child(field_label(
                                    if op == "base64_encode" {
                                        "输入格式"
                                    } else {
                                        "输出格式"
                                    },
                                    p,
                                ))
                                .child(self.selects["codec_fmt"].clone()),
                        )
                    })
                    .when(uses_enc, |r| {
                        r.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.))
                                .child(field_label("文本编码", p))
                                .child(self.selects["codec_enc"].clone()),
                        )
                        .child(dp_tool_btn(
                            "restore-codec-enc",
                            "使用默认编码",
                            Some("icons/rotate-ccw.svg"),
                            24.,
                            9.,
                            false,
                            false,
                            enc == default_enc,
                            p,
                            cx.listener(|s, _, _, cx| s.restore_defaults(true, cx)),
                        ))
                    }),
            );

        if is_escaped_in {
            col = col.child(
                div()
                    .text_size(px(11.))
                    .line_height(px(17.))
                    .text_color(p.muted_foreground)
                    .child(r"\r、\n、\t、\0、\b、\f、\v、\\、\xHH 和转义引号直接表示字节；普通文字按所选编码转换。"),
            );
        }

        col = col
            .child(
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
                                    .child(format!("输入 · {input_format}")),
                            )
                            .child(dp_tool_btn(
                                "clear-codec",
                                "清空",
                                Some("icons/trash.svg"),
                                24.,
                                9.,
                                false,
                                true,
                                input_empty,
                                p,
                                cx.listener(|s, _, _, cx| s.set("/input", json!(""), cx)),
                            )),
                    )
                    .child(
                        div().flex_1().min_h(px(70.)).child(
                            self.wrap_area_ctx(
                                &self.areas["/input"],
                                dp_white_area(&self.areas["/input"], None, false, false, p)
                                    .font_family("Consolas"),
                                cx,
                            )
                            .size_full(),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(dp_soft_action_btn(
                        "dp-run",
                        if busy { "处理中…" } else { action_label },
                        None,
                        32.,
                        16.,
                        busy,
                        p,
                        cx.listener(|s, _, w, cx| s.run(w, cx)),
                    ))
                    .when(stale, |el| {
                        el.child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.warning)
                                .child(format!("已过期 · 输入或设置已改，请重新{action_label}")),
                        )
                    }),
            );

        if let Some(msg) = err {
            col = col.child(div().text_size(px(12.)).text_color(p.error).child(msg));
        }

        col.child(self.codec_result_section(p, cx))
    }

    pub(super) fn sms_form(&self, p: &NeoPalette, cx: &Context<Self>) -> Div {
        let cfg = self.cfg(cx);
        let is_parse = cfg["mode"] != "generate";
        let mode_bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(crate::components::neo_ui::tab_chip(
                "sms-mode-parse",
                "解析 PDU",
                p,
                is_parse,
                cx.listener(|s, _, _, cx| s.set("/mode", json!("parse"), cx)),
            ))
            .child(crate::components::neo_ui::tab_chip(
                "sms-mode-gen",
                "生成 PDU",
                p,
                !is_parse,
                cx.listener(|s, _, _, cx| s.set("/mode", json!("generate"), cx)),
            ));

        let slot = self.slot(cx);
        let stale = self
            .results
            .get(&slot)
            .is_some_and(|sn| !slot.matches(cfg, &sn.config));
        let busy = self.work.is_some();

        let mut col = div().flex().flex_col().gap(px(12.)).child(mode_bar);

        if is_parse {
            let empty = cfg["pdu_input"].as_str().unwrap_or_default().is_empty();
            return col
                .child(
                    div()
                        .flex()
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
                                        .child("完整 PDU"),
                                )
                                .child(dp_tool_btn(
                                    "clear-sms",
                                    "清空",
                                    Some("icons/trash.svg"),
                                    24.,
                                    9.,
                                    false,
                                    true,
                                    empty,
                                    p,
                                    cx.listener(|s, _, _, cx| s.set("/pdu_input", json!(""), cx)),
                                )),
                        )
                        .child(self.wrap_area_ctx(
                            &self.areas["/pdu_input"],
                            dp_white_area(&self.areas["/pdu_input"], Some(88.), false, false, p)
                                .font_family("Consolas"),
                            cx,
                        ))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted_foreground)
                                .child("支持 PDU 模式的 +CMGR / +CMT / +CMGL 返回内容；可粘贴多段长短信一起解析。"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(dp_soft_action_btn(
                            "dp-run",
                            if busy { "解析中…" } else { "解析" },
                            None,
                            32.,
                            16.,
                            busy,
                            p,
                            cx.listener(|s, _, w, cx| s.run(w, cx)),
                        ))
                        .when(stale, |el| {
                            el.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.warning)
                                    .child("已过期 · 输入已改，请重新解析"),
                            )
                        }),
                );
        }

        let more_open = self.sms_more_open;
        col = col
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.foreground)
                                    .child("接收号码"),
                            )
                            .child(
                                self.wrap_input_ctx(
                                    &self.fields["/recipient"],
                                    dp_white_input(&self.fields["/recipient"], false, false, p)
                                        .w_full(),
                                    cx,
                                )
                                .flex_1(),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.foreground)
                                    .child("短信编码"),
                            )
                            .child(self.selects["sms_enc"].clone())
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.muted_foreground)
                                    .child("自动优先 GSM 7-bit"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.foreground)
                            .child("短信正文"),
                    )
                    .child(self.wrap_area_ctx(
                        &self.areas["/text"],
                        dp_white_area(&self.areas["/text"], Some(72.), false, false, p)
                            .font_family("Consolas"),
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("sms-more-toggle")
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
                                        cx.listener(|s, _, _, cx| {
                                            s.sms_more_open = !s.sms_more_open;
                                            cx.notify();
                                        }),
                                    )
                                    .child(neo_icon(
                                        if more_open {
                                            "icons/chevron-down.svg"
                                        } else {
                                            "icons/chevron-right.svg"
                                        },
                                        12.0,
                                        p.muted_foreground,
                                    ))
                                    .child("更多参数"),
                            )
                            .when(more_open, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(8.))
                                        .mt(px(8.))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.))
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .text_color(p.foreground)
                                                        .child("有效期"),
                                                )
                                                .child(self.selects["sms_vp"].clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(p.muted_foreground)
                                                .child("从短信中心收到短信时起计算；不指定时不携带有效期字段。"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.))
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .text_color(p.foreground)
                                                        .child("短信中心"),
                                                )
                                                .child(
                                                    self.wrap_input_ctx(
                                                        &self.fields["/smsc"],
                                                        dp_white_input(
                                                            &self.fields["/smsc"],
                                                            false,
                                                            false,
                                                            p,
                                                        )
                                                        .w_full(),
                                                        cx,
                                                    )
                                                    .flex_1(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .flex_wrap()
                                                .items_center()
                                                .gap(px(8.))
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .text_color(p.foreground)
                                                        .child("长短信参考号"),
                                                )
                                                .child(self.wrap_input_ctx(
                                                    &self.fields["/reference"],
                                                    dp_white_input(
                                                        &self.fields["/reference"],
                                                        false,
                                                        false,
                                                        p,
                                                    )
                                                    .w(px(80.)),
                                                    cx,
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(p.muted_foreground)
                                                        .child("0–255，同一条短信各段共用；不同长短信请更换。"),
                                                ),
                                        )
                                        .child(
                                            div().flex().flex_row().child(dp_tool_btn(
                                                "restore-tool",
                                                "恢复默认参数",
                                                Some("icons/rotate-ccw.svg"),
                                                24.,
                                                9.,
                                                false,
                                                false,
                                                false,
                                                p,
                                                cx.listener(|s, _, _, cx| {
                                                    s.restore_defaults(true, cx)
                                                }),
                                            )),
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(dp_soft_action_btn(
                        "dp-run",
                        if busy { "生成中…" } else { "生成" },
                        None,
                        32.,
                        16.,
                        busy,
                        p,
                        cx.listener(|s, _, w, cx| s.run(w, cx)),
                    ))
                    .when(stale, |el| {
                        el.child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.warning)
                                .child("已过期 · 输入已改，请重新生成"),
                        )
                    }),
            );
        col
    }

    fn save_prefs(&mut self, patch: Value, cx: &mut Context<Self>) {
        let core = self.hub.read(cx).core.clone();
        let rt = core.runtime.clone();
        let job = rt.spawn(neoserial_core::services::config::patch_settings(
            core,
            json!({"ui": patch}),
        ));
        self.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .map(|_| "设置已保存".to_string());
            let _ = this.update(cx, |s, cx| {
                s.saving = false;
                s.notice = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn preferences(&self, cx: &Context<Self>) -> Div {
        let p = &NeoThemeState::global(cx).palette;
        let ui = &self.hub.read(cx).settings.ui;
        let mut form = div().flex().flex_col().gap(px(8.)).child(field_label(
            "选中项可见。隐藏不会清空草稿，基础选项始终保留。",
            p,
        ));
        for (title, path, key, items) in [
            (
                "工具",
                "/tools",
                "hidden_data_tools",
                &[
                    ("frame_builder", "帧构造器"),
                    ("codec", "编解码"),
                    ("sms", "短信 PDU"),
                ][..],
            ),
            (
                "填充方式",
                "/data/source",
                "hidden_data_fill_patterns",
                SOURCES,
            ),
            (
                "校验算法",
                "/checksum/algo",
                "hidden_checksum_algorithms",
                CHECKSUM,
            ),
            ("编解码方式", "/operation", "hidden_codec_operations", OPS),
        ] {
            let excluded = hidden(path, ui);
            form = form
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.foreground)
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(items.iter().map(|&(id, label)| {
                            let fixed =
                                matches!(id, "content" | "none" | "text_to_hex" | "hex_to_text");
                            let visible = ui_model::available(excluded, id);
                            Button::new(SharedString::from(format!("pref-{key}-{id}")))
                                .small()
                                .label(label)
                                .when(visible, |b| b.primary())
                                .disabled(fixed || self.saving)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    let mut next =
                                        hidden(path, &s.hub.read(cx).settings.ui).to_vec();
                                    if visible {
                                        next.push(id.into());
                                    } else {
                                        next.retain(|x| x != id);
                                    }
                                    s.save_prefs(json!({(key): next}), cx);
                                }))
                        })),
                );
        }
        form
    }
}
