//! NeoSerial GPUI Dev 宿主入口（默认启动串口主窗口；传入 `--spike` 启动 P03 压测工作台）。
//!
//! 隔离与原生宿主约束（P02 + R01）：
//! - 严格先执行 `DevProfile::assemble_from_env()`，拒绝任何与正式版数据目录重叠/嵌套的配置并退出码 2（绝不先建目录或抢占互斥量）。
//! - 独立单实例互斥量与命名管道（`neoserial-gpui-dev`），绝不与正式版 Tauri（`com.neoserial.app`）冲突；
//!   同一开发数据目录二次启动时唤醒已有主实例并立即正常退出（exit 0）。
//! - 默认关闭 MCP、自动更新与自动连接；支持后台常驻系统托盘、Windows 原生通知、
//!   Vista+ 原生文件对话框与脱敏崩溃/诊断导出。

use std::sync::{Arc, Mutex};

use gpui_kit::component::TitleBar;
use gpui_kit::gpui::{px, size, Bounds, QuitMode, TaskExt as _, WindowBounds, WindowOptions};
use gpui_kit::{init as kit_init, open_window, AppContext as _};
use neoserial_core::ui_logic::updater::{cleanup_stale_update_backup, UpdateChannelConfig};

use neoserial_gpui::app_hub::AppHub;
use neoserial_gpui::dev_profile::{DevProfile, DEV_APP_USER_MODEL_ID};
use neoserial_gpui::host::single_instance::{self, AcquireOutcome};
use neoserial_gpui::spike::bridge::TokioBridge;
use neoserial_gpui::spike::workbench::SpikeWorkbench;
use neoserial_gpui::views::serial_window::open_serial_window;

