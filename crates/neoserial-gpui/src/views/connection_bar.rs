//! 对应原 `ConnectionBar.svelte`：6 项串口参数下拉、2s 后台热插拔轮询、连接/断开与自动重连分裂按钮。

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::gpui::{
    div, px, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Task, Window,
};
use neoserial_core::config::settings::{DataBits, FlowControl, Parity, Settings, StopBits};
use neoserial_core::services::auto_connect::{AutoConnectBinding, AutoConnectParams};
use neoserial_core::services::connection::PortEntry;
use neoserial_core::ui_logic::ports::{normalize_ports, should_poll_ports};

use crate::app_hub::GlobalAppHub;
use crate::components::{
    ConnectionButton, ConnectionButtonAction, ConnectionVisualState, NeoSelect, NeoSelectEvent,
    NeoSelectOption,
};
use crate::theme::NeoThemeState;

#[derive(Clone, Debug)]
pub struct SelectedSerialParams {
    pub port: String,
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow_control: FlowControl,
}

#[derive(Clone, Debug)]
pub enum ConnectionBarEvent {
    Error {
        title: String,
        detail: String,
    },
    Notice(String),
    BaudAddRequested,
    ParamsChanged,
    AutoStatusChanged {
        target: Option<String>,
        connecting: bool,
        error: String,
    },
}

