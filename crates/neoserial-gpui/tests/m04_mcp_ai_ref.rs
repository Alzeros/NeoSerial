//! M04 端到端集成测试：隔离态 MCP HTTP 服务 + 21 工具握手 + 复制 AI 引用闭环 + MCP 活动与调用日志事件。
//!
//! 严格维持正式目录隔离：
//! - 仅通过 `DevProfile::with_isolated_mcp_test()` 在临时开发根写 `mcp-registry.dev.json`；
//! - 由系统分配临时回环端口，不读取或修改正式版端口配置。

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use neoserial_core::buffer::log_line::{Dir, LogLine};
use neoserial_core::buffer::rx_history::RxHistory;
use neoserial_core::config::settings::FlowControl;
use neoserial_core::connection::{ConnectionHandle, WriteCommand, detached_label};
use neoserial_core::mcp::diagnostics::check_mcp_connection;
use neoserial_core::policy::tray::ConnPolicy;
use neoserial_core::services::connection::{
    attach_mcp_connection, get_mcp_only_connections, get_window_conn_state, get_window_history,
    release_window_connections, validate_ai_log_ref,
};
use neoserial_core::services::mcp_log::{clear_mcp_call_log, get_mcp_activity, get_mcp_call_log};
use neoserial_core::ui_logic::ai_log_ref::{
    AiLogMode, format_ai_log_ref, resolve_ai_log_selection, snapshot_ai_log_ref,
};
use neoserial_core::ui_logic::log_backfill::WindowLogBackfill;
use neoserial_core::ui_logic::log_retention::{LogLimits, RetainedLogLine};
use neoserial_core::ui_logic::mcp_activity::{
    ActivityTone, accept_activity_snapshot, activity_summary,
};
use neoserial_core::{
    AppCore, ChannelEventSink, CoreEvent, GlobalEvent, NoopHostBridge, WindowEvent,
    cleanup_and_shutdown, get_mcp_status, start_background_services,
};
use neoserial_gpui::DevProfile;

struct TempSandbox(PathBuf);

