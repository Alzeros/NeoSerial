//! 三个串口窗口 + 设置窗口，全部使用独立临时数据根和虚拟端口。
use super::*;
use crate::views::SerialWindow;
use gpui_kit::gpui::{AsyncApp, Focusable as _, Keystroke};
use neoserial_core::{
    buffer::{
        log_line::{Dir, LogLine},
        rx_history::RxHistory,
    },
    config::settings::{FlowControl, Settings},
    connection::{detached_label, ConnectionHandle},
    services::{connection, logging},
    CorePolicy, StoragePaths, WindowEvent,
};
use std::{
    fs,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, RwLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn fake(port: &str) -> ConnectionHandle {
    let (write_tx, _) = crossbeam_channel::bounded(5);
    let history = Arc::new(RxHistory::with_conn_id(100, format!("{port}-instance")));
    history.push(
        Dir::Rx,
        LogLine::now(Dir::Rx, port.as_bytes().to_vec(), &[], 1),
    );
    ConnectionHandle {
        running: Arc::new(AtomicBool::new(true)),
        tx_bytes: Arc::new(AtomicU64::new(0)),
        rx_bytes: Arc::new(AtomicU64::new(5)),
        write_tx,
        exit: Arc::new((Mutex::new(true), Condvar::new())),
        port: port.into(),
        baud: 115200,
        rx_history: history,
        window_label: Arc::new(RwLock::new(detached_label(port))),
        line_index: Arc::new(AtomicU64::new(1)),
        mcp_origin: Arc::new(AtomicBool::new(true)),
        flow_control: FlowControl::None,
        status_port: None,
    }
}

async fn wait(cx: &mut AsyncApp, ready: impl Fn(&App) -> bool) {
    for _ in 0..200 {
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
        if cx.update(|cx| ready(cx)) {
            return;
        }
    }
    panic!("等待窗口状态超时");
}

#[test]
#[ignore = "需要 Windows GPUI 桌面，单独运行"]
fn m07_native_windows() {
    let root = std::env::temp_dir().join(format!(
        "neo-m07-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let paths = StoragePaths::isolated(root.clone());
    let mut initial = Settings::default_settings();
    initial.command_index.auto_refresh = false;
    initial.presets.theme = "custom".into();
    initial
        .presets
        .custom_theme
        .insert("primary".into(), "#416AC7".into());
    initial.save_to(&paths.settings_file()).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let finished = done.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hub = AppHub::bootstrap(paths, CorePolicy::dev_isolated(), cx).unwrap();
            cx.global_mut::<Panels>().hidden = true;
            let core = hub.read(cx).core.clone();
            for p in ["COM81", "COM82"] {
                core.connections.lock().unwrap().insert(p.into(), fake(p));
            }
            let targets = connection::get_mcp_only_connections(&core).unwrap();
            let create = |name: &'static str, target, cx: &mut App| {
                gpui_kit::open_window(
                    options("M07", 1240., 682., 760., 530., cx),
                    cx,
                    move |w, cx| cx.new(|cx| SerialWindow::new(name.into(), target, w, cx)),
                )
            };
            let a = create("main", Some(targets[0].clone()), cx);
            let b = create("win-1", Some(targets[1].clone()), cx);
            let c = create("win-2", None, cx);
            cx.spawn(async move |cx| {
                let (wa, a) = a.await.unwrap();
                let (wb, b) = b.await.unwrap();
                let (wc, c) = c.await.unwrap();
                wait(cx, |cx| {
                    a.read(cx).log_view.read(cx).line_count() == 1
                        && b.read(cx).log_view.read(cx).line_count() == 1
                })
                .await;
                assert!(connection::attach_mcp_connection(&core, "win-2", &targets[0]).is_err());

                // 实际窗口接收定向通知，独立停止、续写，关窗后随后台串口转移归属。
                let path_a = logging::start_for_window(&core, "main", "COM81", None).unwrap();
                wait(cx, |cx| {
                    a.read(cx).bottom_panel.read(cx).logging_status().active
                })
                .await;
                cx.update(|cx| {
                    assert!(b
                        .read(cx)
                        .bottom_panel
                        .read(cx)
                        .logging_status()
                        .path
                        .is_none());
                    assert!(c
                        .read(cx)
                        .bottom_panel
                        .read(cx)
                        .logging_status()
                        .path
                        .is_none());
                });
                let path_b = logging::start_for_window(&core, "win-1", "COM82", None).unwrap();
                assert_ne!(path_a, path_b);
                wait(cx, |cx| {
                    b.read(cx).bottom_panel.read(cx).logging_status().active
                })
                .await;
                let panel_b = cx.update(|cx| b.read(cx).bottom_panel.clone());
                cx.update(|cx| panel_b.update(cx, |bp, cx| bp.handle_toggle_logging(cx)));
                wait(cx, |cx| {
                    !panel_b.read(cx).logging_busy() && !panel_b.read(cx).logging_status().active
                })
                .await;
                cx.update(|cx| {
                    let status = a.read(cx).bottom_panel.read(cx).logging_status();
                    assert!(status.active);
                    assert_eq!(status.path.as_deref(), Some(path_a.as_str()));
                    assert_eq!(
                        panel_b.read(cx).logging_status().path.as_deref(),
                        Some(path_b.as_str())
                    );
                });
                cx.update(|cx| panel_b.update(cx, |bp, cx| bp.handle_toggle_logging(cx)));
                wait(cx, |cx| {
                    !panel_b.read(cx).logging_busy() && panel_b.read(cx).logging_status().active
                })
                .await;
                drop(panel_b);

                let extra = core.connections.lock().unwrap()["COM81"]
                    .rx_history
                    .push(Dir::Rx, LogLine::now(Dir::Rx, b"only-A".to_vec(), &[], 2));
                core.emit_to("main", WindowEvent::RxLines(vec![extra]));
                wait(cx, |cx| a.read(cx).log_view.read(cx).line_count() == 2).await;
                wa.update(cx, |_, w, cx| {
                    assert_eq!(b.read(cx).log_view.read(cx).line_count(), 1);
                    assert_eq!(c.read(cx).log_view.read(cx).line_count(), 0);
                    let input = a.read(cx).bottom_panel.read(cx).input_state.clone();
                    input.update(cx, |s, cx| {
                        s.set_value("AT+CSQ", w, cx);
                        s.focus(w, cx);
                    });
                    w.draw(cx).clear(cx);
                    w.dispatch_keystroke(Keystroke::parse("ctrl-a").unwrap(), cx);
                    assert_eq!(input.read(cx).selected_value().as_ref(), "AT+CSQ");
                    assert!(input.read(cx).context_menu_capabilities().is_copyable());
                    let log = a.read(cx).log_view.clone();
                    assert!(log.read(cx).selection.is_none());
                    log.read(cx).focus_handle(cx).focus(w, cx);
                    w.draw(cx).clear(cx);
                    w.dispatch_keystroke(Keystroke::parse("ctrl-a").unwrap(), cx);
                    assert!(log.read(cx).selection.is_some());
                    assert!(b.read(cx).log_view.read(cx).selection.is_none());
                    open(Target::About, cx);
                    open(Target::Baud, cx);
                })
                .unwrap();
                wait(cx, |cx| cx.global::<Panels>().settings.is_some()).await;
                let (ws, weak) = cx.update(|cx| cx.global::<Panels>().settings.clone().unwrap());
                let s = weak.upgrade().unwrap();
                assert_eq!(cx.update(|cx| s.read(cx).target), Target::Baud);
                for target in [
                    Target::About,
                    Target::General,
                    Target::Logs,
                    Target::Quick,
                    Target::Data,
                    Target::Manual,
                    Target::Mcp,
                    Target::Appearance,
                ] {
                    cx.update(|cx| open(target, cx));
                    ws.update(cx, |_, w, cx| {
                        assert_eq!(s.read(cx).target, target);
                        w.draw(cx).clear(cx);
                        assert_eq!(hub.read(cx).host.live_window_count(), 3);
                    })
                    .unwrap();
                }
                let update_source = "https://updates.example/neoserial/latest-gpui.json";
                cx.update(|cx| open(Target::About, cx));
                ws.update(cx, |_, w, cx| {
                    assert!(!s.read(cx).is_section_open("about-update-source"));
                    s.update(cx, |d, cx| d.toggle_section("about-update-source", cx));
                    let field = s.read(cx).fields["/updater/source_url"].clone();
                    field.update(cx, |input, cx| {
                        input.set_value(update_source, w, cx);
                        cx.emit(InputEvent::Change);
                    });
                })
                .unwrap();
                wait(cx, |cx| {
                    s.read(cx).draft.current["updater"]["source_url"] == update_source
                })
                .await;
                assert!(core.settings.lock().unwrap().updater.source_url.is_empty());
                // MCP 页与通用页共用一个草稿，切换页面和预览不能提前打开托盘。
                for (target, enabled) in [(Target::Mcp, true), (Target::General, false)] {
                    cx.update(|cx| open(target, cx));
                    ws.update(cx, |_, w, cx| {
                        s.update(cx, |d, cx| {
                            assert_eq!(d.draft.current["ui"]["background_mode"], !enabled);
                            d.set("/ui/background_mode", json!(enabled), cx);
                        });
                        w.draw(cx).clear(cx);
                        assert!(!core.background_mode());
                    })
                    .unwrap();
                }
                cx.update(|cx| open(Target::Appearance, cx));
                ws.update(cx, |_, _, cx| {
                    s.update(cx, |d, cx| {
                        assert_eq!(NeoThemeState::global(cx).active_key, "custom");
                        assert_eq!(NeoThemeState::global(cx).custom_vars["primary"], "#416AC7");
                        d.set("/ui/log_font_size", json!(18), cx);
                        d.set("/presets/theme", json!("preset-3"), cx);
                    })
                })
                .unwrap();
                ws.update(cx, |_, w, cx| {
                    assert_eq!(cx.windows().len(), 4);
                    for serial in [&a, &b, &c] {
                        assert_eq!(serial.read(cx).log_view.read(cx).options.font_size, 18.);
                    }
                    assert_eq!(NeoThemeState::global(cx).active_key, "preset-3");
                    assert_eq!(core.settings.lock().unwrap().ui.log_font_size, 14);
                    assert_eq!(core.settings.lock().unwrap().presets.theme, "custom");
                    w.draw(cx).clear(cx);
                })
                .unwrap();
                config::patch_settings_impl(
                    &core,
                    &json!({"last_port":"COM19","ui":{"log_send":false}}),
                )
                .unwrap();
                core.emit_global(GlobalEvent::SettingsChanged);
                wait(cx, |cx| hub.read(cx).settings.last_port == "COM19").await;
                ws.update(cx, |_, w, cx| {
                    s.update(cx, |d, cx| {
                        d.apply(false, w, cx);
                        d.set("/ui/log_font_size", json!(20), cx);
                    })
                })
                .unwrap();
                wait(cx, |cx| !s.read(cx).saving).await;
                ws.update(cx, |_, w, cx| {
                    assert!(s.read(cx).dirty());
                    assert_eq!(b.read(cx).log_view.read(cx).options.font_size, 20.);
                    let saved = core.settings.lock().unwrap();
                    assert_eq!(saved.ui.log_font_size, 18);
                    assert_eq!(saved.last_port, "COM19");
                    assert!(!saved.ui.log_send);
                    assert_eq!(saved.updater.source_url, update_source);
                    assert_eq!(saved.presets.theme, "preset-3");
                    assert_eq!(saved.presets.custom_theme["primary"], "#416AC7");
                    drop(saved);
                    s.update(cx, |d, cx| d.set("/presets/theme", json!("preset-2"), cx));
                    assert_eq!(NeoThemeState::global(cx).active_key, "preset-2");
                    w.remove_window();
                })
                .unwrap();
                wait(cx, |cx| cx.global::<Panels>().settings.is_none()).await;
                wb.update(cx, |_, w, cx| {
                    assert_eq!(NeoThemeState::global(cx).active_key, "preset-3");
                    assert_eq!(b.read(cx).log_view.read(cx).options.font_size, 18.);
                    assert!(b.update(cx, |view, cx| view.request_close(false, w, cx)));
                    w.remove_window();
                })
                .unwrap();
                assert_eq!(
                    connection::get_mcp_only_connections(&core).unwrap()[0].port,
                    "COM82"
                );
                assert!(connection::attach_mcp_connection(&core, "win-1", &targets[1]).is_err());
                connection::attach_mcp_connection(&core, "win-2", &targets[1]).unwrap();
                wait(cx, |cx| {
                    let status = c.read(cx).bottom_panel.read(cx).logging_status();
                    c.read(cx).log_view.read(cx).line_count() == 1
                        && status.active
                        && status.path.as_deref() == Some(path_b.as_str())
                })
                .await;
                wc.update(cx, |_, w, cx| {
                    assert_eq!(
                        c.read(cx).log_view.read(cx).backfill.buffer.lines()[0].ascii_text(),
                        "COM82"
                    );
                    assert!(c.update(cx, |view, cx| view.request_close(false, w, cx)));
                    w.remove_window();
                })
                .unwrap();
                wa.update(cx, |_, w, cx| {
                    assert!(!a.update(cx, |view, cx| view.request_close(false, w, cx)));
                    assert!(
                        connection::get_window_conn_state(&core, "main")
                            .unwrap()
                            .connected
                    );
                    w.draw(cx).clear(cx);
                    assert!(a.update(cx, |view, cx| view.request_close(true, w, cx)));
                    assert_eq!(hub.read(cx).host.live_window_count(), 0);
                    hub.update(cx, |h, _| h.shutdown());
                    finished.store(true, Ordering::SeqCst);
                    cx.quit();
                })
                .unwrap();
            })
            .detach();
        });
    assert!(done.load(Ordering::SeqCst));
    fs::remove_dir_all(root).unwrap();
}
