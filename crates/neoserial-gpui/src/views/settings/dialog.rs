use super::*;

const NUMBERS: &[(&str, &str, u32, u32)] = &[
    ("/ui/ring_buffer_capacity", "日志行数", 1000, 10000),
    ("/ui/log_buffer_max_bytes", "日志容量（MiB）", 1, 16),
    ("/ui/log_font_size", "日志字号", 10, 22),
    ("/ui/qc_font_size", "指令字号", 11, 18),
    ("/ui/qc_input_height", "输入框高度", 22, 40),
    ("/ui/qc_row_gap", "行间距", 0, 10),
    ("/ui/sms_default_validity_period", "短信有效期", 0, 255),
    ("/command_index/suggest_min_chars", "起始字符数", 1, 6),
    ("/command_index/suggest_max_manual", "手册候选上限", 1, 50),
    ("/command_index/suggest_max_history", "历史候选上限", 0, 30),
    ("/command_index/history_limit", "历史保留条数", 50, 1000),
    ("/mcp/port", "首选端口", 1024, 65535),
];
const TEXTS: &[(&str, &str)] = &[
    ("/ui/log_line_height", "1.0–3.0"),
    ("/ui/log_font_latin", "default 或字体名称"),
    ("/ui/log_font_cjk", "default 或字体名称"),
    ("/ui/qc_font_family", "default 或字体名称"),
    ("/command_index/base_url", "https://…"),
    ("/ui/sms_default_smsc", "可留空，1–20 位数字，可带 +"),
    ("key", "留空保留现有密钥"),
    ("baud", "自定义波特率"),
    ("keyword", "新增错误关键词"),
];

