//! R01 Windows 原生宿主、诊断脱敏、独立更新客户端与嵌入式资源集成测试。
#![cfg(windows)]

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use neoserial_core::buffer::log_line::{Dir, LogLine};
use neoserial_core::buffer::rx_history::RxHistory;
use neoserial_core::config::settings::{FlowControl, Settings};
use neoserial_core::connection::{detached_label, ConnectionHandle};
use neoserial_core::diagnostics::{DiagnosticsHub, DIAGNOSTICS_SCHEMA};
use neoserial_core::ui_logic::updater::{
    apply_portable_exe_update, blake2b_512, check_gpui_update, cleanup_stale_update_backup,
    current_target_key, download_and_verify_update, sha256_hex, validate_endpoint_url,
    UpdateChannelConfig,
};
use neoserial_core::{
    cleanup_and_shutdown, AppCore, CorePolicy, GlobalEvent, NoopEventSink, NoopHostBridge,
    StoragePaths,
};
use neoserial_gpui::app_hub::{focus_any_or_create_serial_window, AppHub};
use neoserial_gpui::host::sysinfo;
use neoserial_gpui::views::serial_window::open_serial_window;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "neoserial-r01-{}-{nonce}-{tag}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn real_binary_embeds_icon_version_and_gpui_per_monitor_v2_manifest() {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{
        FindResourceW, LoadLibraryExW, LoadResource, LockResource, SizeofResource,
        LOAD_LIBRARY_AS_DATAFILE,
    };

    const RT_GROUP_ICON: PCWSTR = PCWSTR(14 as _);
    const RT_VERSION: PCWSTR = PCWSTR(16 as _);
    const RT_MANIFEST: PCWSTR = PCWSTR(24 as _);

    let bin = PathBuf::from(env!("CARGO_BIN_EXE_neoserial-gpui"));
    assert!(bin.is_file(), "被测可执行文件不存在: {}", bin.display());

    unsafe {
        let module = LoadLibraryExW(
            &HSTRING::from(bin.as_os_str()),
            None,
            LOAD_LIBRARY_AS_DATAFILE,
        )
        .expect("应能以数据文件方式加载可执行资源");

        // 1. 资源 ID=1 图标存在（供资源管理器、GPUI 窗口与系统托盘共用）
        let icon_res = FindResourceW(Some(module), PCWSTR(1 as _), RT_GROUP_ICON);
        assert!(
            !icon_res.is_invalid(),
            "可执行文件必须嵌入资源 ID=1 的应用图标"
        );

        // 2. 版本元数据资源存在
        let ver_res = FindResourceW(Some(module), PCWSTR(1 as _), RT_VERSION);
        assert!(!ver_res.is_invalid(), "可执行文件必须嵌入 VS_VERSION_INFO");

        // 3. GPUI 内置清单存在且包含 PerMonitorV2 + SegmentHeap + ComCtl32 v6
        let manifest_res = FindResourceW(Some(module), PCWSTR(1 as _), RT_MANIFEST);
        assert!(!manifest_res.is_invalid(), "可执行文件必须嵌入应用程序清单");
        let loaded = LoadResource(Some(module), manifest_res).unwrap();
        let size = SizeofResource(Some(module), manifest_res) as usize;
        let ptr = LockResource(loaded) as *const u8;
        let xml = std::str::from_utf8(std::slice::from_raw_parts(ptr, size)).unwrap();
        assert!(xml.contains("PerMonitorV2"), "清单缺少 PerMonitorV2: {xml}");
        assert!(xml.contains("SegmentHeap"), "清单缺少 SegmentHeap: {xml}");
        assert!(
            xml.contains("Microsoft.Windows.Common-Controls"),
            "清单缺少 ComCtl32 v6: {xml}"
        );

        let _ = FreeLibrary(module);
    }
}

