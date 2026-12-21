//! P03 Spike 2: Windows 中文 IME 组合态 + 联想弹层快捷键拦截验证。
//!
//! 验证要点：
//! 1. 微软拼音/第三方中文输入法在 `gpui-component` `InputState` 中的候选框定位与组合态 `is_composing()`。
//! 2. 联想弹层激活时，`↑`/`↓`/`Tab`/`Esc`/`Enter` 的拦截优先级（且组合态中绝不误吞输入法按键）。
//! 3. 空输入按 `↑` 调出历史候选；鼠标点选候选项时不导致输入框失焦。
//! 4. 底部实时打印最近 6 条 IME/Keystroke 事件轨迹，便于实机观察与诊断。

use std::collections::VecDeque;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Sizable as _};
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, AppContext as _, Context, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    Styled as _, Subscription, Window,
};

/// 模拟 AT 指令 + 中文指令候选词库（供 Spike 2 联想弹窗测试）。
const MOCK_MANUAL: &[(&str, &str)] = &[
    ("AT+CSQ", "查询信号强度 (RSSI / BER)"),
    ("AT+CGATT?", "查询 PS 域附着状态"),
    ("AT+CEREG?", "查询 EPS 网络注册状态"),
    ("AT+CPIN?", "查询 SIM 卡 PIN 状态"),
    ("AT+CMGS=", "发送短信 PDU / 文本"),
    ("AT+CMGL=4", "读取全部短信列表"),
    ("AT+CFUN=1,1", "重启模组协议栈"),
    ("中文测试指令", "验证中文 IME 联想与混排发送"),
    ("中文状态查询", "验证拼音连续输入与候选上屏"),
];

/// 联想项（区分历史与手册）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestItem {
    pub command: String,
    pub desc: String,
    pub is_history: bool,
}

/// 纯函数：根据当前输入与历史生成联想候选（用于单测与 UI 共用）。
pub fn build_mock_suggestions(
    query: &str,
    history: &[String],
    show_history_on_empty: bool,
) -> Vec<SuggestItem> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        if !show_history_on_empty {
            return Vec::new();
        }
        return history
            .iter()
            .take(8)
            .map(|h| SuggestItem {
                command: h.clone(),
                desc: "发送历史".to_string(),
                is_history: true,
            })
            .collect();
    }

    let q_lower = trimmed.to_lowercase();
    let mut out = Vec::new();
    for h in history {
        if h.to_lowercase().contains(&q_lower) {
            out.push(SuggestItem {
                command: h.clone(),
                desc: "发送历史".to_string(),
                is_history: true,
            });
            if out.len() >= 3 {
                break;
            }
        }
    }
    for &(cmd, desc) in MOCK_MANUAL {
        if (cmd.to_lowercase().contains(&q_lower) || desc.to_lowercase().contains(&q_lower))
            && !out.iter().any(|x| x.command == cmd)
        {
            out.push(SuggestItem {
                command: cmd.to_string(),
                desc: desc.to_string(),
                is_history: false,
            });
        }
    }
    out.truncate(8);
    out
}

/// 联想按键拦截结果（纯状态机，便于自动化测试）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestKeyDecision {
    /// 放行给输入框本身或输入法。
    PassThrough,
    /// 打开空输入历史联想并选中末项（自底向上列表）。
    OpenHistory,
    /// 在候选中移动高亮。
    MoveHighlight(Option<usize>),
    /// 补全选中项到输入框。
    Accept(usize),
    /// 关闭联想弹层。
    Dismiss,
}

/// 纯函数：决策在 `KeyDown` 阶段如何处理联想键位（严守 IME 组合态不抢键）。
pub fn decide_suggest_key(
    key: &str,
    is_composing: bool,
    popup_open: bool,
    item_count: usize,
    highlighted: Option<usize>,
    input_empty: bool,
) -> SuggestKeyDecision {
    if is_composing {
        return SuggestKeyDecision::PassThrough;
    }

    if !popup_open {
        if key == "up" && input_empty {
            return SuggestKeyDecision::OpenHistory;
        }
        return SuggestKeyDecision::PassThrough;
    }

    match key {
        "escape" => SuggestKeyDecision::Dismiss,
        "up" if item_count > 0 => {
            let next = match highlighted {
                None => Some(item_count - 1),
                Some(0) => Some(item_count - 1),
                Some(i) => Some(i - 1),
            };
            SuggestKeyDecision::MoveHighlight(next)
        }
        "down" if item_count > 0 => {
            let next = match highlighted {
                None => Some(0),
                Some(i) if i + 1 >= item_count => Some(0),
                Some(i) => Some(i + 1),
            };
            SuggestKeyDecision::MoveHighlight(next)
        }
        "tab" if item_count > 0 => {
            SuggestKeyDecision::Accept(highlighted.unwrap_or(item_count - 1))
        }
        "enter" => {
            if let Some(idx) = highlighted {
                if idx < item_count {
                    return SuggestKeyDecision::Accept(idx);
                }
            }
            SuggestKeyDecision::PassThrough
        }
        _ => SuggestKeyDecision::PassThrough,
    }
}

