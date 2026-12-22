//! 真实 GPUI 窗口、托盘与临时回环 MCP 服务。无需连接串口。
use super::*;
use crate::app_hub::AppHub;
use neoserial_core::{CorePolicy, StoragePaths};
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
#[ignore = "需要 Windows GPUI 桌面与托盘，单独运行"]
fn mcp_close_without_serial_connection() {
    run_close_prompt(false);
}

#[test]
#[ignore = "需要 Windows GPUI 桌面与托盘，单独运行"]
fn mcp_close_keeps_service_after_last_window() {
    run_close_prompt(true);
}

fn run_close_prompt(keep_running: bool) {
    let dir = std::env::temp_dir().join(format!(
        "neo-close-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let paths = StoragePaths::isolated(dir.clone());
    let mut settings = Settings::default_settings();
    settings.command_index.auto_refresh = false;
    settings.updater.auto_check = false;
    settings.ui.tray_hint_shown = true;
    settings.save_to(&paths.settings_file()).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let passed = done.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hub = AppHub::bootstrap(
                paths,
                CorePolicy {
                    mcp_enabled: true,
                    ..CorePolicy::dev_isolated()
                },
                cx,
            )
            .unwrap();
            hub.update(cx, |h, cx| {
                h.attach_windows_host("mcp-close-test".into(), None, None, true, false, None, cx)
            });
            let core = hub.read(cx).core.clone();
            assert!(neoserial_core::get_mcp_status(&core).unwrap().running);
            assert!(!core.background_mode());
            assert!(core.connections.lock().unwrap().is_empty());
            let open = |cx: &mut App| {
                open_window(
                    WindowOptions {
                        show: false,
                        focus: false,
                        ..Default::default()
                    },
                    cx,
                    move |w, cx| cx.new(|cx| SerialWindow::new("main".into(), None, w, cx)),
                )
            };
            let first = open(cx);
            cx.spawn(async move |cx| {
                let (w, a) = first.await.unwrap();
                w.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        assert!(
                            !s.request_close(false, w, cx),
                            "MCP 运行时首次关闭末窗应询问"
                        );
                        assert!(s.exit_prompt.is_some());
                        s.exit_prompt = None;
                        assert!(!s.request_close(false, w, cx), "取消后不应记为已选择");
                    });
                    w.draw(cx).clear(cx);
                    if keep_running {
                        a.update(cx, |s, cx| s.keep_running_and_close(w, cx));
                    } else {
                        assert!(a.update(cx, |s, cx| s.request_close(true, w, cx)));
                        w.remove_window();
                    }
                })
                .unwrap();
                let saved = Settings::load_from(&core.paths.settings_file());
                assert!(saved.mcp.background_prompt_answered);
                assert_eq!(saved.ui.background_mode, keep_running);
                assert_eq!(core.background_mode(), keep_running);
                cx.update(|cx| {
                    assert!(cx.windows().is_empty());
                    assert_eq!(
                        hub.read(cx).should_keep_running_in_background(),
                        keep_running
                    );
                });
                if keep_running {
                    let app = core.clone();
                    let check = core
                        .runtime
                        .spawn(async move {
                            neoserial_core::mcp::diagnostics::check_mcp_connection(&app).await
                        })
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(check.tool_count, 21);
                    assert_eq!(
                        Some(check.port),
                        neoserial_core::get_mcp_status(&core).unwrap().port
                    );
                }
                let (w, b) = cx.update(open).await.unwrap();
                w.update(cx, |_, w, cx| {
                    assert!(
                        b.update(cx, |s, cx| s.request_close(false, w, cx)),
                        "已明确退出后不应重复询问"
                    );
                    w.remove_window();
                })
                .unwrap();
                cx.update(|cx| {
                    hub.update(cx, |h, _| h.shutdown());
                    passed.store(true, Ordering::SeqCst);
                    cx.quit();
                });
            })
            .detach();
        });
    assert!(done.load(Ordering::SeqCst));
    std::fs::remove_dir_all(dir).unwrap();
}
