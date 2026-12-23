use super::ui::*;
use super::*;
use crate::components::neo_icon;
use gpui_kit::component::slider::Slider;
use gpui_kit::gpui::{CursorStyle, FontWeight, MouseButton};

fn format_with_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl SettingsDialog {
    fn export_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let export = self.hub.update(cx, |hub, cx| hub.export_diagnostics(cx));
        self.busy = true;
        self.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = export.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.status = match result {
                    Ok(Some(_)) => Some(Ok(
                        "已导出。分享前请检查内容，并附上问题发生时间和操作步骤。".into(),
                    )),
                    Ok(None) => None,
                    Err(e) => Some(Err(format!("导出失败：{e}"))),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn about_disclosure(
        &self,
        key: &'static str,
        label: &'static str,
        p: &crate::theme::NeoPalette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let open = self.is_section_open(key);
        let hover = p.overlay_hover;
        div()
            .id(key)
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(4.))
            .py(px(4.))
            .rounded(px(p.radius_sm))
            .text_size(px(12.))
            .text_color(p.muted_foreground)
            .cursor(CursorStyle::PointingHand)
            .hover(move |el| el.bg(hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, cx| s.toggle_section(key, cx)),
            )
            .child(neo_icon(
                if open {
                    "icons/chevron-down.svg"
                } else {
                    "icons/chevron-right.svg"
                },
                12.,
                p.muted_foreground,
            ))
            .child(label)
    }

    fn updater_card(&self, p: &crate::theme::NeoPalette, cx: &Context<Self>) -> Div {
        use crate::app_hub::UpdaterUiState;

        let hub = self.hub.read(cx);
        let updates_enabled = hub.core.policy.updates_enabled;
        let auto_check = hub.settings.updater.auto_check;
        let ignored_version = hub.settings.updater.ignored_version.clone();
        let state = hub.updater_state.clone();
        let notes = hub.updater_release_notes.clone();
        let saving_pref = hub.updater_saving_pref;
        let pref_error = hub.updater_pref_error.clone();
        let current_ver = env!("CARGO_PKG_VERSION");
        let source = &self.fields["/updater/source_url"];
        let source_configured = self.draft.current["updater"]["source_url"]
            .as_str()
            .is_some_and(|url| !url.is_empty());

        let is_available = matches!(state, UpdaterUiState::Available { .. });
        let edition = if !cfg!(feature = "gpui-release") {
            "开发版"
        } else if hub.updater_config.target_key.ends_with("-nsis") {
            "安装版"
        } else {
            "免安装版"
        };
        let header_title = match &state {
            UpdaterUiState::Available { version } => format!("发现新版本 v{version}"),
            _ => format!("{edition} v{current_ver}"),
        };

        let action_btn = match &state {
            UpdaterUiState::Idle { .. } => Some(
                btn_secondary(
                    "upd-check",
                    "检查更新",
                    Some("icons/refresh-cw.svg"),
                    Some(p.primary),
                    !updates_enabled,
                    24.,
                    10.,
                    12.,
                    false,
                    p,
                    cx.listener(|s, _, _, cx| {
                        s.hub.update(cx, |h, cx| h.check_for_updates_manual(cx));
                    }),
                )
                .into_any_element(),
            ),
            UpdaterUiState::Checking => Some(
                btn_secondary(
                    "upd-checking",
                    "检查中…",
                    Some("icons/refresh-cw.svg"),
                    Some(p.muted_foreground),
                    true,
                    24.,
                    10.,
                    12.,
                    false,
                    p,
                    |_, _, _| {},
                )
                .into_any_element(),
            ),
            UpdaterUiState::Available { .. } => Some(
                btn_primary(
                    "upd-install",
                    "立即更新",
                    Some("icons/download.svg"),
                    false,
                    24.,
                    10.,
                    12.,
                    p,
                    cx.listener(|s, _, _, cx| {
                        s.hub.update(cx, |h, cx| h.download_and_install_update(cx));
                    }),
                )
                .into_any_element(),
            ),
            UpdaterUiState::Error(_) => Some(
                btn_secondary(
                    "upd-retry",
                    "重试",
                    Some("icons/refresh-cw.svg"),
                    Some(p.primary),
                    !updates_enabled,
                    24.,
                    10.,
                    12.,
                    false,
                    p,
                    cx.listener(|s, _, _, cx| {
                        s.hub.update(cx, |h, cx| h.check_for_updates_manual(cx));
                    }),
                )
                .into_any_element(),
            ),
            UpdaterUiState::Downloading { .. } | UpdaterUiState::Installing => None,
        };

        let mut card_box = div()
            .flex()
            .flex_col()
            .w_full()
            .p(px(12.))
            .rounded(px(8.))
            .bg(p.border_subtle)
            .border_2()
            .border_color(if is_available {
                p.primary
            } else {
                p.border.alpha(0.0)
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_available {
                                p.primary
                            } else {
                                p.foreground
                            })
                            .child(header_title),
                    )
                    .when_some(action_btn, |el, btn| el.child(btn)),
            );

        let status_dot = |dot_color: gpui_kit::gpui::Hsla, text: String| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .mt(px(6.))
                .text_size(px(11.))
                .text_color(p.muted_foreground)
                .child(
                    div()
                        .w(px(8.))
                        .h(px(8.))
                        .rounded(px(4.))
                        .flex_shrink_0()
                        .bg(dot_color),
                )
                .child(text)
        };

        match &state {
            UpdaterUiState::Checking => {
                card_box = card_box.child(status_dot(
                    p.muted_foreground.alpha(0.65),
                    "正在检查更新…".into(),
                ));
            }
            UpdaterUiState::Idle { latest: true } => {
                card_box = card_box.child(status_dot(p.rx, "已是最新版本".into()));
            }
            UpdaterUiState::Error(msg) => {
                let text = if msg.trim().is_empty() {
                    "更新失败,请重试".into()
                } else {
                    msg.clone()
                };
                card_box = card_box.child(status_dot(p.error, text));
            }
            UpdaterUiState::Downloading { downloaded, total } => {
                let pct = if *total > 0 {
                    ((*downloaded as f64 / *total as f64) * 100.0)
                        .round()
                        .clamp(0.0, 100.0) as u32
                } else {
                    0
                };
                card_box = card_box.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .mt(px(12.))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_size(px(11.))
                                .text_color(p.muted_foreground)
                                .child("下载中…")
                                .child(if *total > 0 {
                                    format!("{pct}%")
                                } else {
                                    "下载中…".into()
                                }),
                        )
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
                        ),
                );
            }
            UpdaterUiState::Installing => {
                card_box = card_box.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .mt(px(12.))
                        .text_size(px(11.))
                        .text_color(p.primary)
                        .child(neo_icon("icons/rocket.svg", 12.0, p.primary))
                        .child("安装中,即将重启…"),
                );
            }
            UpdaterUiState::Available { version } => {
                let ver_for_ignore = version.clone();
                let already_ignored = ignored_version == *version;
                let notes_open = self.updater_notes_open;
                let muted = p.muted_foreground;
                card_box = card_box
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.))
                            .mt(px(8.))
                            .child(
                                div()
                                    .id("upd-recheck")
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .underline()
                                    .cursor(CursorStyle::PointingHand)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|s, _, _, cx| {
                                            s.hub
                                                .update(cx, |h, cx| h.check_for_updates_manual(cx));
                                        }),
                                    )
                                    .child("重新检查"),
                            )
                            .child(
                                div()
                                    .id("upd-ignore")
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .underline()
                                    .when(saving_pref || already_ignored, |el| el.opacity(0.5))
                                    .when(!(saving_pref || already_ignored), |el| {
                                        el.cursor(CursorStyle::PointingHand).on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |s, _, _, cx| {
                                                s.hub.update(cx, |h, cx| {
                                                    h.ignore_update_version(&ver_for_ignore, cx)
                                                });
                                            }),
                                        )
                                    })
                                    .child(if already_ignored {
                                        "已忽略此版本的自动提醒"
                                    } else {
                                        "忽略此版本"
                                    }),
                            ),
                    )
                    .when(!notes.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .mt(px(10.))
                                .child(
                                    div()
                                        .id("upd-notes-toggle")
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.))
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .cursor(CursorStyle::PointingHand)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|s, _, _, cx| {
                                                s.updater_notes_open = !s.updater_notes_open;
                                                cx.notify();
                                            }),
                                        )
                                        .child(neo_icon(
                                            if notes_open {
                                                "icons/chevron-down.svg"
                                            } else {
                                                "icons/chevron-right.svg"
                                            },
                                            12.0,
                                            muted,
                                        ))
                                        .child("更新说明"),
                                )
                                .when(notes_open, |s| {
                                    s.child(
                                        div()
                                            .id("upd-notes-scroll")
                                            .max_h(px(144.))
                                            .mt(px(8.))
                                            .overflow_y_scroll()
                                            .text_size(px(12.))
                                            .text_color(p.foreground)
                                            .child(notes.clone()),
                                    )
                                }),
                        )
                    });
            }
            UpdaterUiState::Idle { latest: false } => {}
        }

        let auto_help_text = if updates_enabled {
            "启动后后台检查，有更新时在标题栏提醒；不会自动下载安装。此项修改立即保存。"
        } else {
            "当前构建未启用网络更新检查。此项修改会立即保存。"
        };

        card_box.child(
            div()
                .mt(px(8.))
                .pt(px(8.))
                .border_t_1()
                .border_color(p.border)
                .child(switch_row(
                    "upd-auto-toggle",
                    "自动检查更新",
                    auto_check,
                    saving_pref,
                    Some(self.help("upd-auto", true, "自动检查更新", auto_help_text, p, cx)),
                    p,
                    cx.listener(move |s, _, _, cx| {
                        s.hub
                            .update(cx, |h, cx| h.set_update_auto_check(!auto_check, cx));
                    }),
                ))
                .child(
                    div()
                        .mt(px(2.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(self.about_disclosure(
                            "about-update-source",
                            "自定义更新地址",
                            p,
                            cx,
                        ))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted_foreground)
                                .child(if source_configured {
                                    "已配置"
                                } else {
                                    "默认源"
                                }),
                        ),
                )
                .when(self.is_section_open("about-update-source"), |el| {
                    el.child(self.wrap_input_ctx(source, white_input(source, p).w_full(), cx))
                        .child(
                            div()
                                .mt(px(4.))
                                .text_size(px(11.))
                                .text_color(p.muted_foreground)
                                .child("支持 HTTP/HTTPS（仍校验签名），留空使用默认源。保存后完全退出并重启生效。"),
                        )
                })
                .when_some(pref_error, |el, err| {
                    el.child(
                        div()
                            .mt(px(4.))
                            .text_size(px(11.))
                            .text_color(p.error)
                            .child(err),
                    )
                }),
        )
    }

    fn switch_interface(&mut self, keep: bool, cx: &mut Context<Self>) {
        if self.busy || self.saving {
            return;
        }
        let core = self.hub.read(cx).core.clone();
        let previous = self.other_interface.release_id.clone();
        self.other_interface = core.switch_info();
        let info = &self.other_interface;
        let ports_changed = self.switch_ports != info.ports || previous != info.release_id;
        self.switch_message = if !info.compatible {
            self.switch_confirm = false;
            self.switch_ports.clear();
            cx.open_url("https://github.com/Alzeros/NeoSerial/releases");
            "请选择 NeoSerial 的 x64 安装包，安装后点击「重新检测」。".into()
        } else if self.dirty() {
            self.switch_confirm = false;
            "请先保存或取消设置修改。".into()
        } else if info.busy {
            self.switch_confirm = false;
            "正在连接、发送文件或执行序列，请完成后再切换。".into()
        } else if !keep && !info.ports.is_empty() && info.release_id.is_none() {
            self.switch_confirm = false;
            self.switch_ports = info.ports.clone();
            format!(
                "{} 仍在使用。请先停止记录、重连或断开串口，也可以选择「同时打开」。",
                info.ports.join("、")
            )
        } else if !keep && (!self.switch_confirm || ports_changed) {
            self.switch_confirm = true;
            self.switch_ports = info.ports.clone();
            if info.ports.is_empty() {
                "将保存草稿并退出原生版，由经典版接管 MCP 服务。".into()
            } else {
                format!(
                    "将断开 {} 并退出原生版，由经典版接管 MCP 服务。如需保留连接请选「同时打开」。",
                    info.ports.join("、")
                )
            }
        } else if let Err(e) = self.hub.update(cx, |h, _| h.scripts.flush(&core)) {
            e
        } else {
            let release_id = if keep { None } else { info.release_id.clone() };
            self.switch_confirm = false;
            self.switch_ports.clear();
            self.busy = true;
            let runtime = core.runtime.clone();
            let hub = self.hub.clone();
            cx.spawn(async move |this, cx| {
                let result = runtime
                    .spawn_blocking(move || {
                        neoserial_core::switch_to_classic(&core, keep, release_id)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                if result.is_ok() && !keep {
                    // 设置窗口可能已经关闭。由进程级 AppHub 统一退出，包括后台托盘。
                    cx.update(|cx| hub.update(cx, |h, cx| h.request_quit(cx)));
                    return;
                }
                let _ = this.update(cx, |s, cx| {
                    s.busy = false;
                    s.switch_message = result.err().unwrap_or_else(|| {
                        "已请求打开经典版，当前连接和 MCP 服务保持不变。".into()
                    });
                    cx.notify();
                });
            })
            .detach();
            if keep {
                "正在打开…".into()
            } else {
                "正在切换…".into()
            }
        };
        cx.notify();
    }

    fn edition_trait_row(
        label: &'static str,
        text: &'static str,
        p: &crate::theme::NeoPalette,
    ) -> Div {
        div()
            .flex()
            .items_baseline()
            .gap(px(6.))
            .text_size(px(11.))
            .line_height(px(16.))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(p.foreground.opacity(0.75))
                    .child(label),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .text_color(p.muted_foreground)
                    .child(text),
            )
    }

    fn interface_card(&self, p: &crate::theme::NeoPalette, cx: &Context<Self>) -> Div {
        let info = &self.other_interface;
        let detail = match &info.version {
            Some(v) if info.compatible => format!("已安装 v{v}"),
            Some(v) => format!("v{v} 需升级"),
            None => "未安装".into(),
        };
        let confirming = self.switch_confirm && info.compatible;
        let has_port_disconnect = confirming && !self.switch_ports.is_empty();
        let has_details = info.compatible || !info.notice.is_empty();
        let busy = self.busy || self.saving;
        let active_bg = gpui_kit::gpui::Hsla {
            a: 0.06,
            ..p.primary
        };
        let badge_bg = gpui_kit::gpui::Hsla {
            a: 0.14,
            ..p.primary
        };
        div()
            .w_full()
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.muted_foreground)
                            .child("界面版本"),
                    )
                    .child(
                        div()
                            .id("refresh-interface")
                            .text_size(px(12.))
                            .text_color(p.primary)
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|s, _, _, cx| {
                                    s.other_interface = s.hub.read(cx).core.switch_info();
                                    s.switch_ports.clear();
                                    s.switch_confirm = false;
                                    s.switch_message.clear();
                                    cx.notify();
                                }),
                            )
                            .child("重新检测"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(p.primary)
                            .bg(active_bg)
                            .px(px(10.))
                            .py(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.foreground)
                                            .child("原生版 GPUI"),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .py(px(2.))
                                            .rounded(px(4.))
                                            .bg(badge_bg)
                                            .text_size(px(10.))
                                            .line_height(px(10.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.primary)
                                            .child("当前使用"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(Self::edition_trait_row("优点", "Rust 原生界面，无需 WebView2", p))
                                    .child(Self::edition_trait_row("不足", "架构较新，部分细节仍在完善", p)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(p.border)
                            .px(px(10.))
                            .py(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.muted_foreground)
                                            .child("经典版 Tauri"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(p.muted_foreground)
                                            .child(detail),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(Self::edition_trait_row("优点", "界面成熟，细节与兼容性更稳", p))
                                    .child(Self::edition_trait_row("不足", "依赖 WebView2，内存占用偏高", p)),
                            ),
                    ),
            )
            .when(!self.switch_message.is_empty(), |el| {
                el.child(
                    div()
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(p.border)
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.foreground)
                        .child(self.switch_message.clone()),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .when(confirming, |el| {
                        el.child(btn_primary(
                            "confirm-switch-interface",
                            if has_port_disconnect {
                                "断开并切换"
                            } else {
                                "确认切换"
                            },
                            None,
                            busy,
                            28.,
                            12.,
                            12.,
                            p,
                            cx.listener(|s, _, _, cx| s.switch_interface(false, cx)),
                        ))
                        .child(btn_secondary(
                            "open-both",
                            "同时打开",
                            None,
                            None,
                            busy,
                            28.,
                            10.,
                            12.,
                            false,
                            p,
                            cx.listener(|s, _, _, cx| s.switch_interface(true, cx)),
                        ))
                        .child(btn_ghost(
                            "cancel-switch",
                            "取消",
                            busy,
                            28.,
                            8.,
                            12.,
                            p,
                            cx.listener(|s, _, _, cx| {
                                s.switch_confirm = false;
                                s.switch_ports.clear();
                                s.switch_message.clear();
                                cx.notify();
                            }),
                        ))
                    })
                    .when(!confirming, |el| {
                        el.child(btn_secondary(
                            "switch-interface",
                            if info.compatible {
                                "切换至经典版"
                            } else {
                                "获取经典版"
                            },
                            None,
                            None,
                            busy,
                            28.,
                            12.,
                            12.,
                            false,
                            p,
                            cx.listener(|s, _, _, cx| s.switch_interface(false, cx)),
                        ))
                        .when(info.compatible, |el| {
                            el.child(btn_secondary(
                                "open-both",
                                "同时打开",
                                None,
                                None,
                                busy,
                                28.,
                                10.,
                                12.,
                                false,
                                p,
                                cx.listener(|s, _, _, cx| s.switch_interface(true, cx)),
                            ))
                        })
                    })
                    .when(has_details, |el| {
                        let label = if info.notice.is_empty() {
                            "切换说明"
                        } else if info.shared {
                            "切换说明与迁移记录"
                        } else {
                            "查看共享状态"
                        };
                        el.child(div().ml_auto().child(self.about_disclosure("about-switch-details", label, p, cx)))
                    }),
            )
            .when(has_details && self.is_section_open("about-switch-details"), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(p.border)
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.muted_foreground)
                        .when(info.compatible, |details| details.child("切换会退出当前版，由目标版接管 MCP。同时打开时，MCP 仍由先启动服务的版本提供。"))
                        .when(info.compatible && info.shared, |details| details.child("两版共用快捷指令、模板、发送历史和串口偏好。"))
                        .when(!info.notice.is_empty(), |details| details.child(info.notice.clone())),
                )
            })
    }

    pub(super) fn about(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = NeoThemeState::global(cx).palette.clone();
        let diag_dir = self.hub.read(cx).diagnostics.panics_dir().to_path_buf();
        let muted = p.muted_foreground;
        let diag_msg = self.status.clone();

        let diag_card = div()
            .flex()
            .flex_col()
            .w_full()
            .border_t_1()
            .border_color(p.border)
            .px(px(4.))
            .pt(px(8.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.foreground)
                                    .child("应用诊断日志"),
                            )
                            .child(self.help(
                                "diag-help",
                                true,
                                "应用诊断日志",
                                "按需导出本机环境、必要设置、连接状态、本次运行的最近异常和崩溃记录。仅崩溃记录自动保存到本机。\n不采集串口收发正文和 MCP 调用内容。异常文本可能包含业务信息，分享前请检查。",
                                &p,
                                cx,
                            ))
                            .child(
                                div()
                                    .id("open-diag-dir")
                                    .ml(px(6.))
                                    .text_size(px(11.5))
                                    .text_color(muted)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(move |s| s.underline())
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |s, _, _, cx| {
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
                                        }),
                                    )
                                    .child("崩溃目录"),
                            ),
                    )
                    .child(btn_secondary(
                        "export-diag",
                        if self.busy {
                            "正在导出…"
                        } else {
                            "导出诊断日志"
                        },
                        Some("icons/download.svg"),
                        None,
                        self.busy,
                        24.,
                        10.,
                        12.,
                        false,
                        &p,
                        cx.listener(|s, _, _, cx| s.export_diagnostics(cx)),
                    )),
            )
            .when_some(diag_msg, |el, msg| match msg {
                Ok(text) => el.child(
                    div()
                        .mt(px(8.))
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(text),
                ),
                Err(err) => el.child(
                    div()
                        .mt(px(8.))
                        .text_size(px(12.))
                        .text_color(p.error)
                        .child(err),
                ),
            });

        div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(520.))
            .mx_auto()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(4.))
                    .pb(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(app_icon_element(40., window.scale_factor())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .line_height(px(20.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.foreground)
                                            .child("NeoSerial"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(muted)
                                            .child("当前使用原生版 GPUI"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("open-github")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(muted)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.7))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.open_url("https://github.com/Alzeros/NeoSerial");
                            })
                            .child(neo_icon("icons/github.svg", 13.0, muted))
                            .child("GitHub 源码"),
                    ),
            )
            .child(self.interface_card(&p, cx))
            .child(self.updater_card(&p, cx))
            .child(diag_card)
    }

    pub(super) fn general(&self, cx: &Context<Self>) -> Div {
        let p = NeoThemeState::global(cx).palette.clone();
        let hub = self.hub.read(cx);
        let dirs = config::data_dirs(&hub.core);
        let baud_items = self.draft.current["presets"]["baud_rates"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let baud_summary = {
            let parts: Vec<String> = baud_items.iter().map(|v| v.to_string()).collect();
            if parts.is_empty() {
                "无".into()
            } else {
                parts.join(" · ")
            }
        };

        let send_punct = self.draft.current["ui"]["send_halfwidth_punct"]
            .as_bool()
            .unwrap_or(true);
        let send_summary = if send_punct {
            "中文标点转半角"
        } else {
            "原样发送"
        };
        let send_help = if send_punct {
            "把中文标点(？，：（）等)转成半角再发,引号内的不动。只影响输入框与快捷指令,MCP 和 HEX 模式不受影响。"
        } else {
            "原样透传,中文标点按 UTF-8 多字节发出去,模组通常回 ERROR。只影响输入框与快捷指令。"
        };

        let show_log_tools = self.draft.current["ui"]["show_log_tools"]
            .as_bool()
            .unwrap_or(false);
        let show_file_log = self.draft.current["ui"]["show_file_log_panel"]
            .as_bool()
            .unwrap_or(true);
        let panels_summary = match (show_log_tools, show_file_log) {
            (true, true) => "全部显示",
            (true, false) => "仅筛选工具",
            (false, true) => "仅文件与日志",
            (false, false) => "全部隐藏",
        };

        let bg_mode = self.draft.current["ui"]["background_mode"]
            .as_bool()
            .unwrap_or(false);
        let app_summary = if bg_mode {
            "托盘常驻"
        } else {
            "关窗即退出"
        };
        let bg_help = if bg_mode {
            "关窗后串口收发、日志记录、序列和 MCP 服务会继续运行。右键托盘图标可重新打开窗口或退出。"
        } else {
            "关窗会断开本窗口建立的串口。关闭最后一个窗口会退出应用并停止 MCP 服务。服务运行时首次关窗会询问是否留在后台，AI 建立的串口仍在线时每次都会确认。"
        };

        let dirs_summary = match dirs.mode {
            neoserial_core::DirMode::Portable => "便携模式",
            neoserial_core::DirMode::Custom => "自定义目录",
            neoserial_core::DirMode::Standard => "系统标准位置",
        };

        let baud_body = {
            let chips = baud_items.into_iter().enumerate().map(|(i, item)| {
                let fixed = matches!(item.as_u64(), Some(9600 | 115200 | 921600));
                let text = item.to_string();
                chip_pill(
                    ("baud-rm", i),
                    text,
                    !fixed,
                    &p,
                    cx.listener(move |s, _, _, cx| {
                        let mut list = s.draft.current["presets"]["baud_rates"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        if i < list.len() {
                            list.remove(i);
                            s.set("/presets/baud_rates", json!(list), cx);
                        }
                    }),
                )
            });
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(8.))
                        .mb(px(12.))
                        .min_h(px(28.))
                        .children(chips),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            self.wrap_input_ctx(
                                &self.fields["baud"],
                                white_input(&self.fields["baud"], &p).w_full(),
                                cx,
                            )
                            .flex_1(),
                        )
                        .child(btn_secondary(
                            "baud-add",
                            "添加",
                            None,
                            None,
                            false,
                            30.,
                            14.,
                            13.,
                            false,
                            &p,
                            cx.listener(|s, _, w, cx| s.add_item("baud", w, cx)),
                        )),
                )
                .into_any_element()
        };

        let send_body = switch_row(
            "sw-send-punct",
            "中文标点转半角",
            send_punct,
            false,
            Some(self.help("send-punct", true, "中文标点转半角", send_help, &p, cx)),
            &p,
            cx.listener(move |s, _, _, cx| {
                s.set("/ui/send_halfwidth_punct", json!(!send_punct), cx);
            }),
        )
        .into_any_element();

        let panels_body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(switch_row(
                "sw-log-tools",
                "显示日志筛选工具",
                show_log_tools,
                false,
                Some(self.help(
                    "log-tools",
                    false,
                    "日志筛选工具",
                    "关闭后隐藏整个筛选工具区和标题栏，释放日志显示空间，同时清除筛选条件并退出记录选择。不影响日志接收、搜索、暂停或跟随。",
                    &p,
                    cx,
                )),
                &p,
                cx.listener(move |s, _, _, cx| {
                    s.set("/ui/show_log_tools", json!(!show_log_tools), cx);
                }),
            ))
            .child(switch_row(
                "sw-file-log",
                "显示文件发送 / 日志保存区",
                show_file_log,
                false,
                Some(self.help(
                    "file-log",
                    false,
                    "文件发送 / 日志保存区",
                    "关闭后隐藏整个文件发送、日志保存区域及折叠标题栏。仅控制界面显示，不会停止已开始的文件发送或日志存盘，也不影响 MCP 对应功能；需要操作时可重新开启。",
                    &p,
                    cx,
                )),
                &p,
                cx.listener(move |s, _, _, cx| {
                    s.set("/ui/show_file_log_panel", json!(!show_file_log), cx);
                }),
            ))
            .into_any_element();

        let exit_armed = self.exit_armed;
        let app_body = div()
            .flex()
            .flex_col()
            .child(switch_row(
                "sw-bg-mode",
                "托盘常驻",
                bg_mode,
                false,
                Some(self.help("bg-mode", true, "托盘常驻", bg_help, &p, cx)),
                &p,
                cx.listener(move |s, _, _, cx| {
                    s.set("/ui/background_mode", json!(!bg_mode), cx);
                }),
            ))
            .child(
                div()
                    .mt(px(12.))
                    .pt(px(12.))
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(p.foreground)
                            .child("退出 NeoSerial"),
                    )
                    .child(self.help(
                        "exit-app",
                        true,
                        "退出 NeoSerial",
                        "断开所有连接并停止 MCP(agent 正连着也会断)。需要再点一次确认,3 秒内不点则取消。",
                        &p,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(if exit_armed {
                        btn_danger_solid(
                            "exit-btn",
                            "确认退出?",
                            self.saving,
                            24.,
                            10.,
                            12.,
                            &p,
                            cx.listener(|s, _, _, cx| s.handle_exit_click(cx)),
                        )
                        .into_any_element()
                    } else {
                        btn_secondary(
                            "exit-btn",
                            "退出",
                            None,
                            None,
                            self.saving,
                            24.,
                            10.,
                            12.,
                            true,
                            &p,
                            cx.listener(|s, _, _, cx| s.handle_exit_click(cx)),
                        )
                        .into_any_element()
                    }),
            )
            .when(exit_armed, |el| {
                el.child(
                    div()
                        .mt(px(4.))
                        .text_size(px(12.))
                        .text_color(p.error)
                        .child("再点一次立即退出;3 秒内不点则取消。"),
                )
            })
            .into_any_element();

        let dir_row = |id: &'static str, label: &'static str, path: String, cache: bool| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .text_size(px(12.))
                .child(
                    div()
                        .w(px(32.))
                        .flex_shrink_0()
                        .text_color(p.muted_foreground)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family("Consolas")
                        .text_color(p.foreground)
                        .child(path),
                )
                .child(btn_secondary(
                    id,
                    "打开",
                    None,
                    Some(p.primary),
                    false,
                    24.,
                    10.,
                    12.,
                    false,
                    &p,
                    cx.listener(move |s, _, _, cx| {
                        s.status = config::open_data_dir(
                            &s.hub.read(cx).core,
                            cache,
                            id == "open-shared-dir",
                        )
                        .err()
                        .map(Err);
                        cx.notify();
                    }),
                ))
        };

        let dirs_body = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(dir_row("open-cfg-dir", "配置", dirs.config, false))
            .when_some(dirs.shared, |el, root| {
                el.child(dir_row("open-shared-dir", "共享", root, false))
            })
            .child(dir_row("open-cache-dir", "缓存", dirs.local, true))
            .into_any_element();

        let baud_open = self.is_section_open("baud");
        let send_open = self.is_section_open("send");
        let panels_open = self.is_section_open("main-panels");
        let app_open = self.is_section_open("app");
        let dirs_open = self.is_section_open("dirs");

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(settings_group(
                "串口与发送",
                true,
                GroupVariant::Rows,
                None,
                None,
                vec![
                    collapsible_row(
                        "baud",
                        "预设波特率",
                        baud_summary,
                        baud_open,
                        Some(self.help(
                            "baud",
                            false,
                            "预设波特率",
                            "添加后可在连接栏波特率下拉中选择。内置三项不可删除。",
                            &p,
                            cx,
                        )),
                        &p,
                        cx.listener(|s, _, _, cx| s.toggle_section("baud", cx)),
                        Some(baud_body),
                    )
                    .into_any_element(),
                    collapsible_row(
                        "send",
                        "发送处理",
                        send_summary.into(),
                        send_open,
                        None,
                        &p,
                        cx.listener(|s, _, _, cx| s.toggle_section("send", cx)),
                        Some(send_body),
                    )
                    .into_any_element(),
                ],
                &p,
            ))
            .child(settings_group(
                "应用",
                false,
                GroupVariant::Rows,
                None,
                None,
                vec![
                    collapsible_row(
                        "main-panels",
                        "主界面功能区",
                        panels_summary.into(),
                        panels_open,
                        None,
                        &p,
                        cx.listener(|s, _, _, cx| s.toggle_section("main-panels", cx)),
                        Some(panels_body),
                    )
                    .into_any_element(),
                    collapsible_row(
                        "app",
                        "后台与退出",
                        app_summary.into(),
                        app_open,
                        None,
                        &p,
                        cx.listener(|s, _, _, cx| s.toggle_section("app", cx)),
                        Some(app_body),
                    )
                    .into_any_element(),
                    collapsible_row(
                        "dirs",
                        "数据目录",
                        dirs_summary.into(),
                        dirs_open,
                        Some(self.help(
                            "dirs",
                            true,
                            "数据目录",
                            "共享目录中的 backup 保存首次迁移备份，conflicts 保存冲突副本。\nGPUI 正式版用 NEOSERIAL_GPUI_DATA 指定私有目录，或在程序旁创建 neoserial-gpui.portable。自定义目录需另设 NEOSERIAL_SHARED_DIR 才启用共享。",
                            &p,
                            cx,
                        )),
                        &p,
                        cx.listener(|s, _, _, cx| s.toggle_section("dirs", cx)),
                        Some(dirs_body),
                    )
                    .into_any_element(),
                ],
                &p,
            ))
    }

    pub(super) fn logs(&self, cx: &Context<Self>) -> Div {
        let p = NeoThemeState::global(cx).palette.clone();
        let ui = &self.draft.current["ui"];
        let enc_raw = ui["text_encoding"].as_str().unwrap_or("Ascii");
        let enc_label = match enc_raw {
            "Utf8" | "utf8" => "UTF-8",
            "Gbk" | "gbk" => "GBK",
            _ => "ASCII",
        };
        let pause_follow = ui["pause_follow_on_scroll"].as_bool().unwrap_or(false);
        let enc_summary = if pause_follow {
            format!("{enc_label} · 上滚暂停")
        } else {
            enc_label.to_string()
        };

        let ring_lines = ui["ring_buffer_capacity"].as_u64().unwrap_or(5000);
        let buf_mib = ui["log_buffer_max_bytes"].as_u64().unwrap_or(4 * 1048576) / 1048576;
        let buf_summary = format!("{} 行 · {} MiB", format_with_commas(ring_lines), buf_mib);

        let kw_items = self.draft.current["error_keywords"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let kw_summary = if kw_items.is_empty() {
            "未设置".into()
        } else {
            format!("{} 个", kw_items.len())
        };

        let preview_size = (ui["log_font_size"].as_u64().unwrap_or(14) as f32).clamp(10., 22.);
        let preview_lh = (ui["log_line_height"].as_f64().unwrap_or(1.6) as f32).clamp(1.0, 3.0);
        let full_dir = ui["log_dir_label"].as_str() == Some("full");
        let latin_font = ui["log_font_latin"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
            .unwrap_or("Consolas")
            .to_string();

        let enc_body = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(13.))
                            .text_color(p.foreground)
                            .child("文本编码")
                            .child(self.help(
                                "text-enc",
                                false,
                                "文本编码",
                                "HEX显示关闭时的文本模式解码方式。",
                                &p,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.))
                            .child(seg_btn(
                                "enc-ascii",
                                "ASCII",
                                enc_raw.eq_ignore_ascii_case("ascii"),
                                &p,
                                cx.listener(|s, _, _, cx| {
                                    s.set("/ui/text_encoding", json!("Ascii"), cx)
                                }),
                            ))
                            .child(seg_btn(
                                "enc-utf8",
                                "UTF-8",
                                enc_raw.eq_ignore_ascii_case("utf8"),
                                &p,
                                cx.listener(|s, _, _, cx| {
                                    s.set("/ui/text_encoding", json!("Utf8"), cx)
                                }),
                            ))
                            .child(seg_btn(
                                "enc-gbk",
                                "GBK",
                                enc_raw.eq_ignore_ascii_case("gbk"),
                                &p,
                                cx.listener(|s, _, _, cx| {
                                    s.set("/ui/text_encoding", json!("Gbk"), cx)
                                }),
                            )),
                    ),
            )
            .child(
                div().mt(px(12.)).child(switch_row(
                    "sw-pause-follow",
                    "上滚时暂停跟随",
                    pause_follow,
                    false,
                    Some(self.help(
                        "pause-follow",
                        false,
                        "上滚时暂停跟随",
                        "开启后，上滚会停止跟随，需手动恢复。关闭时，新日志仍自动滚到底部。不影响暂停显示。",
                        &p,
                        cx,
                    )),
                    &p,
                    cx.listener(move |s, _, _, cx| {
                        s.set("/ui/pause_follow_on_scroll", json!(!pause_follow), cx);
                    }),
                )),
            )
            .into_any_element();

        let buf_body = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .mb(px(16.))
                    .child(div().w(px(64.)).text_size(px(13.)).child("保留行数"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Slider::new(&self.sliders["/ui/ring_buffer_capacity"])),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .text_size(px(13.))
                            .text_color(p.muted_foreground)
                            .flex()
                            .justify_end()
                            .child(format_with_commas(ring_lines)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(div().w(px(64.)).text_size(px(13.)).child("数据大小"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Slider::new(&self.sliders["/ui/log_buffer_max_bytes"])),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .text_size(px(13.))
                            .text_color(p.muted_foreground)
                            .flex()
                            .justify_end()
                            .child(format!("{buf_mib} MiB")),
                    ),
            )
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(12.))
                    .text_color(p.muted_foreground)
                    .child("达到任一上限就从最旧记录淘汰，调小立即生效。"),
            )
            .into_any_element();

        let kw_body = {
            let has_kw = !kw_items.is_empty();
            let chips = kw_items.into_iter().enumerate().map(|(i, item)| {
                let text = item
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| item.to_string());
                chip_pill(
                    ("kw-rm", i),
                    text,
                    true,
                    &p,
                    cx.listener(move |s, _, _, cx| {
                        let mut list = s.draft.current["error_keywords"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        if i < list.len() {
                            list.remove(i);
                            s.set("/error_keywords", json!(list), cx);
                        }
                    }),
                )
            });
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(8.))
                        .mb(px(12.))
                        .min_h(px(28.))
                        .when(has_kw, |el| el.children(chips))
                        .when(!has_kw, |el| {
                            el.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.muted_foreground)
                                    .child("暂无关键词(不标红任何行)"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            self.wrap_input_ctx(
                                &self.fields["keyword"],
                                white_input(&self.fields["keyword"], &p).w_full(),
                                cx,
                            )
                            .flex_1(),
                        )
                        .child(btn_secondary(
                            "kw-add",
                            "添加",
                            None,
                            None,
                            false,
                            30.,
                            14.,
                            13.,
                            false,
                            &p,
                            cx.listener(|s, _, w, cx| s.add_item("keyword", w, cx)),
                        )),
                )
                .into_any_element()
        };

        let resolved_latin = crate::views::log_view::resolve_installed_mono_font(&latin_font, cx);
        let sample_line = |is_tx: bool, ts: &'static str, body: &'static str| {
            let badge_label = match (full_dir, is_tx) {
                (true, true) => "发送",
                (true, false) => "接收",
                (false, true) => "Tx",
                (false, false) => "Rx",
            };
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .px(px(4.))
                .py(px(1.))
                .font_family(resolved_latin.clone())
                .text_size(px(preview_size))
                .line_height(px((preview_size * preview_lh).round()))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .pr(px(8.))
                        .mr(px(8.))
                        .border_r_1()
                        .border_color(p.border)
                        .child(dir_badge(is_tx, badge_label, &p))
                        .child(div().text_color(p.muted_foreground).child(ts)),
                )
                .child(div().min_w_0().text_color(p.foreground).child(body))
        };

        let enc_open = self.is_section_open("log-enc");
        let buf_open = self.is_section_open("log-buf");
        let kw_open = self.is_section_open("log-kw");

        let display_body = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .px(px(8.))
                    .mb(px(16.))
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
                                    .text_size(px(13.))
                                    .child("英文字体"),
                            )
                            .child(
                                div()
                                    .w(px(130.))
                                    .flex_shrink_0()
                                    .child(self.selects["/ui/log_font_latin"].clone()),
                            )
                            .child(div().flex_1())
                            .child(div().flex_shrink_0().text_size(px(13.)).child("中文字体"))
                            .child(
                                div()
                                    .w(px(130.))
                                    .flex_shrink_0()
                                    .child(self.selects["/ui/log_font_cjk"].clone()),
                            ),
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
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(13.))
                                    .child("字号")
                                    .child(
                                        div()
                                            .text_color(p.muted_foreground)
                                            .child(format!("{}px", preview_size as u32)),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(130.))
                                    .flex_shrink_0()
                                    .child(Slider::new(&self.sliders["/ui/log_font_size"])),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(13.))
                                    .child("行高")
                                    .child(
                                        div()
                                            .text_color(p.muted_foreground)
                                            .child(format!("{preview_lh:.1}")),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(130.))
                                    .flex_shrink_0()
                                    .child(Slider::new(&self.sliders["/ui/log_line_height"])),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .mb(px(16.))
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_size(px(13.))
                            .child("方向标签"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.))
                            .child(seg_btn(
                                "dir-short",
                                "Tx / Rx",
                                !full_dir,
                                &p,
                                cx.listener(|s, _, _, cx| {
                                    s.set("/ui/log_dir_label", json!("short"), cx)
                                }),
                            ))
                            .child(seg_btn(
                                "dir-full",
                                "发送 / 接收",
                                full_dir,
                                &p,
                                cx.listener(|s, _, _, cx| {
                                    s.set("/ui/log_dir_label", json!("full"), cx)
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p(px(12.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.background_data)
                    .child(sample_line(true, "10:39:47.362", "AT"))
                    .child(sample_line(false, "10:39:47.484", "OK"))
                    .child(sample_line(true, "10:39:47.545", "AT+CSQ"))
                    .child(sample_line(false, "10:39:47.612", "模块就绪")),
            )
            .into_any_element();

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(settings_group(
                "内容",
                true,
                GroupVariant::Rows,
                None,
                None,
                vec![
                    collapsible_row(
                        "log-enc",
                        "编码与跟随",
                        enc_summary,
                        enc_open,
                        None,
                        &p,
                        cx.listener(|s, _, _, cx| s.toggle_section("log-enc", cx)),
                        Some(enc_body),
                    )
                    .into_any_element(),
                    collapsible_row(
                        "log-buf",
                        "缓存上限",
                        buf_summary,
                        buf_open,
                        Some(self.help(
                            "log-buf",
                            false,
                            "缓存上限",
                            "按原始数据字节计量，实际内存占用会更高；单条内容超过大小上限时会显示省略提示；文件存盘不受此限。",
                            &p,
                            cx,
                        )),
                        &p,
                        cx.listener(|s, _, _, cx| s.toggle_section("log-buf", cx)),
                        Some(buf_body),
                    )
                    .into_any_element(),
                    collapsible_row(
                        "log-kw",
                        "错误关键词",
                        kw_summary,
                        kw_open,
                        Some(self.help(
                            "log-kw",
                            false,
                            "错误关键词",
                            "接收行含其中任一词就整行标红(大小写无关,自己发的内容不参与)。改完即时生效,不必重连。",
                            &p,
                            cx,
                        )),
                        &p,
                        cx.listener(|s, _, _, cx| s.toggle_section("log-kw", cx)),
                        Some(kw_body),
                    )
                    .into_any_element(),
                ],
                &p,
            ))
            .child(settings_group(
                "显示",
                false,
                GroupVariant::Padded,
                Some(self.help(
                    "log-display",
                    false,
                    "显示",
                    "英文字体用于 ASCII/HEX 对齐（等宽），中文字体渲染中文内容，两者自动拼成回退栈，即时预览。",
                    &p,
                    cx,
                )),
                None,
                vec![display_body],
                &p,
            ))
    }

    pub(super) fn appearance(&self, cx: &Context<Self>) -> Div {
        let p = NeoThemeState::global(cx).palette.clone();
        let current = self.draft.current["presets"]["theme"]
            .as_str()
            .unwrap_or("preset-1");
        let theme_card = |preset: ThemePreset| {
            let key = preset.key();
            let pal = CustomThemePalette::preset(preset);
            let selected = current == key;
            let bg_c = neoserial_core::ui_logic::theme::ThemeRgba::from_hex(&pal.background)
                .map(crate::theme::to_hsla)
                .unwrap_or(p.background);
            let ac_c = neoserial_core::ui_logic::theme::ThemeRgba::from_hex(&pal.primary)
                .map(crate::theme::to_hsla)
                .unwrap_or(p.primary);
            let off_border = p.border;
            let on_border = p.primary;
            let hover_border = if selected { p.primary } else { p.border_strong };
            div()
                .id(SharedString::from(format!("theme-card-{key}")))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.))
                .rounded(px(8.))
                .border_2()
                .px(px(10.))
                .py(px(8.))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.border_color(hover_border))
                .active(|s| s.opacity(0.86))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, _, _, cx| s.set("/presets/theme", json!(key), cx)),
                )
                .child(
                    div()
                        .relative()
                        .w(px(32.))
                        .h(px(32.))
                        .flex_shrink_0()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.border)
                        .bg(bg_c)
                        .child(
                            div()
                                .absolute()
                                .bottom(px(2.))
                                .right(px(2.))
                                .w(px(8.))
                                .h(px(8.))
                                .rounded(px(4.))
                                .bg(ac_c),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.foreground)
                                .child(preset.label()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(p.muted_foreground)
                                .child(pal.primary),
                        ),
                )
                .with_spring(
                    SharedString::from(format!("theme-card-border-{key}")),
                    crate::components::motion::state_spring(selected),
                    move |el, t| {
                        el.border_color(crate::components::motion::lerp_hsla(
                            off_border, on_border, t,
                        ))
                    },
                )
                .into_any_element()
        };

        let grid = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(self.hub.read(cx).settings.presets.theme == "custom", |el| {
                el.child(hint(
                    "已保留旧版自定义配色。应用新预设后，无法在此切回旧配色。",
                    cx,
                ))
            })
            .children(ThemePreset::ALL.chunks(2).map(|pair| {
                div()
                    .flex()
                    .gap(px(12.))
                    .children(pair.iter().copied().map(theme_card))
            }))
            .into_any_element();

        settings_group(
            "主题",
            true,
            GroupVariant::Bare,
            Some(self.help(
                "theme",
                false,
                "主题",
                "选择应用的整体配色方案，点击即时预览。",
                &p,
                cx,
            )),
            None,
            vec![grid],
            &p,
        )
    }
}
