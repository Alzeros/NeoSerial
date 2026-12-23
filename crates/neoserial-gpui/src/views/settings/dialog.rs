use super::ui::*;
use super::*;
use crate::components::motion::{lerp_hsla, state_spring, with_page_enter};
use crate::components::{
    edit_menu_items, exec_edit_menu_action, render_context_menu, ContextMenuState, EditMenuTarget,
    NeoSelect, NeoSelectEvent, NeoSelectOption,
};
use crate::views::data_processing::controls::{ENCODINGS, SMS_ENCODINGS};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::gpui::{Focusable as _, FontWeight, Task};
use std::collections::HashSet;
use std::time::Duration;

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

const SLIDERS: &[(&str, f32, f32, f32)] = &[
    ("/ui/ring_buffer_capacity", 1000.0, 10000.0, 1000.0),
    ("/ui/log_buffer_max_bytes", 1.0, 16.0, 1.0),
    ("/ui/log_font_size", 10.0, 22.0, 1.0),
    ("/ui/log_line_height", 1.0, 3.0, 0.1),
    ("/ui/qc_font_size", 11.0, 18.0, 1.0),
    ("/ui/qc_input_height", 22.0, 40.0, 1.0),
    ("/ui/qc_row_gap", 0.0, 10.0, 1.0),
    ("/command_index/suggest_min_chars", 1.0, 6.0, 1.0),
    ("/command_index/suggest_max_manual", 1.0, 50.0, 1.0),
    ("/command_index/suggest_max_history", 0.0, 30.0, 1.0),
    ("/command_index/history_limit", 50.0, 1000.0, 50.0),
];

