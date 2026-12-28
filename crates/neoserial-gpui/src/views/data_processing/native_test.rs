use super::*;
use crate::views::SerialWindow;
use gpui_kit::gpui::{
    point, size, AnyWindowHandle, AsyncApp, Bounds, InputEvent as _, ScrollDelta, ScrollEvent,
    WindowBounds, WindowOptions,
};
use neoserial_core::{
    config::settings::Settings, ui_logic::scripts::Page, CorePolicy, StoragePaths,
};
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
                        ..crate::components::NeoTitleBar::window_options()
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
                let (wa, serial_a) = first.await.unwrap();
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
                        // 紧凑 Hex 开关同步影响展示与复制、持久化到 ui.hex_compact，不改变填入发送框的原始 Hex 字节
                        s.set_hex_compact(true, w, cx);
                        assert_eq!(s.output.read(cx).value().as_ref(), "410042");
                        assert_eq!(s.copy_text(false, cx).as_deref(), Some("410042"));
                        s.fill(w, cx);
                        assert!(s.bottom.read(cx).hex_send);
                        assert_eq!(
                            s.bottom.read(cx).input_state.read(cx).value().as_ref(),
                            "41 00 42"
                        );
                        s.set_hex_compact(false, w, cx);
                        s.data_text = true;
                        s.update_preview(w, cx);
                        assert_eq!(s.output.read(cx).value().as_ref(), "A·B");
                        // 256 字节 Hex 展开预览必须自动多行换行，而不是挤成单行裁切
                        s.data_text = false;
                        s.set("/data/source", json!("random_bytes"), cx);
                        s.set("/data/length", json!(256), cx);
                        s.run(w, cx);
                    })
                })
                .unwrap();
                wait_result(wa, &a, cx).await;
                wa.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        s.expanded = true;
                        cx.notify();
                    });
                    w.draw(cx).clear(cx);
                    let preview_bounds = a
                        .read(cx)
                        .frame_preview_scroll
                        .bounds_for_item(0)
                        .expect("展开后的预览正文应存在布局边界");
                    assert!(
                        preview_bounds.size.height > px(120.),
                        "256 字节 Hex 预览应多行折行，实际高度 {:?}",
                        preview_bounds.size.height
                    );
                    // 256 字节无空格随机文本也必须按容器宽度折行
                    a.update(cx, |s, cx| {
                        s.set("/data/source", json!("random_text"), cx);
                        s.set("/data/length", json!(256), cx);
                        s.data_text = true;
                        s.run(w, cx);
                    });
                })
                .unwrap();
                wait_result(wa, &a, cx).await;
                wa.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        s.expanded = true;
                        cx.notify();
                    });
                    w.draw(cx).clear(cx);
                    let text_bounds = a
                        .read(cx)
                        .frame_preview_scroll
                        .bounds_for_item(0)
                        .expect("展开后的文本预览应存在布局边界");
                    assert!(
                        text_bounds.size.height > px(60.),
                        "256 字节文本预览应多行折行，实际高度 {:?}",
                        text_bounds.size.height
                    );
                    // 恢复默认测试状态继续验证模板与后续工具
                    a.update(cx, |s, cx| {
                        s.expanded = false;
                        s.data_text = false;
                        s.set("/data/source", json!("manual"), cx);
                    });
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
                        // 编解码输出为 Hex 时支持即时切换无空格展示与复制
                        s.set("/operation", json!("text_to_hex"), cx);
                        s.set("/input", json!("AT"), cx);
                        s.run(w, cx);
                    })
                })
                .unwrap();
                wait_result(wa, &a, cx).await;
                wa.update(cx, |_, w, cx| {
                    a.update(cx, |s, cx| {
                        assert_eq!(s.output.read(cx).value().as_ref(), "41 54");
                        s.set_hex_compact(true, w, cx);
                        assert_eq!(s.output.read(cx).value().as_ref(), "4154");
                        assert_eq!(s.copy_text(false, cx).as_deref(), Some("4154"));
                        s.fill(w, cx);
                        assert!(s.bottom.read(cx).hex_send);
                        assert_eq!(
                            s.bottom.read(cx).input_state.read(cx).value().as_ref(),
                            "41 54"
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
                // 等待异步 hex_compact 设置落盘后再退出窗口，确保断言不与写入竞态
                for _ in 0..100 {
                    let saving = wa
                        .update(cx, |_, _, cx| a.read(cx).hex_compact_saving)
                        .unwrap();
                    if !saving {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                }
                wa.update(cx, |_, w, cx| {
                    let Some(ResultData::Parsed(batch)) = a.read(cx).current_result(cx) else {
                        panic!("未解析短信")
                    };
                    assert_eq!(batch.groups[0].text, Some("中".repeat(71)));
                    // 切回快捷指令并追加足够多页签，验证鼠标纵向滚轮能横向滑动页签栏
                    hub.update(cx, |h, cx| {
                        h.change_scripts(
                            "test",
                            true,
                            |b| {
                                while b.pages.len() < 12 {
                                    let idx = b.pages.len();
                                    b.pages.push(Page::new(idx));
                                }
                            },
                            cx,
                        );
                    });
                    serial_a.update(cx, |s, cx| s.show_quick_for_test(cx));
                    w.draw(cx).clear(cx);
                    let quick = serial_a.read(cx).quick.clone();
                    let tabs = quick.read(cx).tabs.clone();
                    assert!(
                        tabs.max_offset().x > px(0.),
                        "12 个快捷指令页签应产生横向可滚动范围，实际 max_offset={:?}",
                        tabs.max_offset()
                    );
                    let tab_center = tabs.bounds().center();
                    w.dispatch_event(
                        ScrollEvent {
                            position: tab_center,
                            delta: ScrollDelta::Lines(point(0., -3.)),
                            ..Default::default()
                        }
                        .to_platform_input(),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                    assert!(
                        tabs.offset().x < px(0.),
                        "快捷指令页签栏应响应鼠标纵向滚轮横向滑动，实际 offset={:?}",
                        tabs.offset()
                    );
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
    let saved_settings: Value =
        serde_json::from_slice(&fs::read(root.join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved_settings["ui"]["hex_compact"], true);
    fs::remove_dir_all(root).unwrap();
}