fn main() {
    let mut dev = match DevProfile::assemble_from_env() {
        Ok(dev) => dev,
        Err(e) => {
            eprintln!("[neoserial-gpui-dev] 开发配置构建失败:{e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = std::fs::create_dir_all(&dev.data_dir) {
        eprintln!(
            "[neoserial-gpui-dev] 开发数据根创建失败({}):{e}",
            dev.data_dir.display()
        );
        std::process::exit(2);
    }
    match std::env::var("NEOSERIAL_GPUI_DEV_MCP").as_deref() {
        Ok("0") => {}
        Ok("1") => {
            dev = dev.with_isolated_mcp_test();
        }
        _ => {
            dev = dev.with_dev_mcp();
        }
    }

    let updater_override = match (
        std::env::var("NEOSERIAL_GPUI_DEV_UPDATE_URL").ok(),
        std::env::var("NEOSERIAL_GPUI_DEV_UPDATE_PUBKEY").ok(),
    ) {
        (Some(url), Some(pubkey)) if !url.trim().is_empty() && !pubkey.trim().is_empty() => {
            dev = dev.with_isolated_updater_test();
            Some(UpdateChannelConfig::for_local_test(url, pubkey))
        }
        _ => None,
    };

    if let Ok(exe) = std::env::current_exe() {
        cleanup_stale_update_backup(&exe);
    }

    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let spike_mode = raw_args.iter().any(|a| a == "--spike");
    let instance_scope = if spike_mode {
        "neoserial-gpui-spike"
    } else {
        dev.instance_id
    };

    let (single_guard, wake_rx) =
        match single_instance::acquire(instance_scope, &dev.data_dir, raw_args) {
            Ok(AcquireOutcome::Primary { guard, rx }) => (Some(guard), Some(rx)),
            Ok(AcquireOutcome::SecondaryNotified { woken }) => {
                println!(
                    "[neoserial-gpui-dev] secondary instance notified primary (woken={woken})"
                );
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("[neoserial-gpui-dev] 单实例初始化失败，降级继续运行: {e}");
                (None, None)
            }
        };

    println!(
        "[neoserial-gpui-dev] instance={} data_dir={}",
        instance_scope,
        dev.data_dir.display()
    );

    let storage_paths = dev.storage_paths();
    let core_policy = dev.core_policy();

    let spike_bridge = if spike_mode {
        match TokioBridge::start() {
            Ok(b) => Some(Arc::new(Mutex::new(b))),
            Err(e) => {
                eprintln!("[neoserial-gpui-dev] {e}");
                std::process::exit(2);
            }
        }
    } else {
        None
    };
    let spike_bridge_for_ui = spike_bridge.clone();
    let mcp_reg_display = dev.data_dir.join("mcp-registry.dev.json");

    gpui_kit::application()
        .with_assets(neoserial_gpui::components::neo_ui::NeoAppAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            kit_init(cx);
            gpui_kit::component::set_locale("zh-CN");
            cx.set_app_identity(DEV_APP_USER_MODEL_ID, "NeoSerial GPUI Dev");

            let hub = match AppHub::bootstrap(storage_paths, core_policy, cx) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("[neoserial-gpui-dev] AppHub 初始化失败: {e}");
                    std::process::exit(2);
                }
            };

            // 安装进程级链式 panic hook 与 Windows 未处理异常兜底捕获。
            {
                let diag = Arc::clone(&hub.read(cx).diagnostics);
                let panics_dir = diag.panics_dir().to_path_buf();
                neoserial_core::diagnostics::install_panic_hook(diag);
                neoserial_gpui::host::sysinfo::install_unhandled_exception_filter(panics_dir);
            }

            // 挂接单实例唤醒管道、Windows 系统托盘、系统通知响应与自动更新调度。
            hub.update(cx, |h, cx| {
                h.attach_windows_host(
                    instance_scope.to_string(),
                    single_guard,
                    wake_rx,
                    !spike_mode,
                    true,
                    updater_override,
                    cx,
                );
            });

            if core_policy.mcp_enabled {
                let core = &hub.read(cx).core;
                match neoserial_core::get_mcp_status(core)
                    .ok()
                    .and_then(|s| s.port)
                {
                    Some(port) => println!(
                        "[neoserial-gpui-dev] MCP http://127.0.0.1:{port}/mcp (registry={})",
                        mcp_reg_display.display()
                    ),
                    None => {
                        eprintln!("[neoserial-gpui-dev] MCP 未启动，请检查自动启动设置与端口绑定")
                    }
                }
            }

            // 系统注销/关机（WM_ENDSESSION）或 cx.quit() 时兜底释放托盘、单实例、串口、日志与 MCP。
            let hub_for_quit = hub.clone();
            cx.on_app_quit(move |cx| {
                hub_for_quit.update(cx, |h, _| h.shutdown());
                async {}
            })
            .detach();

            // 全部窗口关闭时：仅当未启用托盘后台常驻（或用户主动退出）才真正退出事件循环。
            let hub_for_close = hub.clone();
            cx.on_window_closed(move |cx, _window_id| {
                if cx.windows().is_empty()
                    && !hub_for_close.read(cx).should_keep_running_in_background()
                {
                    hub_for_close.update(cx, |h, _| h.shutdown());
                    cx.quit();
                }
            })
            .detach();

            if let Some(bridge) = spike_bridge_for_ui {
                hub.read(cx).register_window("spike");
                let mut titlebar = TitleBar::title_bar_options();
                titlebar.title = Some("NeoSerial GPUI Dev (P03 Spike)".into());
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(1280.0), px(760.0)),
                        cx,
                    ))),
                    window_min_size: Some(size(px(1216.0), px(600.0))),
                    titlebar: Some(titlebar),
                    ..TitleBar::window_options()
                };
                open_window(options, cx, move |window, cx| {
                    cx.new(|cx| SpikeWorkbench::new(Arc::clone(&bridge), window, cx))
                })
                .detach_and_log_err(cx);
            } else {
                open_serial_window("main".to_string(), cx);
            }
        });

    if let Some(bridge) = spike_bridge {
        if let Ok(mut guard) = bridge.lock() {
            guard.shutdown();
        };
    }
}
