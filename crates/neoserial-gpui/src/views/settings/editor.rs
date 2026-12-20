use super::*;
use crate::theme::{to_hsla, ThemeHighlightZone as Zone};
use gpui_kit::component::{
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    Colorize as _,
};
use gpui_kit::gpui::Hsla;
use neoserial_core::ui_logic::theme::{
    build_theme_file, contrast_ratio, parse_theme_file, ThemeRgba, CUSTOM_THEME_FIELDS,
};

fn zone(field: &str) -> Zone {
    match field {
        "background" => Zone::Background,
        "background-elevated" => Zone::Elevated,
        "background-input" => Zone::Input,
        "background-data" => Zone::Data,
        "background-deep" => Zone::Deep,
        "foreground" => Zone::Foreground,
        "foreground-secondary" => Zone::Secondary,
        "muted-foreground" => Zone::Muted,
        "primary" => Zone::Primary,
        "rx" => Zone::Rx,
        "tx" => Zone::Tx,
        "error" => Zone::Error,
        "warning" => Zone::Warning,
        _ => Zone::Border,
    }
}

fn color(hex: &str) -> Hsla {
    to_hsla(ThemeRgba::from_hex(hex).expect("规范色板"))
}

pub(super) struct ThemeEditor {
    hub: Entity<AppHub>,
    initial: CustomThemePalette,
    current: CustomThemePalette,
    pickers: HashMap<&'static str, Entity<ColorPickerState>>,
    fields: HashMap<&'static str, Entity<InputState>>,
    invalid: std::collections::HashSet<&'static str>,
    pub(super) saving: bool,
    status: Option<Result<String, String>>,
    _subs: Vec<Subscription>,
}

