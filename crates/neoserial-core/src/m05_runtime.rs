use crate::connection::WriteCommand;
use crate::services::{command_index::*, sequence::*};
use crate::ui_logic::scripts::Page;
use crate::{
    AppCore, ChannelEventSink, CoreEvent, CorePolicy, GlobalEvent, NoopHostBridge, StoragePaths,
    WindowEvent,
};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn harness() -> (Arc<AppCore>, async_channel::Receiver<CoreEvent>) {
    let (sink, rx) = ChannelEventSink::unbounded();
    let path = std::env::temp_dir().join(format!(
        "neoserial-m05-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir(&path).unwrap();
    let core = AppCore::new(
        StoragePaths::isolated(path),
        CorePolicy::dev_isolated(),
        tokio::runtime::Handle::current(),
        sink,
        Arc::new(NoopHostBridge),
    );
    (core, rx)
}

#[tokio::test]
async fn sequence_bytes_progress_stop_and_window_routing() {
    let (core, events) = harness();
    let (handle, writes) = crate::mcp::state::test_support::fake_connection("COM101");
    *handle.window_label.write().unwrap() = "win-1".into();
    let (other, other_writes) = crate::mcp::state::test_support::fake_connection("COM102");
    core.connections
        .lock()
        .unwrap()
        .extend([("COM101".into(), handle), ("COM102".into(), other)]);
    let mut page = Page::new(0);
    page.commands[0].command = "AT".into();
    page.commands[2].command = "41 00 FF".into();
    page.commands[2].hex = true;
    page.commands[2].enter = false;
    let port = Some("COM101".to_string());
    sequence_run(&core, page.runnable().unwrap(), 2, 1, port.clone()).unwrap();
    let mut progress = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        if let CoreEvent::Window { label, event } = event {
            assert_eq!(label, "win-1");
            match event {
                WindowEvent::SequenceProgress(p) => {
                    progress.push((p.row, p.round, p.sent, p.planned))
                }
                WindowEvent::SequenceDone(d) => {
                    assert!(!d.aborted);
                    break;
                }
                _ => {}
            }
        }
    }
    assert_eq!(
        progress,
        [(1, 1, 1, 4), (3, 1, 2, 4), (1, 2, 3, 4), (3, 2, 4, 4)]
    );
    for expected in [
        b"AT\r\n".as_slice(),
        &[65, 0, 255],
        b"AT\r\n",
        &[65, 0, 255],
    ] {
        let WriteCommand::SendSilent(data) = writes.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(data, expected);
    }
    assert!(other_writes.is_empty());
    page.commands[0].delay_ms = 60_000;
    sequence_run(&core, page.runnable().unwrap(), 1, 0, port.clone()).unwrap();
    writes.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!sequence_abort_run(&core.sequences, "COM101", Some(0)));
    assert!(sequence_get_state(&core.sequences, "COM101").0);
    assert!(sequence_run(&core, page.runnable().unwrap(), 1, 0, port.clone()).is_err());
    sequence_stop(&core, port).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::Window {
                event: WindowEvent::SequenceDone(done),
                ..
            } = events.recv().await.unwrap()
            {
                assert!(done.aborted);
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(writes.is_empty());
    assert_eq!(
        sequence_get_state(&core.sequences, "COM101"),
        (false, false, 0, 10)
    );
    std::fs::remove_dir_all(&core.paths.config_dir).unwrap();
}

#[tokio::test]
async fn manual_refresh_and_history_broadcast_use_isolated_storage() {
    use axum::{
        http::{HeaderMap, StatusCode},
        routing::get,
        Router,
    };
    let (core, events) = harness();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app=Router::new()
        .route("/api/v1/commands/documents",get(|headers:HeaderMap|async move{
            if headers["x-api-key"]!="local-test"{return Err(StatusCode::UNAUTHORIZED)}
            Ok(json!([{"id":9,"title":"调试手册","cmd_status":"done","cmd_count":1,"updated_at":"v1"}]).to_string())
        }))
        .route("/api/v1/commands",get(||async{json!({"total":1,"items":[{"id":3,"document_id":9,"command":"AT+CSQ"}]}).to_string()}));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let first = command_index_refresh(core.clone(), base.clone(), "local-test".into())
        .await
        .unwrap();
    assert_eq!(
        (first.doc_count, first.cmd_count, first.refreshed),
        (1, 1, 1)
    );
    assert!(matches!(
        events.try_recv().unwrap(),
        CoreEvent::Global(GlobalEvent::CommandIndexChanged)
    ));
    let single = command_index_refresh_doc(core.clone(), base.clone(), "local-test".into(), 9)
        .await
        .unwrap();
    assert_eq!(single.cmd_count, 1);
    assert!(matches!(
        events.try_recv().unwrap(),
        CoreEvent::Global(GlobalEvent::CommandIndexChanged)
    ));
    let error = command_index_refresh(core.clone(), base, "wrong".into())
        .await
        .err()
        .unwrap();
    assert!(error.contains("API Key"));
    let cache = command_index_load(core.clone()).await.unwrap();
    assert_eq!(cache.commands[0].command, "AT+CSQ");
    assert!(!std::fs::read_to_string(core.paths.command_index_file())
        .unwrap()
        .contains("local-test"));
    for cmd in ["AT", "AT+CSQ", "AT"] {
        send_history_push(core.clone(), cmd.into()).await.unwrap();
        assert!(
            matches!(events.try_recv().unwrap(),CoreEvent::Global(GlobalEvent::SendHistoryChanged(items)) if items[0]==cmd)
        );
    }
    assert_eq!(send_history_load(&core).unwrap(), ["AT", "AT+CSQ"]);
    assert_eq!(
        send_history_remove(core.clone(), "AT".into())
            .await
            .unwrap(),
        ["AT+CSQ"]
    );
    send_history_clear(core.clone()).await.unwrap();
    assert!(send_history_load(&core).unwrap().is_empty());
    server.abort();
    std::fs::remove_dir_all(&core.paths.config_dir).unwrap();
}
