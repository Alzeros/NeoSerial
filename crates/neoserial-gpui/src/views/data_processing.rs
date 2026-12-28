//! 数据处理工作台。输入和模板随 sequence.json 共享，结果、光标和预览模式属于当前窗口。
use super::bottom_panel::BottomPanel;
use crate::{
    app_hub::{AppHub, GlobalAppHub, HubNotification},
    components::{
        edit_menu_items, exec_edit_menu_action, render_context_menu, ContextMenuState,
        EditMenuTarget, NeoSelect, NeoSelectEvent, NeoSelectOption,
    },
    theme::NeoThemeState,
};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    Disableable as _, Sizable as _,
};
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, App, AppContext as _, ClipboardItem, Context, Div,
    Entity, Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window,
};
use neoserial_core::dataproc::{
    codec_tool::SendPayload,
    ui_model::{self, ProcessError, ResultData, Sections, Tool},
};
use neoserial_core::GlobalEvent;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub(super) mod controls;
#[cfg(all(test, windows))]
mod native_test;
mod preview;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Frame,
    Codec,
    Parse,
    Generate,
}

impl Slot {
    fn of(tool: Tool, cfg: &Value) -> Self {
        match tool {
            Tool::Frame => Self::Frame,
            Tool::Codec => Self::Codec,
            Tool::Sms if cfg["mode"] == "generate" => Self::Generate,
            Tool::Sms => Self::Parse,
        }
    }
    fn matches(self, current: &Value, previous: &Value) -> bool {
        match self {
            Self::Parse => current["pdu_input"] == previous["pdu_input"],
            Self::Generate => [
                "recipient",
                "smsc",
                "text",
                "encoding",
                "reference",
                "validity_period",
            ]
            .iter()
            .all(|&k| current[k] == previous[k]),
            _ => current == previous,
        }
    }
}

struct Snapshot {
    config: Value,
    result: Result<ResultData, String>,
    index: usize,
}
struct Work {
    kind: Tool,
    config: Value,
    _job: Task<()>,
}