/// 发送事件：通知工作台往日志视口注入一条模拟 TX 行。
#[derive(Debug, Clone)]
pub struct SpikeSendEvent {
    pub text: String,
    pub hex_mode: bool,
    pub crlf: bool,
}

/// Spike 2 底部输入框 + 联想弹层 + IME 轨迹观测条。
pub struct ImeSuggestBar {
    input_state: Entity<InputState>,
    hex_send: bool,
    crlf: bool,
    history: Vec<String>,
    suggestions: Vec<SuggestItem>,
    popup_open: bool,
    highlighted: Option<usize>,
    /// 记录是否刚刚从组合态退出，供观察微软拼音 Enter 上屏语义。
    was_composing: bool,
    trace_log: VecDeque<String>,
    _sub: Subscription,
}

impl EventEmitter<SpikeSendEvent> for ImeSuggestBar {}

impl ImeSuggestBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input_state = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                "Spike 2: 测试中文 IME / AT 指令联想 (空输入按 ↑ 调历史, Tab 补全, Enter 发送)",
            )
        });

        let sub = cx.subscribe_in(
            &input_state,
            window,
            |this, state, ev: &InputEvent, window, cx| {
                let composing = state.read(cx).is_composing();
                let text = state.read(cx).value().to_string();
                match ev {
                    InputEvent::Change => {
                        if this.was_composing && !composing {
                            this.push_trace(format!("IME_COMMIT -> text={text:?}"));
                        } else if composing {
                            this.push_trace(format!("IME_COMPOSING -> text={text:?}"));
                        } else {
                            this.push_trace(format!("CHANGE -> len={}", text.len()));
                        }
                        this.was_composing = composing;

                        if this.hex_send || composing {
                            this.popup_open = false;
                            this.suggestions.clear();
                            this.highlighted = None;
                        } else {
                            this.suggestions = build_mock_suggestions(&text, &this.history, false);
                            this.popup_open = !this.suggestions.is_empty();
                            this.highlighted = None;
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { secondary, shift } => {
                        this.push_trace(format!(
                            "PRESS_ENTER(sec={secondary}, shift={shift}, composing={composing})"
                        ));
                        if !*shift {
                            this.trigger_send(window, cx);
                        }
                    }
                    InputEvent::Focus => {
                        this.push_trace("FOCUS".to_string());
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.popup_open = false;
                        this.highlighted = None;
                        this.push_trace("BLUR".to_string());
                        cx.notify();
                    }
                }
            },
        );

        Self {
            input_state,
            hex_send: false,
            crlf: true,
            history: vec![
                "AT+CSQ".to_string(),
                "AT+CGATT?".to_string(),
                "中文测试指令".to_string(),
            ],
            suggestions: Vec::new(),
            popup_open: false,
            highlighted: None,
            was_composing: false,
            trace_log: VecDeque::from([
                "就绪：请切换微软拼音测试候选框、组合态 Enter 及 ↑/↓/Tab/Esc".to_string(),
            ]),
            _sub: sub,
        }
    }

    fn push_trace(&mut self, msg: String) {
        self.trace_log.push_front(msg);
        while self.trace_log.len() > 6 {
            self.trace_log.pop_back();
        }
    }

    fn accept_suggestion(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.suggestions.get(idx).cloned() else {
            return;
        };
        self.popup_open = false;
        self.highlighted = None;
        self.push_trace(format!("SUGGEST_ACCEPT -> {}", item.command));
        self.input_state.update(cx, |state, cx| {
            state.set_value(item.command, window, cx);
        });
        cx.notify();
    }

    fn trigger_send(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input_state.read(cx).value().to_string();
        if text.is_empty() {
            self.push_trace("SEND_SKIPPED (空输入)".to_string());
            cx.notify();
            return;
        }
        if !self.hex_send {
            self.history.retain(|h| h != &text);
            self.history.insert(0, text.clone());
            self.history.truncate(50);
        }
        self.popup_open = false;
        self.highlighted = None;
        self.push_trace(format!(
            "SEND(hex={}, crlf={}) -> {:?}",
            self.hex_send, self.crlf, text
        ));
        cx.emit(SpikeSendEvent {
            text,
            hex_mode: self.hex_send,
            crlf: self.crlf,
        });
        cx.notify();
    }
}

