use super::*;
use crate::views::SerialWindow;
use gpui_kit::gpui::{size, AnyWindowHandle, AsyncApp, Bounds, WindowBounds, WindowOptions};
use neoserial_core::{config::settings::Settings, CorePolicy, StoragePaths};
use std::{
    cell::RefCell,
    fs,
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

async fn wait_result(win: AnyWindowHandle, panel: &Entity<DataPanel>, cx: &mut AsyncApp) {
    for _ in 0..150 {
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
        if win
            .update(cx, |_, w, cx| {
                let ready = panel.read(cx).work.is_none();
                if ready {
                    w.draw(cx).clear(cx);
                }
                ready
            })
            .unwrap()
        {
            return;
        }
    }
    panic!("数据工具任务未完成");
}

#[test]
#[ignore = "需要 Windows GPUI 图形设备，单独运行"]
fn m06_native_windows() {
    let root = std::env::temp_dir().join(format!(
        "neo-gpui-m06-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let paths = StoragePaths::isolated(root.clone());
    let mut settings = Settings::default_settings();
    settings.command_index.auto_refresh = false;
    settings.ui.sms_default_smsc = "+1234".into();
    settings.save_to(&paths.settings_file()).unwrap();
    let done = Rc::new(RefCell::new(false));
    let completed = done.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hub = AppHub::bootstrap(paths, CorePolicy::dev_isolated(), cx).unwrap();
            let open = |name: &'static str, cx: &mut App| {
                let panel = Rc::new(RefCell::new(None));
                let out = panel.clone();
                let task = gpui_kit::open_window(
                    WindowOptions {
                        show: false,
                        focus: false,
                        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                            None,
                            size(px(1240.), px(780.)),
                            cx,
                        ))),
                        ..Default::default()
                    },
                    cx,
                    move |w, cx| {
                        let (serial, data) = SerialWindow::test_data_window(name, w, cx);
                        *out.borrow_mut() = Some(data);
                        serial
                    },
                );
                (task, panel)
            };
            let (first, a) = open("main", cx);
            let (second, b) = open("win-1", cx);
            cx.spawn(async move |cx| {
                let (wa, _a) = first.await.unwrap();
                let (wb, _b) = second.await.unwrap();
                let a = a.take().unwrap();
                let b = b.take().unwrap();
                wa.update(cx, |_, w, cx| {
                    w.draw(cx).clear(cx);
                    let field = a.read(cx).areas["/data/value"].clone();
                    field.update(cx, |s, cx| s.replace_all("41 00 42", w, cx));
                })
                .unwrap();
                wb.update(cx, |_, _, cx| {
                    assert_eq!(
                        b.read(cx).areas["/data/value"].read(cx).value().as_ref(),
                        "41 00 42"
                    );
                })
                .unwrap();
                wa.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        s.template_name
                            .update(cx, |name, cx| name.set_value("测试模板", w, cx));
                        s.save_template(cx);
                        s.run(w, cx);
                    })
                })
                .unwrap();
                wait_result(wa, &a, cx).await;
                wa.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        assert_eq!(s.output.read(cx).value().as_ref(), "41 00 42");
                        s.fill(w, cx);
                        assert!(s.bottom.read(cx).hex_send);
                        assert_eq!(
                            s.bottom.read(cx).input_state.read(cx).value().as_ref(),
                            "41 00 42"
                        );
                        s.data_text = true;
                        s.update_preview(w, cx);
                        assert_eq!(s.output.read(cx).value().as_ref(), "A·B");
                    })
                })
                .unwrap();
                wb.update(cx, |_, _, cx| {
                    b.update(cx, |s, cx| s.set("/data/value", json!("41 54"), cx))
                })
                .unwrap();
                wa.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        assert!(s.current_result(cx).is_none());
                        s.fill(w, cx);
                        assert_eq!(
                            s.bottom.read(cx).input_state.read(cx).value().as_ref(),
                            "41 00 42"
                        );
                        s.load_template(1, w, cx);
                        assert_eq!(s.cfg(cx)["data"]["value"], "41 00 42");
                        s.activate(Tool::Codec, w, cx);
                        s.set("/operation", json!("hex_to_text"), cx);
                        s.set("/input", json!("41 54"), cx);
                        s.run(w, cx);
                    })
                })
                .unwrap();
                wait_result(wa, &a, cx).await;
                wa.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        s.fill(w, cx);
                        assert!(!s.bottom.read(cx).hex_send);
                        assert_eq!(
                            s.bottom.read(cx).input_state.read(cx).value().as_ref(),
                            "AT"
                        );
                        s.activate(Tool::Sms, w, cx);
                        assert_eq!(s.cfg(cx)["smsc"], "+1234");
                        s.set("/mode", json!("generate"), cx);
                        s.set("/recipient", json!("12345"), cx);
                        s.set("/text", json!("中".repeat(71)), cx);
                        s.run(w, cx);
                    })
                })
                .unwrap();
                wait_result(wa, &a, cx).await;
                wa.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        let Some(ResultData::Generated(parts)) = s.current_result(cx) else {
                            panic!("未生成短信")
                        };
                        assert_eq!(parts.parts.len(), 2);
                        let text = parts
                            .parts
                            .iter()
                            .rev()
                            .map(|p| p.pdu.as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        s.set("/mode", json!("parse"), cx);
                        s.set("/pdu_input", json!(text), cx);
                        s.run(w, cx);
                    })
                })
                .unwrap();
                wait_result(wa, &a, cx).await;
                wa.update(cx, |_, w, cx| {
                    let Some(ResultData::Parsed(batch)) = a.read(cx).current_result(cx) else {
                        panic!("未解析短信")
                    };
                    assert_eq!(batch.groups[0].text, Some("中".repeat(71)));
                    a.update(cx, |s, cx| {
                        s.manage = true;
                        cx.notify();
                    });
                    w.draw(cx).clear(cx);
                    hub.update(cx, |h, _| h.shutdown());
                    *completed.borrow_mut() = true;
                    cx.quit();
                })
                .unwrap();
            })
            .detach();
        });
    assert!(*done.borrow());
    let modules: Value =
        serde_json::from_slice(&fs::read(root.join("sequence.json")).unwrap()).unwrap();
    assert_eq!(modules[1]["tools"][0]["templates"][1]["name"], "测试模板");
    assert_eq!(modules[1]["tools"][2]["config"]["text"], "中".repeat(71));
    fs::remove_dir_all(root).unwrap();
}
