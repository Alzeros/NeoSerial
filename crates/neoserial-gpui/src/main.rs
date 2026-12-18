//! NeoSerial GPUI Dev 最小宿主(P02)。
//!
//! 窗口包含:标题 NeoSerial GPUI Dev、可编辑输入框、点击计数按钮、
//! 可调整大小的日志占位区。原生标题栏,正常关闭退出。
//!
//! P02 约束:不迁移业务模块、不连真实串口、不起 MCP、不自动更新。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::ActiveTheme;
use gpui_kit::gpui::{
    div, px, size, Bounds, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, TaskExt as _, Window,
    WindowBounds, WindowOptions,
};
use gpui_kit::{init as kit_init, open_window, AppContext as _, Styled as _, TitlebarOptions};

use neoserial_gpui::dev_profile::DevProfile;

/// 主视图:输入框 + 计数按钮 + 日志占位区。
pub struct NeoSerialDev {
    click_count: u32,
    input_state: Entity<InputState>,
}

impl NeoSerialDev {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("输入测试(P02)"));
        Self {
            click_count: 0,
            input_state,
        }
    }
}

impl Render for NeoSerialDev {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let focus_handle = self
            .input_state
            .read(cx)
            .presentation()
            .focus_handle()
            .clone();
        div()
            .id("root")
            .track_focus(&focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            // 顶部:标题与计数按钮
            .child(
                div()
                    .id("header")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(Label::new("NeoSerial GPUI Dev").text_size(px(16.)))
                    .child(
                        Button::new("count-btn")
                            .primary()
                            .label(format!("点击了 {} 次", self.click_count))
                            .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                                this.click_count += 1;
                                cx.notify();
                            })),
                    ),
            )
            // 中部:可编辑输入框
            .child(
                div()
                    .id("input-row")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .child(Label::new("输入:"))
                    .child(Input::new(&self.input_state).h(px(30.)).flex_1()),
            )
            // 底部:日志占位区(占满剩余高度,窗口缩放时随之伸缩)
            .child(
                div()
                    .id("log-placeholder")
                    .flex_1()
                    .m_2()
                    .p_2()
                    .overflow_scroll()
                    .border_1()
                    .border_color(theme.border)
                    .rounded_md()
                    .bg(theme.secondary)
                    .child(Label::new("日志占位区域(可调整窗口大小验证伸缩)")),
            )
    }
}

fn main() {
    // 开发环境隔离:开发配置(独立数据根、禁 MCP/更新/自动连接)。
    // assemble_from_env 是全进程唯一的环境读取点;
    // 构建失败立即报错退出,不回落正式位置。
    let dev = match DevProfile::assemble_from_env() {
        Ok(dev) => dev,
        Err(e) => {
            eprintln!("[neoserial-gpui-dev] 开发配置构建失败:{e}");
            std::process::exit(2);
        }
    };
    // 确保开发根可创建(P02 只创建目录,不写任何正式数据)
    if let Err(e) = std::fs::create_dir_all(&dev.data_dir) {
        eprintln!(
            "[neoserial-gpui-dev] 开发数据根创建失败({}):{e}",
            dev.data_dir.display()
        );
        std::process::exit(2);
    }
    println!(
        "[neoserial-gpui-dev] instance={} data_dir={}",
        dev.instance_id,
        dev.data_dir.display()
    );

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            // 使用任何 GPUI Component 前必须先 init
            kit_init(cx);
            open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(800.), px(600.)),
                        cx,
                    ))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("NeoSerial GPUI Dev".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| NeoSerialDev::new(window, cx)),
            )
            .detach_and_log_err(cx);
        });
}
