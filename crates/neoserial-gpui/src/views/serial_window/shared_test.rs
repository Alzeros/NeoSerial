use super::*;
use crate::app_hub::AppHub;
use neoserial_core::{CorePolicy, StoragePaths};
use serde_json::json;

/// 仅在隔离的用户根中运行。对端可使用 main 分支编译的测试程序。
#[test]
#[ignore = "需要独立运行的 Windows 桌面，测试会重定向本进程的配置目录"]
fn native_shared_data_roundtrip() {
    use std::fs;
    let peer =
        std::env::var_os("NEOSERIAL_TEST_COUNTERPART").expect("指定独立构建的 Tauri 测试程序");
    if std::env::var_os("NEOSERIAL_SHARED_FIXTURE").is_none() {
        let dir = std::env::temp_dir().join(format!(
            "neo-share-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let classic = dir.join("classic");
        let native = dir.join("native");
        let common = dir.join("common");
        fs::create_dir_all(&classic).unwrap();
        fs::create_dir_all(&native).unwrap();
        let initial = json!([{"type":"quick_commands","id":"quick_commands","name":"快捷指令","pages":[{"name":"A","commands":[{"command":"a"},{"command":"b"}]}]}]);
        fs::write(classic.join("sequence.json"), initial.to_string()).unwrap();
        let paths = StoragePaths::isolated(native.clone());
        let mut settings = neoserial_core::config::settings::Settings::default_settings();
        settings.command_index.auto_refresh = false;
        settings.save_to(&paths.settings_file()).unwrap();

        // 在单独进程中注入测试数据，避免触碰正在运行的应用。
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["native_shared_data_roundtrip", "--ignored", "--nocapture"])
            .env("NEOSERIAL_SHARED_FIXTURE", &dir)
            .env("NEOSERIAL_SHARED_DIR", &common)
            .env("NEOSERIAL_DATA_DIR", &classic)
            .env("NEOSERIAL_GPUI_DATA", &native)
            .env("APPDATA", dir.join("roaming"))
            .env("LOCALAPPDATA", dir.join("local"))
            .status()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(status.success());
        return;
    }
    let fixture = std::path::PathBuf::from(std::env::var_os("NEOSERIAL_SHARED_FIXTURE").unwrap());
    let mut paths = StoragePaths::isolated(fixture.join("native"));
    paths.share_user_data = true;
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let passed = done.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hub = AppHub::bootstrap(paths, CorePolicy::dev_isolated(), cx).unwrap();
            let core = hub.read(cx).core.clone();
            assert_eq!(hub.read(cx).scripts.book.pages[0].commands[0].command, "a");
            let open = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..Default::default()
                },
                cx,
                |w, cx| cx.new(|cx| crate::views::SerialWindow::new("main".into(), None, w, cx)),
            );
            cx.spawn(async move |cx| {
                let (_window, _view) = open.await.unwrap();
                let peer_status = core
                    .runtime
                    .spawn_blocking(move || {
                        std::process::Command::new(peer)
                            .args(["--exact", "shared::tests::peer_writer", "--quiet"])
                            .env("NEOSERIAL_FIXTURE_PEER", fixture)
                            .env("NEOSERIAL_FIXTURE_SIDE", "a")
                            .status()
                    })
                    .await
                    .unwrap()
                    .unwrap();
                assert!(peer_status.success());
                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    if cx.update(|cx| {
                        hub.read(cx).scripts.book.pages[0].commands[0].command == "A"
                            && hub.read(cx).send_history.len() == 18
                    }) {
                        break;
                    }
                }
                cx.update(|cx| {
                    hub.update(cx, |h, cx| {
                        assert_eq!(h.scripts.book.pages[0].commands[0].command, "A");
                        assert_eq!(h.send_history.len(), 18);
                        h.change_scripts(
                            "test",
                            false,
                            |book| book.pages[0].commands[1].command = "B".into(),
                            cx,
                        );
                    })
                });
                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    if cx.update(|cx| !hub.read(cx).scripts.dirty()) {
                        break;
                    }
                }
                let data = core.shared.as_ref().unwrap().read_sequence().unwrap();
                assert_eq!(data[0]["pages"][0]["commands"][0]["command"], "A");
                assert_eq!(data[0]["pages"][0]["commands"][1]["command"], "B");
                cx.update(|cx| {
                    hub.update(cx, |h, _| h.shutdown());
                    passed.store(true, std::sync::atomic::Ordering::SeqCst);
                    cx.quit();
                });
            })
            .detach();
        });
    assert!(done.load(std::sync::atomic::Ordering::SeqCst));
}