const LINES: &[(Tool, &str, &str)] = &[
    (Tool::Frame, "/header_hex", "十六进制,如 AA 55;留空则无帧头"),
    (Tool::Frame, "/data/length", "字节"),
    (Tool::Frame, "/data/start", "0–255"),
    (Tool::Frame, "/data/random_text/special_chars", "!@#$%^&*"),
    (Tool::Frame, "/data/random_text/min_digits", "0"),
    (Tool::Frame, "/data/random_text/min_special", "0"),
    (Tool::Sms, "/recipient", "例如 +8613800138000"),
    (Tool::Sms, "/smsc", "留空使用模组设置"),
    (Tool::Sms, "/reference", "0–255"),
    (Tool::Sms, "/validity_period", "留空不指定"),
];
const AREAS: &[(Tool, &str, &str)] = &[
    (Tool::Frame, "/data/value", "十六进制，如 61 62"),
    (Tool::Frame, "/data/custom_value", "如 00 FF"),
    (Tool::Codec, "/input", "输入需要处理的文本，使用 UTF-8 编码"),
    (
        Tool::Sms,
        "/pdu_input",
        "每条 PDU 一行，包含 SMSC 长度字段；未指定短信中心时以 00 开头。",
    ),
    (Tool::Sms, "/text", "输入短信内容，超长正文自动分段"),
];
fn numeric(path: &str) -> bool {
    matches!(
        path,
        "/data/length"
            | "/data/start"
            | "/data/random_text/min_digits"
            | "/data/random_text/min_special"
            | "/reference"
            | "/validity_period"
    )
}
fn field_string(cfg: &Value, path: &str) -> String {
    match cfg.pointer(path) {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

pub struct DataPanel {
    hub: Entity<AppHub>,
    bottom: Entity<BottomPanel>,
    current: Tool,
    tool_epoch: u64,
    tool_dir: f32,
    sections: Sections,
    fields: HashMap<&'static str, Entity<InputState>>,
    areas: HashMap<&'static str, Entity<TextareaState>>,
    template_name: Entity<InputState>,
    selects: HashMap<&'static str, Entity<NeoSelect>>,
    deleting: Option<(usize, u64)>,
    save_open: bool,
    copied_key: Option<String>,
    _copy_timer: Option<Task<()>>,
    output: Entity<TextareaState>,
    results: HashMap<Slot, Snapshot>,
    errors: HashMap<Slot, (Value, ProcessError)>,
    charset_open: bool,
    sms_more_open: bool,
    sms_details_open: HashSet<String>,
    expanded: bool,
    data_text: bool,
    hex_compact: bool,
    hex_compact_saving: bool,
    hex_compact_pending: Option<bool>,
    frame_preview_scroll: ScrollHandle,
    tpl_strip_scroll: ScrollHandle,
    work: Option<Work>,
    notice: Option<Result<String, String>>,
    manage: bool,
    saving: bool,
    context_menu: Option<(ContextMenuState, EditMenuTarget)>,
    _subs: Vec<Subscription>,
}

impl DataPanel {
    pub fn new(bottom: Entity<BottomPanel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let initial_hex_compact = hub.read(cx).settings.ui.hex_compact;
        let mut subs = vec![cx.subscribe_in(
            &hub,
            window,
            |s, _, event: &HubNotification, w, cx| match event {
                HubNotification::ToolChanged { kind, replacement } if *kind == s.current => {
                    s.sync(*replacement, w, cx);
                }
                HubNotification::ScriptsChanged {
                    structure: true, ..
                } => {
                    s.activate(s.current, w, cx);
                }
                HubNotification::Global(GlobalEvent::SettingsChanged) => {
                    let (visible, next_compact) = {
                        let ui = &s.hub.read(cx).settings.ui;
                        (s.current.visible(ui), ui.hex_compact)
                    };
                    if !s.hex_compact_saving && s.hex_compact != next_compact {
                        s.hex_compact = next_compact;
                        s.update_preview(w, cx);
                    }
                    if !visible {
                        s.activate(s.current, w, cx);
                    } else {
                        s.sync_selects(cx);
                        cx.notify();
                    }
                }
                HubNotification::ScriptStatus => cx.notify(),
                _ => {}
            },
        )];
        let mut fields = HashMap::new();
        let mut areas = HashMap::new();
        for &(kind, path, placeholder) in LINES {
            let field = cx.new(|cx| {
                let input = InputState::new(window, cx)
                    .context_menu(false)
                    .placeholder(placeholder);
                if numeric(path) {
                    input.validate(|s, _| {
                        s.is_empty()
                            || (s.bytes().all(|c| c.is_ascii_digit()) && s.parse::<u32>().is_ok())
                    })
                } else {
                    input
                }
            });
            subs.push(
                cx.subscribe(&field, move |panel, state, ev: &InputEvent, cx| {
                    let field = state.read(cx);
                    if panel.current == kind
                        && matches!(ev, InputEvent::Change)
                        && !field.is_composing()
                    {
                        let s = field.value();
                        let value = if !numeric(path) {
                            json!(s.as_ref())
                        } else if path == "/validity_period" && s.is_empty() {
                            Value::Null
                        } else {
                            json!(s.parse::<u32>().unwrap_or(0))
                        };
                        panel.set(path, value, cx);
                    }
                }),
            );
            fields.insert(path, field);
        }
        for &(kind, path, placeholder) in AREAS {
            let area = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .context_menu(false)
                    .soft_wrap(true)
                    .placeholder(placeholder)
            });
            subs.push(
                cx.subscribe(&area, move |panel, state, ev: &InputEvent, cx| {
                    let field = state.read(cx);
                    if panel.current == kind
                        && matches!(ev, InputEvent::Change)
                        && !field.is_composing()
                    {
                        panel.set(path, json!(field.value().as_ref()), cx);
                    }
                }),
            );
            areas.insert(path, area);
        }
        let template_name = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("模板名称")
        });
        subs.push(
            cx.subscribe(&template_name, |s, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => {
                    s.save_template(cx);
                    if s.notice.as_ref().is_some_and(Result::is_ok) {
                        s.save_open = false;
                        cx.notify();
                    }
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        );
        let mut selects = HashMap::new();
        let make_sel = |id: &'static str,
                        path: &'static str,
                        min_w: f32,
                        fill: bool,
                        subs: &mut Vec<Subscription>,
                        cx: &mut Context<Self>| {
            let mut sel = NeoSelect::new(id, Vec::new(), "").min_width(px(min_w));
            if fill {
                sel = sel.fill_width();
            }
            let ent = cx.new(|_| sel);
            subs.push(cx.subscribe_in(
                &ent,
                window,
                move |panel, _, ev: &NeoSelectEvent, _, cx| {
                    if let NeoSelectEvent::Selected(val) = ev {
                        if path == "/validity_period" {
                            let v = if val == "none" {
                                Value::Null
                            } else if let Ok(n) = val.parse::<u32>() {
                                json!(n)
                            } else {
                                return;
                            };
                            panel.set(path, v, cx);
                        } else {
                            panel.set(path, json!(val), cx);
                        }
                    }
                },
            ));
            ent
        };
        selects.insert(
            "len_size",
            make_sel("dp-len-size", "/length/size", 90., false, &mut subs, cx),
        );
        selects.insert(
            "len_endian",
            make_sel(
                "dp-len-endian",
                "/length/endian",
                110.,
                false,
                &mut subs,
                cx,
            ),
        );
        selects.insert(
            "len_cov",
            make_sel("dp-len-cov", "/length/coverage", 130., false, &mut subs, cx),
        );
        selects.insert(
            "data_source",
            make_sel("dp-data-source", "/data/source", 120., true, &mut subs, cx),
        );
        selects.insert(
            "data_format",
            make_sel("dp-data-format", "/data/format", 100., true, &mut subs, cx),
        );
        selects.insert(
            "custom_format",
            make_sel(
                "dp-custom-format",
                "/data/custom_format",
                96.,
                true,
                &mut subs,
                cx,
            ),
        );
        selects.insert(
            "ck_algo",
            make_sel("dp-ck-algo", "/checksum/algo", 170., false, &mut subs, cx),
        );
        selects.insert(
            "ck_endian",
            make_sel(
                "dp-ck-endian",
                "/checksum/endian",
                110.,
                false,
                &mut subs,
                cx,
            ),
        );
        selects.insert(
            "codec_op",
            make_sel("dp-codec-op", "/operation", 155., false, &mut subs, cx),
        );
        selects.insert(
            "codec_fmt",
            make_sel("dp-codec-fmt", "/format", 90., false, &mut subs, cx),
        );
        selects.insert(
            "codec_enc",
            make_sel("dp-codec-enc", "/encoding", 120., false, &mut subs, cx),
        );
        selects.insert(
            "sms_enc",
            make_sel("dp-sms-enc", "/encoding", 160., false, &mut subs, cx),
        );
        selects.insert(
            "sms_vp",
            make_sel("dp-sms-vp", "/validity_period", 160., false, &mut subs, cx),
        );

        let mut panel = Self {
            hub,
            bottom,
            current: Tool::Frame,
            tool_epoch: 0,
            tool_dir: 0.0,
            sections: Sections::default(),
            fields,
            areas,
            template_name,
            selects,
            deleting: None,
            save_open: false,
            copied_key: None,
            _copy_timer: None,
            output: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .context_menu(false)
                    .soft_wrap(true)
            }),
            results: HashMap::new(),
            errors: HashMap::new(),
            charset_open: false,
            sms_more_open: false,
            sms_details_open: HashSet::new(),
            expanded: false,
            data_text: false,
            hex_compact: initial_hex_compact,
            hex_compact_saving: false,
            hex_compact_pending: None,
            frame_preview_scroll: ScrollHandle::new(),
            tpl_strip_scroll: ScrollHandle::new(),
            work: None,
            notice: None,
            manage: false,
            saving: false,
            context_menu: None,
            _subs: subs,
        };
        panel.activate(Tool::Frame, window, cx);
        panel
    }

    fn tool<'a>(&self, cx: &'a App) -> &'a Value {
        self.hub.read(cx).scripts.book.tool(self.current)
    }
    fn cfg<'a>(&self, cx: &'a App) -> &'a Value {
        &self.tool(cx)["config"]
    }
    fn slot(&self, cx: &App) -> Slot {
        Slot::of(self.current, self.cfg(cx))
    }

    fn wrap_edit_ctx(
        &self,
        target: EditMenuTarget,
        child: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .min_w_0()
            .on_mouse_down(
                gpui_kit::gpui::MouseButton::Right,
                cx.listener(move |s, ev: &gpui_kit::gpui::MouseDownEvent, w, cx| {
                    let fh = match &target {
                        EditMenuTarget::Input(st) => st.read(cx).focus_handle(cx),
                        EditMenuTarget::Textarea(st) => st.read(cx).focus_handle(cx),
                    };
                    w.focus(&fh, cx);
                    s.context_menu = Some((
                        ContextMenuState {
                            anchor: ev.position,
                            items: edit_menu_items(&target, cx),
                        },
                        target.clone(),
                    ));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(child)
    }

    pub(super) fn wrap_input_ctx(
        &self,
        state: &Entity<InputState>,
        child: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        self.wrap_edit_ctx(EditMenuTarget::Input(state.clone()), child, cx)
    }

    pub(super) fn wrap_area_ctx(
        &self,
        state: &Entity<TextareaState>,
        child: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        self.wrap_edit_ctx(EditMenuTarget::Textarea(state.clone()), child, cx)
    }

    fn tool_index(t: Tool) -> usize {
        match t {
            Tool::Frame => 0,
            Tool::Codec => 1,
            Tool::Sms => 2,
        }
    }

    fn activate(&mut self, kind: Tool, w: &mut Window, cx: &mut Context<Self>) {
        let ui = &self.hub.read(cx).settings.ui;
        let next = if kind.visible(ui) {
            kind
        } else {
            Tool::ALL
                .into_iter()
                .find(|t| t.visible(ui))
                .unwrap_or(Tool::Frame)
        };
        if next != self.current {
            self.tool_dir = if Self::tool_index(next) > Self::tool_index(self.current) {
                6.0
            } else {
                -6.0
            };
            self.tool_epoch = self.tool_epoch.wrapping_add(1);
        }
        self.current = next;
        self.expanded = false;
        self.deleting = None;
        self.save_open = false;
        self.notice = None;
        if self.tool(cx)["defaults_applied"] == false {
            self.restore_defaults(false, cx);
        }
        self.sync(true, w, cx);
    }

    fn mark_copied(&mut self, key: impl Into<String>, cx: &mut Context<Self>) {
        let key = key.into();
        self.copied_key = Some(key.clone());
        self._copy_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |panel, cx| {
                if panel.copied_key.as_deref() == Some(key.as_str()) {
                    panel.copied_key = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn restore_defaults(&mut self, force: bool, cx: &mut Context<Self>) {
        let kind = self.current;
        self.hub.update(cx, |hub, cx| {
            let ui = hub.settings.ui.clone();
            hub.change_tool(
                kind,
                false,
                |t| {
                    kind.apply_defaults(t, &ui, force);
                },
                cx,
            );
        });
        if force {
            self.notice = Some(Ok("已恢复默认参数".into()));
        }
    }

    fn sync(&mut self, replacement: bool, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.cfg(cx).clone();
        if self.current == Tool::Frame {
            let sections = Sections::from_config(&cfg);
            if replacement {
                self.sections = sections;
                self.data_text = is_text_source(&cfg);
            } else {
                // 同窗清空字段时保持展开，另一窗口启用的字段也要可见。
                self.sections.header |= sections.header;
                self.sections.length |= sections.length;
                self.sections.checksum |= sections.checksum;
            }
            if self
                .deleting
                .is_some_and(|(_, revision)| revision != self.hub.read(cx).scripts.revision)
            {
                self.deleting = None;
            }
        }
        for &(kind, path, _) in LINES {
            if kind != self.current {
                continue;
            }
            let input = &self.fields[path];
            let next = field_string(&cfg, path);
            let field = input.read(cx);
            if !replacement && numeric(path) && field.value().is_empty() && next == "0" {
                continue;
            }
            if !field.is_composing() && field.value().as_ref() != next {
                input.update(cx, |i, cx| i.set_value(next, window, cx));
            }
        }
        for &(kind, path, _) in AREAS {
            if kind != self.current {
                continue;
            }
            let input = &self.areas[path];
            let field = input.read(cx);
            let next = cfg
                .pointer(path)
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !field.is_composing() && field.value().as_ref() != next {
                input.update(cx, |i, cx| i.set_value(next.to_owned(), window, cx));
            }
        }
        if self
            .work
            .as_ref()
            .is_some_and(|job| job.kind == self.current && job.config != cfg)
        {
            self.work = None;
        }
        if replacement {
            self.deleting = None;
        }
        if replacement || self.current == Tool::Sms {
            self.update_preview(window, cx);
        }
        self.sync_selects(cx);
        cx.notify();
    }

    fn set(&mut self, path: &'static str, value: Value, cx: &mut Context<Self>) {
        let kind = self.current;
        self.notice = None;
        self.expanded = false;
        let reset_mode = matches!(path, "/data/source" | "/data/format");
        let changed_mode = path == "/mode";
        if changed_mode {
            self.work = None;
        }
        self.hub.update(cx, |hub, cx| {
            hub.change_tool(
                kind,
                false,
                |tool| {
                    let cfg = &mut tool["config"];
                    if path == "/data/source" {
                        if value == "content" {
                            cfg["data"]["mode"] = json!("content");
                        } else {
                            cfg["data"]["mode"] = json!("fill");
                            cfg["data"]["pattern"] = value;
                            cfg["data"]["length_basis"] = json!("data_field");
                        }
                    } else {
                        let (parent, key) = path.rsplit_once('/').unwrap();
                        if let Some(obj) = cfg.pointer_mut(parent).and_then(Value::as_object_mut) {
                            obj.insert(key.into(), value);
                        }
                        if path == "/data/length" {
                            cfg["data"]["length_basis"] = json!("data_field");
                        }
                    }
                    if kind != Tool::Frame {
                        tool["defaults_applied"] = json!(true);
                    }
                },
                cx,
            )
        });
        if reset_mode {
            self.data_text = is_text_source(self.cfg(cx));
        }
        self.sync_selects(cx);
        cx.notify();
    }

    fn save_template(&mut self, cx: &mut Context<Self>) {
        let name = self.template_name.read(cx).value();
        if name.trim().is_empty() {
            self.notice = Some(Err("请输入模板名称".into()));
            cx.notify();
            return;
        }
        let mut status = Ok(());
        self.hub.update(cx, |hub, cx| {
            hub.change_tool(
                Tool::Frame,
                false,
                |t| status = ui_model::save_template(t, &name),
                cx,
            )
        });
        self.notice = Some(status.map(|_| format!("已保存模板 {}", name.trim())));
        cx.notify();
    }

    fn load_template(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let title = self.tool(cx)["templates"][i]["name"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let mut status = Ok(());
        self.hub.update(cx, |hub, cx| {
            hub.change_tool(
                Tool::Frame,
                true,
                |t| status = ui_model::load_template(t, i),
                cx,
            )
        });
        self.template_name
            .update(cx, |state, cx| state.set_value(title, w, cx));
        self.notice = status.err().map(Err);
        self.expanded = false;
        cx.notify();
    }

    fn run(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let kind = self.current;
        let cfg = self.cfg(cx).clone();
        let slot = self.slot(cx);
        let job_cfg = cfg.clone();
        let job = self
            .hub
            .read(cx)
            .core
            .runtime
            .spawn_blocking(move || ui_model::process_detailed(kind, job_cfg));
        self.notice = None;
        self.expanded = false;
        let snapshot = cfg.clone();
        let task = cx.spawn_in(w, async move |this, cx| {
            let result = job
                .await
                .map_err(|e| ProcessError::plain(e.to_string()))
                .and_then(|r| r);
            let _ = this.update_in(cx, |panel, w, cx| {
                panel.work = None;
                if panel.hub.read(cx).scripts.book.tool(kind)["config"] == snapshot {
                    match result {
                        Ok(data) => {
                            panel.errors.remove(&slot);
                            panel.results.insert(
                                slot,
                                Snapshot {
                                    config: snapshot,
                                    result: Ok(data),
                                    index: 0,
                                },
                            );
                            if panel.slot(cx) == slot {
                                panel.update_preview(w, cx);
                            }
                        }
                        Err(err) => {
                            // 失败时保留上次有效预览（置灰展示）并记录具体出错字段
                            panel.errors.insert(slot, (snapshot, err));
                        }
                    }
                }
                cx.notify();
            });
        });
        self.work = Some(Work {
            kind,
            config: cfg,
            _job: task,
        });
        cx.notify();
    }

    fn active_error<'a>(&'a self, cx: &App) -> Option<&'a ProcessError> {
        let slot = self.slot(cx);
        let (cfg, err) = self.errors.get(&slot)?;
        slot.matches(self.cfg(cx), cfg).then_some(err)
    }

    fn current_result<'a>(&'a self, cx: &App) -> Option<&'a ResultData> {
        let slot = self.slot(cx);
        if self.active_error(cx).is_some() {
            return None;
        }
        let snapshot = self.results.get(&slot)?;
        if self.work.is_some() || !slot.matches(self.cfg(cx), &snapshot.config) {
            return None;
        }
        snapshot.result.as_ref().ok()
    }

    fn fill(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let payload = match self.current_result(cx) {
            Some(ResultData::Frame(f)) => f.send_payload(),
            Some(ResultData::Codec(r)) => r.send_payload(),
            Some(ResultData::Generated(g)) => SendPayload {
                text: g.parts[self.results[&Slot::Generate].index].pdu.clone(),
                hex: false,
            },
            _ => return,
        };
        if payload.text.is_empty() {
            return;
        }
        self.bottom.update(cx, |bp, cx| {
            bp.fill_payload(payload.text, payload.hex, w, cx)
        });
        self.notice = Some(Ok(if payload.hex {
            "已按 HEX 字节填入"
        } else {
            "已按文本填入"
        }
        .into()));
        cx.notify();
    }
}

fn is_text_source(cfg: &Value) -> bool {
    let d = &cfg["data"];
    if d["mode"] == "content" {
        d["format"] == "text"
    } else {
        d["pattern"] == "random_text"
    }
}