impl ThemeEditor {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let palette = normalize_custom_theme(Some(&NeoThemeState::global(cx).custom_vars));
        let vars = palette.to_vars_map();
        let mut pickers = HashMap::new();
        let mut fields = HashMap::new();
        let mut subs = Vec::new();
        for &(key, _) in CUSTOM_THEME_FIELDS {
            let picker = cx.new(|cx| ColorPickerState::new(w, cx).default_value(color(&vars[key])));
            let field = cx.new(|cx| InputState::new(w, cx).default_value(vars[key].clone()));
            subs.push(
                cx.subscribe_in(&picker, w, move |s, _, ev: &ColorPickerEvent, w, cx| {
                    if let ColorPickerEvent::Change(Some(value)) = ev {
                        // NeoSerial 的主题文件仅保存不透明的 #RRGGBB。
                        let text = Hsla { a: 1., ..*value }.to_hex();
                        s.fields[key].update(cx, |input, cx| input.set_value(text.clone(), w, cx));
                        s.change(key, &text, w, cx);
                    }
                }),
            );
            subs.push(
                cx.subscribe_in(&field, w, move |s, state, ev: &InputEvent, w, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let value = state.read(cx).value();
                        s.change(key, value.trim(), w, cx);
                    }
                }),
            );
            pickers.insert(key, picker);
            fields.insert(key, field);
        }
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |_, cx| {
            weak.upgrade().is_none_or(|s| !s.read(cx).saving)
        });
        hub.update(cx, |h, cx| h.preview_palette(Some(palette.clone()), cx));
        Self {
            hub,
            current: palette.clone(),
            initial: palette,
            pickers,
            fields,
            invalid: Default::default(),
            saving: false,
            status: None,
            _subs: subs,
        }
    }

    pub(super) fn dirty(&self) -> bool {
        self.current != self.initial || !self.invalid.is_empty()
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        self.hub.update(cx, |h, cx| {
            h.preview_palette(Some(self.current.clone()), cx)
        });
        cx.notify();
    }

    pub(super) fn change(
        &mut self,
        key: &'static str,
        value: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rgb) = ThemeRgba::from_hex(value) else {
            self.invalid.insert(key);
            cx.notify();
            return;
        };
        self.invalid.remove(key);
        self.pickers[key].update(cx, |picker, cx| picker.set_value(to_hsla(rgb), w, cx));
        let mut map = self.current.to_vars_map();
        map.insert(key.to_owned(), value.to_ascii_uppercase());
        self.current = normalize_custom_theme(Some(&map));
        self.preview(cx);
    }

    fn replace(&mut self, palette: CustomThemePalette, w: &mut Window, cx: &mut Context<Self>) {
        self.invalid.clear();
        self.current = palette;
        let vars = self.current.to_vars_map();
        for &(k, _) in CUSTOM_THEME_FIELDS {
            self.fields[k].update(cx, |s, cx| s.set_value(vars[k].clone(), w, cx));
            self.pickers[k].update(cx, |s, cx| s.set_value(color(&vars[k]), w, cx));
        }
        self.preview(cx);
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving || !self.invalid.is_empty() {
            return;
        }
        let snapshot = self.current.clone();
        let patch = json!({"presets":{"theme":"custom","custom_theme":snapshot.to_vars_map()}});
        let core = self.hub.read(cx).core.clone();
        let job = core
            .runtime
            .clone()
            .spawn(config::patch_settings(core, patch));
        self.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |editor, cx| {
                editor.saving = false;
                editor.status = Some(result.map(|_| {
                    editor.initial = snapshot;
                    editor.hub.update(cx, |hub, cx| {
                        hub.refresh_settings(cx);
                        cx.emit(HubNotification::ThemeSaved);
                    });
                    if editor.dirty() {
                        "已保存，仍有新修改".into()
                    } else {
                        "主题已保存".into()
                    }
                }));
                cx.notify();
            });
        })
        .detach();
    }

    fn import(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let core = self.hub.read(cx).core.clone();
        let picker = crate::host::dialog::open_file_async(crate::host::dialog::OpenFileRequest {
            title: "导入主题 JSON".into(),
            initial_dir: Some(core.paths.config_dir.clone()),
            filters: vec![
                crate::host::dialog::FileFilter::new("主题配置 (*.json)", "*.json"),
                crate::host::dialog::FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        });
        let previous = self.current.clone();
        cx.spawn_in(w, async move |this, cx| {
            let Ok(Ok(Some(path))) = picker.recv().await else {
                return;
            };
            let result = core
                .runtime
                .spawn(config::import_theme_file(
                    path.to_string_lossy().into_owned(),
                ))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .and_then(|v| parse_theme_file(&v).ok_or_else(|| "主题文件格式无效".to_owned()));
            let _ = this.update_in(cx, |s, w, cx| {
                match result {
                    Ok(palette) if previous == s.current => s.replace(palette, w, cx),
                    Ok(_) => s.status = Some(Err("读取期间色板已变化，请重新导入".into())),
                    Err(e) => s.status = Some(Err(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let core = self.hub.read(cx).core.clone();
        let picker = crate::host::dialog::save_file_async(crate::host::dialog::SaveFileRequest {
            title: "导出主题 JSON".into(),
            initial_dir: Some(core.paths.config_dir.clone()),
            default_name: Some("neoserial-theme.json".into()),
            default_ext: Some("json".into()),
            filters: vec![
                crate::host::dialog::FileFilter::new("主题配置 (*.json)", "*.json"),
                crate::host::dialog::FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        });
        let data = json!(build_theme_file(&self.current, None));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut path))) = picker.recv().await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension("json");
            }
            let result =
                if path == core.paths.settings_file() || path == core.paths.sequence_auto_file() {
                    Err("不能覆盖设置或序列文件".into())
                } else {
                    core.runtime
                        .spawn(config::export_theme_file(
                            path.to_string_lossy().into_owned(),
                            data,
                        ))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                };
            let _ = this.update(cx, |s, cx| {
                s.status = Some(result.map(|_| "已导出主题".into()));
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ThemeEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let invalid = !self.invalid.is_empty();
        let status = if invalid {
            Some(Err("颜色须为 #RRGGBB".into()))
        } else {
            self.status.clone()
        };
        let groups: &[(&str, &[(&str, &str)])] = &[
            ("背景颜色", &CUSTOM_THEME_FIELDS[0..5]),
            ("文字颜色", &CUSTOM_THEME_FIELDS[5..8]),
            ("功能色", &CUSTOM_THEME_FIELDS[8..13]),
            ("边框", &CUSTOM_THEME_FIELDS[13..14]),
        ];
        let mut grid = div().flex().flex_col().gap_3();
        for &(group_title, fields) in groups {
            let mut group_box = div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(hint(group_title, cx));
            for pair in fields.chunks(2) {
                let mut line = div().flex().gap_3();
                for &(key, label) in pair {
                    let target = zone(key);
                    line = line.child(
                        div()
                            .id(key)
                            .flex()
                            .flex_1()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1p5()
                            .rounded(px(p.radius_sm))
                            .bg(p.background_elevated)
                            .border_1()
                            .border_color(if self.invalid.contains(key) {
                                p.error
                            } else {
                                p.border_subtle
                            })
                            .hover(move |r| r.border_color(p.primary))
                            .on_hover(move |hover, _, cx| {
                                if *hover {
                                    set_highlight_zone(Some(target), cx);
                                } else if NeoThemeState::global(cx).highlight_zone == Some(target) {
                                    set_highlight_zone(None, cx);
                                }
                            })
                            .child(ColorPicker::new(&self.pickers[key]).small())
                            .child(div().flex_1().child(label))
                            .child(Input::new(&self.fields[key]).small().w(px(108.))),
                    );
                }
                group_box = group_box.child(line);
            }
            grid = grid.child(group_box);
        }
        let radius = self.current.radius;
        let dirty = self.dirty();
        let ratio = contrast_ratio(&self.current.foreground, &self.current.background);
        div()
            .id("theme-editor")
            .flex()
            .flex_col()
            .size_full()
            .bg(p.background)
            .text_color(p.foreground)
            .text_size(px(13.))
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape"
                    && !s.saving
                    && !s.pickers.values().any(|p| p.read(cx).is_open())
                {
                    w.remove_window();
                    cx.stop_propagation();
                }
                if e.keystroke.key == "s" && e.keystroke.modifiers.control {
                    s.save(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                NeoTitleBar::new().h(px(32.)).left_drag(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.5))
                        .text_color(p.foreground)
                        .child("NeoSerial · 主题编辑器")
                        .child(hint(
                            if self.dirty() {
                                "● 有未保存改动"
                            } else {
                                "已保存"
                            },
                            cx,
                        )),
                ),
            )
            .child(
                div()
                    .id("palette-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        stack()
                            .p_4()
                            .gap_3()
                            .child(
                                row()
                                    .child(div().text_size(px(18.)).child("自定义主题"))
                                    .child(hint(
                                        "悬停颜色可定位主窗口区域。修改即时预览，保存后写入。",
                                        cx,
                                    )),
                            )
                            .child(row().child("从预设开始").children(
                                ThemePreset::ALL.into_iter().map(|preset| {
                                    Button::new(preset.key())
                                        .small()
                                        .label(preset.label())
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            s.replace(CustomThemePalette::preset(preset), w, cx)
                                        }))
                                }),
                            ))
                            .child(grid)
                            .child(
                                row()
                                    .child("圆角")
                                    .children([(-1i16, "−"), (1, "+")].into_iter().map(
                                        |(delta, label)| {
                                            Button::new(label).small().label(label).on_click(
                                                cx.listener(move |s, _, _, cx| {
                                                    s.current.radius = (s.current.radius as i16
                                                        + delta)
                                                        .clamp(0, 24)
                                                        as u8;
                                                    s.preview(cx);
                                                }),
                                            )
                                        },
                                    ))
                                    .child(format!("{radius} px"))
                                    .children([0u8, 4, 6, 8, 12, 16, 20].into_iter().map(|rv| {
                                        Button::new(("rad-preset", rv as usize))
                                            .xsmall()
                                            .when(radius == rv, |b| b.primary())
                                            .label(format!("{rv}"))
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.current.radius = rv;
                                                s.preview(cx);
                                            }))
                                    }))
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .text_color(if ratio >= 4.5 { p.rx } else { p.error })
                                            .child(format!("正文对比度 {ratio:.2} : 1")),
                                    ),
                            )
                            .child(
                                row()
                                    .rounded(px(p.radius))
                                    .bg(p.background_data)
                                    .p_3()
                                    .child(div().text_color(p.tx).child("Tx  AT+CSQ"))
                                    .child(div().text_color(p.rx).child("Rx  +CSQ: 25,99"))
                                    .child(div().text_color(p.error).child("ERROR"))
                                    .child(div().text_color(p.warning).child("超时"))
                                    .child(div().text_color(p.primary).child("主色")),
                            ),
                    ),
            )
            .child(
                row()
                    .p_3()
                    .bg(p.background_elevated)
                    .child(
                        Button::new("import")
                            .small()
                            .label("导入 JSON")
                            .on_click(cx.listener(|s, _, w, cx| s.import(w, cx))),
                    )
                    .child(
                        Button::new("export")
                            .small()
                            .disabled(invalid)
                            .label("导出")
                            .on_click(cx.listener(|s, _, _, cx| s.export(cx))),
                    )
                    .child(
                        Button::new("reset-default")
                            .small()
                            .label("重置默认")
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.replace(CustomThemePalette::preset(ThemePreset::Preset1), w, cx)
                            })),
                    )
                    .child(
                        Button::new("restore")
                            .small()
                            .disabled(!dirty)
                            .label("恢复")
                            .on_click(
                                cx.listener(|s, _, w, cx| s.replace(s.initial.clone(), w, cx)),
                            ),
                    )
                    .child(feedback(&status, cx))
                    .child(
                        Button::new("cancel")
                            .small()
                            .disabled(self.saving)
                            .label("关闭")
                            .on_click(cx.listener(|_, _, w, _| w.remove_window())),
                    )
                    .child(
                        Button::new("save")
                            .small()
                            .primary()
                            .disabled(invalid || self.saving)
                            .label("保存并使用")
                            .on_click(cx.listener(|s, _, _, cx| s.save(cx))),
                    ),
            )
    }
}