fn field_value(doc: &Value, path: &str) -> String {
    let value = doc.pointer(path).unwrap_or(&Value::Null);
    if path == "/ui/log_buffer_max_bytes" {
        return (value.as_u64().unwrap_or(0) / 1048576).to_string();
    }
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

fn parse(path: &str, raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    if path == "/ui/log_line_height" {
        return raw
            .parse::<f64>()
            .ok()
            .filter(|v| (1.0..=3.).contains(v))
            .map(|n| json!(n))
            .ok_or("行高应在 1.0–3.0 之间".into());
    }
    if path == "/ui/sms_default_validity_period" && raw.is_empty() {
        return Ok(Value::Null);
    }
    if let Some(&(_, label, min, max)) = NUMBERS.iter().find(|r| r.0 == path) {
        let n = raw
            .parse::<u32>()
            .ok()
            .filter(|n| (min..=max).contains(n))
            .ok_or_else(|| format!("{label}应为 {min}–{max} 的整数"))?;
        return Ok(json!(if path == "/ui/log_buffer_max_bytes" {
            n * 1048576
        } else {
            n
        }));
    }
    if raw.is_empty() && path.contains("font_") {
        return Ok(json!("default"));
    }
    Ok(json!(raw))
}

pub(super) struct SettingsDialog {
    pub(super) hub: Entity<AppHub>,
    pub(super) target: Target,
    pub(super) draft: SettingsDraft,
    pub(super) fields: HashMap<&'static str, Entity<InputState>>,
    pub(super) saving: bool,
    pub(super) busy: bool,
    pub(super) clear_key: bool,
    pub(super) credentials: command_index::KbCredentialStatus,
    pub(super) client: McpClient,
    pub(super) scope: McpScope,
    pub(super) status: Option<Result<String, String>>,
    pub(super) confirm: Option<&'static str>,
    pub(super) updater_notes_open: bool,
    pub(super) show_api_key: bool,
    pub(super) mcp_troubleshoot_open: bool,
    pub(super) collapsed_doc_groups: std::collections::HashSet<String>,
    invalid: HashMap<&'static str, String>,
    pub(super) key_edited: bool,
    _subs: Vec<Subscription>,
}

impl SettingsDialog {
    pub(super) fn new(target: Target, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let draft = SettingsDraft::new(&hub.read(cx).settings);
        let credentials = command_index::kb_credential_status(&hub.read(cx).core);
        let mut fields = HashMap::new();
        let mut subs = Vec::new();
        for (path, placeholder) in TEXTS
            .iter()
            .copied()
            .chain(NUMBERS.iter().map(|r| (r.0, r.1)))
        {
            let value = field_value(&draft.current, path);
            let input = cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(placeholder)
                    .masked(path == "key")
                    .default_value(value)
            });
            subs.push(
                cx.subscribe_in(&input, w, move |s, state, ev: &InputEvent, w, cx| {
                    let input = state.read(cx);
                    if input.is_composing() {
                        return;
                    }
                    if matches!(ev, InputEvent::PressEnter { .. })
                        && matches!(path, "baud" | "keyword")
                    {
                        s.add_item(path, w, cx);
                        return;
                    }
                    if !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    let raw = input.value();
                    if path == "key" {
                        s.key_edited = !raw.trim().is_empty();
                        s.clear_key = false;
                        s.status = None;
                        cx.notify();
                    }
                    if !path.starts_with('/') {
                        return;
                    }
                    match parse(path, &raw) {
                        Ok(value) => {
                            s.invalid.remove(path);
                            s.set(path, value, cx);
                        }
                        Err(e) => {
                            s.invalid.insert(path, e);
                            cx.notify();
                        }
                    }
                }),
            );
            fields.insert(path, input);
        }
        subs.push(cx.subscribe_in(
            &hub,
            w,
            |s, hub, event: &HubNotification, w, cx| match event {
                HubNotification::Global(GlobalEvent::SettingsChanged) if !s.saving => {
                    s.draft.rebase(&hub.read(cx).settings, None);
                    s.sync_fields(w, cx);
                    s.preview(cx);
                }
                HubNotification::ThemeSaved => {
                    s.draft.accept_theme(&hub.read(cx).settings);
                    s.preview(cx);
                }
                HubNotification::ManualReady
                | HubNotification::UpdaterChanged
                | HubNotification::Global(GlobalEvent::SendHistoryChanged(_)) => cx.notify(),
                _ => {}
            },
        ));
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |_, cx| {
            weak.upgrade().is_none_or(|s| !s.read(cx).saving)
        });
        let mut result = Self {
            hub,
            target,
            draft,
            fields,
            saving: false,
            busy: false,
            clear_key: false,
            key_edited: false,
            credentials,
            client: McpClient::Generic,
            scope: McpScope::User,
            status: None,
            invalid: HashMap::new(),
            confirm: None,
            updater_notes_open: false,
            show_api_key: false,
            mcp_troubleshoot_open: false,
            collapsed_doc_groups: std::collections::HashSet::new(),
            _subs: subs,
        };
        result.navigate(target, w, cx);
        result
    }

    pub(super) fn dirty(&self) -> bool {
        self.draft.dirty() || self.key_edited || self.clear_key || !self.invalid.is_empty()
    }

    fn sync_fields(&self, w: &mut Window, cx: &mut Context<Self>) {
        for (&key, field) in &self.fields {
            if !key.starts_with('/') || self.invalid.contains_key(key) {
                continue;
            }
            let next = field_value(&self.draft.current, key);
            let input = field.read(cx);
            if !input.is_composing() && input.value().as_ref() != next {
                field.update(cx, |s, cx| s.set_value(next, w, cx));
            }
        }
    }

    pub(super) fn navigate(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        self.target = target;
        self.confirm = None;
        if target == Target::Baud {
            self.fields["baud"].update(cx, |i, cx| i.focus(w, cx));
        }
        cx.notify();
    }

    fn preview(&self, cx: &mut Context<Self>) {
        let preview = self.draft.preview();
        self.hub.update(cx, |h, cx| h.preview_settings(preview, cx));
        cx.notify();
    }

    pub(super) fn set(&mut self, path: &str, value: Value, cx: &mut Context<Self>) {
        if let Some(dst) = self.draft.current.pointer_mut(path) {
            *dst = value;
            self.status = None;
            self.confirm = None;
            self.preview(cx);
        }
    }

    pub(super) fn add_item(&mut self, kind: &str, w: &mut Window, cx: &mut Context<Self>) {
        let field = &self.fields[kind];
        let raw = field.read(cx).value();
        let result = if kind == "baud" {
            self.draft.add_baud(&raw)
        } else {
            self.draft.add_keyword(&raw)
        };
        if result.is_ok() {
            field.update(cx, |i, cx| i.set_value("", w, cx));
        }
        self.status = result.err().map(Err);
        cx.notify();
    }

    pub(super) fn apply(&mut self, close: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !self.invalid.is_empty() {
            return;
        }
        if !self.dirty() {
            if close {
                w.remove_window();
            }
            return;
        }
        let submitted = self.draft.current.clone();
        let patch = self.draft.patch();
        let key_input = self.fields["key"].read(cx).value();
        let key = if self.clear_key {
            Some(String::new())
        } else if self.key_edited {
            Some(key_input.trim().to_owned())
        } else {
            None
        };
        let clear = self.clear_key;
        let core = self.hub.read(cx).core.clone();
        if let Err(err) = self.hub.read(cx).settings.apply_patch(&patch) {
            self.status = Some(Err(err));
            cx.notify();
            return;
        }
        self.saving = true;
        self.status = None;
        cx.notify();
        let job = core
            .runtime
            .clone()
            .spawn(config::commit_dialog(core, patch, key));
        cx.spawn_in(w, async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update_in(cx, |s, w, cx| {
                s.saving = false;
                if let Err(e) = result {
                    s.status = Some(Err(e));
                    cx.notify();
                    return;
                }
                s.hub.update(cx, |h, cx| h.refresh_settings(cx));
                let hub = s.hub.read(cx);
                s.draft.rebase(&hub.settings, Some(&submitted));
                s.credentials = command_index::kb_credential_status(&hub.core);
                if s.fields["key"].read(cx).value() == key_input && clear == s.clear_key {
                    s.fields["key"].update(cx, |field, cx| field.set_value("", w, cx));
                    s.key_edited = false;
                    s.clear_key = false;
                }
                s.sync_fields(w, cx);
                s.preview(cx);
                s.status = Some(Ok(if s.dirty() {
                    "已应用，仍有新修改"
                } else {
                    "设置已应用"
                }
                .into()));
                if close && !s.dirty() {
                    w.remove_window();
                }
            });
        })
        .detach();
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let group = self.target.group();
        let dirty = self.dirty();
        let saving = self.saving;
        let status = self
            .invalid
            .values()
            .next()
            .cloned()
            .map(Err)
            .or_else(|| self.status.clone());
        let nav = [
            (Target::About, "关于"),
            (Target::General, "通用"),
            (Target::Logs, "日志"),
            (Target::Appearance, "外观"),
            (Target::Quick, "扩展"),
        ];
        let title = nav.iter().find(|(t, _)| *t == group).unwrap().1;
        let page = match self.target {
            Target::About => self.about(cx),
            Target::General | Target::Baud => self.general(cx),
            Target::Logs => self.logs(cx),
            Target::Appearance => self.appearance(cx),
            _ => self.extensions(cx),
        };
        div()
            .id("settings")
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .bg(p.background)
            .text_color(p.foreground)
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && !s.saving {
                    w.remove_window();
                    cx.stop_propagation();
                }
                if e.keystroke.modifiers.control && e.keystroke.key == "s" {
                    s.apply(false, w, cx);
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
                        .child("NeoSerial · 设置")
                        .when(dirty, |el| el.child(hint("● 有未应用的修改", cx))),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        stack()
                            .w(px(136.))
                            .p_3()
                            .bg(p.background_deep)
                            .child(div().text_size(px(16.)).py_3().child("NeoSerial"))
                            .children(nav.into_iter().map(|(target, label)| {
                                Button::new(label)
                                    .w_full()
                                    .label(label)
                                    .when(group == target, |b| b.primary())
                                    .on_click(
                                        cx.listener(move |s, _, w, cx| s.navigate(target, w, cx)),
                                    )
                            }))
                            .child(div().flex_1())
                            .child(hint("GPUI · 开发隔离", cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                row()
                                    .px_4()
                                    .py_3()
                                    .child(div().text_size(px(19.)).child(title))
                                    .when(dirty, |r| r.child(hint("有未应用的修改", cx))),
                            )
                            .child(
                                div()
                                    .id(("settings-page", self.target as usize))
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .child(stack().px_4().pb_4().gap_3().child(page)),
                            ),
                    ),
            )
            .child(
                row()
                    .p_3()
                    .bg(p.background_elevated)
                    .border_t_1()
                    .border_color(p.border)
                    .child(feedback(&status, cx))
                    .child(
                        Button::new("cancel")
                            .label("取消")
                            .disabled(saving)
                            .on_click(cx.listener(|_, _, w, _| w.remove_window())),
                    )
                    .child(
                        Button::new("apply")
                            .label("应用")
                            .disabled(!dirty || saving || !self.invalid.is_empty())
                            .on_click(cx.listener(|s, _, w, cx| s.apply(false, w, cx))),
                    )
                    .child(
                        Button::new("save")
                            .label(if saving { "保存中…" } else { "确定" })
                            .primary()
                            .disabled(saving || !self.invalid.is_empty())
                            .on_click(cx.listener(|s, _, w, cx| s.apply(true, w, cx))),
                    ),
            )
    }
}