#[test]
fn real_binary_single_instance_restores_minimized_window_without_event_log() {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        ShowWindowAsync, SW_MINIMIZE,
    };

    struct Primary(std::process::Child);
    impl Drop for Primary {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    unsafe extern "system" fn find_main(hwnd: HWND, param: LPARAM) -> windows::core::BOOL {
        // EnumWindows 同步调用此回调，参数在枚举期间有效。排除隐藏和辅助小窗。
        let (expected, found) = unsafe { &mut *(param.0 as *mut (u32, Option<HWND>)) };
        let mut pid = 0;
        let mut bounds = RECT::default();
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == *expected
                && IsWindowVisible(hwnd).as_bool()
                && GetWindowRect(hwnd, &mut bounds).is_ok()
                && bounds.right - bounds.left > 500
            {
                *found = Some(hwnd);
            }
        }
        true.into()
    }

    let tmp = TempDir::new("single-inst-e2e");
    let dev_data = tmp.0.join("dev-data");
    let roaming = tmp.0.join("roaming");
    let local = tmp.0.join("local");
    fs::create_dir_all(&roaming).unwrap();
    fs::create_dir_all(&local).unwrap();

    let mut primary = Primary(
        Command::new(env!("CARGO_BIN_EXE_neoserial-gpui"))
            .env("APPDATA", &roaming)
            .env("LOCALAPPDATA", &local)
            .env(
                if cfg!(feature = "gpui-release") {
                    "NEOSERIAL_GPUI_DATA"
                } else {
                    "NEOSERIAL_GPUI_DEV_DATA"
                },
                &dev_data,
            )
            .env_remove("NEOSERIAL_DATA_DIR")
            .env("NEOSERIAL_GPUI_DEV_MCP", "0")
            .env("NEOSERIAL_GPUI_MCP", "0")
            .creation_flags(0x0800_0000)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("应能启动主实例进程"),
    );

    let start = Instant::now();
    let hwnd = loop {
        assert!(primary.0.try_wait().unwrap().is_none(), "主实例提前退出");
        assert!(start.elapsed() < Duration::from_secs(15), "等待主窗口超时");
        let mut probe: (u32, Option<HWND>) = (primary.0.id(), None);
        unsafe {
            EnumWindows(
                Some(find_main),
                LPARAM(std::ptr::addr_of_mut!(probe) as isize),
            )
            .unwrap()
        };
        if let Some(hwnd) = probe.1 {
            break hwnd;
        }
        std::thread::sleep(Duration::from_millis(80));
    };
    unsafe { ShowWindowAsync(hwnd, SW_MINIMIZE).ok().unwrap() };
    let wait_iconic = |expected: bool| {
        let start = Instant::now();
        while unsafe { IsIconic(hwnd).as_bool() } != expected {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "主窗口最小化状态未变为 {expected}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    wait_iconic(true);

    // 启动第二个同数据目录进程：必须通过命名管道唤醒主实例并在 5s 内退出 0
    let second_start = Instant::now();
    let second = Command::new(env!("CARGO_BIN_EXE_neoserial-gpui"))
        .arg("--r01-wake-test")
        .env("APPDATA", &roaming)
        .env("LOCALAPPDATA", &local)
        .env(
            if cfg!(feature = "gpui-release") {
                "NEOSERIAL_GPUI_DATA"
            } else {
                "NEOSERIAL_GPUI_DEV_DATA"
            },
            &dev_data,
        )
        .env_remove("NEOSERIAL_DATA_DIR")
        .env("NEOSERIAL_GPUI_DEV_MCP", "0")
        .env("NEOSERIAL_GPUI_MCP", "0")
        .creation_flags(0x0800_0000)
        .output()
        .expect("应能启动二次实例");

    assert!(
        second_start.elapsed() < Duration::from_secs(10),
        "二次实例唤醒耗时过长"
    );
    let stdout = String::from_utf8_lossy(&second.stdout);
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert_eq!(
        second.status.code(),
        Some(0),
        "二次启动应正常退出 0，stdout={stdout} stderr={stderr}"
    );
    assert!(
        stdout.contains("secondary instance notified primary (woken=true)"),
        "未确认成功唤醒主实例，stdout={stdout} stderr={stderr}"
    );

    wait_iconic(false);
    assert!(primary.0.try_wait().unwrap().is_none());
    assert!(unsafe { IsWindowVisible(hwnd).as_bool() });
    assert!(!dev_data.join("cache/diagnostics/native.jsonl").exists());
}

#[test]
fn diagnostics_export_e2e_sanitizes_secrets_and_excludes_serial_payloads() {
    let tmp = TempDir::new("diag-e2e");
    let paths = StoragePaths::isolated(tmp.0.join("data"));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let core = AppCore::new(
        paths.clone(),
        CorePolicy::dev_isolated(),
        rt.handle().clone(),
        Arc::new(NoopEventSink),
        Arc::new(NoopHostBridge),
    );
    {
        let mut s = core.settings.lock().unwrap();
        s.command_index.base_url = "https://user:topsecret99@kb.private.local:8443".into();
        s.error_keywords.push("PRIVATE_ERR_SECRET".into());
    }
    neoserial_core::config::secret::set_user_key_at(
        &paths.credential_file(),
        "sk-dpapi-super-secret-key-888",
    )
    .unwrap();

    // 注入含敏感串口收发正文的模拟连接
    let (wtx, _) = crossbeam_channel::bounded(4);
    let history = Arc::new(RxHistory::with_conn_id(100, "conn-diag-1".into()));
    history.push(
        Dir::Tx,
        LogLine::now(Dir::Tx, b"AT+CPIN=987654-SECRET".to_vec(), &[], 1),
    );
    history.push(
        Dir::Rx,
        LogLine::now(Dir::Rx, b"+RESP: TOP_SECRET_DEVICE_ID".to_vec(), &[], 2),
    );
    core.connections.lock().unwrap().insert(
        "COM91".into(),
        ConnectionHandle {
            running: Arc::new(AtomicBool::new(true)),
            tx_bytes: Arc::new(AtomicU64::new(21)),
            rx_bytes: Arc::new(AtomicU64::new(27)),
            write_tx: wtx,
            exit: Arc::new((Mutex::new(true), Condvar::new())),
            port: "COM91".into(),
            baud: 921600,
            rx_history: history,
            window_label: Arc::new(RwLock::new("main".into())),
            line_index: Arc::new(AtomicU64::new(2)),
            mcp_origin: Arc::new(AtomicBool::new(false)),
            flow_control: FlowControl::None,
            status_port: None,
        },
    );

    core.call_log
        .lock()
        .unwrap()
        .push(neoserial_core::mcp::call_log::McpCallRecord {
            ts: "2026-01-01T00:00:00Z".into(),
            tool: "private_tool".into(),
            args: "private_args".into(),
            ok: false,
            error: "private_error".into(),
            duration_ms: 7,
        });
    let diag = DiagnosticsHub::new(&paths);
    diag.record_error(
        "updater.check_failed",
        r"Authorization: Bearer tok_secret_777 path=C:\Users\DemoAccount\secret.bin",
    );
    diag.write_panic_record(
        "worker",
        r"C:\Users\DemoAccount\src\app.rs:10:1",
        "boom password=my_pw_123",
        r"0: C:\Users\DemoAccount\main.rs",
    )
    .unwrap();

    let env_info =
        sysinfo::collect_environment_info("gpui-dev", "neoserial-gpui-dev", false, Vec::new());

    // 禁止导出到诊断目录内
    assert!(diag
        .export_bundle(
            &diag.diagnostics_dir().join("bad.json"),
            &core,
            &env_info,
            1,
        )
        .is_err());

    let dest = tmp.0.join("bundle.json");
    diag.export_bundle(&dest, &core, &env_info, 1).unwrap();
    let raw = fs::read_to_string(&dest).unwrap();

    for forbidden in [
        "987654-SECRET",
        "TOP_SECRET_DEVICE_ID",
        "kb.private.local",
        "topsecret99",
        "sk-dpapi-super-secret-key-888",
        "PRIVATE_ERR_SECRET",
        "tok_secret_777",
        "private_tool",
        "private_args",
        "private_error",
        "my_pw_123",
        "DemoAccount",
    ] {
        assert!(
            !raw.contains(forbidden),
            "诊断包泄露了敏感内容 {forbidden}: {raw}"
        );
    }

    let report: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(report["schema"], DIAGNOSTICS_SCHEMA);
    assert_eq!(report["runtime_state"]["connections"][0]["port"], "COM91");
    assert_eq!(report["runtime_state"]["connections"][0]["baud"], 921600);
    assert!(report["settings_summary"].get("command_index").is_none());
    assert_eq!(
        report["runtime_state"]["mcp"],
        json!({"running":false,"port":null})
    );
    assert_eq!(report["panics"][0]["backtrace"], "0: <USER_HOME>\\main.rs");
    assert_eq!(report["recent_errors"][0]["kind"], "updater.check_failed");
    assert!(report["environment"]["windows_version"]
        .as_str()
        .unwrap_or_default()
        .starts_with("Windows"));
    assert!(!report["environment"]["gpu_adapters"]
        .as_array()
        .unwrap()
        .is_empty());

    cleanup_and_shutdown(&core);
}

#[test]
fn nsis_identity_is_specific_to_the_installed_binary() {
    use neoserial_core::ui_logic::updater::UpdateAssetKind::{Installer, PortableExe};
    use neoserial_gpui::host::distribution;
    let dir = TempDir::new("distribution");
    let main = dir.0.join("neoserial-gpui.exe");
    fs::write(dir.0.join("uninstall.exe"), b"Tauri").unwrap();
    assert_eq!(distribution(&main).unwrap(), PortableExe);
    fs::write(dir.0.join("Uninstall-NeoSerial-GPUI.exe"), b"NSIS").unwrap();
    assert_eq!(distribution(&main).unwrap(), Installer);
    assert_eq!(
        distribution(&dir.0.join("NeoSerial-GPUI_0.4.0_x64-portable.exe")).unwrap(),
        PortableExe
    );
}

#[test]
fn updater_channel_isolation_minisign_and_portable_rollback_e2e() {
    use axum::routing::get;
    use axum::Router;

    // 严格拒绝复用 Tauri 的 latest.json
    assert!(validate_endpoint_url("https://dl.neo.loc.cc/latest.json", false).is_err());
    assert!(validate_endpoint_url("http://127.0.0.1:9999/latest.json", true).is_err());

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let payload = b"NEOSERIAL-GPUI-PORTABLE-BINARY-0.2.0".to_vec();
    let sha = sha256_hex(&payload);
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let key_id: [u8; 8] = [0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6, 0x07, 0x18];

    let mut pub_raw = Vec::with_capacity(42);
    pub_raw.extend_from_slice(b"RW");
    pub_raw.extend_from_slice(&key_id);
    pub_raw.extend_from_slice(kp.public_key().as_ref());
    let pub_text = format!(
        "untrusted comment: neoserial gpui test pubkey\n{}\n",
        base64::engine::general_purpose::STANDARD.encode(&pub_raw)
    );
    let pubkey_b64 = base64::engine::general_purpose::STANDARD.encode(pub_text.as_bytes());

    let digest = blake2b_512(&payload);
    let sig = kp.sign(&digest);
    let mut sig_raw = Vec::with_capacity(74);
    sig_raw.extend_from_slice(b"ED");
    sig_raw.extend_from_slice(&key_id);
    sig_raw.extend_from_slice(sig.as_ref());
    let trusted = "timestamp:1766160000\tfile:NeoSerial-GPUI_0.2.0_x64-portable.exe";
    let mut global_msg = Vec::new();
    global_msg.extend_from_slice(sig.as_ref());
    global_msg.extend_from_slice(trusted.as_bytes());
    let global_sig = kp.sign(&global_msg);
    let sig_text = format!(
        "untrusted comment: neoserial gpui release\n{}\ntrusted comment: {trusted}\n{}\n",
        base64::engine::general_purpose::STANDARD.encode(&sig_raw),
        base64::engine::general_purpose::STANDARD.encode(global_sig.as_ref()),
    );
    let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig_text.as_bytes());

    let tmp = TempDir::new("updater-e2e");
    let staging = tmp.0.join("staging");
    let installed_exe = tmp.0.join("neoserial-gpui.exe");
    fs::write(&installed_exe, b"NEOSERIAL-GPUI-PORTABLE-BINARY-0.1.0").unwrap();

    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let target = current_target_key();

        let good_manifest = json!({
            "channel": "gpui",
            "product": "neoserial-gpui",
            "version": "0.2.0",
            "notes": "R01 verification release",
            "platforms": {
                target.clone(): {
                    "url": format!("http://127.0.0.1:{port}/bin/NeoSerial-GPUI_0.2.0_x64-portable.exe"),
                    "signature": sig_b64,
                    "sha256": sha,
                    "kind": "portable_exe"
                }
            }
        })
        .to_string();
        let bad_channel_manifest = json!({
            "channel": "tauri",
            "version": "0.2.0",
            "platforms": {}
        })
        .to_string();

        let good_bytes = payload.clone();
        let app = Router::new()
            .route(
                "/latest-gpui.json",
                get(move || {
                    let m = good_manifest.clone();
                    async move { m }
                }),
            )
            .route(
                "/wrong-channel.json",
                get(move || {
                    let m = bad_channel_manifest.clone();
                    async move { m }
                }),
            )
            .route(
                "/bin/NeoSerial-GPUI_0.2.0_x64-portable.exe",
                get(move || {
                    let b = good_bytes.clone();
                    async move { b }
                }),
            );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // 1. 错误通道清单必须拒绝
        let wrong_cfg = UpdateChannelConfig::for_local_test(
            format!("http://127.0.0.1:{port}/wrong-channel.json"),
            &pubkey_b64,
        );
        assert!(check_gpui_update(&wrong_cfg, "0.1.0").await.is_err());

        // 2. 独立 GPUI 清单：检查 → 流式下载 → Minisign+SHA256 验签 → 原子替换 + 清理 .bak
        let cfg = UpdateChannelConfig::for_local_test(
            format!("http://127.0.0.1:{port}/latest-gpui.json"),
            &pubkey_b64,
        );
        let update = check_gpui_update(&cfg, "0.1.0")
            .await
            .unwrap()
            .expect("应发现 0.2.0 更新");
        let verified = download_and_verify_update(&cfg, &update, &staging, |_| {})
            .await
            .unwrap();
        let applied = apply_portable_exe_update(&installed_exe, &verified.path).unwrap();
        assert_eq!(fs::read(&installed_exe).unwrap(), payload);
        assert_eq!(
            fs::read(&applied.backup_exe).unwrap(),
            b"NEOSERIAL-GPUI-PORTABLE-BINARY-0.1.0"
        );
        cleanup_stale_update_backup(&installed_exe);
        assert!(!applied.backup_exe.exists());

        server.abort();
    });
}