pub struct ConnectionBar {
    window_label: String,
    ports: Vec<PortEntry>,
    connected: bool,
    busy: bool,
    auto_binding: Option<AutoConnectBinding>,
    auto_connecting: bool,
    pub auto_error: String,
    port_select: Entity<NeoSelect>,
    baud_select: Entity<NeoSelect>,
    data_bits_select: Entity<NeoSelect>,
    parity_select: Entity<NeoSelect>,
    stop_bits_select: Entity<NeoSelect>,
    flow_select: Entity<NeoSelect>,
    conn_button: Entity<ConnectionButton>,
    _poll_task: Task<()>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ConnectionBarEvent> for ConnectionBar {}

impl ConnectionBar {
    pub fn new(window_label: String, settings: &Settings, cx: &mut Context<Self>) -> Self {
        let initial_port = settings.last_port.clone();
        let initial_baud = settings.serial_defaults.baud_rate;
        let baud_options = build_baud_options(&settings.presets.baud_rates, initial_baud);

        let port_select = cx.new(|_| {
            NeoSelect::new("cb-port", vec![], initial_port.clone())
                .placeholder("暂无可用端口")
                .min_width(px(100.0))
        });
        let baud_select = cx.new(|_| {
            NeoSelect::new("cb-baud", baud_options, initial_baud.to_string())
                .min_width(px(96.0))
                .footer_action("+ 添加…")
        });
        let data_bits_select = cx.new(|_| {
            NeoSelect::new(
                "cb-databits",
                vec![
                    NeoSelectOption::simple("Eight", "8"),
                    NeoSelectOption::simple("Seven", "7"),
                    NeoSelectOption::simple("Six", "6"),
                    NeoSelectOption::simple("Five", "5"),
                ],
                format!("{:?}", settings.serial_defaults.data_bits),
            )
            .min_width(px(64.0))
        });
        let parity_select = cx.new(|_| {
            NeoSelect::new(
                "cb-parity",
                vec![
                    NeoSelectOption::simple("None", "None"),
                    NeoSelectOption::simple("Odd", "Odd"),
                    NeoSelectOption::simple("Even", "Even"),
                ],
                format!("{:?}", settings.serial_defaults.parity),
            )
            .min_width(px(80.0))
        });
        let stop_bits_select = cx.new(|_| {
            NeoSelect::new(
                "cb-stopbits",
                vec![
                    NeoSelectOption::simple("1", "1"),
                    NeoSelectOption::simple("2", "2"),
                ],
                match settings.serial_defaults.stop_bits {
                    StopBits::Two => "2",
                    StopBits::One => "1",
                },
            )
            .min_width(px(60.0))
        });
        let flow_select = cx.new(|_| {
            NeoSelect::new(
                "cb-flow",
                vec![
                    NeoSelectOption::simple("None", "None"),
                    NeoSelectOption::simple("Software", "Soft"),
                    NeoSelectOption::simple("Hardware", "Hard"),
                ],
                format!("{:?}", settings.serial_defaults.flow_control),
            )
            .min_width(px(84.0))
        });
        let conn_button = cx.new(|_| ConnectionButton::new());

        let mut subs = Vec::new();
        subs.push(
            cx.subscribe(&port_select, |_this, _, ev: &NeoSelectEvent, cx| {
                if matches!(ev, NeoSelectEvent::Selected(_)) {
                    cx.emit(ConnectionBarEvent::ParamsChanged);
                }
            }),
        );
        subs.push(
            cx.subscribe(&baud_select, |_this, _, ev: &NeoSelectEvent, cx| match ev {
                NeoSelectEvent::FooterClicked => cx.emit(ConnectionBarEvent::BaudAddRequested),
                NeoSelectEvent::Selected(_) => cx.emit(ConnectionBarEvent::ParamsChanged),
            }),
        );
        for sel in [
            &data_bits_select,
            &parity_select,
            &stop_bits_select,
            &flow_select,
        ] {
            subs.push(cx.subscribe(sel, |_this, _, ev: &NeoSelectEvent, cx| {
                if matches!(ev, NeoSelectEvent::Selected(_)) {
                    cx.emit(ConnectionBarEvent::ParamsChanged);
                }
            }));
        }
        subs.push(cx.subscribe(
            &conn_button,
            |this, _, action: &ConnectionButtonAction, cx| match *action {
                ConnectionButtonAction::PrimaryClicked => this.on_primary_click(cx),
                ConnectionButtonAction::ToggleAutoReconnect(enabled) => {
                    this.on_toggle_auto_reconnect(enabled, cx);
                }
            },
        ));

        // 后台 2s 热插拔串口枚举轮询（运行在 Tokio 阻塞线程池，绝不阻塞 GPUI 渲染）
        let poll_task = cx.spawn(async move |this, cx| loop {
            let (should_poll, core) = match this.read_with(cx, |bar, cx| {
                let poll = should_poll_ports(bar.connected, &bar.ports);
                let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
                (poll, core)
            }) {
                Ok(v) => v,
                Err(_) => break,
            };

            if should_poll {
                let list = core
                    .runtime
                    .spawn_blocking(neoserial_core::services::connection::list_ports_inner)
                    .await
                    .unwrap_or_default();
                let normalized = normalize_ports(&list);
                let ok = this.update(cx, |bar, cx| {
                    bar.apply_ports(normalized, cx);
                    bar.maybe_attempt_auto_connect(cx);
                });
                if ok.is_err() {
                    break;
                }
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        });

        let mut bar = Self {
            window_label: window_label.clone(),
            ports: Vec::new(),
            connected: false,
            busy: false,
            auto_binding: None,
            auto_connecting: false,
            auto_error: String::new(),
            port_select,
            baud_select,
            data_bits_select,
            parity_select,
            stop_bits_select,
            flow_select,
            conn_button,
            _poll_task: poll_task,
            _subs: subs,
        };
        // 挂载时恢复本窗口已有的自动重连绑定（对齐 ConnectionBar.svelte onMount）
        if let Some(global) = cx.try_global::<GlobalAppHub>() {
            let core = Arc::clone(&global.0.read(cx).core);
            if let Ok(Some(binding)) =
                neoserial_core::services::auto_connect::get_auto_connect(&core, &window_label)
            {
                bar.sync_auto_connect_binding(Some(binding), cx);
            }
        }
        bar
    }

    pub fn current_params(&self, cx: &gpui_kit::gpui::App) -> SelectedSerialParams {
        let port = self.port_select.read(cx).selected().trim().to_string();
        let baud_rate = self
            .baud_select
            .read(cx)
            .selected()
            .parse::<u32>()
            .unwrap_or(115200);
        let data_bits = match self.data_bits_select.read(cx).selected() {
            "Five" => DataBits::Five,
            "Six" => DataBits::Six,
            "Seven" => DataBits::Seven,
            _ => DataBits::Eight,
        };
        let parity = match self.parity_select.read(cx).selected() {
            "Odd" => Parity::Odd,
            "Even" => Parity::Even,
            _ => Parity::None,
        };
        let stop_bits = if self.stop_bits_select.read(cx).selected() == "2" {
            2
        } else {
            1
        };
        let flow_control = match self.flow_select.read(cx).selected() {
            "Software" => FlowControl::Software,
            "Hardware" => FlowControl::Hardware,
            _ => FlowControl::None,
        };
        SelectedSerialParams {
            port,
            baud_rate,
            data_bits,
            parity,
            stop_bits,
            flow_control,
        }
    }

    pub fn sync_baud_presets(&mut self, presets: &[u32], cx: &mut Context<Self>) {
        let cur = self
            .baud_select
            .read(cx)
            .selected()
            .parse::<u32>()
            .unwrap_or(115200);
        let opts = build_baud_options(presets, cur);
        self.baud_select.update(cx, |s, cx| s.set_options(opts, cx));
    }

    pub fn sync_connection_state(
        &mut self,
        connected: bool,
        port: Option<&str>,
        baud: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        self.connected = connected;
        self.busy = false;
        if connected {
            self.auto_connecting = false;
            self.auto_error.clear();
            if let Some(p) = port {
                self.port_select.update(cx, |s, cx| s.set_selected(p, cx));
            }
            if let Some(b) = baud {
                self.baud_select
                    .update(cx, |s, cx| s.set_selected(b.to_string(), cx));
            }
        }
        self.sync_controls_visual(cx);
    }

    pub fn sync_auto_connect_binding(
        &mut self,
        binding: Option<AutoConnectBinding>,
        cx: &mut Context<Self>,
    ) {
        if self.auto_binding.as_ref().map(|b| b.id) != binding.as_ref().map(|b| b.id) {
            self.auto_connecting = false;
        }
        self.auto_error.clear();
        if let Some(ref b) = binding {
            self.port_select
                .update(cx, |s, cx| s.set_selected(b.params.port.clone(), cx));
            self.baud_select.update(cx, |s, cx| {
                s.set_selected(b.params.baud_rate.to_string(), cx)
            });
            self.data_bits_select.update(cx, |s, cx| {
                s.set_selected(format!("{:?}", b.params.data_bits), cx)
            });
            self.parity_select.update(cx, |s, cx| {
                s.set_selected(format!("{:?}", b.params.parity), cx)
            });
            self.stop_bits_select.update(cx, |s, cx| {
                s.set_selected(if b.params.stop_bits == 2 { "2" } else { "1" }, cx)
            });
            self.flow_select.update(cx, |s, cx| {
                s.set_selected(format!("{:?}", b.params.flow_control), cx)
            });
            cx.emit(ConnectionBarEvent::ParamsChanged);
        }
        self.auto_binding = binding;
        self.emit_auto_status(cx);
        self.sync_controls_visual(cx);
    }

    fn emit_auto_status(&self, cx: &mut Context<Self>) {
        cx.emit(ConnectionBarEvent::AutoStatusChanged {
            target: self.auto_binding.as_ref().map(|b| b.params.port.clone()),
            connecting: self.auto_connecting,
            error: self.auto_error.clone(),
        });
    }

    pub fn has_auto_binding(&self) -> bool {
        self.auto_binding.is_some()
    }

    pub fn auto_binding_port(&self) -> Option<&str> {
        self.auto_binding.as_ref().map(|b| b.params.port.as_str())
    }

    pub fn is_auto_connecting(&self) -> bool {
        self.auto_connecting
    }

    pub fn set_auto_error(&mut self, msg: String, cx: &mut Context<Self>) {
        self.auto_error = msg;
        cx.notify();
    }

    fn apply_ports(&mut self, ports: Vec<PortEntry>, cx: &mut Context<Self>) {
        self.ports = ports;
        let opts: Vec<NeoSelectOption> = self
            .ports
            .iter()
            .map(|p| NeoSelectOption::with_hint(&p.port, &p.port, p.device.clone()))
            .collect();
        let cur = self.port_select.read(cx).selected().to_string();
        let cur_present = !cur.is_empty() && self.ports.iter().any(|p| p.port == cur);
        let first_port = self.ports.first().map(|p| p.port.clone());
        let allow_auto_pick = !self.connected && self.auto_binding.is_none();
        let mut auto_selected = false;
        self.port_select.update(cx, |sel, cx| {
            sel.set_options(opts, cx);
            // 未连接且未锁定自动重连时，若当前端口为空或已拔出，自动切到首个可用端口（对齐 ConnectionBar.svelte）
            if allow_auto_pick && !cur_present {
                if let Some(first) = first_port {
                    sel.set_selected(first, cx);
                    auto_selected = true;
                }
            }
        });
        if auto_selected {
            cx.emit(ConnectionBarEvent::ParamsChanged);
        }
        cx.notify();
    }

    fn refresh_ports_now(&self, cx: &mut Context<Self>) {
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        cx.spawn(async move |this, cx| {
            let list = core
                .runtime
                .spawn_blocking(neoserial_core::services::connection::list_ports_inner)
                .await
                .unwrap_or_default();
            let normalized = normalize_ports(&list);
            let _ = this.update(cx, |bar, cx| {
                bar.apply_ports(normalized, cx);
                bar.maybe_attempt_auto_connect(cx);
            });
        })
        .detach();
    }

    fn sync_controls_visual(&mut self, cx: &mut Context<Self>) {
        let locked = self.connected || self.busy || self.auto_binding.is_some();
        for sel in [
            &self.port_select,
            &self.baud_select,
            &self.data_bits_select,
            &self.parity_select,
            &self.stop_bits_select,
            &self.flow_select,
        ] {
            sel.update(cx, |s, cx| s.set_disabled(locked, cx));
        }
        let visual = if self.connected {
            ConnectionVisualState::Connected
        } else if self.auto_binding.is_some() {
            ConnectionVisualState::AutoReconnecting
        } else if self.busy {
            ConnectionVisualState::Connecting
        } else {
            ConnectionVisualState::Disconnected
        };
        let auto_on = self.auto_binding.is_some() || self.conn_button.read(cx).auto_reconnect();
        let busy = self.busy;
        self.conn_button.update(cx, |b, cx| {
            b.set_disabled(busy, cx);
            b.set_state(visual, auto_on, cx);
        });
        cx.notify();
    }

    fn on_toggle_auto_reconnect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled {
            return;
        }
        if self.auto_binding.is_some() {
            let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
            let _ = neoserial_core::services::auto_connect::set_auto_connect(
                &core,
                &self.window_label,
                None,
            );
            self.auto_binding = None;
            self.auto_connecting = false;
            self.auto_error.clear();
            self.emit_auto_status(cx);
            self.sync_controls_visual(cx);
        }
    }