impl Render for ImeSuggestBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let composing = self.input_state.read(cx).is_composing();
        let hex_send = self.hex_send;
        let crlf = self.crlf;

        let popup_open = self.popup_open && !self.suggestions.is_empty();
        let highlighted = self.highlighted;
        let suggestions = self.suggestions.clone();
        let trace_summary = self
            .trace_log
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("  |  ");

        div()
            .id("spike-ime-bar")
            .relative()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            // 在捕获阶段拦截联想导航键，严守 is_composing() == false
            .capture_key_down(
                cx.listener(|this: &mut Self, ev: &KeyDownEvent, window, cx| {
                    let state = this.input_state.read(cx);
                    let is_composing = state.is_composing();
                    let input_empty = state.value().trim().is_empty();
                    let key = ev.keystroke.key.as_str();

                    let decision = decide_suggest_key(
                        key,
                        is_composing,
                        this.popup_open,
                        this.suggestions.len(),
                        this.highlighted,
                        input_empty,
                    );
                    match decision {
                        SuggestKeyDecision::PassThrough => {}
                        SuggestKeyDecision::OpenHistory => {
                            this.suggestions = build_mock_suggestions("", &this.history, true);
                            this.popup_open = !this.suggestions.is_empty();
                            this.highlighted = this.suggestions.len().checked_sub(1);
                            this.push_trace(format!(
                                "KEY({key}) -> OPEN_HISTORY ({} 项)",
                                this.suggestions.len()
                            ));
                            cx.stop_propagation();
                            cx.notify();
                        }
                        SuggestKeyDecision::MoveHighlight(next) => {
                            this.highlighted = next;
                            this.push_trace(format!("KEY({key}) -> HIGHLIGHT({next:?})"));
                            cx.stop_propagation();
                            cx.notify();
                        }
                        SuggestKeyDecision::Accept(idx) => {
                            this.accept_suggestion(idx, window, cx);
                            cx.stop_propagation();
                        }
                        SuggestKeyDecision::Dismiss => {
                            this.popup_open = false;
                            this.highlighted = None;
                            this.push_trace("KEY(escape) -> DISMISS_SUGGEST".to_string());
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                }),
            )
            // 联想弹层（悬浮在输入框上方，防点击抢焦）
            .when(popup_open, |el| {
                el.child(
                    div()
                        .id("spike-suggest-popup")
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .p_1()
                        .mb_1()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .children(suggestions.into_iter().enumerate().map(|(idx, item)| {
                            let is_active = highlighted == Some(idx);
                            div()
                                .id(("suggest-row", idx))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .when(is_active, |row| row.bg(theme.accent))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this: &mut Self, _, window, cx| {
                                        // 阻止冒泡避免输入框失焦，直接补全候选
                                        window.prevent_default();
                                        this.accept_suggestion(idx, window, cx);
                                    }),
                                )
                                .child(
                                    Label::new(item.command)
                                        .text_size(px(12.5))
                                        .text_color(theme.foreground),
                                )
                                .child(
                                    Label::new(if item.is_history {
                                        "历史"
                                    } else {
                                        item.desc.as_str()
                                    })
                                    .text_size(px(11.0))
                                    .text_color(theme.muted_foreground),
                                )
                        })),
                )
            })
            // 输入行 + HEX/CRLF 芯片 + 发送按钮
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        Input::new(&self.input_state).h(px(32.0)).flex_1().suffix(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("chip-hex")
                                        .xsmall()
                                        .when(hex_send, |b| b.primary())
                                        .label("HEX")
                                        .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                                            this.hex_send = !this.hex_send;
                                            if this.hex_send {
                                                this.popup_open = false;
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("chip-crlf")
                                        .xsmall()
                                        .when(crlf, |b| b.primary())
                                        .label("CRLF")
                                        .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                                            this.crlf = !this.crlf;
                                            cx.notify();
                                        })),
                                ),
                        ),
                    )
                    .child(
                        Button::new("spike-send-btn")
                            .primary()
                            .small()
                            .label("发送")
                            .on_click(cx.listener(|this: &mut Self, _, window, cx| {
                                this.trigger_send(window, cx);
                            })),
                    ),
            )
            // IME 状态与事件轨迹观测行
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        Label::new(if composing {
                            "[IME: 组合中]"
                        } else {
                            "[IME: 空闲]"
                        })
                        .text_size(px(11.5))
                        .text_color(if composing {
                            theme.primary
                        } else {
                            theme.muted_foreground
                        }),
                    )
                    .child(
                        Label::new(trace_summary)
                            .text_size(px(11.5))
                            .text_color(theme.muted_foreground),
                    ),
            )
    }
}