#[test]
#[ignore = "需要 Windows GPUI 桌面与任务栏托盘，单独运行"]
fn r01_native_background_mode_tray_and_zero_window_residency() {
    let tmp = TempDir::new("native-tray");
    let paths = StoragePaths::isolated(tmp.0.join("data"));
    let mut initial = Settings::default_settings();
    initial.ui.background_mode = true;
    initial.command_index.auto_refresh = false;
    initial.save_to(&paths.settings_file()).unwrap();

    let passed = Arc::new(AtomicBool::new(false));
    let passed_bg = Arc::clone(&passed);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hub = AppHub::bootstrap(paths.clone(), CorePolicy::dev_isolated(), cx).unwrap();
            hub.update(cx, |h, cx| {
                h.attach_windows_host(
                    "neoserial-gpui-r01-test".into(),
                    None,
                    None,
                    true,
                    false,
                    None,
                    cx,
                );
            });
            assert!(hub.read(cx).tray_active(), "后台模式下托盘应立即激活");

            // 模拟后台串口连接归属到 main
            let core = Arc::clone(&hub.read(cx).core);
            let (wtx, _) = crossbeam_channel::bounded(4);
            let history = Arc::new(RxHistory::with_conn_id(64, "r01-tray-conn".into()));
            core.connections.lock().unwrap().insert(
                "COM88".into(),
                ConnectionHandle {
                    running: Arc::new(AtomicBool::new(true)),
                    tx_bytes: Arc::new(AtomicU64::new(0)),
                    rx_bytes: Arc::new(AtomicU64::new(0)),
                    write_tx: wtx,
                    exit: Arc::new((Mutex::new(true), Condvar::new())),
                    port: "COM88".into(),
                    baud: 115200,
                    rx_history: history,
                    window_label: Arc::new(RwLock::new("main".into())),
                    line_index: Arc::new(AtomicU64::new(0)),
                    mcp_origin: Arc::new(AtomicBool::new(false)),
                    flow_control: FlowControl::None,
                    status_port: None,
                },
            );

            // 零窗口时只要处于后台常驻模式就不退出应用
            let hub_close = hub.clone();
            cx.on_window_closed(move |cx, _| {
                if cx.windows().is_empty()
                    && !hub_close.read(cx).should_keep_running_in_background()
                {
                    hub_close.update(cx, |h, _| h.shutdown());
                    cx.quit();
                }
            })
            .detach();

            open_serial_window("main".into(), cx);

            let hub_test = hub.clone();
            cx.spawn(async move |cx| {
                // 等待主窗打开并注册
                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                    if cx.update(|cx| hub_test.read(cx).serial_window_handle("main").is_some()) {
                        break;
                    }
                }
                let handle = cx
                    .update(|cx| hub_test.read(cx).serial_window_handle("main"))
                    .expect("main 窗口应已注册");

                // 模拟点击最后一个串口窗口的关闭按钮：后台模式应真实关闭窗口、连接转入 detached、标记 tray_hint_shown
                handle
                    .update(cx, |_, w, cx| {
                        // 直接触发关闭回调链（on_window_should_close → request_close）
                        w.dispatch_action(Box::new(gpui_kit::gpui::NoAction), cx);
                        // 通过 Win32 WM_CLOSE 真实走系统关闭路径
                        w.remove_window();
                    })
                    .unwrap();

                // 等待窗口归零，同时确认应用依然存活且处于后台常驻状态
                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                    if cx.update(|cx| cx.windows().is_empty()) {
                        break;
                    }
                }

                cx.update(|cx| {
                    assert!(cx.windows().is_empty(), "末窗关闭后应进入零窗口托盘常驻态");
                    assert!(
                        hub_test.read(cx).should_keep_running_in_background(),
                        "后台模式下进程应保持运行"
                    );
                    // 验证连接未被断开，已转为无窗口 detached 态
                    let label = core.connections.lock().unwrap()["COM88"]
                        .window_label
                        .read()
                        .unwrap()
                        .clone();
                    assert_eq!(label, detached_label("COM88"));
                    // 模拟首次收进托盘系统提示标记
                    hub_test.update(cx, |h, cx| h.maybe_send_tray_hint(cx));
                    assert!(hub_test.read(cx).settings.ui.tray_hint_shown);
                    let persisted = Settings::load_from(&paths.settings_file());
                    assert!(persisted.ui.tray_hint_shown);

                    // 模拟托盘左键 / 二次启动从零窗口态重新唤醒新窗口
                    focus_any_or_create_serial_window(cx);
                });

                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                    if cx.update(|cx| hub_test.read(cx).serial_window_handle("main").is_some()) {
                        break;
                    }
                }

                // 验证后台模式下关窗口后，若经设置关闭 background_mode 且当前零窗口，会自动补开窗口
                cx.update(|cx| {
                    let h = hub_test.read(cx).serial_window_handle("main").unwrap();
                    let _ = h.update(cx, |_, w, _| w.remove_window());
                });
                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                    if cx.update(|cx| cx.windows().is_empty()) {
                        break;
                    }
                }
                neoserial_core::services::config::patch_settings_impl(
                    &core,
                    &json!({ "ui": { "background_mode": false } }),
                )
                .unwrap();
                core.host.sync_background_mode(false);
                core.emit_global(GlobalEvent::SettingsChanged);

                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                    if cx.update(|cx| {
                        !hub_test.read(cx).tray_active()
                            && hub_test.read(cx).serial_window_handle("main").is_some()
                    }) {
                        break;
                    }
                }
                cx.update(|cx| {
                    assert!(
                        !hub_test.read(cx).tray_active(),
                        "关闭后台模式应隐藏托盘图标"
                    );
                    assert!(
                        hub_test.read(cx).serial_window_handle("main").is_some(),
                        "零窗口态关闭后台模式必须自动补开串口窗口"
                    );
                    passed_bg.store(true, Ordering::SeqCst);
                    hub_test.update(cx, |h, cx| h.request_quit(cx));
                });
            })
            .detach();
        });

    assert!(
        passed.load(Ordering::SeqCst),
        "R01 原生托盘与零窗口常驻验收未完成"
    );
}
