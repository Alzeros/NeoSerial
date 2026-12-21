//! Real Windows `WM_NCHITTEST` + `WM_LBUTTONDOWN`/`WM_LBUTTONUP` clickability verification.
//!
//! 专门针对 Windows 无边框标题栏按钮（原 `gpui_component::TitleBar` 全宽 `WindowControlArea::Drag`
//! 导致 `WM_NCHITTEST` 返回 `HTCAPTION`、按钮完全无法点击）、弹出层二次点击关闭、
//! `Input::suffix` 芯片按钮与侧栏按钮的真实 Win32 回归测试。
//!
//! 运行命令（桌面会话）：
//! ```powershell
//! cargo test -p neoserial-gpui --test ui_clickability -- --ignored --nocapture
//! ```
#![cfg(windows)]

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::gpui::{
    px, size, AppContext as _, AsyncApp, Bounds, ParentElement as _, QuitMode, Styled as _,
    WindowBounds, WindowOptions,
};
use neoserial_core::config::settings::Settings;
use neoserial_core::{CorePolicy, StoragePaths};
use neoserial_gpui::app_hub::{AppHub, GlobalAppHub};
use neoserial_gpui::components::{
    ConnectionButton, ConnectionButtonAction, NeoSelect, NeoSelectEvent, NeoSelectOption,
};
use neoserial_gpui::views::bottom_panel::{BottomPanel, BottomPanelEvent};
use neoserial_gpui::views::serial_window::open_serial_window;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW, SendMessageW, GWL_EXSTYLE, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON,
    HTMINBUTTON, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WS_EX_TOPMOST,
};

fn make_lparam(x: i32, y: i32) -> LPARAM {
    LPARAM((((y as i16 as u16) as usize) << 16 | ((x as i16 as u16) as usize)) as isize)
}

fn client_to_screen(hwnd: HWND, cx_px: i32, cy_px: i32) -> (i32, i32) {
    let mut pt = POINT { x: cx_px, y: cy_px };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
    }
    (pt.x, pt.y)
}

fn probe_nchittest(hwnd: HWND, scale: f32, lx: f32, ly: f32) -> u32 {
    let cx_px = (lx * scale).round() as i32;
    let cy_px = (ly * scale).round() as i32;
    let (sx, sy) = client_to_screen(hwnd, cx_px, cy_px);
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_MOUSEMOVE,
            Some(WPARAM(0)),
            Some(make_lparam(cx_px, cy_px)),
        );
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(make_lparam(sx, sy)),
        )
        .0 as u32
    }
}

fn real_win32_click(hwnd: HWND, scale: f32, lx: f32, ly: f32) -> u32 {
    let cx_px = (lx * scale).round() as i32;
    let cy_px = (ly * scale).round() as i32;
    let (sx, sy) = client_to_screen(hwnd, cx_px, cy_px);
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_MOUSEMOVE,
            Some(WPARAM(0)),
            Some(make_lparam(cx_px, cy_px)),
        );
        let ht = SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(make_lparam(sx, sy)),
        )
        .0 as u32;
        if ht == HTCLIENT {
            let lp = make_lparam(cx_px, cy_px);
            let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(lp));
            let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(lp));
        }
        ht
    }
}

fn extract_hwnd(window: &gpui_kit::gpui::Window) -> HWND {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let h = HasWindowHandle::window_handle(window).expect("window_handle");
    match h.as_raw() {
        RawWindowHandle::Win32(w) => HWND(w.hwnd.get() as *mut std::ffi::c_void),
        other => panic!("unexpected handle: {other:?}"),
    }
}

async fn wait_for(cx: &mut AsyncApp, pred: impl Fn(&gpui_kit::gpui::App) -> bool, label: &str) {
    for _ in 0..300 {
        cx.background_executor()
            .timer(Duration::from_millis(15))
            .await;
        if cx.update(|cx| pred(cx)) {
            return;
        }
    }
    panic!("ui_clickability 超时: {label}");
}

