use super::*;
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
    ("text_to_hex", "文本 → HEX"),
    ("hex_to_text", "HEX → 文本"),
    ("base64_encode", "Base64 编码"),
    ("base64_decode", "Base64 解码"),
    ("escaped_to_hex", "转义文本 → HEX"),
    ("hex_to_escaped", "HEX → 转义文本"),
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
const FORMAT: &[(&str, &str)] = &[("text", "文本"), ("hex", "HEX")];
const ENDIAN: &[(&str, &str)] = &[("le", "小端"), ("be", "大端")];

fn line() -> Div {
    div().flex().items_center().gap_1p5().flex_wrap()
}
fn stack() -> Div {
    div().flex().flex_col().gap_2().min_w_0()
}
fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(11.))
        .text_color(NeoThemeState::global(cx).palette.muted_foreground)
        .child(text.into())
}
fn hidden<'a>(path: &str, ui: &'a neoserial_core::config::settings::UiSettings) -> &'a [String] {
    match path {
        "/data/source" => &ui.hidden_data_fill_patterns,
        "/checksum/algo" => &ui.hidden_checksum_algorithms,
        "/operation" => &ui.hidden_codec_operations,
        "/tools" => &ui.hidden_data_tools,
        _ => &[],
    }
}

impl DataPanel {
    fn choices(
        &self,
        path: &'static str,
        items: &'static [(&str, &str)],
        cx: &Context<Self>,
    ) -> Div {
        let cfg = self.cfg(cx);
        let hidden = hidden(path, &self.hub.read(cx).settings.ui);
        let current = match path {
            "/data/source" if cfg["data"]["mode"] == "content" => "content",
            "/data/source" => cfg["data"]["pattern"].as_str().unwrap_or(""),
            "/encoding" if self.current == Tool::Codec => {
                cfg["encoding"].as_str().unwrap_or("utf8")
            }
            _ => cfg
                .pointer(path)
                .and_then(Value::as_str)
                .unwrap_or_default(),
        };
        let mut row = line();
        for &(key, label) in items {
            if !ui_model::available(hidden, key) {
                if current == key {
                    row = row.child(hint(format!("{label}（已隐藏）"), cx));
                }
                continue;
            }
            row = row.child(
                Button::new(SharedString::from(format!("dp{path}-{key}")))
                    .xsmall()
                    .label(label)
                    .when(current == key, |b| b.primary())
                    .on_click(cx.listener(move |s, _, _, cx| s.set(path, json!(key), cx))),
            );
        }
        row
    }
    fn flag(&self, path: &'static str, label: &'static str, cx: &Context<Self>) -> Button {
        let checked = self
            .cfg(cx)
            .pointer(path)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Button::new(path)
            .xsmall()
            .when(checked, |b| b.primary())
            .label(label)
            .on_click(cx.listener(move |s, _, _, cx| s.set(path, json!(!checked), cx)))
    }
    fn field(&self, path: &str, width: f32) -> Input {
        Input::new(&self.fields[path]).small().w(px(width))
    }
    fn area(&self, path: &str, h: f32) -> Textarea {
        Textarea::new(&self.areas[path]).small().h(px(h))
    }
    fn section(
        &self,
        key: &'static str,
        title: &'static str,
        active: bool,
        cx: &Context<Self>,
    ) -> Button {
        Button::new(key)
            .small()
            .when(active, |b| b.primary())
            .label(title)
            .on_click(cx.listener(move |s, _, _, cx| {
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
            }))
    }
    fn templates(&self, cx: &Context<Self>) -> Div {
        let p = &NeoThemeState::global(cx).palette;
        let mut strip = div()
            .id("template-strip")
            .flex()
            .gap_1()
            .overflow_x_scroll()
            .w_full();
        if let Some(templates) = self.tool(cx)["templates"].as_array() {
            for (i, t) in templates.iter().enumerate() {
                let name = t["name"].as_str().unwrap_or("未命名").to_owned();
                let revision = self.hub.read(cx).scripts.revision;
                let confirming = self.deleting == Some((i, revision));
                strip = strip.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .rounded(px(5.))
                        .bg(p.background_deep)
                        .child(
                            Button::new(("load-tpl", i))
                                .xsmall()
                                .max_w(px(225.))
                                .label(name)
                                .on_click(
                                    cx.listener(move |s, _, w, cx| s.load_template(i, w, cx)),
                                ),
                        )
                        .child(
                            Button::new(("del-tpl", i))
                                .xsmall()
                                .when(confirming, |b| b.danger())
                                .label(if confirming { "确认删除" } else { "×" })
                                .on_click(cx.listener(move |s, _, _, cx| {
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
                                        s.deleting = None;
                                        s.notice = Some(Ok("模板已删除".into()));
                                    } else {
                                        s.deleting = Some((i, revision));
                                    }
                                    cx.notify();
                                })),
                        )
                        .when(confirming, |el| {
                            el.on_mouse_down_out(cx.listener(|s, _, _, cx| {
                                s.deleting = None;
                                cx.notify();
                            }))
                        }),
                );
            }
        }
        let tpl_input = self.template_name.read(cx).value().trim().to_string();
        let will_overwrite = !tpl_input.is_empty()
            && self.tool(cx)["templates"].as_array().is_some_and(|list| {
                list.iter()
                    .any(|t| t["name"].as_str().map(str::trim) == Some(tpl_input.as_str()))
            });
        let warn_color = NeoThemeState::global(cx).palette.warning;
        stack()
            .child(
                line()
                    .child("模板")
                    .child(Input::new(&self.template_name).small().flex_1())
                    .child(
                        Button::new("save-tpl")
                            .xsmall()
                            .when(will_overwrite, |b| b.primary())
                            .label(if will_overwrite {
                                "覆盖模板"
                            } else {
                                "保存模板"
                            })
                            .on_click(cx.listener(|s, _, _, cx| s.save_template(cx))),
                    ),
            )
            .when(will_overwrite, |el| {
                el.child(
                    div()
                        .text_size(px(11.))
                        .text_color(warn_color)
                        .child("同名模板将被覆盖"),
                )
            })
            .child(strip)
    }

    fn err_wrap(&self, field_key: &str, child: impl IntoElement, cx: &App) -> Div {
        let has_err = self
            .active_error(cx)
            .and_then(|e| e.field.as_deref())
            .is_some_and(|f| f == field_key);
        let err_color = NeoThemeState::global(cx).palette.error;
        div()
            .flex_1()
            .min_w_0()
            .rounded(px(4.))
            .when(has_err, |el| el.border_1().border_color(err_color))
            .child(child)
    }

    pub(super) fn frame_form(&self, cx: &Context<Self>) -> Div {
        let cfg = self.cfg(cx);
        let d = &cfg["data"];
        let fill = d["mode"] == "fill";
        let pattern = d["pattern"].as_str().unwrap_or_default();
        let algo = cfg["checksum"]["algo"].as_str().unwrap_or("none");
        let sec = self.sections;
        let digits_on = cfg["data"]["random_text"]["digits"] == json!(true);
        let special_on = cfg["data"]["random_text"]["special"] == json!(true);
        let charset_open = self.charset_open;
        let mut form = stack()
            .child(self.templates(cx))
            .child(
                line()
                    .child(self.section("header", "帧头", sec.header, cx))
                    .child(self.section("length", "长度字段", sec.length, cx))
                    .child(
                        Button::new("data-field")
                            .small()
                            .primary()
                            .disabled(true)
                            .label("数据域"),
                    )
                    .child(self.section("checksum", "校验", sec.checksum, cx))
                    .child(hint("点击切换参与构帧的字段", cx)),
            )
            .when(sec.header, |el| {
                el.child(line().child("帧头 HEX").child(self.err_wrap(
                    "header",
                    Input::new(&self.fields["/header_hex"]).small().w_full(),
                    cx,
                )))
            })
            .when(sec.length, |el| {
                el.child(
                    line()
                        .child("长度")
                        .child(self.choices(
                            "/length/size",
                            &[("none", "无"), ("one", "1 字节"), ("two", "2 字节")],
                            cx,
                        ))
                        .when(cfg["length"]["size"] == "two", |r| {
                            r.child(self.choices("/length/endian", ENDIAN, cx))
                        }),
                )
                .child(self.choices(
                    "/length/coverage",
                    &[
                        ("data", "仅数据域"),
                        ("data_plus_checksum", "数据 + 校验"),
                        ("whole_frame", "整帧"),
                    ],
                    cx,
                ))
            })
            .child(hint("数据来源", cx))
            .child(self.choices("/data/source", SOURCES, cx));
        if !fill {
            form = form
                .child(self.choices("/data/format", FORMAT, cx))
                .child(self.err_wrap("data", self.area("/data/value", 88.), cx));
        } else {
            form = form.child(
                line()
                    .child("数据长度")
                    .child(self.err_wrap("length", self.field("/data/length", 96.), cx))
                    .child("字节")
                    .when(pattern == "increment", |el| {
                        el.child("起始值").child(self.field("/data/start", 72.))
                    }),
            );
            if pattern == "custom_loop" {
                form = form
                    .child(self.choices("/data/custom_format", FORMAT, cx))
                    .child(self.err_wrap("custom", self.area("/data/custom_value", 68.), cx));
            } else if pattern == "random_text" {
                let charset_err = self
                    .active_error(cx)
                    .and_then(|e| e.field.as_deref())
                    .is_some_and(|f| f == "charset");
                form = form
                    .child(
                        line()
                            .child(
                                Button::new("toggle-charset")
                                    .xsmall()
                                    .label(if charset_open || charset_err {
                                        "▾ 收起字符设置"
                                    } else {
                                        "▸ 字符设置（大小写/数字/特殊字符）"
                                    })
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.charset_open = !s.charset_open;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(charset_open || charset_err, |el| {
                        el.child(self.err_wrap(
                            "charset",
                            stack()
                                .p_1p5()
                                .child(
                                    line()
                                        .child(self.flag("/data/random_text/upper", "大写 A–Z", cx))
                                        .child(self.flag("/data/random_text/lower", "小写 a–z", cx))
                                        .child(self.flag("/data/random_text/digits", "数字", cx))
                                        .child(
                                            self.flag("/data/random_text/special", "特殊字符", cx),
                                        ),
                                )
                                .child(
                                    line()
                                        .child("字符集")
                                        .child(
                                            Input::new(&self.fields["/data/random_text/special_chars"])
                                                .small()
                                                .w(px(110.))
                                                .disabled(!special_on),
                                        )
                                        .child("最少数字")
                                        .child(
                                            Input::new(&self.fields["/data/random_text/min_digits"])
                                                .small()
                                                .w(px(58.))
                                                .disabled(!digits_on),
                                        )
                                        .child("最少特殊")
                                        .child(
                                            Input::new(&self.fields["/data/random_text/min_special"])
                                                .small()
                                                .w(px(58.))
                                                .disabled(!special_on),
                                        ),
                                ),
                            cx,
                        ))
                    });
            }
        }
        form.when(sec.checksum, |el| {
            el.child(hint("校验算法", cx))
                .child(self.choices("/checksum/algo", CHECKSUM, cx))
                .when(algo != "none", |el| {
                    el.child(
                        line()
                            .when(algo.starts_with("crc"), |r| {
                                r.child(self.choices("/checksum/endian", ENDIAN, cx))
                            })
                            .child(self.flag("/checksum/include_header", "包含帧头", cx))
                            .child(self.flag("/checksum/include_length", "包含长度", cx)),
                    )
                })
        })
    }

    fn defaults(&self, cx: &Context<Self>) -> Div {
        line().child(Button::new("restore-tool").xsmall().label("恢复默认参数")
            .on_click(cx.listener(|s,_,_,cx|s.restore_defaults(true,cx))))
            .child(Button::new("remember-tool").xsmall().label("设为默认").disabled(self.saving)
                .on_click(cx.listener(|s,_,_,cx|{
                    let c=s.cfg(cx);
                    if c["validity_period"].as_i64().is_some_and(|n|!(0..=255).contains(&n)){
                        s.notice=Some(Err("有效期应在 0–255 之间".into()));cx.notify();return;
                    }
                    let patch=if s.current==Tool::Codec {json!({"codec_default_encoding":c["encoding"].as_str().unwrap_or("utf8")})}
                        else{json!({"sms_default_smsc":c["smsc"],"sms_default_encoding":c["encoding"],"sms_default_validity_period":c["validity_period"]})};
                    s.save_prefs(patch,cx);
                })))
    }

    pub(super) fn codec_form(&self, cx: &Context<Self>) -> Div {
        let cfg = self.cfg(cx);
        let op = cfg["operation"].as_str().unwrap_or("");
        let uses =
            serde_json::from_value::<CodecConfig>(cfg.clone()).is_ok_and(|c| c.uses_encoding());
        let label = match op {
            "base64_decode" => "标准 Base64，允许省略末尾补位",
            "escaped_to_hex" => r"普通文本按所选编码转换，\r \n \xHH 等转义按单字节写入",
            "text_to_hex" => "文本输入，保留空白与换行",
            "base64_encode" if cfg["format"] == "text" => "文本输入，保留空白与换行",
            _ => "HEX 输入，每字节两位，可连续输入或用空白分隔",
        };
        stack()
            .child(self.choices("/operation", OPS, cx))
            .when(op.starts_with("base64_"), |r| {
                r.child(
                    line()
                        .child(if op == "base64_decode" {
                            "输出格式"
                        } else {
                            "输入格式"
                        })
                        .child(self.choices("/format", FORMAT, cx)),
                )
            })
            .when(uses, |r| {
                r.child(self.choices("/encoding", ENCODINGS, cx))
                    .child(self.defaults(cx))
            })
            .child(hint(label, cx))
            .child(self.area("/input", 125.))
            .child(
                Button::new("clear-codec")
                    .xsmall()
                    .disabled(cfg["input"].as_str().unwrap_or_default().is_empty())
                    .label("清空输入")
                    .on_click(cx.listener(|s, _, _, cx| s.set("/input", json!(""), cx))),
            )
    }

    pub(super) fn sms_form(&self, cx: &Context<Self>) -> Div {
        let cfg = self.cfg(cx);
        let mut form = stack().child(self.choices(
            "/mode",
            &[("parse", "解析 PDU"), ("generate", "生成 PDU")],
            cx,
        ));
        if cfg["mode"] != "generate" {
            return form
                .child(hint(
                    "含 SMSC 长度字段。支持多条 PDU、AT 返回头、长短信重组及缺段检查。",
                    cx,
                ))
                .child(self.area("/pdu_input", 146.))
                .child(
                    Button::new("clear-sms")
                        .xsmall()
                        .disabled(cfg["pdu_input"].as_str().unwrap_or_default().is_empty())
                        .label("清空输入")
                        .on_click(cx.listener(|s, _, _, cx| s.set("/pdu_input", json!(""), cx))),
                );
        }
        let vp = cfg["validity_period"].as_i64();
        let label = vp
            .and_then(|n| u8::try_from(n).ok())
            .map(neoserial_core::dataproc::sms_pdu::relative_validity)
            .unwrap_or_default();
        let more_open = self.sms_more_open;
        form = form
            .child(
                line()
                    .child("接收号码")
                    .child(self.field("/recipient", 180.))
                    .child(
                        Button::new("sms-more-toggle")
                            .xsmall()
                            .label(if more_open {
                                "▾ 收起更多参数"
                            } else {
                                "▸ 更多参数（SMSC/编码/有效期）"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.sms_more_open = !s.sms_more_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(more_open, |el| {
                el.child(
                    line()
                        .child("短信中心")
                        .child(self.field("/smsc", 160.))
                        .child("参考号")
                        .child(self.field("/reference", 74.)),
                )
                .child(self.choices("/encoding", SMS_ENCODINGS, cx))
                .child(
                    line()
                        .child("有效期 TP-VP")
                        .child(self.field("/validity_period", 96.))
                        .child(hint(label, cx)),
                )
                .child(
                    line().children(
                        [
                            (None, "不指定"),
                            (Some(11), "1h"),
                            (Some(71), "6h"),
                            (Some(143), "12h"),
                            (Some(167), "1 天"),
                            (Some(168), "2 天"),
                            (Some(170), "4 天"),
                            (Some(173), "7 天"),
                            (Some(196), "30 天"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (n, label))| {
                            Button::new(("vp", i))
                                .xsmall()
                                .when(vp == n, |b| b.primary())
                                .label(label)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.set("/validity_period", json!(n), cx)
                                }))
                        }),
                    ),
                )
                .child(self.defaults(cx))
            })
            .child(self.area("/text", 94.))
            .child(hint(
                "CMGS 长度不含短信中心地址部分。PDU 在模组输入提示符后以文本字符输入。",
                cx,
            ));
        form
    }

    fn save_prefs(&mut self, patch: Value, cx: &mut Context<Self>) {
        let core = self.hub.read(cx).core.clone();
        let job = core
            .runtime
            .clone()
            .spawn(neoserial_core::services::config::patch_settings(
                core,
                json!({"ui":patch}),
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
        let ui = &self.hub.read(cx).settings.ui;
        let mut form = stack().child(hint("选中项可见。隐藏不会清空草稿，基础选项始终保留。", cx));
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
                .child(title)
                .child(line().children(items.iter().map(|&(id, label)| {
                    let fixed = matches!(id, "content" | "none" | "text_to_hex" | "hex_to_text");
                    let visible = ui_model::available(excluded, id);
                    Button::new(SharedString::from(format!("pref-{key}-{id}")))
                        .small()
                        .label(label)
                        .when(visible, |b| b.primary())
                        .disabled(fixed || self.saving)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let mut next = hidden(path, &s.hub.read(cx).settings.ui).to_vec();
                            if visible {
                                next.push(id.into());
                            } else {
                                next.retain(|x| x != id);
                            }
                            s.save_prefs(json!({(key):next}), cx);
                        }))
                })));
        }
        form
    }
}