impl TempSandbox {
    fn new(tag: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "neoserial-m04-{}-{stamp}-{tag}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn synthetic_mcp_connection(
    port: &str,
    conn_id: &str,
    baud: u32,
) -> (ConnectionHandle, crossbeam_channel::Receiver<WriteCommand>) {
    let (tx, rx) = crossbeam_channel::bounded::<WriteCommand>(32);
    let history = Arc::new(RxHistory::with_conn_id(1000, conn_id.to_string()));
    let samples = [
        (Dir::Tx, "10:00:00.001", b"AT+CSQ".as_slice()),
        (Dir::Rx, "10:00:00.015", b"+CSQ: 24,99".as_slice()),
        (Dir::Rx, "10:00:00.020", b"OK".as_slice()),
        (Dir::Rx, "10:00:00.120", b"ERROR: timeout".as_slice()),
        (Dir::Rx, "10:00:00.250", b"READY".as_slice()),
    ];

    for (idx, (dir, ts, raw)) in samples.iter().enumerate() {
        let line = LogLine::new(
            (*ts).to_string(),
            *dir,
            raw.to_vec(),
            &["ERROR".to_string()],
            (idx + 1) as u64,
        );
        history.push(*dir, line);
    }

    let handle = ConnectionHandle {
        running: Arc::new(AtomicBool::new(true)),
        tx_bytes: Arc::new(AtomicU64::new(6)),
        rx_bytes: Arc::new(AtomicU64::new(34)),
        write_tx: tx,
        // 预设为 true，便于无真实线程的虚拟连接在 cleanup_and_shutdown 时立即返回
        exit: Arc::new((Mutex::new(true), Condvar::new())),
        port: port.to_string(),
        baud,
        rx_history: history,
        window_label: Arc::new(RwLock::new(detached_label(port))),
        line_index: Arc::new(AtomicU64::new(samples.len() as u64)),
        mcp_origin: Arc::new(AtomicBool::new(true)),
        flow_control: FlowControl::None,
        status_port: None,
    };
    (handle, rx)
}

#[test]
fn m04_isolated_mcp_ai_log_ref_takeover_and_activity_end_to_end() {
    let sb = TempSandbox::new("mcp_e2e");
    let formal_dir = sb.0.join("formal-roaming").join("neoserial");
    let dev_dir = sb.0.join("dev-root");
    fs::create_dir_all(&formal_dir).unwrap();
    fs::write(formal_dir.join("sentinel.txt"), b"formal-untouched").unwrap();

    let dev = DevProfile::new_checked(
        &dev_dir.to_string_lossy(),
        &[formal_dir.to_string_lossy().to_string()],
    )
    .expect("独立开发目录应通过校验")
    .with_isolated_mcp_test();

    let paths = dev.storage_paths();
    let expected_reg = dev_dir.join("mcp-registry.dev.json");
    assert_eq!(paths.mcp_registry.as_deref(), Some(expected_reg.as_path()));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let (sink, rx) = ChannelEventSink::bounded(256);
    let core = AppCore::new(
        paths,
        dev.core_policy(),
        rt.handle().clone(),
        sink,
        Arc::new(NoopHostBridge),
    );

    // 与 AppHub 一样启动，配置中的正式端口保持原值。
    start_background_services(&core);
    let port = get_mcp_status(&core)
        .unwrap()
        .port
        .expect("隔离 MCP 服务应启动");
    assert_ne!(port, 0);
    assert_ne!(port, 34594);
    assert_eq!(core.settings.lock().unwrap().mcp.port, 34594);
    assert!(
        expected_reg.exists(),
        "隔离态 registry 文件应落在开发目录: {}",
        expected_reg.display()
    );

    // 1. 真实回环 HTTP 连接检测：校验 server/discover + 21 工具列表
    let check = rt
        .block_on(check_mcp_connection(&core))
        .expect("check_mcp_connection 应通过");
    assert_eq!(check.port, port);
    assert_eq!(check.server_name, "NeoSerial");
    assert_eq!(check.protocol_version, "2026-07-28");
    assert_eq!(check.tool_count, 21);

    // 2. 注入虚拟串口，走窗口实际使用的接管、历史和计数器路径。
    let (handle, _write_rx) = synthetic_mcp_connection("COM98", "m04-test-conn", 115200);
    {
        let mut conns = core.connections.lock().unwrap();
        conns.insert("COM98".to_string(), handle);
    }

    let mcp_only = get_mcp_only_connections(&core).unwrap();
    assert_eq!(mcp_only.len(), 1);
    assert_eq!(mcp_only[0].port, "COM98");
    assert_eq!(mcp_only[0].baud, 115200);

    let target = &mcp_only[0];
    let mut stale = target.clone();
    stale.conn_id = "previous-connection".to_owned();
    assert!(attach_mcp_connection(&core, "win-1", &stale).is_err());
    attach_mcp_connection(&core, "win-1", target).unwrap();
    assert!(attach_mcp_connection(&core, "win-2", target).is_err());
    assert!(get_mcp_only_connections(&core).unwrap().is_empty());
    assert!(!get_window_conn_state(&core, "win-2").unwrap().connected);
    let mut backfill = WindowLogBackfill::new();
    let limits = LogLimits::default();
    let state = match rx.try_recv().unwrap() {
        CoreEvent::Window {
            label,
            event: WindowEvent::ConnectionState(state),
        } => {
            assert_eq!(label, "win-1");
            state
        }
        other => panic!("应先通知目标窗口，实际收到 {other:?}"),
    };
    assert!(matches!(
        rx.try_recv(),
        Ok(CoreEvent::Global(GlobalEvent::McpConnectionsChanged))
    ));
    let req = backfill
        .on_connection_change(state, false, false, limits)
        .unwrap();
    assert_eq!(req.conn_id.as_deref(), Some("m04-test-conn"));
    let history = get_window_history(&core, &req.port, req.conn_id.as_deref()).unwrap();
    // 模拟回填时已收到最后一条实时记录，重叠的 seq 只能显示一次。
    backfill.receive(
        vec![RetainedLogLine::from_arc(history[4].clone())],
        false,
        limits,
    );
    let token = backfill
        .apply_history(
            &req,
            history.into_iter().map(RetainedLogLine::from_arc).collect(),
            limits,
        )
        .unwrap();
    let counters = get_window_conn_state(&core, "win-1").unwrap();
    backfill.apply_counters(token, &counters);
    assert_eq!((backfill.tx_bytes, backfill.rx_bytes), (6, 34));
    let retained = backfill.buffer.lines();
    assert_eq!(
        retained.iter().map(|l| l.seq).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );

    // 3. 从回填后的窗口缓存构造 AI 引用。
    let indexed_rows: Vec<_> = retained.iter().enumerate().skip(1).take(3).collect();
    let sel_rows: Vec<_> = indexed_rows.iter().map(|(_, line)| *line).collect();
    let resolved = resolve_ai_log_selection(
        &sel_rows,
        counters.port.as_deref(),
        counters.conn_id.as_deref(),
    )
    .unwrap();
    let mut markers = HashMap::new();
    markers.insert(3usize, "复现超时现场".to_string());
    let ai_ref = snapshot_ai_log_ref(
        resolved,
        &indexed_rows,
        AiLogMode::Ascii,
        &markers,
        |_, _| None,
    );
    let validation = validate_ai_log_ref(
        &core,
        &ai_ref.history.port,
        &ai_ref.history.conn_id,
        ai_ref.history.min_seq,
        ai_ref.history.max_seq,
    )
    .expect("validate_ai_log_ref 调用应成功");
    assert!(validation.ok, "校验应通过: {:?}", validation.error);
    assert_eq!(validation.oldest_seq, Some(1));
    assert_eq!(validation.latest_seq, Some(5));

    let prompt_text = format_ai_log_ref(&ai_ref);
    assert!(prompt_text.contains("\"port\":\"COM98\""));
    assert!(prompt_text.contains("\"expected_conn_id\":\"m04-test-conn\""));
    assert!(prompt_text.contains("复现超时现场"));
    let since_seq = ai_ref.history.min_seq - 1;
    let until_seq = ai_ref.history.max_seq;
    assert!(prompt_text.contains(&format!("\"since_seq\":{since_seq}")));
    assert!(prompt_text.contains(&format!("\"until_seq\":{until_seq}")));

    // 4. 直接执行引用生成的参数，不能在测试里另写一份。
    let args_text = prompt_text
        .split_once("search_history(")
        .unwrap()
        .1
        .split_once(")。")
        .unwrap()
        .0;
    let arguments: serde_json::Value = serde_json::from_str(args_text).unwrap();
    let tool_resp = rt.block_on(async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let resp = client
            .post(format!("http://127.0.0.1:{port}/mcp"))
            .header("Accept", "application/json, text/event-stream")
            .header("Mcp-Method", "tools/call")
            .header("Mcp-Name", "search_history")
            .header("Mcp-Protocol-Version", "2026-07-28")
            .json(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "tools/call",
                "params": {
                    "name": "search_history",
                    "arguments": arguments,
                    "_meta": {
                        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                        "io.modelcontextprotocol/clientCapabilities": {},
                        "io.modelcontextprotocol/clientInfo": { "name": "m04-test", "version": "0.1.0" }
                    }
                }
            }))
            .send()
            .await
            .expect("MCP tools/call 请求应成功");
        assert!(resp.status().is_success(), "HTTP 状态异常: {}", resp.status());
        resp.text().await.unwrap()
    });
    let message: serde_json::Value = serde_json::from_str(&tool_resp)
        .or_else(|_| {
            tool_resp
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .find_map(|data| {
                    serde_json::from_str::<serde_json::Value>(data)
                        .ok()
                        .filter(|v| v["id"] == 42)
                })
                .ok_or("没有 JSON-RPC 响应")
        })
        .unwrap();
    assert_eq!(message["id"], 42);
    let result = &message["result"]["structuredContent"];
    assert_eq!(result["ok"], true, "{message}");
    let rows = result["lines"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|line| line["seq"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [2, 3, 4]
    );
    assert_eq!(rows[0]["text"], "+CSQ: 24,99");
    assert_eq!(rows[2]["text"], "ERROR: timeout");

    // 5. 校验 MCP 调用日志、活动摘要纯逻辑与 ChannelEventSink 事件流
    let records = get_mcp_call_log(&core);
    assert!(
        records.iter().any(|r| r.tool == "search_history" && r.ok),
        "应记录 search_history 成功调用: {records:?}"
    );

    let act_state = get_mcp_activity(&core).unwrap();
    assert!(act_state.running);
    let snap = accept_activity_snapshot(None, act_state.activity);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let summary = activity_summary(&snap, Some("COM98"), now_ms);
    assert_eq!(summary.tone, ActivityTone::Idle);
    assert!(
        summary.text.contains("检索历史") || summary.text.contains("历史"),
        "活动摘要应展示近期检索历史，实际: {:?}",
        summary
    );

    let mut saw_mcp_call = false;
    let mut saw_mcp_activity = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            CoreEvent::Global(GlobalEvent::McpCall(rec)) if rec.tool == "search_history" => {
                saw_mcp_call = true;
            }
            CoreEvent::Global(GlobalEvent::McpActivity(_)) => {
                saw_mcp_activity = true;
            }
            _ => {}
        }
    }
    assert!(saw_mcp_call && saw_mcp_activity);

    // 清空 MCP 调用日志应同步清空并派发事件
    clear_mcp_call_log(&core).unwrap();
    assert!(get_mcp_call_log(&core).is_empty());
    let mut saw_cleared = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, CoreEvent::Global(GlobalEvent::McpCallLogCleared)) {
            saw_cleared = true;
        }
    }
    assert!(saw_cleared);

    // 6. 关窗归还原连接，再次接管保留相同历史。关闭服务后旧引用必须失效。
    release_window_connections(&core, "win-1", ConnPolicy::ReleaseGuiKeepAgent);
    assert!(!get_window_conn_state(&core, "win-1").unwrap().connected);
    assert_eq!(
        get_mcp_only_connections(&core).unwrap()[0].conn_id,
        target.conn_id
    );
    attach_mcp_connection(&core, "win-2", target).unwrap();
    assert_eq!(
        get_window_history(&core, &target.port, Some(&target.conn_id))
            .unwrap()
            .len(),
        5
    );
    cleanup_and_shutdown(&core);
    rt.shutdown_timeout(Duration::from_secs(2));
    assert!(!get_mcp_status(&core).unwrap().running);
    assert!(
        std::net::TcpStream::connect_timeout(
            &([127, 0, 0, 1], port).into(),
            Duration::from_millis(100)
        )
        .is_err()
    );
    assert!(
        !validate_ai_log_ref(&core, &target.port, &target.conn_id, 2, 4)
            .unwrap()
            .ok
    );
    let registry: serde_json::Value =
        serde_json::from_slice(&fs::read(&expected_reg).unwrap()).unwrap();
    assert_eq!(registry, serde_json::json!([]));

    let formal_entries: Vec<String> = fs::read_dir(&formal_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(formal_entries, vec!["sentinel.txt".to_string()]);
    assert_eq!(
        fs::read(formal_dir.join("sentinel.txt")).unwrap(),
        b"formal-untouched"
    );
}
