use super::*;

impl SettingsDialog {
    pub(super) fn input(&self, key: &str, width: f32) -> Input {
        Input::new(&self.fields[key]).small().w(px(width))
    }
    pub(super) fn toggle(
        &self,
        path: &'static str,
        title: &'static str,
        cx: &Context<Self>,
    ) -> Button {
        let on = self.draft.current.pointer(path) == Some(&Value::Bool(true));
        Button::new(path)
            .small()
            .when(on, |b| b.primary())
            .label(format!("{} {title}", if on { "✓" } else { "○" }))
            .on_click(cx.listener(move |s, _, _, cx| s.set(path, json!(!on), cx)))
    }
    pub(super) fn options(
        &self,
        path: &'static str,
        choices: &'static [(&str, &str)],
        cx: &Context<Self>,
    ) -> Div {
        let current = self
            .draft
            .current
            .pointer(path)
            .and_then(Value::as_str)
            .unwrap_or_default();
        row().children(choices.iter().map(|&(key, name)| {
            Button::new(SharedString::from(format!("{path}-{key}")))
                .small()
                .when(current == key, |b| b.primary())
                .label(name)
                .on_click(cx.listener(move |s, _, _, cx| s.set(path, json!(key), cx)))
        }))
    }

    pub(super) fn font(&self, title: &'static str, path: &'static str, cx: &Context<Self>) -> Div {
        let choices: &[(&str, &str)] = if path.ends_with("cjk") {
            &[
                ("default", "默认"),
                ("Microsoft YaHei", "微软雅黑"),
                ("DengXian", "等线"),
                ("SimSun", "宋体"),
                ("SimHei", "黑体"),
                ("KaiTi", "楷体"),
            ]
        } else {
            &[
                ("default", "默认"),
                ("Cascadia Code", "Cascadia Code"),
                ("JetBrains Mono", "JetBrains Mono"),
                ("Consolas", "Consolas"),
                ("Courier New", "Courier New"),
            ]
        };
        stack()
            .child(row().child(title).child(self.input(path, 230.)))
            .child(row().children(choices.iter().enumerate().map(|(i, &(font, label))| {
                Button::new(SharedString::from(format!("font-{path}-{i}")))
                    .xsmall()
                    .label(label)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.fields[path].update(cx, |input, cx| input.set_value(font, w, cx));
                        s.set(path, json!(font), cx);
                    }))
            })))
    }

    fn list(&self, baud: bool, cx: &Context<Self>) -> Div {
        let (path, field, title) = if baud {
            ("/presets/baud_rates", "baud", "波特率预设")
        } else {
            ("/error_keywords", "keyword", "接收错误关键词")
        };
        let items = self
            .draft
            .current
            .pointer(path)
            .and_then(Value::as_array)
            .unwrap();
        let entries = items.iter().enumerate().map(|(i, item)| {
            let fixed = baud && matches!(item.as_u64(), Some(9600 | 115200 | 921600));
            let text = item
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| item.to_string());
            Button::new((field, i))
                .small()
                .label(if fixed { text } else { format!("{text}  ×") })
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
                    if i < list.len() {
                        list.remove(i);
                        s.set(path, json!(list), cx);
                    }
                }))
        });
        card(title, cx)
            .child(hint(
                if baud {
                    "内置的三档波特率始终保留。添加后点击应用即可在各窗口选择。"
                } else {
                    "忽略大小写，只标记新接收的数据。点击关键词移除。"
                },
                cx,
            ))
            .child(row().children(entries))
            .child(
                row().child(self.input(field, 210.)).child(
                    Button::new(field)
                        .small()
                        .primary()
                        .label("添加")
                        .on_click(cx.listener(move |s, _, w, cx| s.add_item(field, w, cx))),
                ),
            )
    }

    fn export_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let hub = self.hub.read(cx);
        let env_info = hub.collect_host_environment(cx);
        let core = std::sync::Arc::clone(&hub.core);
        let diagnostics = std::sync::Arc::clone(&hub.diagnostics);
        let live_windows = hub.host.live_window_labels();
        let wakeups = hub.event_wakeups;
        let processed = hub.events_processed;
        let initial_dir = core.paths.local_dir.clone();
        let _ = std::fs::create_dir_all(&initial_dir);

        self.busy = true;
        self.status = None;
        cx.notify();

        let picker = crate::host::dialog::save_file_async(crate::host::dialog::SaveFileRequest {
            title: "导出 NeoSerial 脱敏诊断文件".into(),
            initial_dir: Some(initial_dir),
            default_name: Some(neoserial_core::diagnostics::default_diagnostics_filename()),
            default_ext: Some("json".into()),
            filters: vec![
                crate::host::dialog::FileFilter::new("JSON 诊断文件 (*.json)", "*.json"),
                crate::host::dialog::FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        });

        cx.spawn(async move |this, cx| {
            let picked = picker.recv().await.ok().and_then(|r| r.ok()).flatten();
            let Some(mut dest) = picked else {
                let _ = this.update(cx, |s, cx| {
                    s.busy = false;
                    cx.notify();
                });
                return;
            };
            if dest.extension().is_none() {
                dest.set_extension("json");
            }
            let dest_for_work = dest.clone();
            let core_work = std::sync::Arc::clone(&core);
            let res = core
                .runtime
                .spawn_blocking(move || {
                    diagnostics.export_bundle(
                        &dest_for_work,
                        &core_work,
                        &env_info,
                        &live_windows,
                        wakeups,
                        processed,
                    )
                })
                .await
                .map_err(|e| format!("导出诊断任务异常: {e}"))
                .and_then(|r| r);

            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.status = Some(match res {
                    Ok(()) => Ok(format!("诊断文件已导出：{}", dest.display())),
                    Err(e) => Err(e),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn updater_card(&self, cx: &Context<Self>) -> Div {
        use crate::app_hub::UpdaterUiState;

        let p = NeoThemeState::global(cx).palette.clone();
        let hub = self.hub.read(cx);
        let updates_enabled = hub.core.policy.updates_enabled;
        let auto_check = hub.settings.updater.auto_check;
        let ignored_version = hub.settings.updater.ignored_version.clone();
        let state = hub.updater_state.clone();
        let notes = hub.updater_release_notes.clone();
        let saving_pref = hub.updater_saving_pref;
        let pref_error = hub.updater_pref_error.clone();
        let current_ver = env!("CARGO_PKG_VERSION");

        let is_available = matches!(state, UpdaterUiState::Available { .. });
        let header_title = match &state {
            UpdaterUiState::Available { version } => format!("发现新版本 v{version}"),
            _ => format!("当前版本 v{current_ver}（GPUI 独立通道）"),
        };

        let action_btn = match &state {
            UpdaterUiState::Idle { .. } => Some(
                Button::new("upd-check")
                    .small()
                    .disabled(!updates_enabled)
                    .label("检查更新")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.hub.update(cx, |h, cx| h.check_for_updates_manual(cx));
                    })),
            ),
            UpdaterUiState::Checking => Some(
                Button::new("upd-checking")
                    .small()
                    .disabled(true)
                    .label("检查中…"),
            ),
            UpdaterUiState::Available { .. } => Some(
                Button::new("upd-install")
                    .small()
                    .primary()
                    .label("立即更新")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.hub.update(cx, |h, cx| h.download_and_install_update(cx));
                    })),
            ),
            UpdaterUiState::Error(_) => Some(
                Button::new("upd-retry")
                    .small()
                    .disabled(!updates_enabled)
                    .label("重试")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.hub.update(cx, |h, cx| h.check_for_updates_manual(cx));
                    })),
            ),
            UpdaterUiState::Downloading { .. } | UpdaterUiState::Installing => None,
        };

        let mut box_card = stack()
            .flex_shrink_0()
            .bg(p.background_elevated)
            .rounded(px(p.radius))
            .p_3()
            .border_2()
            .border_color(if is_available {
                p.primary
            } else {
                p.border_subtle
            })
            .child(
                row()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(if is_available { p.primary } else { p.foreground })
                            .child(header_title),
                    )
                    .when_some(action_btn, |el, btn| el.child(btn)),
            );

        match &state {
            UpdaterUiState::Checking => {
                box_card = box_card.child(hint("正在检查 GPUI 独立更新通道…", cx));
            }
            UpdaterUiState::Idle { latest: true } => {
                box_card = box_card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.rx)
                        .child("● 已是最新版本"),
                );
            }
            UpdaterUiState::Error(msg) => {
                box_card = box_card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.error)
                        .child(format!("● {msg}")),
                );
            }
            UpdaterUiState::Downloading { downloaded, total } => {
                let pct = if *total > 0 {
                    ((*downloaded as f64 / *total as f64) * 100.0)
                        .round()
                        .clamp(0.0, 100.0) as u32
                } else {
                    0
                };
                box_card = box_card
                    .child(hint(
                        if *total > 0 {
                            format!("正在下载并验签… {pct}% ({downloaded}/{total} 字节)")
                        } else {
                            format!("正在下载并验签… 已接收 {downloaded} 字节")
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .h(px(6.))
                            .w_full()
                            .rounded(px(3.))
                            .bg(p.border)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(if *total > 0 {
                                        (pct as f32 / 100.0).clamp(0.0, 1.0)
                                    } else {
                                        0.33
                                    }))
                                    .rounded(px(3.))
                                    .bg(p.primary),
                            ),
                    );
            }
            UpdaterUiState::Installing => {
                box_card = box_card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.primary)
                        .child("验签通过，正在替换程序并准备重启…"),
                );
            }
            UpdaterUiState::Available { version } => {
                let ver_for_ignore = version.clone();
                let already_ignored = ignored_version == *version;
                let notes_open = self.updater_notes_open;
                box_card = box_card
                    .when(!notes.trim().is_empty(), |el| {
                        el.child(
                            stack()
                                .gap_1()
                                .child(
                                    row().child(
                                        Button::new("upd-notes-toggle")
                                            .xsmall()
                                            .label(if notes_open {
                                                "▾ 收起更新说明"
                                            } else {
                                                "▸ 查看更新说明"
                                            })
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                s.updater_notes_open = !s.updater_notes_open;
                                                cx.notify();
                                            })),
                                    ),
                                )
                                .when(notes_open, |s| {
                                    s.child(
                                        div()
                                            .id("upd-notes-scroll")
                                            .max_h(px(144.))
                                            .overflow_y_scroll()
                                            .p_2()
                                            .rounded(px(p.radius_sm))
                                            .bg(p.background_data)
                                            .text_size(px(12.))
                                            .text_color(p.foreground)
                                            .child(notes.clone()),
                                    )
                                }),
                        )
                    })
                    .child(
                        row()
                            .child(
                                Button::new("upd-recheck")
                                    .xsmall()
                                    .label("重新检查")
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.hub.update(cx, |h, cx| h.check_for_updates_manual(cx));
                                    })),
                            )
                            .child(
                                Button::new("upd-ignore")
                                    .xsmall()
                                    .disabled(saving_pref || already_ignored)
                                    .label(if already_ignored {
                                        "已忽略此版本的自动提醒"
                                    } else {
                                        "忽略此版本"
                                    })
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.hub.update(cx, |h, cx| {
                                            h.ignore_update_version(&ver_for_ignore, cx)
                                        });
                                    })),
                            ),
                    );
            }
            UpdaterUiState::Idle { latest: false } => {}
        }

        box_card
            .child(
                row()
                    .pt_2()
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .child(
                        Button::new("upd-auto-toggle")
                            .small()
                            .disabled(saving_pref)
                            .when(auto_check, |b| b.primary())
                            .label(format!(
                                "{} 自动检查更新",
                                if auto_check { "✓" } else { "○" }
                            ))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.hub.update(cx, |h, cx| h.set_update_auto_check(!auto_check, cx));
                            })),
                    )
                    .child(hint(
                        if updates_enabled {
                            "启动后在后台检查 GPUI 独立通道（绝不混用 Tauri 更新清单），不会自动下载安装。"
                        } else {
                            "开发隔离版已禁用网络更新检查；可改写偏好供测试，正式版构建默认启用独立 GPUI 通道。"
                        },
                        cx,
                    )),
            )
            .when_some(pref_error, |el, err| {
                el.child(div().text_size(px(12.)).text_color(p.error).child(err))
            })
    }

    pub(super) fn about(&self, cx: &Context<Self>) -> Div {
        let hub = self.hub.read(cx);
        let dirs = config::data_dirs(&hub.core);
        let env_info = hub.collect_host_environment(cx);
        let panic_count = hub.diagnostics.panic_record_count();
        let gpu_summary = env_info
            .gpu_adapters
            .first()
            .map(|g| {
                if g.software {
                    format!("{} (WARP 软件渲染)", g.name)
                } else {
                    g.name.clone()
                }
            })
            .unwrap_or_else(|| "未知渲染器".into());
        let diag_dir = hub.diagnostics.diagnostics_dir().to_path_buf();

        let mode_badge = match dirs.mode {
            neoserial_core::DirMode::Standard => "系统标准位置",
            neoserial_core::DirMode::Portable => "便携模式（neoserial.portable）",
            neoserial_core::DirMode::Custom => "自定义 / 开发隔离目录",
        };

        let mut page = stack()
            .gap_3()
            .child(
                card("NeoSerial", cx)
                    .child(
                        row()
                            .justify_between()
                            .child(format!(
                                "版本 {}   ·   纯 Rust / GPUI   ·   {} 个串口窗口",
                                env!("CARGO_PKG_VERSION"),
                                hub.host.live_window_count()
                            ))
                            .child(
                                Button::new("open-github")
                                    .xsmall()
                                    .label("GitHub 源码 ↗")
                                    .on_click(|_, _, cx| {
                                        cx.open_url("https://github.com/Alzeros/NeoSerial");
                                    }),
                            ),
                    )
                    .child(hint(
                        format!(
                            "{} · DPI: {} · 图形: {}",
                            env_info.windows_version, env_info.dpi_awareness, gpu_summary
                        ),
                        cx,
                    )),
            )
            .child(self.updater_card(cx))
            .child(
                card("原生诊断与崩溃日志", cx)
                    .child(hint(
                        format!(
                            "导出脱敏 JSON 诊断包（系统环境、配置摘要、运行态、事件环与 {} 条崩溃记录）。绝不包含串口正文、API Key 与完整用户路径。",
                            panic_count
                        ),
                        cx,
                    ))
                    .child(
                        row()
                            .child(
                                Button::new("export-diag")
                                    .small()
                                    .primary()
                                    .disabled(self.busy)
                                    .label(if self.busy {
                                        "导出中…"
                                    } else {
                                        "导出诊断文件"
                                    })
                                    .on_click(cx.listener(|s, _, _, cx| s.export_diagnostics(cx))),
                            )
                            .child(
                                Button::new("open-diag-dir")
                                    .small()
                                    .label("打开诊断目录")
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        let _ = std::fs::create_dir_all(&diag_dir);
                                        #[cfg(windows)]
                                        let res = std::process::Command::new("explorer")
                                            .arg(&diag_dir)
                                            .spawn()
                                            .map(|_| ())
                                            .map_err(|e| format!("打开诊断目录失败: {e}"));
                                        #[cfg(not(windows))]
                                        let res: Result<(), String> = Ok(());
                                        s.status = res.err().map(Err);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        for (cache, label, path) in [
            (false, "配置目录", dirs.config),
            (true, "缓存与日志目录", dirs.local),
        ] {
            let copy_path = path.clone();
            page = page.child(
                card(label, cx)
                    .child(hint(format!("存储模式：{mode_badge}"), cx))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(12.))
                            .child(path),
                    )
                    .child(
                        row()
                            .child(Button::new(label).small().label("打开文件夹").on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.status = config::open_data_dir(&s.hub.read(cx).core, cache)
                                        .err()
                                        .map(Err);
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new(SharedString::from(format!("copy-{label}")))
                                    .small()
                                    .label("复制路径")
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_path.clone(),
                                        ));
                                        s.status = Some(Ok("目录路径已复制".into()));
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        page.child(
            card("退出应用", cx)
                .child(hint(
                    "关闭全部窗口、移除系统托盘、断开所有串口并停止 MCP。未应用的设置及主题修改将被放弃。",
                    cx,
                ))
                .child(
                    row()
                        .child(
                            Button::new("exit-app")
                                .small()
                                .danger()
                                .disabled(self.saving)
                                .label(if self.confirm == Some("exit") {
                                    "确认退出全部窗口"
                                } else {
                                    "退出 NeoSerial"
                                })
                                .on_click(cx.listener(|s, _, _, cx| {
                                    if s.confirm == Some("exit") {
                                        s.confirm = None;
                                        if !saving(cx) {
                                            s.hub.update(cx, |h, cx| h.request_quit(cx));
                                        }
                                    } else {
                                        s.confirm = Some("exit");
                                        cx.notify();
                                    }
                                })),
                        )
                        .when(self.confirm == Some("exit"), |el| {
                            el.child(Button::new("exit-no").small().label("取消退出").on_click(
                                cx.listener(|s, _, _, cx| {
                                    s.confirm = None;
                                    cx.notify();
                                }),
                            ))
                        }),
                ),
        )
    }

    pub(super) fn general(&self, cx: &Context<Self>) -> Div {
        stack().gap_3()
            .child(self.list(true,cx))
            .child(card("串口与发送",cx)
                .child(row().child(self.toggle("/ui/send_halfwidth_punct","中文标点转半角",cx))
                    .child(self.toggle("/ui/show_file_log_panel","文件发送与存盘面板",cx)))
                .child(hint("只转换手动发送和快捷指令中的标点，保留引号内的正文。",cx)))
            .child(card("窗口行为",cx)
                .child(row().child(self.toggle("/ui/background_mode","后台运行",cx)))
                .child(hint("开启后显示系统托盘图标；关闭窗口连接留在后台，关闭最后一个窗口收进托盘常驻，可点击托盘图标恢复或右键退出。",cx)))
    }

    pub(super) fn logs(&self, cx: &Context<Self>) -> Div {
        let p = NeoThemeState::global(cx).palette.clone();
        let ui = &self.draft.current["ui"];
        let preview_size = (ui["log_font_size"].as_u64().unwrap_or(14) as f32).clamp(10., 22.);
        let preview_lh = (ui["log_line_height"].as_f64().unwrap_or(1.6) as f32).clamp(1.0, 3.0);
        let full_dir = ui["log_dir_label"].as_str() == Some("full");
        let (rx_tag, tx_tag) = if full_dir {
            ("[接收]", "[发送]")
        } else {
            ("[Rx]", "[Tx]")
        };
        let latin_font = ui["log_font_latin"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
            .unwrap_or("Consolas")
            .to_string();
        let sample_line = |tag: &'static str, tag_col, body: &'static str, body_col| {
            div()
                .flex()
                .gap_2()
                .text_size(px(preview_size))
                .line_height(px((preview_size * preview_lh).round()))
                .font_family(latin_font.clone())
                .child(div().text_color(p.muted_foreground).child("10:08:12.045"))
                .child(div().text_color(tag_col).child(tag))
                .child(div().text_color(body_col).child(body))
        };

        stack()
            .gap_3()
            .child(
                card("显示与保留", cx)
                    .child(
                        row()
                            .child(self.toggle("/ui/show_log_tools", "显示诊断工具条", cx))
                            .child(self.toggle("/ui/pause_follow_on_scroll", "上滚暂停跟随", cx)),
                    )
                    .child(
                        row()
                            .child("行数上限")
                            .child(self.input("/ui/ring_buffer_capacity", 98.))
                            .child("容量上限")
                            .child(self.input("/ui/log_buffer_max_bytes", 70.))
                            .child("MiB"),
                    )
                    .child(hint(
                        "保留 1,000–10,000 行、1–16 MiB 原始数据。缩小上限后，应用时会淘汰较早的记录。",
                        cx,
                    )),
            )
            .child(
                card("文本和排版", cx)
                    .child(row().child("文本编码").child(self.options(
                        "/ui/text_encoding",
                        &[("Ascii", "ASCII"), ("Utf8", "UTF-8"), ("Gbk", "GBK")],
                        cx,
                    )))
                    .child(row().child("方向标签").child(self.options(
                        "/ui/log_dir_label",
                        &[("short", "Rx / Tx"), ("full", "接收 / 发送")],
                        cx,
                    )))
                    .child(
                        row()
                            .child("字号")
                            .child(self.input("/ui/log_font_size", 70.))
                            .child("px    行高")
                            .child(self.input("/ui/log_line_height", 70.))
                            .child("倍"),
                    )
                    .child(self.font("西文字体", "/ui/log_font_latin", cx))
                    .child(self.font("中文字体", "/ui/log_font_cjk", cx))
                    .child(
                        div()
                            .p_2()
                            .rounded(px(p.radius_sm))
                            .border_1()
                            .border_color(p.border_subtle)
                            .bg(p.background_data)
                            .flex()
                            .flex_col()
                            .child(sample_line(tx_tag, p.tx, "AT+CSQ", p.foreground))
                            .child(sample_line(rx_tag, p.rx, "+CSQ: 25,99 信号正常", p.foreground))
                            .child(sample_line(rx_tag, p.rx, "OK", p.foreground))
                            .child(sample_line(rx_tag, p.rx, "+CME ERROR: SIM not inserted", p.error)),
                    ),
            )
            .child(self.list(false, cx))
    }

    pub(super) fn appearance(&self, cx: &Context<Self>) -> Div {
        let current = &self.draft.current["presets"]["theme"];
        let vars = serde_json::from_value(self.draft.current["presets"]["custom_theme"].clone())
            .unwrap_or_default();
        let custom = normalize_custom_theme(Some(&vars));
        let mut page = card("主题配色", cx).child(hint(
            "选择后所有窗口即时预览。取消恢复已保存的外观，主题编辑器的保存独立生效。",
            cx,
        ));
        for (key, label, palette) in ThemePreset::ALL
            .into_iter()
            .map(|p| (p.key(), p.label(), CustomThemePalette::preset(p)))
            .chain([("custom", "自定义", custom)])
        {
            let colors = neoserial_core::ui_logic::theme::derive_theme(&palette);
            page = page.child(
                row()
                    .child(
                        Button::new(key)
                            .w(px(118.))
                            .label(label)
                            .when(current == key, |b| b.primary())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.set("/presets/theme", json!(key), cx)
                            })),
                    )
                    .child(
                        row()
                            .flex_1()
                            .px_3()
                            .py_2()
                            .rounded(px(colors.radius_sm))
                            .bg(crate::theme::to_hsla(colors.background_data))
                            .child(
                                div()
                                    .text_color(crate::theme::to_hsla(colors.tx))
                                    .child("Tx  AT+CSQ"),
                            )
                            .child(
                                div()
                                    .text_color(crate::theme::to_hsla(colors.rx))
                                    .child("Rx  +CSQ: 25,99"),
                            )
                            .child(
                                div()
                                    .text_color(crate::theme::to_hsla(colors.error))
                                    .child("ERROR"),
                            )
                            .child(
                                div()
                                    .text_color(crate::theme::to_hsla(colors.primary))
                                    .child("主色"),
                            ),
                    ),
            );
        }
        page.child(
            row().child(
                Button::new("open-editor")
                    .primary()
                    .label("编辑自定义主题")
                    .on_click(cx.listener(|_, _, _, cx| open_editor(cx))),
            ),
        )
    }
}