    fn on_primary_click(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let label = self.window_label.clone();

        if self.connected || self.auto_binding.is_some() {
            // 断开当前串口并取消自动重连
            self.busy = true;
            self.sync_controls_visual(cx);
            let port_opt = {
                let p = self.port_select.read(cx).selected().trim().to_string();
                (!p.is_empty()).then_some(p)
            };
            cx.spawn(async move |this, cx| {
                let res = core
                    .runtime
                    .spawn(neoserial_core::services::connection::disconnect(
                        Arc::clone(&core),
                        label,
                        port_opt,
                    ))
                    .await
                    .unwrap_or_else(|e| Err(format!("断开任务异常: {e}")));
                let _ = this.update(cx, |bar, cx| {
                    bar.busy = false;
                    if let Err(err) = res {
                        cx.emit(ConnectionBarEvent::Error {
                            title: "断开失败".into(),
                            detail: err,
                        });
                    }
                    bar.sync_controls_visual(cx);
                });
            })
            .detach();
            return;
        }

        let params = self.current_params(cx);
        if params.port.is_empty() {
            cx.emit(ConnectionBarEvent::Error {
                title: "未选择串口".into(),
                detail: "请先在端口下拉框中选择可用串口".into(),
            });
            return;
        }

        let auto_checked = self.conn_button.read(cx).auto_reconnect();
        if auto_checked {
            let ac_params = AutoConnectParams {
                port: params.port.clone(),
                baud_rate: params.baud_rate,
                data_bits: params.data_bits,
                parity: params.parity,
                stop_bits: params.stop_bits,
                flow_control: params.flow_control,
            };
            match neoserial_core::services::auto_connect::set_auto_connect(
                &core,
                &label,
                Some(ac_params),
            ) {
                Ok(binding) => {
                    self.sync_auto_connect_binding(binding, cx);
                    self.refresh_ports_now(cx);
                    self.maybe_attempt_auto_connect(cx);
                    return;
                }
                Err(err) => {
                    cx.emit(ConnectionBarEvent::Error {
                        title: "无法开启自动重连".into(),
                        detail: err,
                    });
                    self.conn_button.update(cx, |b, cx| {
                        b.set_state(ConnectionVisualState::Disconnected, false, cx)
                    });
                    return;
                }
            }
        }

        self.busy = true;
        self.sync_controls_visual(cx);
        let data_bits = format!("{:?}", params.data_bits);
        let parity = format!("{:?}", params.parity);
        let flow = format!("{:?}", params.flow_control);
        cx.spawn(async move |this, cx| {
            let res = core
                .runtime
                .spawn(neoserial_core::services::connection::connect(
                    Arc::clone(&core),
                    label,
                    params.port,
                    params.baud_rate,
                    data_bits,
                    parity,
                    params.stop_bits,
                    flow,
                ))
                .await
                .unwrap_or_else(|e| Err(format!("连接任务异常: {e}")));
            let _ = this.update(cx, |bar, cx| {
                bar.busy = false;
                if let Err(err) = res {
                    cx.emit(ConnectionBarEvent::Error {
                        title: "连接串口失败".into(),
                        detail: err,
                    });
                }
                bar.sync_controls_visual(cx);
            });
        })
        .detach();
    }