const TEXTS: &[(&str, &str)] = &[
    ("/ui/log_line_height", "1.0–3.0"),
    ("/ui/log_font_latin", "default 或字体名称"),
    ("/ui/log_font_cjk", "default 或字体名称"),
    ("/ui/qc_font_family", "default 或字体名称"),
    ("/command_index/base_url", "例 http://127.0.0.1:8200"),
    ("/updater/source_url", "http(s)://…/latest-gpui.json"),
    (
        "/ui/sms_default_smsc",
        "留空使用模组设置，例如 +8613800210500",
    ),
    ("key", "kb_…"),
    ("baud", "输入波特率，如 4800"),
    ("keyword", "输入关键词,如 +CME ERROR"),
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

fn slider_value_from_doc(doc: &Value, path: &str) -> f32 {
    let value = doc.pointer(path).unwrap_or(&Value::Null);
    if path == "/ui/log_buffer_max_bytes" {
        return (value.as_u64().unwrap_or(4 * 1048576) / 1048576) as f32;
    }
    value.as_f64().unwrap_or(1.0) as f32
}

fn parse(path: &str, raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    if path == "/updater/source_url" {
        return neoserial_core::ui_logic::updater::normalize_custom_source(raw).map(Value::String);
    }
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

fn font_options(presets: &[(&str, &str)], current_key: &str) -> Vec<NeoSelectOption> {
    let mut opts: Vec<NeoSelectOption> = presets
        .iter()
        .map(|&(v, l)| NeoSelectOption::simple(v, l))
        .collect();
    if !presets
        .iter()
        .any(|(v, _)| v.eq_ignore_ascii_case(current_key))
    {
        opts.push(NeoSelectOption::simple(current_key, current_key));
    }
    opts
}

fn validity_options(current: Option<u64>) -> Vec<NeoSelectOption> {
    let mut opts: Vec<NeoSelectOption> = SMS_VALIDITY_PRESETS
        .iter()
        .map(|&(vp, label)| {
            let key = vp.map(|n| n.to_string()).unwrap_or_else(|| "none".into());
            NeoSelectOption::simple(key, label)
        })
        .collect();
    if let Some(n) = current {
        if !SMS_VALIDITY_PRESETS
            .iter()
            .any(|(vp, _)| vp.map(u64::from) == Some(n))
        {
            opts.push(NeoSelectOption::simple(
                n.to_string(),
                format!("自定义（{n}）"),
            ));
        }
    }
    opts
}

pub(super) fn mcp_scope_options(client: McpClient) -> Vec<NeoSelectOption> {
    let user_label = if client == McpClient::Vscode {
        "当前 VS Code 配置文件"
    } else {
        "当前用户 · 各项目可用"
    };
    let project_label = if client == McpClient::Claude {
        "当前项目 · 仅自己"
    } else {
        "仅当前项目"
    };
    vec![
        NeoSelectOption::simple("user", user_label),
        NeoSelectOption::simple("project", project_label),
    ]
}

pub(super) struct SettingsDialog {
    pub(super) hub: Entity<AppHub>,
    pub(super) target: Target,
    pub(super) ext_list: bool,
    page_epoch: u64,
    page_offset: (f32, f32),
    pub(super) draft: SettingsDraft,
    pub(super) fields: HashMap<&'static str, Entity<InputState>>,
    pub(super) sliders: HashMap<&'static str, Entity<SliderState>>,
    pub(super) selects: HashMap<&'static str, Entity<NeoSelect>>,
    pub(super) saving: bool,
    pub(super) busy: bool,
    pub(super) clear_key: bool,
    pub(super) credentials: command_index::KbCredentialStatus,
    pub(super) client: McpClient,
    pub(super) scope: McpScope,
    pub(super) status: Option<Result<String, String>>,
    pub(super) confirm: Option<&'static str>,
    pub(super) other_interface: neoserial_core::shared::switch::SwitchInfo,
    pub(super) switch_message: String,
    pub(super) switch_ports: Vec<String>,
    pub(super) switch_confirm: bool,
    pub(super) exit_armed: bool,
    pub(super) history_cleared: bool,
    pub(super) copied_key: Option<&'static str>,
    pub(super) updater_notes_open: bool,
    pub(super) show_api_key: bool,
    pub(super) show_mcp_alt: bool,
    pub(super) mcp_troubleshoot_open: bool,
    pub(super) mcp_check_msg: Option<(bool, String)>,
    pub(super) mcp_status_err: Option<String>,
    pub(super) kb_refresh_msg: Option<(bool, String)>,
    pub(super) open_sections: HashSet<&'static str>,
    pub(super) open_help: Option<&'static str>,
    pub(super) open_help_bounds:
        std::rc::Rc<std::cell::Cell<Option<gpui_kit::gpui::Bounds<gpui_kit::gpui::Pixels>>>>,
    pub(super) expanded_doc_groups: HashSet<String>,
    pub(super) key_edited: bool,
    context_menu: Option<(ContextMenuState, EditMenuTarget)>,
    invalid: HashMap<&'static str, String>,
    _exit_timer: Option<Task<()>>,
    _history_timer: Option<Task<()>>,
    _copy_timer: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl SettingsDialog {
    pub(super) fn new(target: Target, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let draft = SettingsDraft::new(&hub.read(cx).settings);
        let credentials = command_index::kb_credential_status(&hub.read(cx).core);
        let mut fields = HashMap::new();
        let mut sliders = HashMap::new();
        let mut selects = HashMap::new();
        let mut subs = Vec::new();

        for (path, placeholder) in TEXTS
            .iter()
            .copied()
            .chain(NUMBERS.iter().map(|r| (r.0, r.1)))
        {
            let value = field_value(&draft.current, path);
            let input = cx.new(|cx| {
                InputState::new(w, cx)
                    .context_menu(false)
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

        for &(path, min, max, step) in SLIDERS {
            let init_val = slider_value_from_doc(&draft.current, path).clamp(min, max);
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(min)
                    .max(max)
                    .step(step)
                    .default_value(init_val)
            });
            subs.push(
                cx.subscribe_in(&slider, w, move |s, _, ev: &SliderEvent, w, cx| {
                    if let SliderEvent::Change(val) = ev {
                        let raw_v = val.end();
                        let (json_val, text_val) = if path == "/ui/log_line_height" {
                            let rounded = ((raw_v * 10.0).round() / 10.0).clamp(1.0, 3.0);
                            (json!(rounded as f64), format!("{rounded:.1}"))
                        } else if path == "/ui/log_buffer_max_bytes" {
                            let mib = (raw_v.round() as u32).clamp(1, 16);
                            (json!(mib * 1048576), mib.to_string())
                        } else {
                            let n = (raw_v.round() as u32).clamp(min as u32, max as u32);
                            (json!(n), n.to_string())
                        };
                        s.invalid.remove(path);
                        if let Some(field) = s.fields.get(path) {
                            let current_txt = field.read(cx).value().to_string();
                            if current_txt != text_val {
                                field.update(cx, |i, cx| i.set_value(text_val, w, cx));
                            }
                        }
                        s.set(path, json_val, cx);
                    }
                }),
            );
            sliders.insert(path, slider);
        }

        // 字体下拉（日志英文/中文、快捷指令字体）
        let init_latin = normalize_font_key(
            LATIN_FONT_PRESETS,
            draft.current["ui"]["log_font_latin"]
                .as_str()
                .unwrap_or("default"),
        );
        let sel_latin = cx.new(|_| {
            NeoSelect::new(
                "sel-log-latin",
                font_options(LATIN_FONT_PRESETS, &init_latin),
                init_latin,
            )
            .min_width(px(130.0))
        });
        subs.push(
            cx.subscribe_in(&sel_latin, w, |s, _, ev: &NeoSelectEvent, w, cx| {
                if let NeoSelectEvent::Selected(val) = ev {
                    s.fields["/ui/log_font_latin"]
                        .update(cx, |i, cx| i.set_value(val.clone(), w, cx));
                    s.set("/ui/log_font_latin", json!(val), cx);
                }
            }),
        );
        selects.insert("/ui/log_font_latin", sel_latin);

        let init_cjk = normalize_font_key(
            CJK_FONT_PRESETS,
            draft.current["ui"]["log_font_cjk"]
                .as_str()
                .unwrap_or("default"),
        );
        let sel_cjk = cx.new(|_| {
            NeoSelect::new(
                "sel-log-cjk",
                font_options(CJK_FONT_PRESETS, &init_cjk),
                init_cjk,
            )
            .min_width(px(130.0))
        });
        subs.push(
            cx.subscribe_in(&sel_cjk, w, |s, _, ev: &NeoSelectEvent, w, cx| {
                if let NeoSelectEvent::Selected(val) = ev {
                    s.fields["/ui/log_font_cjk"]
                        .update(cx, |i, cx| i.set_value(val.clone(), w, cx));
                    s.set("/ui/log_font_cjk", json!(val), cx);
                }
            }),
        );
        selects.insert("/ui/log_font_cjk", sel_cjk);

        let init_qc_font = normalize_font_key(
            LATIN_FONT_PRESETS,
            draft.current["ui"]["qc_font_family"]
                .as_str()
                .unwrap_or("default"),
        );
        let sel_qc_font = cx.new(|_| {
            NeoSelect::new(
                "sel-qc-font",
                font_options(LATIN_FONT_PRESETS, &init_qc_font),
                init_qc_font,
            )
            .min_width(px(160.0))
            .fill_width()
        });
        subs.push(
            cx.subscribe_in(&sel_qc_font, w, |s, _, ev: &NeoSelectEvent, w, cx| {
                if let NeoSelectEvent::Selected(val) = ev {
                    s.fields["/ui/qc_font_family"]
                        .update(cx, |i, cx| i.set_value(val.clone(), w, cx));
                    s.set("/ui/qc_font_family", json!(val), cx);
                }
            }),
        );
        selects.insert("/ui/qc_font_family", sel_qc_font);

        // 数据处理默认参数下拉
        let init_codec_enc = draft.current["ui"]["codec_default_encoding"]
            .as_str()
            .unwrap_or("utf8")
            .to_string();
        let sel_codec_enc = cx.new(|_| {
            NeoSelect::new(
                "sel-codec-enc",
                ENCODINGS
                    .iter()
                    .map(|&(v, l)| NeoSelectOption::simple(v, l))
                    .collect(),
                init_codec_enc,
            )
            .min_width(px(160.0))
            .fill_width()
        });
        subs.push(
            cx.subscribe_in(&sel_codec_enc, w, |s, _, ev: &NeoSelectEvent, _, cx| {
                if let NeoSelectEvent::Selected(val) = ev {
                    s.set("/ui/codec_default_encoding", json!(val), cx);
                }
            }),
        );
        selects.insert("/ui/codec_default_encoding", sel_codec_enc);

        let init_sms_enc = draft.current["ui"]["sms_default_encoding"]
            .as_str()
            .unwrap_or("auto")
            .to_string();
        let sel_sms_enc = cx.new(|_| {
            NeoSelect::new(
                "sel-sms-enc",
                SMS_ENCODINGS
                    .iter()
                    .map(|&(v, l)| NeoSelectOption::simple(v, l))
                    .collect(),
                init_sms_enc,
            )
            .min_width(px(160.0))
            .fill_width()
        });
        subs.push(
            cx.subscribe_in(&sel_sms_enc, w, |s, _, ev: &NeoSelectEvent, _, cx| {
                if let NeoSelectEvent::Selected(val) = ev {
                    s.set("/ui/sms_default_encoding", json!(val), cx);
                }
            }),
        );
        selects.insert("/ui/sms_default_encoding", sel_sms_enc);

        let init_vp = draft.current["ui"]["sms_default_validity_period"].as_u64();
        let sel_vp = cx.new(|_| {
            NeoSelect::new(
                "sel-sms-vp",
                validity_options(init_vp),
                init_vp
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "none".into()),
            )
            .min_width(px(160.0))
            .fill_width()
        });
        subs.push(
            cx.subscribe_in(&sel_vp, w, |s, _, ev: &NeoSelectEvent, w, cx| {
                if let NeoSelectEvent::Selected(val) = ev {
                    if val == "none" {
                        s.fields["/ui/sms_default_validity_period"]
                            .update(cx, |i, cx| i.set_value("", w, cx));
                        s.set("/ui/sms_default_validity_period", Value::Null, cx);
                    } else if let Ok(n) = val.parse::<u8>() {
                        s.fields["/ui/sms_default_validity_period"]
                            .update(cx, |i, cx| i.set_value(n.to_string(), w, cx));
                        s.set("/ui/sms_default_validity_period", json!(n), cx);
                    }
                }
            }),
        );
        selects.insert("/ui/sms_default_validity_period", sel_vp);

        // MCP 客户端 / 生效范围下拉
        let sel_mcp_client = cx.new(|_| {
            NeoSelect::new(
                "sel-mcp-client",
                McpClient::ALL
                    .into_iter()
                    .map(|c| NeoSelectOption::simple(format!("{c:?}"), c.label()))
                    .collect(),
                format!("{:?}", McpClient::Generic),
            )
            .min_width(px(160.0))
            .fill_width()
        });
        subs.push(
            cx.subscribe_in(&sel_mcp_client, w, |s, _, ev: &NeoSelectEvent, _, cx| {
                if let NeoSelectEvent::Selected(val) = ev {
                    if let Some(c) = McpClient::ALL
                        .into_iter()
                        .find(|c| format!("{c:?}") == *val)
                    {
                        s.client = c;
                        s.show_mcp_alt = false;
                        s.mcp_troubleshoot_open = false;
                        s.selects["mcp_scope"].update(cx, |sel, cx| {
                            sel.set_options(mcp_scope_options(c), cx);
                        });
                        cx.notify();
                    }
                }
            }),
        );
        selects.insert("mcp_client", sel_mcp_client);

        let sel_mcp_scope = cx.new(|_| {
            NeoSelect::new(
                "sel-mcp-scope",
                mcp_scope_options(McpClient::Generic),
                "user",
            )
            .min_width(px(160.0))
            .fill_width()
        });
        subs.push(
            cx.subscribe_in(&sel_mcp_scope, w, |s, _, ev: &NeoSelectEvent, _, cx| {
                if let NeoSelectEvent::Selected(val) = ev {
                    s.scope = if val == "project" {
                        McpScope::Project
                    } else {
                        McpScope::User
                    };
                    s.show_mcp_alt = false;
                    s.mcp_troubleshoot_open = false;
                    cx.notify();
                }
            }),
        );
        selects.insert("mcp_scope", sel_mcp_scope);

        subs.push(cx.subscribe_in(
            &hub,
            w,
            |s, hub, event: &HubNotification, w, cx| match event {
                HubNotification::Global(GlobalEvent::SettingsChanged) if !s.saving => {
                    s.draft.rebase(&hub.read(cx).settings, None);
                    s.credentials = command_index::kb_credential_status(&hub.read(cx).core);
                    s.sync_fields(w, cx);
                    s.preview(cx);
                }
                HubNotification::Global(GlobalEvent::McpActivity(state)) => {
                    if state.running {
                        s.mcp_status_err = None;
                    }
                    cx.notify();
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
            other_interface: hub.read(cx).core.switch_info(),
            switch_message: String::new(),
            switch_ports: Vec::new(),
            switch_confirm: false,
            hub,
            target,
            ext_list: false,
            page_epoch: 0,
            page_offset: (0.0, 0.0),
            draft,
            fields,
            sliders,
            selects,
            saving: false,
            busy: false,
            clear_key: false,
            key_edited: false,
            context_menu: None,
            credentials,
            client: McpClient::Generic,
            scope: McpScope::User,
            status: None,
            invalid: HashMap::new(),
            confirm: None,
            exit_armed: false,
            history_cleared: false,
            copied_key: None,
            updater_notes_open: false,
            show_api_key: false,
            show_mcp_alt: false,
            mcp_troubleshoot_open: false,
            mcp_check_msg: None,
            mcp_status_err: None,
            kb_refresh_msg: None,
            open_sections: HashSet::new(),
            open_help: None,
            open_help_bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            expanded_doc_groups: HashSet::new(),
            _exit_timer: None,
            _history_timer: None,
            _copy_timer: None,
            _subs: subs,
        };
        result.navigate(target, w, cx);
        result
    }

    pub(super) fn dirty(&self) -> bool {
        self.draft.dirty() || self.key_edited || self.clear_key || !self.invalid.is_empty()
    }

    pub(super) fn is_section_open(&self, key: &'static str) -> bool {
        self.open_sections.contains(key)
    }

    pub(super) fn toggle_section(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if !self.open_sections.remove(key) {
            self.open_sections.insert(key);
        }
        self.open_help = None;
        self.open_help_bounds.set(None);
        cx.notify();
    }

    pub(super) fn help(
        &self,
        id: &'static str,
        is_alert: bool,
        title: &'static str,
        body: &'static str,
        p: &crate::theme::NeoPalette,
        cx: &Context<Self>,
    ) -> gpui_kit::gpui::AnyElement {
        let open = self.open_help == Some(id);
        help_icon(
            id,
            is_alert,
            open,
            self.open_help_bounds.clone(),
            title,
            body,
            p,
            cx.listener(move |s, ev: &gpui_kit::gpui::MouseDownEvent, _, cx| {
                if s.open_help == Some(id) {
                    s.open_help = None;
                    s.open_help_bounds.set(None);
                } else {
                    s.open_help = Some(id);
                    s.open_help_bounds
                        .set(Some(gpui_kit::gpui::Bounds::from_corners(
                            ev.position,
                            ev.position,
                        )));
                }
                cx.notify();
            }),
            cx.listener(move |s, _, _, cx| {
                if s.open_help == Some(id) {
                    s.open_help = None;
                    s.open_help_bounds.set(None);
                    cx.notify();
                }
            }),
        )
    }

    pub(super) fn wrap_input_ctx(
        &self,
        state: &Entity<InputState>,
        child: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        let target = EditMenuTarget::Input(state.clone());
        let st = state.clone();
        div()
            .min_w_0()
            .on_mouse_down(
                gpui_kit::gpui::MouseButton::Right,
                cx.listener(move |s, ev: &gpui_kit::gpui::MouseDownEvent, w, cx| {
                    let fh = st.read(cx).focus_handle(cx);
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

    pub(super) fn copy_with_feedback(
        &mut self,
        key: &'static str,
        payload: String,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(payload));
        self.copied_key = Some(key);
        self._copy_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.copied_key == Some(key) {
                    s.copied_key = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn mark_history_cleared(&mut self, cx: &mut Context<Self>) {
        self.history_cleared = true;
        self._history_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |s, cx| {
                s.history_cleared = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn handle_exit_click(&mut self, cx: &mut Context<Self>) {
        if self.exit_armed {
            self.exit_armed = false;
            self._exit_timer = None;
            if !saving(cx) {
                self.hub.update(cx, |h, cx| h.request_quit(cx));
            }
            return;
        }
        self.exit_armed = true;
        self._exit_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |s, cx| {
                s.exit_armed = false;
                cx.notify();
            });
        }));
        cx.notify();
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
        for &(path, min, max, _) in SLIDERS {
            let v = slider_value_from_doc(&self.draft.current, path).clamp(min, max);
            if let Some(slider) = self.sliders.get(path) {
                if (slider.read(cx).value().end() - v).abs() > 0.01 {
                    slider.update(cx, |st, cx| st.set_value(v, w, cx));
                }
            }
        }
        for (path, presets) in [
            ("/ui/log_font_latin", LATIN_FONT_PRESETS),
            ("/ui/log_font_cjk", CJK_FONT_PRESETS),
            ("/ui/qc_font_family", LATIN_FONT_PRESETS),
        ] {
            if let Some(sel) = self.selects.get(path) {
                let raw = self
                    .draft
                    .current
                    .pointer(path)
                    .and_then(Value::as_str)
                    .unwrap_or("default");
                let key = normalize_font_key(presets, raw);
                if sel.read(cx).selected() != key {
                    sel.update(cx, |s, cx| {
                        s.set_options(font_options(presets, &key), cx);
                        s.set_selected(key, cx);
                    });
                }
            }
        }
        if let Some(sel) = self.selects.get("/ui/codec_default_encoding") {
            let val = self.draft.current["ui"]["codec_default_encoding"]
                .as_str()
                .unwrap_or("utf8");
            if sel.read(cx).selected() != val {
                sel.update(cx, |s, cx| s.set_selected(val, cx));
            }
        }
        if let Some(sel) = self.selects.get("/ui/sms_default_encoding") {
            let val = self.draft.current["ui"]["sms_default_encoding"]
                .as_str()
                .unwrap_or("auto");
            if sel.read(cx).selected() != val {
                sel.update(cx, |s, cx| s.set_selected(val, cx));
            }
        }
        if let Some(sel) = self.selects.get("/ui/sms_default_validity_period") {
            let vp = self.draft.current["ui"]["sms_default_validity_period"].as_u64();
            let key = vp.map(|n| n.to_string()).unwrap_or_else(|| "none".into());
            if sel.read(cx).selected() != key {
                sel.update(cx, |s, cx| {
                    s.set_options(validity_options(vp), cx);
                    s.set_selected(key, cx);
                });
            }
        }
    }

    fn group_index(t: Target) -> usize {
        match t.group() {
            Target::About => 0,
            Target::General => 1,
            Target::Logs => 2,
            Target::Appearance => 3,
            _ => 4,
        }
    }

    pub(super) fn navigate(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        if target == Target::About {
            self.other_interface = self.hub.read(cx).core.switch_info();
            self.switch_ports.clear();
            self.switch_confirm = false;
            self.switch_message.clear();
        }
        let prev_group = self.target.group();
        let prev_ext_list = self.ext_list;
        let prev_target = self.target;
        self.target = target;
        self.ext_list = false;
        self.confirm = None;
        self.open_help = None;
        self.open_help_bounds.set(None);
        let next_group = target.group();
        if prev_group != next_group {
            let dir = if Self::group_index(next_group) > Self::group_index(prev_group) {
                6.0
            } else {
                -6.0
            };
            self.page_epoch = self.page_epoch.wrapping_add(1);
            self.page_offset = (0.0, dir);
        } else if prev_ext_list || prev_target != target {
            self.page_epoch = self.page_epoch.wrapping_add(1);
            self.page_offset = (8.0, 0.0);
        }
        if target == Target::Baud {
            self.open_sections.insert("baud");
            self.fields["baud"].update(cx, |i, cx| i.focus(w, cx));
        }
        cx.notify();
    }

    pub(super) fn navigate_ext_list(&mut self, cx: &mut Context<Self>) {
        let prev_group = self.target.group();
        let was_ext_subpage = !self.ext_list && prev_group == Target::Quick;
        self.target = Target::Quick;
        self.ext_list = true;
        self.confirm = None;
        self.open_help = None;
        self.open_help_bounds.set(None);
        if was_ext_subpage {
            self.page_epoch = self.page_epoch.wrapping_add(1);
            self.page_offset = (-8.0, 0.0);
        } else if prev_group != Target::Quick {
            self.page_epoch = self.page_epoch.wrapping_add(1);
            self.page_offset = (0.0, 6.0);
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = NeoThemeState::global(cx).palette.clone();
        let group = self.target.group();
        let dirty = self.dirty();
        let saving = self.saving;
        let menu_snap = self.context_menu.clone();
        let save_err = self
            .invalid
            .values()
            .next()
            .cloned()
            .map(Err)
            .or_else(|| self.status.clone().filter(|r| r.is_err()));
        let nav = [
            (Target::About, "关于", false),
            (Target::General, "通用", false),
            (Target::Logs, "日志", false),
            (Target::Appearance, "外观", false),
            (Target::Quick, "扩展", true),
        ];
        let page = match self.target {
            Target::About => self.about(window, cx),
            Target::General | Target::Baud => self.general(cx),
            Target::Logs => self.logs(cx),
            Target::Appearance => self.appearance(cx),
            _ => self.extensions(cx),
        };
        let scroll_key = if self.ext_list {
            99
        } else {
            self.target as usize
        };
        let hover_bg = p.overlay_hover;
        let fg = p.foreground;
        let muted = p.muted_foreground;
        let primary = p.primary;

        div()
            .id("settings")
            .size_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(p.border)
            .text_size(px(13.))
            .bg(p.background_elevated)
            .text_color(fg)
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    if s.open_help.take().is_some() {
                        s.open_help_bounds.set(None);
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    if !s.saving {
                        w.remove_window();
                        cx.stop_propagation();
                    }
                }
                if e.keystroke.modifiers.control && e.keystroke.key == "s" {
                    s.apply(false, w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                NeoTitleBar::new().h(px(32.)).compact_controls().left_drag(
                    div()
                        .flex()
                        .items_center()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted)
                        .child("设置"),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .w(px(96.))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .py(px(8.))
                            .border_r_1()
                            .border_color(p.border)
                            .children(nav.into_iter().map(|(target, label, is_ext)| {
                                let active = group == target;
                                let off_border = primary.alpha(0.0);
                                let on_border = primary;
                                let off_bg = hover_bg.alpha(0.0);
                                let on_bg = hover_bg;
                                let off_fg = muted;
                                let on_fg = primary;
                                div()
                                    .id(SharedString::from(format!("settings-nav-{label}")))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .py(px(14.))
                                    .px(px(8.))
                                    .border_l_2()
                                    .text_size(px(13.))
                                    .font_weight(if active {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .cursor(gpui_kit::gpui::CursorStyle::PointingHand)
                                    .hover(move |s| {
                                        if active {
                                            s.bg(hover_bg)
                                        } else {
                                            s.bg(hover_bg).text_color(fg)
                                        }
                                    })
                                    .active(|s| s.opacity(0.84))
                                    .on_mouse_down(
                                        gpui_kit::gpui::MouseButton::Left,
                                        cx.listener(move |s, _, w, cx| {
                                            if is_ext {
                                                s.navigate_ext_list(cx);
                                            } else {
                                                s.navigate(target, w, cx);
                                            }
                                        }),
                                    )
                                    .child(label)
                                    .with_spring(
                                        SharedString::from(format!("settings-nav-anim-{label}")),
                                        state_spring(active),
                                        move |el, t| {
                                            el.border_color(lerp_hsla(off_border, on_border, t))
                                                .bg(lerp_hsla(off_bg, on_bg, t))
                                                .text_color(lerp_hsla(off_fg, on_fg, t))
                                        },
                                    )
                            })),
                    )
                    .child(
                        div()
                            .id(("settings-page", scroll_key))
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .overflow_y_scroll()
                            .child(with_page_enter(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .px(px(24.))
                                    .py(px(20.))
                                    .child(page),
                                ("settings-page-enter", self.page_epoch),
                                self.page_offset.0,
                                self.page_offset.1,
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .px(px(20.))
                    .pt(px(8.))
                    .pb(px(12.))
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .when_some(save_err, |el, res| match res {
                                Err(e) => el.text_color(p.error).child(e),
                                Ok(_) => el,
                            }),
                    )
                    .child(btn_ghost(
                        "settings-cancel",
                        "取消",
                        saving,
                        28.,
                        12.,
                        13.,
                        &p,
                        cx.listener(|_, _, w, _| w.remove_window()),
                    ))
                    .child(btn_secondary(
                        "settings-apply",
                        "应用",
                        None,
                        None,
                        !dirty || saving || !self.invalid.is_empty(),
                        28.,
                        12.,
                        13.,
                        false,
                        &p,
                        cx.listener(|s, _, w, cx| s.apply(false, w, cx)),
                    ))
                    .child(btn_primary(
                        "settings-save",
                        if saving { "保存中…" } else { "保存" },
                        None,
                        saving || !self.invalid.is_empty(),
                        28.,
                        12.,
                        13.,
                        &p,
                        cx.listener(|s, _, w, cx| s.apply(true, w, cx)),
                    )),
            )
            .when_some(menu_snap, |el, (state, target)| {
                let entity_sel = cx.entity().clone();
                let entity_dis = cx.entity().clone();
                el.child(render_context_menu(
                    &state,
                    window,
                    cx,
                    move |id, w, cx| {
                        entity_sel.update(cx, |s, cx| {
                            s.context_menu = None;
                            cx.notify();
                        });
                        exec_edit_menu_action(&target, &id, w, cx);
                    },
                    move |_, cx| {
                        entity_dis.update(cx, |s, cx| {
                            s.context_menu = None;
                            cx.notify();
                        });
                    },
                ))
            })
    }
}
