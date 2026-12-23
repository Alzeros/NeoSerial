//! GPUI 宿主。正式版使用内置更新公钥，开发联调的环境变量覆盖项仅在开发版编译。
#![cfg_attr(
    all(windows, any(feature = "gpui-release", not(debug_assertions))),
    windows_subsystem = "windows"
)]

use std::sync::{Arc, Mutex};

use gpui_kit::component::TitleBar;
use gpui_kit::gpui::{px, size, Bounds, QuitMode, TaskExt as _, WindowBounds, WindowOptions};
use gpui_kit::{init as kit_init, open_window, AppContext as _};
use neoserial_core::ui_logic::updater::{
    cleanup_stale_update_backup, UpdateAssetKind, UpdateChannelConfig,
};

use neoserial_gpui::app_hub::AppHub;
use neoserial_gpui::dev_profile::{DevProfile, BUILD_INSTANCE_ID as PROFILE_LOG_LABEL};
use neoserial_gpui::host::single_instance::{self, AcquireOutcome};
use neoserial_gpui::spike::bridge::TokioBridge;
use neoserial_gpui::spike::workbench::SpikeWorkbench;
use neoserial_gpui::views::serial_window::open_serial_window;

fn main() {
    let mut profile = match profile_from_environment() {
        Ok(profile) => profile,
        Err(e) => {
            eprintln!("[{PROFILE_LOG_LABEL}] 配置构建失败:{e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = std::fs::create_dir_all(&profile.data_dir) {
        eprintln!(
            "[{PROFILE_LOG_LABEL}] 数据根创建失败({}):{e}",
            profile.data_dir.display()
        );
        std::process::exit(2);
    }
    #[cfg(not(feature = "gpui-release"))]
    match std::env::var("NEOSERIAL_GPUI_DEV_MCP").as_deref() {
        Ok("0") => {}
        Ok("1") => profile = profile.with_isolated_mcp_test(),
        _ => profile = profile.with_dev_mcp(),
    }
    #[cfg(feature = "gpui-release")]
    if matches!(std::env::var("NEOSERIAL_GPUI_MCP").as_deref(), Ok("0")) {
        profile.mcp_enabled = false;
        profile.registry_custom_path = false;
    }

    let distribution = std::env::current_exe().and_then(|exe| {
        let kind = neoserial_gpui::host::distribution(&exe)?;
        if kind == UpdateAssetKind::PortableExe {
            cleanup_stale_update_backup(&exe);
        }
        Ok(kind)
    });
    if let Err(e) = &distribution {
        eprintln!("[{PROFILE_LOG_LABEL}] 无法判断安装方式，已停用更新: {e}");
    }
    #[cfg(feature = "gpui-release")]
    let updater_override = {
        let mut cfg = UpdateChannelConfig::default_gpui();
        if let Ok(kind) = &distribution {
            cfg.target_key = kind.target_key();
        }
        profile.updates_enabled = distribution.is_ok()
            && neoserial_core::ui_logic::updater::MinisignPublicKey::parse(&cfg.pubkey).is_ok();
        Some(cfg)
    };
    #[cfg(not(feature = "gpui-release"))]
    let updater_override = match (
        std::env::var("NEOSERIAL_GPUI_DEV_UPDATE_URL").ok(),
        std::env::var("NEOSERIAL_GPUI_DEV_UPDATE_PUBKEY").ok(),
    ) {
        (Some(url), Some(pubkey)) if !url.trim().is_empty() && !pubkey.trim().is_empty() => {
            profile = profile.with_isolated_updater_test();
            Some(UpdateChannelConfig::for_local_test(url, pubkey))
        }
        _ => None,
    };

    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let spike_mode = !profile.is_release && raw_args.iter().any(|a| a == "--spike");
    let instance_scope = if spike_mode {
        "neoserial-gpui-spike"
    } else {
        profile.instance_id
    };

    let (single_guard, wake_rx) =
        match single_instance::acquire(instance_scope, &profile.data_dir, raw_args) {
            Ok(AcquireOutcome::Primary { guard, rx }) => (Some(guard), Some(rx)),
            Ok(AcquireOutcome::SecondaryNotified { woken }) => {
                println!(
                    "[{PROFILE_LOG_LABEL}] secondary instance notified primary (woken={woken})"
                );
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("[{PROFILE_LOG_LABEL}] 单实例初始化失败，降级继续运行: {e}");
                (None, None)
            }
        };

    println!(
        "[{PROFILE_LOG_LABEL}] instance={} data_dir={}",
        instance_scope,
        profile.data_dir.display()
    );

    let storage_paths = profile.storage_paths();
    let core_policy = profile.core_policy();

    let spike_bridge = if spike_mode {
        match TokioBridge::start() {
            Ok(b) => Some(Arc::new(Mutex::new(b))),
            Err(e) => {
                eprintln!("[{PROFILE_LOG_LABEL}] {e}");
                std::process::exit(2);
            }
        }
    } else {
        None
    };
    let spike_bridge_for_ui = spike_bridge.clone();
    let mcp_reg_display = storage_paths.mcp_registry.clone().unwrap_or_default();

    gpui_kit::application()
        .with_assets(neoserial_gpui::components::neo_ui::NeoAppAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            kit_init(cx);
            gpui_kit::component::set_locale("zh-CN");
            cx.set_app_identity(profile.app_user_model_id, profile.product_name);

            let hub = match AppHub::bootstrap(storage_paths, core_policy, cx) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("[{PROFILE_LOG_LABEL}] AppHub 初始化失败: {e}");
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
                        "[{PROFILE_LOG_LABEL}] MCP http://127.0.0.1:{port}/mcp (registry={})",
                        mcp_reg_display.display()
                    ),
                    None => {
                        eprintln!("[{PROFILE_LOG_LABEL}] MCP 未启动，请检查自动启动设置与端口绑定")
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
                titlebar.title = Some(format!("{} (P03 Spike)", profile.product_name).into());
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

#[cfg(feature = "gpui-release")]
fn profile_from_environment() -> Result<DevProfile, String> {
    DevProfile::assemble_release_from_env()
}

#[cfg(not(feature = "gpui-release"))]
fn profile_from_environment() -> Result<DevProfile, String> {
    DevProfile::assemble_from_env()
}
