use super::ui::*;
use super::*;
use crate::components::{neo_checkbox, neo_icon};
use crate::views::data_processing::controls::{CHECKSUM, ENCODINGS, OPS, SOURCES};
use gpui_kit::component::slider::Slider;
use gpui_kit::gpui::{CursorStyle, FontWeight, MouseButton};
use neoserial_core::ui_logic::mcp_setup::{mcp_endpoint, mcp_setup_guide, MCP_VERIFY_PROMPT};

impl SettingsDialog {
    pub(super) fn extensions(&self, cx: &Context<Self>) -> Div {
        let p = NeoThemeState::global(cx).palette.clone();
        if self.ext_list {
            return self.ext_folder_list(&p, cx);
        }
        match self.target {
            Target::Data => self.data_options(&p, cx),
            Target::Manual => self.manual_options(&p, cx),
            Target::Mcp => self.mcp(&p, cx),
            _ => self.quick_options(&p, cx),
        }
    }

    fn ext_folder_list(&self, p: &crate::theme::NeoPalette, cx: &Context<Self>) -> Div {
        let show_data = self.draft.current["ui"]["show_data_tab"]
            .as_bool()
            .unwrap_or(true);
        let suggest_on = self.draft.current["command_index"]["suggest_enabled"]
            .as_bool()
            .unwrap_or(true);
        let mcp_on = self.draft.current["mcp"]["auto_start"]
            .as_bool()
            .unwrap_or(true);
        let hover_bg = p.overlay_hover;

        let static_row = div()
            .id("ext-row-quick")
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .min_h(px(46.))
            .px(px(12.))
            .py(px(12.))
            .mb(px(8.))
            .rounded(px(p.radius))
            .border_1()
            .border_color(p.border)
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| s.navigate(Target::Quick, w, cx)),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.foreground)
                    .child("快捷指令"),
            )
            .child(
                div()
                    .ml(px(8.))
                    .text_size(px(12.))
                    .text_color(p.primary)
                    .child("常驻"),
            )
            .child(div().flex_1())
            .child(neo_icon(
                "icons/chevron-right.svg",
                14.0,
                p.muted_foreground,
            ));

        let toggle_row = |id: &'static str,
                          title: &'static str,
                          target: Target,
                          checked: bool,
                          path: &'static str,
                          last: bool| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .w_full()
                .min_h(px(46.))
                .px(px(12.))
                .py(px(12.))
                .when(!last, |el| el.mb(px(8.)))
                .rounded(px(p.radius))
                .border_1()
                .border_color(p.border)
                .hover(move |s| s.bg(hover_bg))
                .child(
                    div()
                        .id(SharedString::from(format!("ext-open-{id}")))
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _, w, cx| s.navigate(target, w, cx)),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.foreground)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("ext-sw-{id}")))
                        .flex_shrink_0()
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _, _, cx| {
                                cx.stop_propagation();
                                s.set(path, json!(!checked), cx);
                            }),
                        )
                        .child(crate::components::neo_switch_track(
                            SharedString::from(format!("ext-sw-track-{id}")),
                            checked,
                            p,
                        )),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("ext-arrow-{id}")))
                        .px(px(4.))
                        .flex_shrink_0()
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _, w, cx| s.navigate(target, w, cx)),
                        )
                        .child(neo_icon(
                            "icons/chevron-right.svg",
                            14.0,
                            p.muted_foreground,
                        )),
                )
        };

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .mb(px(16.))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(p.muted_foreground)
                    .child("扩展功能按模块独立管理。右侧开关直接启用或停用;点开进入各自设置。"),
            )
            .child(static_row)
            .child(toggle_row(
                "data",
                "数据处理",
                Target::Data,
                show_data,
                "/ui/show_data_tab",
                false,
            ))
            .child(toggle_row(
                "suggest",
                "指令联想",
                Target::Manual,
                suggest_on,
                "/command_index/suggest_enabled",
                false,
            ))
            .child(toggle_row(
                "mcp",
                "MCP 服务",
                Target::Mcp,
                mcp_on,
                "/mcp/auto_start",
                true,
            ))
    }

    fn quick_options(&self, p: &crate::theme::NeoPalette, cx: &Context<Self>) -> Div {
        let ui = &self.draft.current["ui"];
        let font_size = ui["qc_font_size"].as_u64().unwrap_or(13).clamp(11, 18) as f32;
        let input_h = ui["qc_input_height"].as_u64().unwrap_or(28).clamp(22, 40) as f32;
        let row_gap = ui["qc_row_gap"].as_u64().unwrap_or(4).clamp(0, 10) as f32;
        let family = ui["qc_font_family"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
            .unwrap_or("Consolas")
            .to_string();

        let slider_row = |label: &'static str, path: &'static str, readout: String, mb: f32| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .mb(px(mb))
                .child(
                    div()
                        .w(px(80.))
                        .flex_shrink_0()
                        .text_size(px(13.))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Slider::new(&self.sliders[path])),
                )
                .child(
                    div()
                        .w(px(48.))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(p.muted_foreground)
                        .child(readout),
                )
        };

        let sample = |text: &'static str| {
            div().py(px(row_gap)).child(
                div()
                    .h(px(input_h))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.background_input)
                    .font_family(family.clone())
                    .text_size(px(font_size))
                    .text_color(p.foreground)
                    .child(text),
            )
        };

        let body = div()
            .flex()
            .flex_col()
            .child(slider_row(
                "字号",
                "/ui/qc_font_size",
                format!("{}px", font_size as u32),
                16.,
            ))
            .child(slider_row(
                "输入框高度",
                "/ui/qc_input_height",
                format!("{}px", input_h as u32),
                16.,
            ))
            .child(slider_row(
                "行间距",
                "/ui/qc_row_gap",
                format!("{}px", row_gap as u32),
                16.,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .mb(px(16.))
                    .child(
                        div()
                            .w(px(80.))
                            .flex_shrink_0()
                            .text_size(px(13.))
                            .child("字体"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.selects["/ui/qc_font_family"].clone()),
                    ),
            )
            .child(
                div()
                    .pt(px(12.))
                    .border_t_1()
                    .border_color(p.border)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mb(px(8.))
                            .text_size(px(12.))
                            .text_color(p.muted_foreground)
                            .child("预览"),
                    )
                    .child(sample("AT+CSQ?"))
                    .child(sample("AT+CGDCONT?")),
            )
            .into_any_element();

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(ext_subpage_header(
                "快捷指令",
                Some(self.help(
                    "ext-quick",
                    false,
                    "快捷指令",
                    "调整快捷指令编辑区的字号、输入框高度、行间距与字体。",
                    p,
                    cx,
                )),
                Some("常驻开启"),
                p,
                cx.listener(|s, _, _, cx| s.navigate_ext_list(cx)),
            ))
            .child(settings_group(
                "编辑区",
                false,
                GroupVariant::Padded,
                None,
                None,
                vec![body],
                p,
            ))
    }

    fn two_col_checks(
        &self,
        path: &'static str,
        options: &'static [(&str, &str)],
        fixed_pred: impl Fn(&str) -> bool,
        p: &crate::theme::NeoPalette,
        cx: &Context<Self>,
    ) -> gpui_kit::gpui::AnyElement {
        let items = self
            .draft
            .current
            .pointer(path)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut rows = Vec::new();
        for pair in options.chunks(2) {
            let cells = pair
                .iter()
                .map(|&(key, label)| {
                    let fixed = fixed_pred(key);
                    let visible = fixed || !items.iter().any(|v| v == key);
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(check_label_row(
                            SharedString::from(format!("{path}-{key}")),
                            label,
                            fixed,
                            visible,
                            p,
                            cx.listener(move |s, _, _, cx| {
                                let mut list = s
                                    .draft
                                    .current
                                    .pointer(path)
                                    .and_then(Value::as_array)
                                    .cloned()
                                    .unwrap_or_default();
                                if visible {
                                    list.push(json!(key));
                                } else {
                                    list.retain(|k| k != key);
                                }
                                s.set(path, json!(list), cx);
                            }),
                        ))
                        .into_any_element()
                })
                .collect::<Vec<_>>();
            let mut r = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .children(cells);
            if pair.len() == 1 {
                r = r.child(div().flex_1().min_w_0());
            }
            rows.push(r.into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(rows)
            .into_any_element()
    }

    fn data_options(&self, p: &crate::theme::NeoPalette, cx: &Context<Self>) -> Div {
        let ui = &self.draft.current["ui"];
        let hidden_tools = ui["hidden_data_tools"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let hidden_fill = ui["hidden_data_fill_patterns"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let hidden_cksum = ui["hidden_checksum_algorithms"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let hidden_ops = ui["hidden_codec_operations"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        let fill_summary = format!(
            "已显示 {}/{}",
            SOURCES.len().saturating_sub(hidden_fill.len()),
            SOURCES.len()
        );
        let cksum_summary = format!(
            "已显示 {}/{}",
            CHECKSUM.len().saturating_sub(hidden_cksum.len()),
            CHECKSUM.len()
        );
        let ops_summary = format!(
            "已显示 {}/{}",
            OPS.len().saturating_sub(hidden_ops.len()),
            OPS.len()
        );
        let codec_enc = ui["codec_default_encoding"].as_str().unwrap_or("utf8");
        let codec_enc_label = ENCODINGS
            .iter()
            .find(|(k, _)| *k == codec_enc)
            .map(|(_, l)| *l)
            .unwrap_or("UTF-8")
            .to_string();
        let sms_summary = ui["sms_default_smsc"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("使用模组短信中心")
            .to_string();

        let tools_row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(16.))
            .children(
                [
                    ("frame_builder", "帧构造器"),
                    ("codec", "编解码"),
                    ("sms", "短信 PDU"),
                ]
                .into_iter()
                .map(|(key, label)| {
                    let visible = !hidden_tools.iter().any(|v| v == key);
                    check_label_row(
                        SharedString::from(format!("tool-vis-{key}")),
                        label,
                        false,
                        visible,
                        p,
                        cx.listener(move |s, _, _, cx| {
                            let mut list = s.draft.current["ui"]["hidden_data_tools"]
                                .as_array()
                                .cloned()
                                .unwrap_or_default();
                            if visible {
                                list.push(json!(key));
                            } else {
                                list.retain(|k| k != key);
                            }
                            s.set("/ui/hidden_data_tools", json!(list), cx);
                        }),
                    )
                }),
            )
            .into_any_element();

        let fill_open = self.is_section_open("data-fill");
        let cksum_open = self.is_section_open("data-cksum");
        let codec_def_open = self.is_section_open("codec-def");
        let codec_ops_open = self.is_section_open("codec-ops");
        let sms_def_open = self.is_section_open("sms-def");

        let fill_body = fill_open.then(|| {
            self.two_col_checks(
                "/ui/hidden_data_fill_patterns",
                SOURCES,
                |k| k == "content",
                p,
                cx,
            )
        });
        let cksum_body = cksum_open.then(|| {
            self.two_col_checks(
                "/ui/hidden_checksum_algorithms",
                CHECKSUM,
                |k| k == "none",
                p,
                cx,
            )
        });
        let codec_def_body = codec_def_open.then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .text_size(px(13.))
                        .child("默认文本编码"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.selects["/ui/codec_default_encoding"].clone()),
                )
                .into_any_element()
        });
        let codec_ops_body = codec_ops_open.then(|| {
            self.two_col_checks(
                "/ui/hidden_codec_operations",
                OPS,
                |k| matches!(k, "text_to_hex" | "hex_to_text"),
                p,
                cx,
            )
        });
        let sms_def_body = sms_def_open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(13.)).child("默认短信中心号码"))
                        .child(self.wrap_input_ctx(
                            &self.fields["/ui/sms_default_smsc"],
                            white_input(&self.fields["/ui/sms_default_smsc"], p).w_full(),
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .w(px(96.))
                                .flex_shrink_0()
                                .text_size(px(13.))
                                .child("默认短信编码"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.selects["/ui/sms_default_encoding"].clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .w(px(96.))
                                .flex_shrink_0()
                                .text_size(px(13.))
                                .child("默认有效期"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.selects["/ui/sms_default_validity_period"].clone()),
                        ),
                )
                .into_any_element()
        });

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(ext_subpage_header(
                "数据处理",
                Some(self.help(
                    "ext-data",
                    false,
                    "数据处理",
                    "关闭后隐藏数据处理入口，已填写的内容、配置和模板仍会保留。",
                    p,
                    cx,
                )),
                None,
                p,
                cx.listener(|s, _, _, cx| s.navigate_ext_list(cx)),
            ))
            .child(settings_group(
                "显示模块",
                false,
                GroupVariant::Padded,
                None,
                None,
                vec![tools_row],
                p,
            ))
            .child(settings_group(
                "帧构造器选项",
                false,
                GroupVariant::Rows,
                None,
                None,
                vec![
                    collapsible_row(
                        "data-fill",
                        "数据域生成方式",
                        fill_summary,
                        fill_open,
                        None,
                        p,
                        cx.listener(|s, _, _, cx| s.toggle_section("data-fill", cx)),
                        fill_body,
                    )
                    .into_any_element(),
                    collapsible_row(
                        "data-cksum",
                        "校验算法",
                        cksum_summary,
                        cksum_open,
                        None,
                        p,
                        cx.listener(|s, _, _, cx| s.toggle_section("data-cksum", cx)),
                        cksum_body,
                    )
                    .into_any_element(),
                ],
                p,
            ))
            .child(settings_group(
                "编解码选项",
                false,
                GroupVariant::Rows,
                None,
                None,
                vec![
                    collapsible_row(
                        "codec-def",
                        "默认参数",
                        codec_enc_label,
                        codec_def_open,
                        Some(self.help(
                            "codec-def",
                            false,
                            "默认参数",
                            "首次使用时生效；已有草稿可在工具中点击“使用默认编码”。",
                            p,
                            cx,
                        )),
                        p,
                        cx.listener(|s, _, _, cx| s.toggle_section("codec-def", cx)),
                        codec_def_body,
                    )
                    .into_any_element(),
                    collapsible_row(
                        "codec-ops",
                        "处理方式",
                        ops_summary,
                        codec_ops_open,
                        None,
                        p,
                        cx.listener(|s, _, _, cx| s.toggle_section("codec-ops", cx)),
                        codec_ops_body,
                    )
                    .into_any_element(),
                ],
                p,
            ))
            .child(settings_group(
                "短信选项",
                false,
                GroupVariant::Rows,
                None,
                None,
                vec![collapsible_row(
                    "sms-def",
                    "默认参数",
                    sms_summary,
                    sms_def_open,
                    Some(self.help(
                        "sms-def",
                        false,
                        "默认参数",
                        "首次使用或点击“恢复默认参数”时采用这些设置，不覆盖正在编辑的内容。",
                        p,
                        cx,
                    )),
                    p,
                    cx.listener(|s, _, _, cx| s.toggle_section("sms-def", cx)),
                    sms_def_body,
                )
                .into_any_element()],
                p,
            ))
    }

    fn knowledge(&mut self, test: bool, doc: Option<i64>, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let core = hub.core.clone();
        let url = self.draft.current["command_index"]["base_url"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned();
        let key = self.fields["key"].read(cx).value().trim().to_owned();
        if self.clear_key || (url != hub.settings.command_index.base_url && key.is_empty()) {
            self.kb_refresh_msg = Some((
                true,
                "知识库地址或密钥已变更。请先应用设置，或同时填写临时地址和密钥。".into(),
            ));
            cx.notify();
            return;
        }
        if self.busy {
            return;
        }
        self.busy = true;
        self.kb_refresh_msg = Some((
            false,
            if test {
                "正在测试连接…".into()
            } else {
                "正在刷新指令库…".into()
            },
        ));
        cx.notify();
        let rt = core.runtime.clone();
        let handle = rt.spawn(async move {
            if test {
                return command_index::command_index_test_connection(core, url, key).await;
            }
            if let Some(id) = doc {
                let result = command_index::command_index_refresh_doc(core, url, key, id).await?;
                Ok(format!("{} · {} 条指令", result.title, result.cmd_count))
            } else {
                let result = command_index::command_index_refresh(core, url, key).await?;
                if !result.failed.is_empty() {
                    return Err(format!("部分手册刷新失败：{}", result.failed.join("、")));
                }
                Ok(format!(
                    "刷新 {} 本，沿用 {} 本，共 {} 条指令",
                    result.refreshed, result.skipped, result.cmd_count
                ))
            }
        });
        cx.spawn(async move |this, cx| {
            let res = handle.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.kb_refresh_msg = Some(match res {
                    Ok(msg) => (false, msg),
                    Err(err) => (true, err),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn manual_options(&self, p: &crate::theme::NeoPalette, cx: &Context<Self>) -> Div {
        use neoserial_core::config::secret::KeyState;
        let hub = self.hub.read(cx);
        let ci = &self.draft.current["command_index"];
        let show_tab = self.draft.current["ui"]["show_suggest_tab"]
            .as_bool()
            .unwrap_or(true);
        let ignore_at = ci["suggest_ignore_at_prefix"].as_bool().unwrap_or(true);
        let min_chars = ci["suggest_min_chars"].as_u64().unwrap_or(2) as usize;
        let max_manual = ci["suggest_max_manual"].as_u64().unwrap_or(10);
        let max_history = ci["suggest_max_history"].as_u64().unwrap_or(5);
        let history_limit = ci["history_limit"].as_u64().unwrap_or(200);
        let auto_refresh = ci["auto_refresh"].as_bool().unwrap_or(true);
        let stored_base = !ci["base_url"].as_str().unwrap_or("").trim().is_empty();
        let has_base = stored_base || self.credentials.builtin_base_url;
        let has_key = !self.clear_key
            && (self.key_edited
                || self.credentials.user_key == KeyState::Set
                || self.credentials.builtin_api_key);
        let can_refresh = has_base && has_key;

        let kb_summary = if !has_base || !has_key {
            "未配置"
        } else if stored_base {
            "已配置"
        } else {
            "已内置"
        };

        let ready_docs = hub
            .manuals
            .documents
            .iter()
            .filter(|d| d.cmd_status == "done")
            .count();
        let disabled = ci["disabled_doc_ids"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let selected_docs = hub
            .manuals
            .documents
            .iter()
            .filter(|d| d.cmd_status == "done" && !disabled.contains(&json!(d.id)))
            .count();
        let manual_summary = format!("已选 {selected_docs}/{ready_docs}");
        let behavior_summary = format!(
            "{}≥{min_chars} 字符 · 手册 {max_manual} / 历史 {max_history}",
            if ignore_at { "忽略 AT+ · " } else { "" }
        );
        let history_summary = format!(
            "已记录 {} 条 · 上限 {history_limit}",
            hub.send_history.len()
        );

        let desc_el = if let Some((is_err, ref msg)) = self.kb_refresh_msg {
            div()
                .text_color(if is_err { p.error } else { p.muted_foreground })
                .child(msg.clone())
                .into_any_element()
        } else if self.credentials.user_key == KeyState::Undecryptable {
            div()
                .text_color(p.error)
                .child("已存的知识库 Key 解不开,请在下面重新填写。")
                .into_any_element()
        } else if !has_base || !has_key {
            div()
                .child("填写地址和 API Key 后可刷新;未配置时联想只用发送历史。")
                .into_any_element()
        } else if let Some(fetched) = hub.manuals.fetched_at.as_deref().filter(|s| !s.is_empty()) {
            div()
                .child(format!(
                    "上次更新 {fetched} · {ready_docs} 本手册 · {} 条指令",
                    hub.manuals.command_count
                ))
                .into_any_element()
        } else {
            div()
                .child("尚未拉取过,点\"刷新指令库\"。")
                .into_any_element()
        };

        let key_hint = if self.clear_key {
            "应用后清除当前用户密钥"
        } else {
            match self.credentials.user_key {
                KeyState::Undecryptable => "已存的 Key 解不开(换了 Windows 用户或机器),请重新填写",
                KeyState::Set => "已保存一个 Key(加密存放,不显示);填新值可替换",
                KeyState::Unset if self.credentials.builtin_api_key => "使用内置 Key,填了才覆盖",
                KeyState::Unset => "知识库管理员给的 X-API-Key",
            }
        };

        let kb_open = self.is_section_open("kb-server");
        let manuals_open = self.is_section_open("kb-manuals");
        let beh_open = self.is_section_open("suggest-beh");
        let hist_open = self.is_section_open("suggest-hist");

        let kb_body = kb_open.then(|| {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .mb(px(12.))
                        .child(
                            div()
                                .w(px(64.))
                                .flex_shrink_0()
                                .text_size(px(13.))
                                .child("地址"),
                        )
                        .child(
                            self.wrap_input_ctx(
                                &self.fields["/command_index/base_url"],
                                white_input(&self.fields["/command_index/base_url"], p).w_full(),
                                cx,
                            )
                            .flex_1(),
                        )
                        .child(icon_ghost_btn(
                            "test-kb",
                            "icons/plug.svg",
                            14.0,
                            28.,
                            28.,
                            !can_refresh || self.busy,
                            p,
                            cx.listener(|s, _, _, cx| s.knowledge(true, None, cx)),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .mb(px(4.))
                        .child(
                            div()
                                .w(px(64.))
                                .flex_shrink_0()
                                .text_size(px(13.))
                                .child("API Key"),
                        )
                        .child(
                            self.wrap_input_ctx(
                                &self.fields["key"],
                                white_input(&self.fields["key"], p).w_full(),
                                cx,
                            )
                            .flex_1(),
                        )
                        .child(icon_ghost_btn(
                            "toggle-key-vis",
                            if self.show_api_key {
                                "icons/eye-off.svg"
                            } else {
                                "icons/eye.svg"
                            },
                            14.0,
                            28.,
                            28.,
                            false,
                            p,
                            cx.listener(|s, _, w, cx| {
                                s.show_api_key = !s.show_api_key;
                                let masked = !s.show_api_key;
                                s.fields["key"].update(cx, |i, cx| i.set_masked(masked, w, cx));
                                cx.notify();
                            }),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .mb(px(12.))
                        .text_size(px(12.))
                        .text_color(if self.credentials.user_key == KeyState::Undecryptable {
                            p.warning
                        } else {
                            p.muted_foreground
                        })
                        .child(div().flex_1().min_w_0().child(key_hint))
                        .when(
                            self.credentials.user_key != KeyState::Unset || self.clear_key,
                            |r| {
                                r.child(btn_ghost(
                                    "forget-key",
                                    if self.clear_key {
                                        "撤销清除"
                                    } else {
                                        "清除"
                                    },
                                    false,
                                    24.,
                                    8.,
                                    12.,
                                    p,
                                    cx.listener(|s, _, w, cx| {
                                        s.fields["key"].update(cx, |i, cx| i.set_value("", w, cx));
                                        s.key_edited = false;
                                        s.clear_key = !s.clear_key;
                                        cx.notify();
                                    }),
                                ))
                            },
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .child(check_label_row(
                            "kb-auto-refresh",
                            "启动时自动刷新",
                            false,
                            auto_refresh,
                            p,
                            cx.listener(move |s, _, _, cx| {
                                s.set("/command_index/auto_refresh", json!(!auto_refresh), cx);
                            }),
                        ))
                        .child(div().flex_1())
                        .child(btn_secondary(
                            "refresh-kb",
                            if self.busy {
                                "刷新中…"
                            } else {
                                "刷新指令库"
                            },
                            None,
                            None,
                            !can_refresh || self.busy,
                            30.,
                            14.,
                            13.,
                            false,
                            p,
                            cx.listener(|s, _, _, cx| s.knowledge(false, None, cx)),
                        )),
                )
                .into_any_element()
        });

        let mut kb_rows = vec![collapsible_row(
            "kb-server",
            "知识库服务器",
            kb_summary.into(),
            kb_open,
            None,
            p,
            cx.listener(|s, _, _, cx| s.toggle_section("kb-server", cx)),
            kb_body,
        )
        .into_any_element()];

        if !hub.manuals.documents.is_empty() {
            let manuals_body = manuals_open.then(|| {
                let has_groups = hub
                    .manuals
                    .documents
                    .iter()
                    .any(|d| !d.group_names.is_empty());
                let mut grouped: std::collections::BTreeMap<
                    String,
                    Vec<(
                        usize,
                        &neoserial_core::config::command_index::ManualDocument,
                    )>,
                > = std::collections::BTreeMap::new();
                for (i, doc) in hub.manuals.documents.iter().enumerate() {
                    if !has_groups {
                        grouped.entry(String::new()).or_default().push((i, doc));
                    } else if doc.group_names.is_empty() {
                        grouped.entry("未分组".into()).or_default().push((i, doc));
                    } else {
                        for g in &doc.group_names {
                            grouped.entry(g.clone()).or_default().push((i, doc));
                        }
                    }
                }
                let doc_row =
                    |key_id: usize, doc: &neoserial_core::config::command_index::ManualDocument| {
                        let id = doc.id;
                        let ready = doc.cmd_status == "done";
                        let on = ready && !disabled.contains(&json!(id));
                        let status_cn =
                            crate::views::command_detail::localize_cmd_status(&doc.cmd_status);
                        let meta = if ready {
                            format!("({} 条指令)", doc.cmd_count)
                        } else {
                            status_cn.to_string()
                        };
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child(neo_checkbox(
                                ("doc-chk", key_id),
                                on,
                                !ready,
                                p,
                                cx.listener(move |s, _, _, cx| {
                                    let path = "/command_index/disabled_doc_ids";
                                    let mut ids = s
                                        .draft
                                        .current
                                        .pointer(path)
                                        .and_then(Value::as_array)
                                        .cloned()
                                        .unwrap_or_default();
                                    if on {
                                        ids.push(json!(id));
                                    } else {
                                        ids.retain(|v| v.as_i64() != Some(id));
                                    }
                                    s.set(path, json!(ids), cx);
                                }),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.))
                                    .when(!ready, |el| el.opacity(0.5))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(13.))
                                            .text_color(p.foreground)
                                            .child(doc.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(12.))
                                            .text_color(p.muted_foreground)
                                            .child(meta),
                                    ),
                            )
                            .child(icon_ghost_btn(
                                ("doc-refresh", key_id),
                                "icons/refresh-cw.svg",
                                13.0,
                                24.,
                                24.,
                                !can_refresh || self.busy,
                                p,
                                cx.listener(move |s, _, _, cx| s.knowledge(false, Some(id), cx)),
                            ))
                    };

                let mut list = div().flex().flex_col().gap(px(6.));
                for (g_idx, (group_name, group_docs)) in grouped.into_iter().enumerate() {
                    if !group_name.is_empty() {
                        let expanded = self.expanded_doc_groups.contains(&group_name);
                        let done_ids: Vec<i64> = group_docs
                            .iter()
                            .filter(|(_, d)| d.cmd_status == "done")
                            .map(|(_, d)| d.id)
                            .collect();
                        let checked_cnt = done_ids
                            .iter()
                            .filter(|id| !disabled.contains(&json!(id)))
                            .count();
                        let all_on = !done_ids.is_empty() && checked_cnt == done_ids.len();
                        let g_key = group_name.clone();
                        list = list.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.))
                                .child(neo_checkbox(
                                    ("doc-grp-chk", g_idx),
                                    all_on,
                                    done_ids.is_empty(),
                                    p,
                                    cx.listener(move |s, _, _, cx| {
                                        let path = "/command_index/disabled_doc_ids";
                                        let mut ids = s
                                            .draft
                                            .current
                                            .pointer(path)
                                            .and_then(Value::as_array)
                                            .cloned()
                                            .unwrap_or_default();
                                        if all_on {
                                            for id in &done_ids {
                                                if !ids.contains(&json!(id)) {
                                                    ids.push(json!(id));
                                                }
                                            }
                                        } else {
                                            ids.retain(|v| {
                                                v.as_i64().is_none_or(|x| !done_ids.contains(&x))
                                            });
                                        }
                                        s.set(path, json!(ids), cx);
                                    }),
                                ))
                                .child(
                                    div()
                                        .id(("doc-grp-fold", g_idx))
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.))
                                        .cursor(CursorStyle::PointingHand)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |s, _, _, cx| {
                                                if !s.expanded_doc_groups.remove(&g_key) {
                                                    s.expanded_doc_groups.insert(g_key.clone());
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child(neo_icon(
                                            if expanded {
                                                "icons/chevron-down.svg"
                                            } else {
                                                "icons/chevron-right.svg"
                                            },
                                            13.0,
                                            p.muted_foreground,
                                        ))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.foreground)
                                                .child(group_name),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(12.))
                                                .text_color(p.muted_foreground)
                                                .child(if checked_cnt == 0 && all_on {
                                                    "无已提取手册".into()
                                                } else {
                                                    format!("{checked_cnt}/{}", group_docs.len())
                                                }),
                                        ),
                                ),
                        );
                        if !expanded {
                            continue;
                        }
                        let mut indented = div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .ml(px(6.))
                            .pl(px(8.))
                            .border_l_1()
                            .border_color(p.border_subtle);
                        for (i, doc) in group_docs {
                            indented = indented.child(doc_row(g_idx * 10_000 + i, doc));
                        }
                        list = list.child(indented);
                    } else {
                        for (i, doc) in group_docs {
                            list = list.child(doc_row(i, doc));
                        }
                    }
                }
                div()
                    .id("kb-docs-scroll")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .px(px(6.))
                    .py(px(6.))
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(p.radius))
                    .child(list)
                    .into_any_element()
            });
            kb_rows.push(
                collapsible_row(
                    "kb-manuals",
                    "参与联想的手册",
                    manual_summary,
                    manuals_open,
                    None,
                    p,
                    cx.listener(|s, _, _, cx| s.toggle_section("kb-manuals", cx)),
                    manuals_body,
                )
                .into_any_element(),
            );
        }

        let beh_body = Some({
            let sample_prefix = "MIPLCREATE";
            let sample = format!(
                "AT+{}",
                &sample_prefix[..min_chars.min(sample_prefix.len())]
            );
            let sample_short = &sample[..sample.len().saturating_sub(1)];
            let min_hint = if ignore_at {
                format!(
                    "去掉 AT/AT+/AT& 前缀后够 {min_chars} 个字符才弹：{sample} 弹，{sample_short} 不弹。"
                )
            } else {
                format!("按输入的字符数算：输满 {min_chars} 个字符就弹（AT、AT+ 也算）。")
            };
            div()
                .flex()
                .flex_col()
                .child(
                    div().mb(px(12.)).child(switch_row(
                        "sw-ignore-at",
                        "算长度时忽略 AT+ 前缀",
                        ignore_at,
                        false,
                        None,
                        p,
                        cx.listener(move |s, _, _, cx| {
                            s.set("/command_index/suggest_ignore_at_prefix", json!(!ignore_at), cx)
                        }),
                    )),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .mb(px(8.))
                        .child(div().w(px(80.)).flex_shrink_0().text_size(px(13.)).child("最少输入"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Slider::new(&self.sliders["/command_index/suggest_min_chars"])),
                        )
                        .child(
                            div()
                                .w(px(52.))
                                .flex_shrink_0()
                                .flex()
                                .justify_center()
                                .text_size(px(13.))
                                .text_color(p.muted_foreground)
                                .child(format!("{min_chars} 字符")),
                        ),
                )
                .child(
                    div()
                        .mb(px(16.))
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.muted_foreground)
                        .child(min_hint),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .mb(px(12.))
                        .child(div().w(px(80.)).flex_shrink_0().text_size(px(13.)).child("手册指令"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Slider::new(&self.sliders["/command_index/suggest_max_manual"])),
                        )
                        .child(
                            div()
                                .w(px(52.))
                                .flex_shrink_0()
                                .flex()
                                .justify_center()
                                .text_size(px(13.))
                                .text_color(p.muted_foreground)
                                .child(format!("{max_manual} 条")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .mb(px(8.))
                        .child(div().w(px(80.)).flex_shrink_0().text_size(px(13.)).child("发送历史"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Slider::new(&self.sliders["/command_index/suggest_max_history"])),
                        )
                        .child(
                            div()
                                .w(px(52.))
                                .flex_shrink_0()
                                .flex()
                                .justify_center()
                                .text_size(px(13.))
                                .text_color(p.muted_foreground)
                                .child(format!("{max_history} 条")),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.muted_foreground)
                        .child("两类各自限量,历史再多也挤不掉手册卡片;被挡住的条数会显示在弹层顶部。历史上限设 0 = 联想里不出历史;空输入按 ↑ 翻历史不受此限。"),
                )
                .into_any_element()
        });

        let hist_body = Some({
            let empty = hub.send_history.is_empty();
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .mb(px(12.))
                        .child(
                            div()
                                .w(px(80.))
                                .flex_shrink_0()
                                .text_size(px(13.))
                                .child("留存上限"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Slider::new(&self.sliders["/command_index/history_limit"])),
                        )
                        .child(
                            div()
                                .w(px(56.))
                                .flex_shrink_0()
                                .flex()
                                .justify_center()
                                .text_size(px(13.))
                                .text_color(p.muted_foreground)
                                .child(format!("{history_limit} 条")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.muted_foreground)
                                .child(format!("已记录 {} 条", hub.send_history.len())),
                        )
                        .child(div().flex_1())
                        .child(btn_secondary(
                            "clear-history",
                            if self.history_cleared {
                                "已清空"
                            } else {
                                "清空"
                            },
                            None,
                            None,
                            self.busy || empty,
                            30.,
                            14.,
                            13.,
                            false,
                            p,
                            cx.listener(|s, _, _, cx| {
                                let core = s.hub.read(cx).core.clone();
                                if s.busy {
                                    return;
                                }
                                s.busy = true;
                                cx.notify();
                                let rt = core.runtime.clone();
                                let handle = rt.spawn(async move {
                                    command_index::send_history_clear(core).await
                                });
                                cx.spawn(async move |this, cx| {
                                    let res =
                                        handle.await.map_err(|e| e.to_string()).and_then(|r| r);
                                    let _ = this.update(cx, |s, cx| {
                                        s.busy = false;
                                        match res {
                                            Ok(()) => s.mark_history_cleared(cx),
                                            Err(e) => {
                                                s.status = Some(Err(e));
                                                cx.notify();
                                            }
                                        }
                                    });
                                })
                                .detach();
                            }),
                        )),
                )
                .into_any_element()
        });

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(ext_subpage_header(
                "指令联想",
                Some(self.help(
                    "ext-suggest",
                    false,
                    "指令联想",
                    "输入指令时显示知识库手册和发送历史候选，手册包含语法、参数与示例。",
                    p,
                    cx,
                )),
                None,
                p,
                cx.listener(|s, _, _, cx| s.navigate_ext_list(cx)),
            ))
            .child(
                div()
                    .mt(px(12.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(p.radius))
                    .border_1()
                    .border_color(p.border)
                    .child(switch_row(
                        "sw-suggest-tab",
                        "显示指令查询标签页",
                        show_tab,
                        false,
                        None,
                        p,
                        cx.listener(move |s, _, _, cx| s.set("/ui/show_suggest_tab", json!(!show_tab), cx)),
                    )),
            )
            .child(settings_group(
                "知识库",
                false,
                GroupVariant::Rows,
                None,
                Some(desc_el),
                kb_rows,
                p,
            ))
            .child(settings_group(
                "联想与历史",
                false,
                GroupVariant::Rows,
                None,
                None,
                vec![
                    collapsible_row(
                        "suggest-beh",
                        "联想行为",
                        behavior_summary,
                        beh_open,
                        Some(self.help(
                            "suggest-beh",
                            false,
                            "联想行为",
                            "↑ 进列表并选中最佳候选,继续 ↑ 向上翻;Tab / 有高亮时回车 = 填入,Esc 收起;无高亮时回车照旧发送。",
                            p,
                            cx,
                        )),
                        p,
                        cx.listener(|s, _, _, cx| s.toggle_section("suggest-beh", cx)),
                        beh_body,
                    )
                    .into_any_element(),
                    collapsible_row(
                        "suggest-hist",
                        "发送历史",
                        history_summary,
                        hist_open,
                        None,
                        p,
                        cx.listener(|s, _, _, cx| s.toggle_section("suggest-hist", cx)),
                        hist_body,
                    )
                    .into_any_element(),
                ],
                p,
            ))
    }

    fn mcp(&self, p: &crate::theme::NeoPalette, cx: &Context<Self>) -> Div {
        let hub = self.hub.read(cx);
        let show_mcp_tab = self.draft.current["ui"]["show_mcp_tab"]
            .as_bool()
            .unwrap_or(true);
        let keep_running = self.draft.current["ui"]["background_mode"]
            .as_bool()
            .unwrap_or(false);
        let mcp_policy_enabled = hub.core.policy.mcp_enabled;
        let mcp_auto_start = self.draft.current["mcp"]["auto_start"]
            .as_bool()
            .unwrap_or(true);
        let port_edited =
            self.draft.current["mcp"]["port"].as_u64() != Some(u64::from(hub.settings.mcp.port));
        let status_res = neoserial_core::get_mcp_status(&hub.core);
        let endpoint = status_res
            .as_ref()
            .ok()
            .and_then(|s| mcp_endpoint(s.running, s.port));

        let failure = status_res.as_ref().ok().and_then(|s| s.error.clone());
        let running = endpoint.is_some();
        let setup_top = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(if self.mcp_status_err.is_some() || failure.is_some() {
                        p.error
                    } else {
                        p.muted_foreground
                    })
                    .child(if let Some(ref e) = self.mcp_status_err {
                        e.clone()
                    } else if endpoint.is_some() {
                        "服务运行中 · Streamable HTTP · 仅本机".into()
                    } else if !mcp_policy_enabled {
                        "当前运行策略已禁用 MCP 服务。".into()
                    } else {
                        failure
                            .clone()
                            .unwrap_or_else(|| "服务未运行。可在此启动本次服务。".into())
                    }),
            )
            .child(btn_secondary(
                "mcp-refresh-status",
                "刷新状态",
                None,
                None,
                self.busy,
                32.,
                12.,
                12.,
                false,
                p,
                cx.listener(|s, _, _, cx| {
                    s.mcp_check_msg = None;
                    s.mcp_status_err = neoserial_core::get_mcp_status(&s.hub.read(cx).core)
                        .err()
                        .map(|e| format!("读取服务状态失败：{e}"));
                    cx.notify();
                }),
            ));

        let controls = div()
            .mt(px(8.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(p.muted_foreground)
                    .child(if port_edited {
                        "请先应用端口修改。"
                    } else {
                        "停止服务会断开 Agent 会话，串口连接和启动偏好保持不变。"
                    }),
            )
            .child(btn_secondary(
                "toggle-mcp-service",
                if running {
                    "停止服务"
                } else if failure.is_some() {
                    "重新尝试启动"
                } else {
                    "启动服务"
                },
                None,
                None,
                self.busy || !mcp_policy_enabled || (!running && port_edited),
                32.,
                12.,
                12.,
                false,
                p,
                cx.listener(move |s, _, _, cx| {
                    let core = s.hub.read(cx).core.clone();
                    let runtime = core.runtime.clone();
                    s.busy = true;
                    s.mcp_status_err = None;
                    s.mcp_check_msg = None;
                    cx.notify();
                    cx.spawn(async move |this, cx| {
                        let result = runtime
                            .spawn_blocking(move || {
                                neoserial_core::set_mcp_running(&core, !running)
                            })
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|v| v);
                        let _ = this.update(cx, |s, cx| {
                            s.busy = false;
                            s.mcp_status_err = result.err();
                            cx.notify();
                        });
                    })
                    .detach();
                }),
            ));
        let mut setup_children = vec![setup_top.into_any_element(), controls.into_any_element()];

        if let Some(url) = endpoint {
            let guide = mcp_setup_guide(self.client, self.scope, &url);
            let show_scope = self.client != McpClient::Generic;
            let url_copy = url.clone();
            let docs_url = guide.docs.clone();
            let first_is_merge = guide.blocks.first().is_some_and(|b| b.merge);
            let copied_key = self.copied_key;

            let mut form = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .mt(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(64.))
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(p.muted_foreground)
                                .child("服务地址"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(32.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.background_input)
                                .font_family("Consolas")
                                .text_size(px(12.))
                                .text_color(p.foreground)
                                .child(url),
                        )
                        .child(btn_secondary(
                            "mcp-copy-url",
                            if copied_key == Some("mcp-addr") {
                                "已复制"
                            } else {
                                "复制地址"
                            },
                            None,
                            None,
                            false,
                            32.,
                            12.,
                            12.,
                            false,
                            p,
                            cx.listener(move |s, _, _, cx| {
                                s.copy_with_feedback("mcp-addr", url_copy.clone(), cx);
                            }),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(64.))
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(p.muted_foreground)
                                .child("客户端"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.selects["mcp_client"].clone()),
                        ),
                );

            if show_scope {
                form = form.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(64.))
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(p.muted_foreground)
                                .child("生效范围"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.selects["mcp_scope"].clone()),
                        ),
                );
            }

            form = form.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(p.muted_foreground)
                            .child("连接自检"),
                    )
                    .child(btn_secondary(
                        "mcp-test",
                        if self.busy {
                            "自检中…"
                        } else {
                            "本机服务自检"
                        },
                        None,
                        None,
                        self.busy,
                        32.,
                        12.,
                        12.,
                        false,
                        p,
                        cx.listener(|s, _, _, cx| {
                            if s.busy {
                                return;
                            }
                            let core = s.hub.read(cx).core.clone();
                            s.busy = true;
                            s.mcp_check_msg = None;
                            cx.notify();
                            let rt = core.runtime.clone();
                            let handle = rt.spawn(async move {
                                neoserial_core::mcp::diagnostics::check_mcp_connection(&core).await
                            });
                            cx.spawn(async move |this, cx| {
                                let res = handle.await.map_err(|e| e.to_string()).and_then(|r| r);
                                let _ = this.update(cx, |s, cx| {
                                    s.busy = false;
                                    s.mcp_check_msg = Some(match res {
                                        Ok(r) => (
                                            false,
                                            format!(
                                                "本机服务正常 · {} 个工具可读取。客户端是否接入请在客户端确认。",
                                                r.tool_count
                                            ),
                                        ),
                                        Err(e) => (true, format!("自检失败：{e}")),
                                    });
                                    cx.notify();
                                });
                            })
                            .detach();
                        }),
                    ))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted_foreground)
                            .child("检查协议与工具列表，不操作串口。"),
                    ),
            );

            if let Some((failed, ref msg)) = self.mcp_check_msg {
                form = form.child(
                    div()
                        .text_size(px(12.))
                        .text_color(if failed { p.error } else { p.primary })
                        .child(msg.clone()),
                );
            }
            setup_children.push(form.into_any_element());

            let render_block = |block: &neoserial_core::ui_logic::mcp_setup::SetupBlock,
                                idx: usize| {
                let copy_id: &'static str = match idx {
                    0 => "mcp-blk-0",
                    1 => "mcp-blk-1",
                    _ => "mcp-blk-n",
                };
                let code = block.code.clone();
                let is_copied = copied_key == Some(copy_id);
                let primary = p.primary;
                div()
                    .flex()
                    .flex_col()
                    .mt(px(8.))
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(p.muted_foreground)
                            .child(format!(
                                "{}{}",
                                if block.merge {
                                    "配置位置："
                                } else {
                                    "执行位置："
                                },
                                block.location
                            )),
                    )
                    .when(block.merge, |el| {
                        el.child(
                            div()
                                .mt(px(4.))
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(p.muted_foreground)
                                .child("将以下内容合并到现有配置，保留其他服务；已有 neoserial 时更新该项，不要覆盖整个文件。"),
                        )
                    })
                    .child(
                        div()
                            .mt(px(8.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(p.border)
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .px(px(8.))
                                    .py(px(4.))
                                    .bg(p.overlay_hover)
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(p.muted_foreground)
                                            .child(block.label.clone()),
                                    )
                                    .child(
                                        div()
                                            .id(("mcp-copy", idx))
                                            .px(px(4.))
                                            .py(px(2.))
                                            .text_size(px(12.))
                                            .text_color(if is_copied {
                                                primary
                                            } else {
                                                p.foreground
                                            })
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(move |s| s.text_color(primary))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |s, _, _, cx| {
                                                    s.copy_with_feedback(copy_id, code.clone(), cx);
                                                }),
                                            )
                                            .child(if is_copied { "已复制" } else { "复制" }),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .p(px(8.))
                                    .bg(p.background_input)
                                    .font_family("Consolas")
                                    .text_size(px(12.))
                                    .line_height(px(20.))
                                    .text_color(p.foreground)
                                    .child(block.code.clone()),
                            ),
                    )
            };

            let step_heading = |num: &'static str, title: &'static str| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .mb(px(8.))
                    .child(
                        div()
                            .w(px(20.))
                            .h(px(20.))
                            .rounded(px(10.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(p.overlay_hover)
                            .text_size(px(12.))
                            .text_color(p.primary)
                            .child(num),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.foreground)
                            .child(title),
                    )
            };

            let mut step1 = div()
                .flex()
                .flex_col()
                .mt(px(16.))
                .pt(px(12.))
                .border_t_1()
                .border_color(p.border)
                .child(step_heading("1", "添加到客户端"))
                .child(
                    div().text_size(px(12.)).line_height(px(18.)).text_color(p.muted_foreground)
                        .child("两版默认共用 neoserial 和 34594 端口。已配置该地址的客户端无需重复添加。"),
                )
                .when(!first_is_merge, |el| {
                    el.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(p.muted_foreground)
                            .child(guide.instructions.clone()),
                    )
                })
                .when(
                    self.client == McpClient::Codex && self.scope == McpScope::Project,
                    |el| {
                        el.child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(p.muted_foreground)
                                .child("需先在 Codex 中信任该项目，项目配置才会生效。"),
                        )
                    },
                );
            if let Some(first) = guide.blocks.first() {
                step1 = step1.child(render_block(first, 0));
            }
            if guide.blocks.len() > 1 {
                let alt_open = self.show_mcp_alt;
                let alt_body = Some({
                    let mut list = div().flex().flex_col().child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted_foreground)
                            .child("与上方命令二选一，无需重复配置。"),
                    );
                    for (offset, b) in guide.blocks[1..].iter().enumerate() {
                        list = list.child(render_block(b, offset + 1));
                    }
                    list.into_any_element()
                });
                step1 = step1.child(div().mt(px(8.)).child(collapsible_inline(
                    "mcp-alt",
                    "手动配置（替代命令）",
                    alt_open,
                    p,
                    cx.listener(|s, _, _, cx| {
                        s.show_mcp_alt = !s.show_mcp_alt;
                        cx.notify();
                    }),
                    alt_body,
                )));
            }
            setup_children.push(step1.into_any_element());

            let step2 = div()
                .flex()
                .flex_col()
                .mt(px(16.))
                .pt(px(12.))
                .border_t_1()
                .border_color(p.border)
                .child(step_heading("2", "验证接入"))
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.foreground)
                        .child(guide.verification.clone()),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .p(px(8.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .mb(px(4.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(p.muted_foreground)
                                        .child("在客户端对话中发送"),
                                )
                                .child(
                                    div()
                                        .id("mcp-verify")
                                        .text_size(px(12.))
                                        .text_color(p.primary)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.underline())
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|s, _, _, cx| {
                                                s.copy_with_feedback(
                                                    "mcp-verify",
                                                    MCP_VERIFY_PROMPT.into(),
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(if copied_key == Some("mcp-verify") {
                                            "已复制"
                                        } else {
                                            "复制验证提示词"
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(p.foreground)
                                .child(MCP_VERIFY_PROMPT),
                        ),
                );
            setup_children.push(step2.into_any_element());

            let trouble_open = self.mcp_troubleshoot_open;
            let trouble_body = Some({
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(p.muted_foreground)
                    .child(guide.notes.clone())
                    .child("本机自检通过，客户端仍连不上：自检仅验证 NeoSerial 的服务，不会替客户端注册配置。请核对配置位置、生效范围，再按上方步骤验证。")
                    .child("端口变化：请使用上方当前服务地址，更新客户端中的旧地址。")
                    .child("WSL、容器或远程环境：当前地址用于本机接入；需先确认客户端能够访问 NeoSerial 所在电脑的服务。")
                    .into_any_element()
            });
            setup_children.push(
                div()
                    .mt(px(12.))
                    .child(collapsible_inline(
                        "mcp-troubleshoot",
                        "接入遇到问题？",
                        trouble_open,
                        p,
                        cx.listener(|s, _, _, cx| {
                            s.mcp_troubleshoot_open = !s.mcp_troubleshoot_open;
                            cx.notify();
                        }),
                        trouble_body,
                    ))
                    .into_any_element(),
            );
            if !docs_url.is_empty() {
                setup_children.push(
                    div()
                        .id("mcp-official-docs")
                        .mt(px(8.))
                        .self_start()
                        .text_size(px(12.))
                        .text_color(p.primary)
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.underline())
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.open_url(&docs_url);
                        })
                        .child("查看官方接入说明 ↗")
                        .into_any_element(),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(ext_subpage_header(
                "MCP 服务",
                Some(self.help(
                    "ext-mcp",
                    false,
                    "MCP 服务",
                    "支持 MCP Streamable HTTP 的客户端可接入并操作串口。",
                    p,
                    cx,
                )),
                None,
                p,
                cx.listener(|s, _, _, cx| s.navigate_ext_list(cx)),
            ))
            .child(
                div()
                    .mt(px(12.))
                    .rounded(px(p.radius))
                    .border_1()
                    .border_color(p.border)
                    .child(
                        div().px(px(12.)).py(px(8.)).child(switch_row(
                            "sw-mcp-auto-start",
                            "随应用启动 MCP 服务",
                            mcp_auto_start,
                            false,
                            None,
                            p,
                            cx.listener(move |s, _, _, cx| {
                                s.set("/mcp/auto_start",json!(!mcp_auto_start),cx)
                            }),
                        )),
                    )
                    .child(div().h(px(1.)).w_full().bg(p.border))
                    .child(
                        div().px(px(12.)).py(px(8.)).child(switch_row(
                            "sw-mcp-background",
                            "关闭窗口后保持 MCP 服务运行",
                            keep_running,
                            false,
                            Some(self.help(
                                "mcp-background",
                                false,
                                "托盘常驻",
                                "与「通用 → 后台与退出 → 托盘常驻」共用同一个开关。应用后，关窗会保留串口连接和正在运行的 MCP 服务。要彻底退出，请右键托盘图标选择「退出」。",
                                p,
                                cx,
                            )),
                            p,
                            cx.listener(move |s, _, _, cx| {
                                s.set("/ui/background_mode", json!(!keep_running), cx)
                            }),
                        )),
                    )
                    .child(div().h(px(1.)).w_full().bg(p.border))
                    .child(
                        div().px(px(12.)).py(px(8.)).child(switch_row(
                            "sw-mcp-tab",
                            "显示 MCP 日志标签页",
                            show_mcp_tab,
                            false,
                            None,
                            p,
                            cx.listener(move |s, _, _, cx| {
                                s.set("/ui/show_mcp_tab", json!(!show_mcp_tab), cx)
                            }),
                        )),
                    )
                    .child(div().h(px(1.)).w_full().bg(p.border))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.))
                            .px(px(12.))
                            .py(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.))
                                    .w(px(80.))
                                    .flex_shrink_0()
                                    .text_size(px(13.))
                                    .child("端口")
                                    .child(self.help(
                                        "mcp-port",
                                        false,
                                        "MCP 端口",
                                        "两版默认共用 34594。被占用时不会改用其他端口。改动后先应用，再停止并启动 MCP。",
                                        p,
                                        cx,
                                    )),
                            )
                            .child(self.wrap_input_ctx(
                                &self.fields["/mcp/port"],
                                white_input(&self.fields["/mcp/port"], p).w(px(96.)),
                                cx,
                            )),
                    ),
            )
            .child(settings_group(
                "客户端接入",
                false,
                GroupVariant::Padded,
                None,
                None,
                setup_children,
                p,
            ))
    }
}
