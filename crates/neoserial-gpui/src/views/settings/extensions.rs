use super::*;
use crate::views::data_processing::controls::{CHECKSUM, ENCODINGS, OPS, SMS_ENCODINGS, SOURCES};
use neoserial_core::ui_logic::mcp_setup::{mcp_endpoint, mcp_setup_guide, MCP_VERIFY_PROMPT};

impl SettingsDialog {
    pub(super) fn extensions(&self, cx: &Context<Self>) -> Div {
        let tabs = [
            (Target::Quick, "快捷指令"),
            (Target::Data, "数据处理"),
            (Target::Manual, "指令联想"),
            (Target::Mcp, "MCP"),
        ];
        stack()
            .gap_3()
            .child(row().children(tabs.into_iter().map(|(target, title)| {
                Button::new(title)
                    .small()
                    .when(self.target == target, |b| b.primary())
                    .label(title)
                    .on_click(cx.listener(move |s, _, w, cx| s.navigate(target, w, cx)))
            })))
            .child(match self.target {
                Target::Data => self.data_options(cx),
                Target::Manual => self.manual_options(cx),
                Target::Mcp => self.mcp(cx),
                _ => card("快捷指令表格", cx)
                    .child(
                        row()
                            .child("字号")
                            .child(self.input("/ui/qc_font_size", 64.))
                            .child("输入框高度")
                            .child(self.input("/ui/qc_input_height", 64.))
                            .child("行距")
                            .child(self.input("/ui/qc_row_gap", 64.)),
                    )
                    .child(self.font("编辑区字体", "/ui/qc_font_family", cx))
                    .child(hint(
                        "仅影响快捷指令表格。字号 11–18 px，高度 22–40 px，行距 0–10 px。",
                        cx,
                    )),
            })
    }

