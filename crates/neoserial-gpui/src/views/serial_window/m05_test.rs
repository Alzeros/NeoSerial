//! 使用独立的 GPUI 应用事件循环，不在无桌面 CI 上自动运行。
use super::*;
use crate::app_hub::AppHub;
use gpui_kit::gpui::{EntityInputHandler, Keystroke};
use neoserial_core::{CorePolicy, StoragePaths};
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
#[ignore = "需要 Windows GPUI 图形设备；单独运行此测试"]
fn m05_native_windows() {
    let path = std::env::temp_dir().join(format!(
        "neo-gpui-m05-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    let paths = StoragePaths::isolated(path.clone());
    let mut settings = Settings::default_settings();
    settings.command_index.auto_refresh = false;
    settings.save_to(&paths.settings_file()).unwrap();
    let cache:neoserial_core::config::command_index::CommandIndexCache=serde_json::from_value(serde_json::json!({
        "documents":[{"id":1,"cmd_status":"done","title":"测试手册"}],
        "commands":[{"id":1,"document_id":1,"command":"at+csq ","name":"信号强度","example":"测试: AT+CSQ\nOK"}]
    })).unwrap();
    cache.save_to(&paths.command_index_file()).unwrap();
    fs::write(paths.send_history_file(), r#"["AT+READY","AT+TEST"]"#).unwrap();
    let legacy = path.join("legacy").join("sequence.json");
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    let pages =
        (0..8)
            .map(|i| {
                let rows = (0..26).map(|j| serde_json::json!({
            "command": format!("AT+LEGACY{i}_{j}"), "note": "旧指令", "delay_ms": 120
        })).collect::<Vec<_>>();
                serde_json::json!({"name":format!("Page{i}"), "commands":rows})
            })
            .collect::<Vec<_>>();
    fs::write(
        &legacy,
        serde_json::json!([
            {"type":"quick_commands","id":"quick_commands","pages":pages},
            {"type":"data_processing","id":"data_processing","tools":"不应覆盖原工具"}
        ])
        .to_string(),
    )
    .unwrap();
    let result = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let result_bg = result.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hub = AppHub::bootstrap(paths, CorePolicy::dev_isolated(), cx).unwrap();
            let open = |label: &'static str, cx: &mut App| {
                open_window(
                    WindowOptions {
                        show: false,
                        focus: false,
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| {
                        cx.new(|cx| SerialWindow::new(label.into(), None, window, cx))
                    },
                )
            };
            let a = open("main", cx);
            let b = open("win-1", cx);
            cx.spawn(async move |cx| {
                let (wa, a) = a.await.unwrap();
                let (wb, b) = b.await.unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                wa.update(cx, |_, _, cx| {
                    let quick = a.read(cx).quick.clone();
                    quick.update(cx, |panel, cx| panel.import(Some(legacy), cx));
                })
                .unwrap();
                for _ in 0..100 {
                    if wa
                        .update(cx, |_, _, cx| hub.read(cx).scripts.book.pages.len() == 8)
                        .unwrap()
                    {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(30))
                        .await;
                }
                for (handle, view) in [(&wa, &a), (&wb, &b)] {
                    handle
                        .update(cx, |_, _, cx| {
                            let quick = view.read(cx).quick.read(cx);
                            assert_eq!(quick.fields.len(), 26);
                            assert_eq!(
                                quick.fields[25].command.read(cx).value().as_ref(),
                                "AT+LEGACY0_25"
                            );
                            assert_eq!(hub.read(cx).scripts.book.pages.len(), 8);
                        })
                        .unwrap();
                }
                wa.update(cx, |_, window, cx| {
                    let quick = a.read(cx).quick.clone();
                    let input = quick.read(cx).fields[0].command.clone();
                    input.update(cx, |s, cx| s.replace_all("AT+SYNC", window, cx));
                })
                .unwrap();
                wb.update(cx, |_, _, cx| {
                    let quick = b.read(cx).quick.read(cx);
                    assert_eq!(quick.fields[0].command.read(cx).value().as_ref(), "AT+SYNC");
                })
                .unwrap();
                let bp = wa
                    .update(cx, |_, window, cx| {
                        let bp = a.read(cx).bottom_panel.clone();
                        bp.update(cx, |panel, cx| panel.fill_command("".into(), window, cx));
                        bp
                    })
                    .unwrap();
                let key = |name: &'static str, cx: &mut gpui_kit::gpui::AsyncApp| {
                    wa.update(cx, |_, w, cx| {
                        w.dispatch_keystroke(Keystroke::parse(name).unwrap(), cx);
                    })
                    .unwrap();
                };
                key("up", cx);
                wa.update(cx, |_, _, cx| {
                    let popup = &bp.read(cx).suggestions;
                    assert_eq!(popup.items.len(), 2);
                    assert_eq!(popup.selected, None);
                })
                .unwrap();
                key("up", cx);
                key("enter", cx);
                wa.update(cx, |_, w, cx| {
                    let input = bp.read(cx).input_state.clone();
                    assert_eq!(input.read(cx).value().as_ref(), "AT+READY");
                    assert!(bp.read(cx).suggestions.items.is_empty());
                    input.update(cx, |s, cx| s.replace_all("cs", w, cx));
                })
                .unwrap();
                key("tab", cx);
                wa.update(cx, |_, w, cx| {
                    let input = bp.read(cx).input_state.clone();
                    assert_eq!(input.read(cx).value().as_ref(), "AT+CSQ");
                    input.update(cx, |s, cx| {
                        s.replace_and_mark_text_in_range(None, "拼", None, w, cx)
                    });
                    assert!(input.read(cx).is_composing());
                })
                .unwrap();
                key("up", cx);
                wa.update(cx, |_, w, cx| {
                    assert!(bp.read(cx).suggestions.items.is_empty());
                    let input = bp.read(cx).input_state.clone();
                    input.update(cx, |s, cx| s.set_value("", w, cx));
                    a.update(cx, |s, cx| {
                        s.sidebar_tab = SidebarTab::Manual;
                        cx.notify();
                    });
                    let query = a.read(cx).manual.read(cx).query.clone();
                    query.update(cx, |s, cx| {
                        s.focus(w, cx);
                        s.replace_all("信号", w, cx);
                    });
                })
                .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                key("enter", cx);
                wa.update(cx, |_, _, cx| {
                    assert_eq!(bp.read(cx).input_state.read(cx).value().as_ref(), "AT+CSQ");
                    hub.update(cx, |h, _| h.shutdown());
                    result_bg.store(true, std::sync::atomic::Ordering::SeqCst);
                    cx.quit();
                })
                .unwrap();
            })
            .detach();
        });
    assert!(result.load(std::sync::atomic::Ordering::SeqCst));
    let saved = fs::read_to_string(path.join("sequence.json")).unwrap();
    assert!(saved.contains("AT+SYNC"));
    assert!(saved.contains("AT+LEGACY7_25"));
    fs::remove_dir_all(path).unwrap();
}
