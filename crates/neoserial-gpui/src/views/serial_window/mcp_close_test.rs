//! 真实 GPUI 窗口、托盘与临时回环 MCP 服务。无需连接串口。
use super::*;
use crate::app_hub::AppHub;
use gpui_kit::gpui::{point, MouseDownEvent, PlatformInput};
use neoserial_core::buffer::rx_history::RxHistory;
use neoserial_core::config::settings::FlowControl;
use neoserial_core::connection::{detached_label, ConnectionHandle};
use neoserial_core::{CorePolicy, StoragePaths};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, RwLock};

#[test]
#[ignore = "需要 Windows GPUI 桌面，单独运行"]
fn mcp_takeover_menu_survives_leaving_the_plus() {
    let dir = std::env::temp_dir().join(format!("neo-takeover-menu-{}", std::process::id()));
    let paths = StoragePaths::isolated(dir.clone());
    let mut settings = Settings::default_settings();
    settings.command_index.auto_refresh = false;
    settings.updater.auto_check = false;
    settings.save_to(&paths.settings_file()).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let passed = done.clone();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hub = AppHub::bootstrap(paths, CorePolicy::dev_isolated(), cx).unwrap();
            let core = hub.read(cx).core.clone();
            let (write_tx, _write_rx) = crossbeam_channel::bounded(1);
            core.connections.lock().unwrap().insert(
                "COM98".into(),
                ConnectionHandle {
                    running: Arc::new(AtomicBool::new(true)),
                    tx_bytes: Default::default(),
                    rx_bytes: Default::default(),
                    write_tx,
                    exit: Arc::new((Mutex::new(true), Condvar::new())),
                    port: "COM98".into(),
                    baud: 115200,
                    rx_history: Arc::new(RxHistory::with_conn_id(100, "menu-test-98".into())),
                    window_label: Arc::new(RwLock::new(detached_label("COM98"))),
                    line_index: Default::default(),
                    flow_control: FlowControl::None,
                    mcp_origin: Arc::new(AtomicBool::new(true)),
                    status_port: None,
                },
            );
            hub.update(cx, |hub, _| {
                hub.mcp_only_connections =
                    neoserial_core::services::connection::get_mcp_only_connections(&core).unwrap();
            });
            let window = open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..NeoTitleBar::window_options()
                },
                cx,
                |w, cx| cx.new(|cx| SerialWindow::new("main".into(), None, w, cx)),
            );
            cx.spawn(async move |cx| {
                let (handle, view) = window.await.unwrap();
                let (plus, item) = handle
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        let width = w.viewport_size().width;
                        let edge = (1..=70)
                            .map(|step| point(width - px(step as f32 * 6.), px(15.)))
                            .find(|position| {
                                w.dispatch_event(
                                    PlatformInput::MouseMove(MouseMoveEvent {
                                        position: *position,
                                        ..Default::default()
                                    }),
                                    cx,
                                );
                                view.read(cx).takeover_menu_open
                            })
                            .expect("hovering the title-bar + must open the takeover menu");
                        w.draw(cx).clear(cx);
                        let item = point(edge.x - px(60.), px(48.));
                        for position in [point(item.x, px(29.)), item] {
                            w.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position,
                                    ..Default::default()
                                }),
                                cx,
                            );
                            w.draw(cx).clear(cx);
                        }
                        assert!(
                            view.read(cx).takeover_menu_open,
                            "moving from + to a port must keep the menu open"
                        );
                        (edge, item)
                    })
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                handle
                    .update(cx, |_, w, cx| {
                        assert!(
                            view.read(cx).takeover_menu_open,
                            "hovering a menu row must keep it open"
                        );
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: point(px(10.), px(100.)),
                                ..Default::default()
                            }),
                            cx,
                        );
                    })
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                handle
                    .update(cx, |_, w, cx| {
                        assert!(
                            !view.read(cx).takeover_menu_open,
                            "leaving both regions should close the menu"
                        );
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: plus,
                                ..Default::default()
                            }),
                            cx,
                        );
                        w.draw(cx).clear(cx);
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: item,
                                ..Default::default()
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: item,
                                modifiers: Default::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        assert!(!view.read(cx).takeover_menu_open);
                    })
                    .unwrap();
                for _ in 0..100 {
                    if neoserial_core::services::connection::get_mcp_only_connections(&core)
                        .unwrap()
                        .is_empty()
                    {
                        passed.store(true, Ordering::SeqCst);
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    assert!(
        done.load(Ordering::SeqCst),
        "clicking the port must attach the background connection to the new window"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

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