struct RightHost(gpui_kit::gpui::Entity<ConnectionButton>);
impl gpui_kit::gpui::Render for RightHost {
    fn render(
        &mut self,
        _: &mut gpui_kit::gpui::Window,
        _: &mut gpui_kit::gpui::Context<Self>,
    ) -> impl gpui_kit::gpui::IntoElement {
        gpui_kit::gpui::div()
            .size_full()
            .p_4()
            .flex()
            .items_start()
            .justify_end()
            .child(self.0.clone())
    }
}

#[test]
#[ignore = "需要 Windows 桌面会话发送真实 WM_NCHITTEST 与鼠标消息"]
fn windows_titlebar_and_popovers_real_win32_clickability() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "neoserial-click-all-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let paths = StoragePaths::isolated(root.clone());
    let mut settings = Settings::default_settings();
    settings.command_index.auto_refresh = false;
    settings.presets.theme = "preset-1".into();
    settings.save_to(&paths.settings_file()).unwrap();

    let passed = Arc::new(AtomicBool::new(false));
    let passed_bg = Arc::clone(&passed);

    gpui_kit::application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hub = AppHub::bootstrap(paths.clone(), CorePolicy::dev_isolated(), cx).unwrap();
            open_serial_window("main".into(), cx);

            let hub_b = hub.clone();
            cx.spawn(async move |cx| {
                // =========================================================
                // 阶段 A：主窗口标题栏整排按钮 WM_NCHITTEST 与真实 Win32 点击
                // =========================================================
                wait_for(
                    cx,
                    |cx| hub_b.read(cx).serial_window_handle("main").is_some(),
                    "main window opened",
                )
                .await;
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;

                let main_handle =
                    cx.update(|cx| hub_b.read(cx).serial_window_handle("main").unwrap());
                let (hwnd, scale, width) = main_handle
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        (
                            extract_hwnd(w),
                            w.scale_factor(),
                            f32::from(w.viewport_size().width),
                        )
                    })
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;

                // 1. 左侧标题与中间空白必须是 HTCAPTION（保证拖动/双击最大化）
                assert_eq!(probe_nchittest(hwnd, scale, 40.0, 16.0), HTCAPTION);
                assert_eq!(probe_nchittest(hwnd, scale, 260.0, 16.0), HTCAPTION);

                // 2. 右侧 Windows 原生窗口控制按钮（48px × 3）必须是 HTMINBUTTON / HTMAXBUTTON / HTCLOSE
                assert_eq!(
                    probe_nchittest(hwnd, scale, width - 120.0, 16.0),
                    HTMINBUTTON
                );
                assert_eq!(
                    probe_nchittest(hwnd, scale, width - 72.0, 16.0),
                    HTMAXBUTTON
                );
                assert_eq!(probe_nchittest(hwnd, scale, width - 24.0, 16.0), HTCLOSE);

                // 3. 标题栏右侧 4 枚图标按钮区（设置、侧栏切换、置顶、+ 新窗，位于 x = width - 145..width - 305）必须全部为 HTCLIENT
                let mut x = width - 154.0;
                while x >= width - 294.0 {
                    let ht = probe_nchittest(hwnd, scale, x, 16.0);
                    assert_eq!(
                        ht, HTCLIENT,
                        "标题栏图标按钮区 x={x:.1} 必须为 HTCLIENT(1)，实际={ht}"
                    );
                    x -= 14.0;
                }

                // 4. 真实点击「设置」齿轮图标（width - 144 - 1 - 19 = width - 164）→ 打开 SettingsDialog
                assert_eq!(real_win32_click(hwnd, scale, width - 164.0, 16.0), HTCLIENT);
                wait_for(cx, |cx| cx.windows().len() >= 2, "打开设置窗").await;
                cx.update(|cx| {
                    let main_id = main_handle.window_id();
                    for w in cx.windows() {
                        if w.window_id() != main_id {
                            let _ = w.update(cx, |_, win, _| win.remove_window());
                        }
                    }
                });
                wait_for(cx, |cx| cx.windows().len() == 1, "关闭设置窗").await;

                // 5. 真实点击「置顶」图钉图标（width - 243）→ 验证真实 Win32 WS_EX_TOPMOST 开关可逆
                let mut toggled_topmost = false;
                for offset in [242.0f32, 232.0, 250.0] {
                    assert_eq!(
                        real_win32_click(hwnd, scale, width - offset, 16.0),
                        HTCLIENT
                    );
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;
                    let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
                    if (ex & WS_EX_TOPMOST.0) != 0 {
                        toggled_topmost = true;
                        let _ = real_win32_click(hwnd, scale, width - offset, 16.0);
                        cx.background_executor()
                            .timer(Duration::from_millis(60))
                            .await;
                        let ex2 = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
                        assert_eq!(ex2 & WS_EX_TOPMOST.0, 0, "再次点击应取消置顶");
                        break;
                    }
                }
                assert!(toggled_topmost, "点击「置顶」图标应生效");

                // 6. 真实点击「+」新窗口图标（width - 282）→ 打开第二串口窗
                let mut opened_new_win = false;
                for offset in [282.0f32, 272.0, 290.0] {
                    assert_eq!(
                        real_win32_click(hwnd, scale, width - offset, 16.0),
                        HTCLIENT
                    );
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    if cx.update(|cx| hub_b.read(cx).serial_window_handle("win-1").is_some()) {
                        opened_new_win = true;
                        break;
                    }
                }
                assert!(opened_new_win, "点击「+」新窗口图标应打开第二窗口");

                // 7. 真实点击「收起侧栏」图标（width - 203）→ 隐藏右侧栏，再点展开
                let _ = real_win32_click(hwnd, scale, width - 203.0, 16.0);
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                let _ = real_win32_click(hwnd, scale, width - 203.0, 16.0);
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;

                // 8. 真实点击主窗口侧栏快捷指令页签栏「+」图标（紧跟 Page0 右侧，x ≈ width - side_w + 88, y ≈ 78）
                let pages_before = cx.update(|cx| hub_b.read(cx).scripts.book.pages.len());
                let mut added_page = false;
                for dx in [82.0f32, 92.0, 102.0, 72.0] {
                    let _ = real_win32_click(hwnd, scale, width - 510.0 + dx, 78.0);
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;
                    if cx.update(|cx| hub_b.read(cx).scripts.book.pages.len() > pages_before) {
                        added_page = true;
                        break;
                    }
                }
                assert!(added_page, "点击快捷指令页签栏「+」按钮应新增页签");

                // 清理主窗与 win-1
                cx.update(|cx| {
                    for w in cx.windows() {
                        let _ = w.update(cx, |_, win, _| win.remove_window());
                    }
                });
                wait_for(cx, |cx| cx.windows().is_empty(), "关闭主窗口").await;

                // =========================================================
                // 阶段 B：BottomPanel 选项▾ 二次点关 + Input::suffix 芯片
                // =========================================================
                let bp_events: Arc<std::sync::Mutex<Vec<String>>> =
                    Arc::new(std::sync::Mutex::new(Vec::new()));
                let bp_ev_sub = Arc::clone(&bp_events);
                let bp_slot: Arc<std::sync::Mutex<Option<gpui_kit::gpui::Entity<BottomPanel>>>> =
                    Arc::new(std::sync::Mutex::new(None));
                let bp_slot_in = Arc::clone(&bp_slot);

                let (win_bp, _) = cx
                    .update(|cx| {
                        gpui_kit::open_window(
                            WindowOptions {
                                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                                    None,
                                    size(px(760.0), px(220.0)),
                                    cx,
                                ))),
                                ..Default::default()
                            },
                            cx,
                            move |w, cx| {
                                let hub_ref = cx.global::<GlobalAppHub>().0.read(cx);
                                let ui = hub_ref.settings.ui.clone();
                                let logging = hub_ref.logging_status.clone();
                                let bp = cx.new(|cx| BottomPanel::new(&ui, &logging, w, cx));
                                let evs = Arc::clone(&bp_ev_sub);
                                cx.subscribe(&bp, move |_, ev: &BottomPanelEvent, _| {
                                    evs.lock().unwrap().push(format!("{ev:?}"));
                                })
                                .detach();
                                *bp_slot_in.lock().unwrap() = Some(bp.clone());
                                bp
                            },
                        )
                    })
                    .await
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                let (hwnd_bp, scale_bp, w_bp) = win_bp
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        (
                            extract_hwnd(w),
                            w.scale_factor(),
                            f32::from(w.viewport_size().width),
                        )
                    })
                    .unwrap();
                let bp_entity = bp_slot.lock().unwrap().clone().unwrap();

                let mut opt_x = None;
                let mut bx = w_bp - 32.0;
                while bx > w_bp - 160.0 {
                    let _ = real_win32_click(hwnd_bp, scale_bp, bx, 22.0);
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    if cx.update(|cx| bp_entity.read(cx).is_options_open()) {
                        opt_x = Some(bx);
                        break;
                    }
                    bx -= 12.0;
                }
                let opt_x = opt_x.expect("应能打开「选项」弹层");
                let _ = real_win32_click(hwnd_bp, scale_bp, opt_x, 22.0);
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                assert!(
                    !cx.update(|cx| bp_entity.read(cx).is_options_open()),
                    "再次点击「选项」必须收起弹层"
                );

                let mut crlf_toggled = false;
                let mut sx = w_bp - 135.0;
                while sx > w_bp - 240.0 {
                    let before = bp_events.lock().unwrap().len();
                    let _ = real_win32_click(hwnd_bp, scale_bp, sx, 62.0);
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    let evs = bp_events.lock().unwrap();
                    if evs.len() > before
                        && evs[before..].iter().any(|s| s.contains("ToggleLineEnding"))
                    {
                        crlf_toggled = true;
                        break;
                    }
                    sx -= 12.0;
                }
                assert!(crlf_toggled, "Input::suffix 内 CRLF 芯片应可点击");
                let _ = win_bp.update(cx, |_, w, _| w.remove_window());

                // =========================================================
                // 阶段 C：NeoSelect 与 ConnectionButton 二次点关及菜单选择
                // =========================================================
                let sel_events: Arc<std::sync::Mutex<Vec<String>>> =
                    Arc::new(std::sync::Mutex::new(Vec::new()));
                let sel_ev_sub = Arc::clone(&sel_events);
                let sel_slot: Arc<std::sync::Mutex<Option<gpui_kit::gpui::Entity<NeoSelect>>>> =
                    Arc::new(std::sync::Mutex::new(None));
                let sel_slot_in = Arc::clone(&sel_slot);

                let (win_sel, _) = cx
                    .update(|cx| {
                        gpui_kit::open_window(
                            WindowOptions {
                                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                                    None,
                                    size(px(360.0), px(240.0)),
                                    cx,
                                ))),
                                ..Default::default()
                            },
                            cx,
                            move |_, cx| {
                                let sel = cx.new(|_| {
                                    NeoSelect::new(
                                        "test-sel",
                                        vec![
                                            NeoSelectOption::simple("COM1", "COM1"),
                                            NeoSelectOption::simple("COM3", "COM3"),
                                        ],
                                        "COM1",
                                    )
                                    .min_width(px(140.0))
                                });
                                let evs = Arc::clone(&sel_ev_sub);
                                cx.subscribe(&sel, move |_, ev: &NeoSelectEvent, _| {
                                    if let NeoSelectEvent::Selected(v) = ev {
                                        evs.lock().unwrap().push(v.clone());
                                    }
                                })
                                .detach();
                                *sel_slot_in.lock().unwrap() = Some(sel.clone());
                                sel
                            },
                        )
                    })
                    .await
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(160))
                    .await;
                let (hwnd_sel, scale_sel) = win_sel
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        (extract_hwnd(w), w.scale_factor())
                    })
                    .unwrap();
                let sel_entity = sel_slot.lock().unwrap().clone().unwrap();
                let _ = real_win32_click(hwnd_sel, scale_sel, 60.0, 14.0);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let _ = real_win32_click(hwnd_sel, scale_sel, 60.0, 14.0);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let _ = real_win32_click(hwnd_sel, scale_sel, 60.0, 72.0);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                assert_eq!(
                    cx.update(|cx| sel_entity.read(cx).selected().to_string()),
                    "COM1"
                );
                let _ = real_win32_click(hwnd_sel, scale_sel, 60.0, 14.0);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let _ = real_win32_click(hwnd_sel, scale_sel, 60.0, 72.0);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                assert_eq!(
                    cx.update(|cx| sel_entity.read(cx).selected().to_string()),
                    "COM3"
                );
                let _ = win_sel.update(cx, |_, w, _| w.remove_window());

                let cb_events: Arc<std::sync::Mutex<Vec<bool>>> =
                    Arc::new(std::sync::Mutex::new(Vec::new()));
                let cb_ev_sub = Arc::clone(&cb_events);
                let cb_slot: Arc<
                    std::sync::Mutex<Option<gpui_kit::gpui::Entity<ConnectionButton>>>,
                > = Arc::new(std::sync::Mutex::new(None));
                let cb_slot_in = Arc::clone(&cb_slot);

                let (win_cb, _) = cx
                    .update(|cx| {
                        gpui_kit::open_window(
                            WindowOptions {
                                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                                    None,
                                    size(px(320.0), px(200.0)),
                                    cx,
                                ))),
                                ..Default::default()
                            },
                            cx,
                            move |_, cx| {
                                let cb = cx.new(|_| ConnectionButton::new());
                                let evs = Arc::clone(&cb_ev_sub);
                                cx.subscribe(&cb, move |_, ev: &ConnectionButtonAction, _| {
                                    if let ConnectionButtonAction::ToggleAutoReconnect(v) = *ev {
                                        evs.lock().unwrap().push(v);
                                    }
                                })
                                .detach();
                                *cb_slot_in.lock().unwrap() = Some(cb.clone());
                                cx.new(|_| RightHost(cb))
                            },
                        )
                    })
                    .await
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(160))
                    .await;
                let (hwnd_cb, scale_cb, w_cb) = win_cb
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        (
                            extract_hwnd(w),
                            w.scale_factor(),
                            f32::from(w.viewport_size().width),
                        )
                    })
                    .unwrap();
                let cb_entity = cb_slot.lock().unwrap().clone().unwrap();
                let (chev_x, chev_y, item_x, item_y) = (w_cb - 28.0, 30.0, w_cb - 80.0, 68.0);
                let _ = real_win32_click(hwnd_cb, scale_cb, chev_x, chev_y);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let _ = real_win32_click(hwnd_cb, scale_cb, chev_x, chev_y);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let _ = real_win32_click(hwnd_cb, scale_cb, item_x, item_y);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                assert!(!cx.update(|cx| cb_entity.read(cx).auto_reconnect()));
                let _ = real_win32_click(hwnd_cb, scale_cb, chev_x, chev_y);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let _ = real_win32_click(hwnd_cb, scale_cb, item_x, item_y);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                assert!(cx.update(|cx| cb_entity.read(cx).auto_reconnect()));
                assert_eq!(*cb_events.lock().unwrap(), vec![true]);
                let _ = win_cb.update(cx, |_, w, _| w.remove_window());

                passed_bg.store(true, Ordering::SeqCst);
                cx.update(|cx| {
                    hub_b.update(cx, |h, _| h.shutdown());
                    cx.quit();
                });
            })
            .detach();
        });

    assert!(passed.load(Ordering::SeqCst), "Windows 点击测试未完成");
    let _ = fs::remove_dir_all(&root);
}