    fn maybe_attempt_auto_connect(&mut self, cx: &mut Context<Self>) {
        let Some(binding) = self.auto_binding.clone() else {
            return;
        };
        if self.connected || self.busy || self.auto_connecting {
            return;
        }
        if !self.ports.iter().any(|p| p.port == binding.params.port) {
            return;
        }
        self.auto_connecting = true;
        self.emit_auto_status(cx);
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let label = self.window_label.clone();
        let binding_id = binding.id;
        cx.spawn(async move |this, cx| {
            let res = core
                .runtime
                .spawn(neoserial_core::services::auto_connect::auto_connect_once(
                    Arc::clone(&core),
                    label,
                    binding_id,
                ))
                .await
                .unwrap_or_else(|e| Err(format!("自动连接任务异常: {e}")));
            let _ = this.update(cx, |bar, cx| {
                if bar.auto_binding.as_ref().map(|b| b.id) == Some(binding_id) {
                    bar.auto_connecting = false;
                    match res {
                        Ok(_) => bar.auto_error.clear(),
                        Err(err) => bar.auto_error = err,
                    }
                    bar.emit_auto_status(cx);
                    bar.sync_controls_visual(cx);
                }
            });
        })
        .detach();
    }
}

fn build_baud_options(presets: &[u32], current: u32) -> Vec<NeoSelectOption> {
    let mut rates: Vec<u32> = if presets.is_empty() {
        vec![9600, 115200, 921600]
    } else {
        presets.to_vec()
    };
    if !rates.contains(&current) && current > 0 {
        rates.push(current);
        rates.sort_unstable();
    }
    rates
        .into_iter()
        .map(|b| NeoSelectOption::simple(b.to_string(), b.to_string()))
        .collect()
}

impl Render for ConnectionBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let label_fg = p.foreground_secondary;
        let field = |label: &'static str, child: Entity<NeoSelect>| {
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(6.0))
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_size(px(12.0))
                        .text_color(label_fg)
                        .child(label),
                )
                .child(child)
        };
        div()
            .id("serial-connection-bar")
            .flex()
            .flex_row()
            .items_end()
            .justify_between()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(p.border)
            .bg(p.background_elevated)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .min_w_0()
                    .mr(px(24.0))
                    .gap(px(12.0))
                    .child(field("端口号", self.port_select.clone()))
                    .child(field("波特率", self.baud_select.clone()))
                    .child(field("数据位", self.data_bits_select.clone()))
                    .child(field("校验位", self.parity_select.clone()))
                    .child(field("停止位", self.stop_bits_select.clone()))
                    .child(field("流控制", self.flow_select.clone())),
            )
            .child(self.conn_button.clone())
    }
}