    fn visibility(
        &self,
        title: &str,
        path: &'static str,
        options: &'static [(&str, &str)],
        cx: &Context<Self>,
    ) -> Div {
        let items = self
            .draft
            .current
            .pointer(path)
            .unwrap()
            .as_array()
            .unwrap();
        stack()
            .child(hint(title.to_owned(), cx))
            .child(row().children(options.iter().map(|&(key, name)| {
                let fixed = matches!(key, "text_to_hex" | "hex_to_text" | "content" | "none");
                let visible = fixed || !items.iter().any(|v| v == key);
                Button::new(SharedString::from(format!("{path}-{key}")))
                    .xsmall()
                    .label(if fixed {
                        format!("{name}（固定）")
                    } else {
                        name.to_string()
                    })
                    .when(visible, |b| b.primary())
                    .disabled(fixed)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let mut list = s
                            .draft
                            .current
                            .pointer(path)
                            .unwrap()
                            .as_array()
                            .unwrap()
                            .clone();
                        if visible {
                            list.push(json!(key));
                        } else {
                            list.retain(|k| k != key);
                        }
                        s.set(path, json!(list), cx);
                    }))
            })))
    }

    fn data_options(&self, cx: &Context<Self>) -> Div {
        stack()
            .gap_3()
            .child(
                card("工具和候选项", cx)
                    .child(row().child(self.toggle("/ui/show_data_tab", "显示数据处理页签", cx)))
                    .child(self.visibility(
                        "工具",
                        "/ui/hidden_data_tools",
                        &[
                            ("frame_builder", "帧构造器"),
                            ("codec", "编解码"),
                            ("sms", "短信 PDU"),
                        ],
                        cx,
                    ))
                    .child(self.visibility(
                        "数据来源",
                        "/ui/hidden_data_fill_patterns",
                        SOURCES,
                        cx,
                    ))
                    .child(self.visibility(
                        "校验方式",
                        "/ui/hidden_checksum_algorithms",
                        CHECKSUM,
                        cx,
                    ))
                    .child(self.visibility("编解码方式", "/ui/hidden_codec_operations", OPS, cx)),
            )
            .child(
                card("新草稿的默认参数", cx)
                    .child(row().child("文本编码").child(self.options(
                        "/ui/codec_default_encoding",
                        ENCODINGS,
                        cx,
                    )))
                    .child(row().child("短信编码").child(self.options(
                        "/ui/sms_default_encoding",
                        SMS_ENCODINGS,
                        cx,
                    )))
                    .child(
                        row()
                            .child("短信中心")
                            .child(self.input("/ui/sms_default_smsc", 194.))
                            .child("有效期 TP-VP")
                            .child(self.input("/ui/sms_default_validity_period", 76.)),
                    )
                    .child(row().children(
                        [
                            (None, "不指定"),
                            (Some(11u8), "1 小时"),
                            (Some(143), "12 小时"),
                            (Some(167), "1 天"),
                            (Some(173), "7 天"),
                            (Some(196), "30 天"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (vp, label))| {
                            let active = self.draft.current["ui"]["sms_default_validity_period"]
                                .as_u64()
                                == vp.map(u64::from);
                            Button::new(("sms-def-vp", i))
                                .xsmall()
                                .when(active, |b| b.primary())
                                .label(label)
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    let text = vp.map(|n| n.to_string()).unwrap_or_default();
                                    s.fields["/ui/sms_default_validity_period"]
                                        .update(cx, |input, cx| input.set_value(text, w, cx));
                                    s.set("/ui/sms_default_validity_period", json!(vp), cx);
                                }))
                        }),
                    ))
                    .child(hint(
                        "有效期取值 0–255，留空不指定。修改默认参数不会替换已有草稿。",
                        cx,
                    )),
            )
    }

    fn perform(
        &mut self,
        job: impl std::future::Future<Output = Result<String, String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = Some(Ok("处理中…".into()));
        let handle = self.hub.read(cx).core.runtime.spawn(job);
        cx.spawn(async move |this, cx| {
            let result = handle.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.status = Some(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
            self.status = Some(Err(
                "知识库地址或密钥已变更。请先应用设置，或同时填写临时地址和密钥。".into(),
            ));
            cx.notify();
            return;
        }
        self.perform(
            async move {
                if test {
                    return command_index::command_index_test_connection(core, url, key).await;
                }
                if let Some(id) = doc {
                    let result =
                        command_index::command_index_refresh_doc(core, url, key, id).await?;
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
            },
            cx,
        );
    }

    fn manual_options(&self, cx: &Context<Self>) -> Div {
        use neoserial_core::config::secret::KeyState;
        let hub = self.hub.read(cx);
        let key_hint = if self.clear_key {
            "应用后清除当前用户密钥"
        } else {
            match self.credentials.user_key {
                KeyState::Set => "已保存当前用户密钥",
                KeyState::Undecryptable => "无法读取本机凭据，请重新输入",
                KeyState::Unset if self.credentials.builtin_api_key => "使用内置密钥",
                _ => "未配置密钥",
            }
        };
        let mut page = stack()
            .gap_3()
            .child(
                card("输入框联想", cx)
                    .child(
                        row()
                            .child(self.toggle("/command_index/suggest_enabled", "启用联想", cx))
                            .child(self.toggle("/ui/show_suggest_tab", "显示指令查询页签", cx))
                            .child(self.toggle(
                                "/command_index/suggest_ignore_at_prefix",
                                "忽略 AT 前缀",
                                cx,
                            )),
                    )
                    .child(
                        row()
                            .child("起始字符数")
                            .child(self.input("/command_index/suggest_min_chars", 60.))
                            .child("手册上限")
                            .child(self.input("/command_index/suggest_max_manual", 60.))
                            .child("历史上限")
                            .child(self.input("/command_index/suggest_max_history", 60.)),
                    )
                    .child(
                        row()
                            .child("历史保留")
                            .child(self.input("/command_index/history_limit", 80.))
                            .child(hint(format!("当前 {} 条", hub.send_history.len()), cx))
                            .child(
                                Button::new("clear-history")
                                    .small()
                                    .disabled(self.busy || hub.send_history.is_empty())
                                    .label(if self.confirm == Some("history") {
                                        "确认立即清空"
                                    } else {
                                        "清空发送历史"
                                    })
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        if s.confirm == Some("history") {
                                            s.confirm = None;
                                            let core = s.hub.read(cx).core.clone();
                                            s.perform(
                                                async move {
                                                    command_index::send_history_clear(core)
                                                        .await
                                                        .map(|_| "发送历史已清空".into())
                                                },
                                                cx,
                                            );
                                        } else {
                                            s.confirm = Some("history");
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .child(
                card("知识库", cx)
                    .child(
                        row().child("服务地址").child(
                            Input::new(&self.fields["/command_index/base_url"])
                                .small()
                                .flex_1(),
                        ),
                    )
                    .when(self.credentials.builtin_base_url, |el| {
                        el.child(hint("已内置默认知识库地址；上方留空即使用内置地址。", cx))
                    })
                    .child(
                        row()
                            .child("API Key")
                            .child(Input::new(&self.fields["key"]).small().flex_1())
                            .child(
                                Button::new("toggle-key-vis")
                                    .xsmall()
                                    .label(if self.show_api_key { "隐藏" } else { "显示" })
                                    .on_click(cx.listener(|s, _, w, cx| {
                                        s.show_api_key = !s.show_api_key;
                                        let masked = !s.show_api_key;
                                        s.fields["key"]
                                            .update(cx, |i, cx| i.set_masked(masked, w, cx));
                                        cx.notify();
                                    })),
                            )
                            .when(
                                self.credentials.user_key != KeyState::Unset || self.clear_key,
                                |r| {
                                    r.child(
                                        Button::new("forget-key")
                                            .xsmall()
                                            .label(if self.clear_key {
                                                "撤销清除"
                                            } else {
                                                "清除已保存密钥"
                                            })
                                            .on_click(cx.listener(|s, _, w, cx| {
                                                s.fields["key"].update(cx, |i, cx| {
                                                    i.set_value("", w, cx)
                                                });
                                                s.key_edited = false;
                                                s.clear_key = !s.clear_key;
                                                cx.notify();
                                            })),
                                    )
                                },
                            ),
                    )
                    .child(hint(
                        format!("{key_hint} · Windows DPAPI 保护，密钥不会写入设置文件。"),
                        cx,
                    ))
                    .child(
                        row()
                            .child(self.toggle("/command_index/auto_refresh", "启动时刷新", cx))
                            .child(
                                Button::new("test-kb")
                                    .small()
                                    .disabled(self.busy)
                                    .label("测试连接")
                                    .on_click(
                                        cx.listener(|s, _, _, cx| s.knowledge(true, None, cx)),
                                    ),
                            )
                            .child(
                                Button::new("refresh-kb")
                                    .small()
                                    .disabled(self.busy)
                                    .label("刷新指令库")
                                    .on_click(
                                        cx.listener(|s, _, _, cx| s.knowledge(false, None, cx)),
                                    ),
                            ),
                    ),
            );
        let disabled = self.draft.current["command_index"]["disabled_doc_ids"]
            .as_array()
            .unwrap();
        let mut docs = card("参与联想的手册", cx);
        if let Some(fetched) = hub
            .manuals
            .fetched_at
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            docs = docs.child(hint(format!("上次同步：{fetched}"), cx));
        }
        if hub.manuals.documents.is_empty() {
            docs = docs.child(hint(
                "暂无可用手册。配置知识库地址和密钥后，可点击上方“刷新指令库”。",
                cx,
            ));
        } else {
            // 若手册包含分组信息，按分组折叠并支持按组一键全选/取消
            let has_groups = hub
                .manuals
                .documents
                .iter()
                .any(|d| !d.group_names.is_empty());
            let mut grouped: std::collections::BTreeMap<
                String,
                Vec<(usize, &neoserial_core::config::command_index::ManualDocument)>,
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
            let mut list_box = stack().gap_1();
            for (g_idx, (group_name, group_docs)) in grouped.into_iter().enumerate() {
                let collapsed =
                    !group_name.is_empty() && self.collapsed_doc_groups.contains(&group_name);
                if !group_name.is_empty() {
                    let done_ids: Vec<i64> = group_docs
                        .iter()
                        .filter(|(_, d)| d.cmd_status == "done")
                        .map(|(_, d)| d.id)
                        .collect();
                    let all_on =
                        !done_ids.is_empty() && done_ids.iter().all(|id| !disabled.contains(&json!(id)));
                    let g_key_toggle = group_name.clone();
                    list_box = list_box.child(
                        row()
                            .pt_1()
                            .child(
                                Button::new(("doc-grp-fold", g_idx))
                                    .xsmall()
                                    .label(if collapsed {
                                        format!("▸ {group_name} ({})", group_docs.len())
                                    } else {
                                        format!("▾ {group_name} ({})", group_docs.len())
                                    })
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if !s.collapsed_doc_groups.remove(&g_key_toggle) {
                                            s.collapsed_doc_groups.insert(g_key_toggle.clone());
                                        }
                                        cx.notify();
                                    })),
                            )
                            .when(!done_ids.is_empty(), |r| {
                                r.child(
                                    Button::new(("doc-grp-all", g_idx))
                                        .xsmall()
                                        .when(all_on, |b| b.primary())
                                        .label(if all_on { "整组取消" } else { "整组启用" })
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            let path = "/command_index/disabled_doc_ids";
                                            let mut ids = s
                                                .draft
                                                .current
                                                .pointer(path)
                                                .unwrap()
                                                .as_array()
                                                .unwrap()
                                                .clone();
                                            if all_on {
                                                for id in &done_ids {
                                                    if !ids.contains(&json!(id)) {
                                                        ids.push(json!(id));
                                                    }
                                                }
                                            } else {
                                                ids.retain(|v| {
                                                    v.as_i64()
                                                        .is_none_or(|x| !done_ids.contains(&x))
                                                });
                                            }
                                            s.set(path, json!(ids), cx);
                                        })),
                                )
                            }),
                    );
                }
                if collapsed {
                    continue;
                }
                for (i, doc) in group_docs {
                    let id = doc.id;
                    let on = !disabled.contains(&json!(id));
                    let status_cn = crate::views::command_detail::localize_cmd_status(&doc.cmd_status);
                    list_box = list_box.child(
                        row()
                            .child(
                                Button::new(("doc", g_idx * 10_000 + i))
                                    .xsmall()
                                    .when(on, |b| b.primary())
                                    .disabled(doc.cmd_status != "done")
                                    .label(if on { "已选" } else { "未选" })
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        let path = "/command_index/disabled_doc_ids";
                                        let mut ids = s
                                            .draft
                                            .current
                                            .pointer(path)
                                            .unwrap()
                                            .as_array()
                                            .unwrap()
                                            .clone();
                                        if on {
                                            ids.push(json!(id));
                                        } else {
                                            ids.retain(|v| v.as_i64() != Some(id));
                                        }
                                        s.set(path, json!(ids), cx);
                                    })),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(doc.title.clone()))
                            .child(hint(format!("{status_cn} · {} 条", doc.cmd_count), cx))
                            .child(
                                Button::new(("refresh", g_idx * 10_000 + i))
                                    .xsmall()
                                    .label("刷新")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.knowledge(false, Some(id), cx)
                                    })),
                            ),
                    );
                }
            }
            docs = docs.child(
                div()
                    .id("kb-docs-scroll")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .child(list_box),
            );
        }
        page = page.child(docs);
        page
    }

    fn mcp(&self, cx: &Context<Self>) -> Div {
        let p = NeoThemeState::global(cx).palette.clone();
        let hub = self.hub.read(cx);
        let endpoint = neoserial_core::get_mcp_status(&hub.core)
            .ok()
            .and_then(|s| mcp_endpoint(s.running, s.port));
        let mut page = stack().gap_3().child(
            card("MCP 服务", cx)
                .child(
                    row()
                        .child(self.toggle("/mcp/auto_start", "自动启动", cx))
                        .child(self.toggle("/ui/show_mcp_tab", "显示 MCP 日志页签", cx))
                        .child(
                            Button::new("mcp-refresh-status")
                                .xsmall()
                                .label("刷新状态")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.status = Some(Ok("已刷新 MCP 运行状态".into()));
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    row()
                        .child("首选端口")
                        .child(self.input("/mcp/port", 110.))
                        .child(hint("1024–65535，重启后生效", cx)),
                )
                .child(hint(
                    "开发版默认禁用 MCP。NEOSERIAL_GPUI_DEV_MCP=1 仅使用临时回环端口和隔离注册文件，首选端口不参与联调。",
                    cx,
                )),
        );
        let Some(url) = endpoint else {
            return page.child(
                card("当前服务未运行", cx).child("启动隔离联调实例后可检测服务并复制客户端配置。"),
            );
        };
        let guide = mcp_setup_guide(self.client, self.scope, &url);
        let url_for_copy = url.clone();
        let show_scope = self.client != McpClient::Generic;
        let docs_url = guide.docs.clone();
        let troubleshoot_open = self.mcp_troubleshoot_open;
        let mut block = card("客户端接入", cx)
            .child(
                row()
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_color(p.primary)
                            .child(url),
                    )
                    .child(
                        Button::new("mcp-copy-url")
                            .xsmall()
                            .label("复制地址")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    url_for_copy.clone(),
                                ));
                                s.status = Some(Ok("已复制 MCP 地址".into()));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("mcp-test")
                            .small()
                            .label("检测连接")
                            .disabled(self.busy)
                            .on_click(cx.listener(|s, _, _, cx| {
                                let core = s.hub.read(cx).core.clone();
                                s.perform(
                                    async move {
                                        let r = neoserial_core::mcp::diagnostics::check_mcp_connection(
                                            &core,
                                        )
                                        .await?;
                                        Ok(format!(
                                            "{} · {} · {} 个工具",
                                            r.server_name, r.protocol_version, r.tool_count
                                        ))
                                    },
                                    cx,
                                );
                            })),
                    ),
            )
            .child(row().children(McpClient::ALL.into_iter().map(|client| {
                Button::new(client.label())
                    .xsmall()
                    .when(self.client == client, |b| b.primary())
                    .label(client.label())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.client = client;
                        cx.notify();
                    }))
            })))
            .when(show_scope, |el| {
                el.child(
                    row().children(
                        [(McpScope::User, "用户级"), (McpScope::Project, "项目级")]
                            .into_iter()
                            .map(|(scope, label)| {
                                Button::new(label)
                                    .xsmall()
                                    .when(self.scope == scope, |b| b.primary())
                                    .label(label)
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.scope = scope;
                                        cx.notify();
                                    }))
                            }),
                    ),
                )
            })
            .child(guide.instructions);
        for (i, part) in guide.blocks.into_iter().enumerate() {
            block = block
                .child(
                    row()
                        .child(part.label)
                        .child(hint(part.location, cx))
                        .child(
                            Button::new(("mcp-copy", i))
                                .xsmall()
                                .label("复制")
                                .on_click(cx.listener({
                                    let code = part.code.clone();
                                    move |s, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code.clone(),
                                        ));
                                        s.status = Some(Ok("已复制配置代码".into()));
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .when(part.merge, |el| {
                    el.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(p.warning)
                            .child("⚠ 请将该片段合并到现有配置中，不要直接覆盖原文件。"),
                    )
                })
                .child(
                    div()
                        .bg(p.background_deep)
                        .rounded(px(p.radius_sm))
                        .p_2()
                        .font_family("Consolas")
                        .text_size(px(12.))
                        .child(part.code),
                );
        }
        page = page.child(
            block
                .child(hint(guide.notes, cx))
                .child(guide.verification)
                .child(
                    div()
                        .p_2()
                        .rounded(px(p.radius_sm))
                        .bg(p.background_data)
                        .border_1()
                        .border_color(p.border_subtle)
                        .text_size(px(12.))
                        .child(MCP_VERIFY_PROMPT),
                )
                .child(
                    row()
                        .child(
                            Button::new("mcp-verify")
                                .small()
                                .primary()
                                .label("复制验证提示词")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        MCP_VERIFY_PROMPT.into(),
                                    ));
                                    s.status = Some(Ok("已复制验证提示词".into()));
                                    cx.notify();
                                })),
                        )
                        .when(!docs_url.is_empty(), |r| {
                            r.child(
                                Button::new("mcp-official-docs")
                                    .small()
                                    .label("查看官方接入说明 ↗")
                                    .on_click(move |_, _, cx| cx.open_url(&docs_url)),
                            )
                        })
                        .child(
                            Button::new("mcp-troubleshoot-toggle")
                                .small()
                                .label(if troubleshoot_open {
                                    "▾ 收起排查指引"
                                } else {
                                    "▸ 接入遇到问题？"
                                })
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.mcp_troubleshoot_open = !s.mcp_troubleshoot_open;
                                    cx.notify();
                                })),
                        ),
                )
                .when(troubleshoot_open, |el| {
                    el.child(
                        div()
                            .p_2()
                            .rounded(px(p.radius_sm))
                            .bg(p.background_deep)
                            .text_size(px(11.5))
                            .text_color(p.muted_foreground)
                            .child(
                                "1. 确认“检测连接”通过；若端口被占用，NeoSerial 会自动递增端口，请以本页实际地址为准。\n\
                                 2. 修改客户端配置后需重启或新开对话会话才能重新发现工具。\n\
                                 3. 若系统开启了 HTTP 代理，请确保 127.0.0.1 已加入直连白名单（NO_PROXY）。",
                            ),
                    )
                }),
        );
        page
    }
}
