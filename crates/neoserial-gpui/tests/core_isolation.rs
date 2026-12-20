//! M01 端到端隔离集成测试：`DevProfile` → `neoserial_core::AppCore`。
//!
//! 验证：
//! 1. 开发态 `AppCore` 的 `start_background_services` / `start_mcp` 绝不启动 MCP 且绝不读写正式注册表。
//! 2. `CorePolicy::dev_isolated()` 正确拦截 `set_auto_connect`。
//! 3. `patch_settings`、`send_history_push`、`save_sequence_auto` 全部落盘在开发隔离根下，
//!    模拟正式根哨兵目录纹丝不动，且强类型领域事件经 `ChannelEventSink` 零 JSON 往返正确派发。

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use neoserial_core::config::settings::{DataBits, FlowControl, Parity};
use neoserial_core::services::auto_connect::AutoConnectParams;
use neoserial_core::{
    AppCore, ChannelEventSink, CoreEvent, GlobalEvent, NoopHostBridge, cleanup_and_shutdown,
    get_mcp_status, start_background_services, start_mcp,
};
use neoserial_gpui::DevProfile;

struct TempSandbox(PathBuf);

impl TempSandbox {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "neoserial-m01-{}-{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn dev_profile_wired_to_app_core_stays_strictly_isolated_and_emits_typed_events() {
    let sb = TempSandbox::new("core_isolation");
    let formal_dir = sb.0.join("formal-roaming").join("neoserial");
    let dev_dir = sb.0.join("dev-root");
    fs::create_dir_all(&formal_dir).unwrap();
    fs::write(formal_dir.join("sentinel.txt"), b"formal-untouched").unwrap();

    let dev = DevProfile::new_checked(
        &dev_dir.to_string_lossy(),
        &[formal_dir.to_string_lossy().to_string()],
    )
    .expect("独立开发目录应通过校验");

    let paths = dev.storage_paths();
    let policy = dev.core_policy();
    assert!(paths.mcp_registry.is_none(), "开发态必须彻底禁用正式注册表路径");
    assert!(!policy.mcp_enabled && !policy.updates_enabled && !policy.auto_connect_enabled);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let (sink, rx) = ChannelEventSink::bounded(64);
    let core = AppCore::new(
        paths,
        policy,
        rt.handle().clone(),
        sink,
        Arc::new(NoopHostBridge),
    );

    // 1. 启动后台服务与显式 start_mcp 均须被 CorePolicy 拦截
    start_background_services(&core);
    assert!(start_mcp(&core).is_none(), "开发隔离态不得绑定 MCP 端口");
    let mcp = get_mcp_status(&core).unwrap();
    assert!(!mcp.running && mcp.port.is_none());

    // 2. 自动连接被策略禁止
    let err = neoserial_core::services::auto_connect::set_auto_connect(
        &core,
        "main",
        Some(AutoConnectParams {
            port: "COM99".into(),
            baud_rate: 115200,
            data_bits: DataBits::Eight,
            parity: Parity::None,
            stop_bits: 1,
            flow_control: FlowControl::None,
        }),
    )
    .expect_err("开发隔离态应拒绝开启自动连接");
    assert!(err.contains("禁用"), "实际错误: {err}");

    // 3. 写入设置、发送历史、快捷指令序列：全部仅落盘在 dev_dir，且发强类型领域事件
    rt.block_on(async {
        let updated = neoserial_core::services::config::patch_settings(
            Arc::clone(&core),
            serde_json::json!({ "ui": { "ring_buffer_capacity": 2500 } }),
        )
        .await
        .expect("patch_settings 应成功");
        assert_eq!(updated.ui.ring_buffer_capacity, 2500);

        let hist = neoserial_core::services::command_index::send_history_push(
            Arc::clone(&core),
            "AT+CSQ".into(),
        )
        .await
        .expect("send_history_push 应成功");
        assert_eq!(hist, vec!["AT+CSQ".to_string()]);

        neoserial_core::services::sequence::save_sequence_auto(
            Arc::clone(&core),
            "main".into(),
            vec![serde_json::json!({ "id": "quick_commands", "pages": [] })],
        )
        .await
        .expect("save_sequence_auto 应成功");
    });

    assert!(dev_dir.join("settings.json").exists());
    assert!(dev_dir.join("send-history.json").exists());
    assert!(dev_dir.join("sequence.json").exists());
    assert!(!dev_dir.join("mcp-registry.dev.json").exists());

    // 校验强类型事件全部送达，无 JSON 字符串事件名
    let mut saw_settings = false;
    let mut saw_history = false;
    let mut saw_sequence = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            CoreEvent::Global(GlobalEvent::SettingsChanged) => saw_settings = true,
            CoreEvent::Global(GlobalEvent::SendHistoryChanged(items)) => {
                assert_eq!(items, vec!["AT+CSQ".to_string()]);
                saw_history = true;
            }
            CoreEvent::Global(GlobalEvent::SequenceChanged { source }) => {
                assert_eq!(source, "main");
                saw_sequence = true;
            }
            _ => {}
        }
    }
    assert!(saw_settings && saw_history && saw_sequence);

    // 4. 正式哨兵目录绝对未被修改
    let formal_entries: Vec<String> = fs::read_dir(&formal_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(formal_entries, vec!["sentinel.txt".to_string()]);
    assert_eq!(
        fs::read(formal_dir.join("sentinel.txt")).unwrap(),
        b"formal-untouched"
    );

    cleanup_and_shutdown(&core);
}
