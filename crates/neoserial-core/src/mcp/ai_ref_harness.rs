//! Child process for tests/browser/log-ai-ref.mjs. Only stdin can change the
//! fixture. The ephemeral HTTP listener is the application's real MCP router.
use std::io::{self, BufRead, Write};
use std::sync::Arc;

use serde_json::{json, Value};

use super::protocol_tests::spawn_test_endpoint_with;
use super::state::test_support::{fake_connection, test_shared};
use crate::buffer::log_line::{Dir, LogLine};
use crate::buffer::rx_history::RxHistory;
use crate::connection::new_connection_id;

const PORT: &str = "COM-ai-ref-fixture";
const CAPACITY: usize = 110;

fn bytes(label: &str, seq: u64) -> Vec<u8> {
    let prefix = format!("{label}-row-{seq:03}");
    match seq {
        1..=80 => {
            let mut bytes = prefix.into_bytes();
            bytes.resize(2048, b'x');
            bytes
        }
        81 => format!("{} +CME ERROR: 13", "x".repeat(4096)).into_bytes(),
        82 => "设备上线".as_bytes().to_vec(),
        83 => encoding_rs::GBK.encode("设备离线").0.into_owned(),
        84 | 87 | 88 | 92 => format!("{prefix} visible").into_bytes(),
        _ => prefix.into_bytes(),
    }
}

fn line(raw: Vec<u8>, seq: u64) -> LogLine {
    LogLine::new("12:00:00.000".into(), Dir::Rx, raw, &[], seq)
}

fn reply(message: Value) {
    println!("AI_REF_FIXTURE {message}");
    io::stdout().flush().unwrap();
}

#[tokio::test]
#[ignore = "driven by node tests/browser/log-ai-ref.mjs"]
async fn serve_browser_fixture() {
    if std::env::var("NEOSERIAL_AI_REF_FIXTURE").as_deref() != Ok("1") {
        return;
    }
    let shared = test_shared();
    let port = spawn_test_endpoint_with(shared.clone()).await;
    tokio::task::spawn_blocking(move || {
        reply(json!({ "port": port }));
        let mut writes = None;
        for command in io::stdin().lock().lines() {
            let command = command.unwrap();
            let (op, arg) = command.split_once(' ').expect("command and argument");
            match op {
                "connect" => {
                    assert!(matches!(arg, "A" | "B" | "restart"));
                    let (mut handle, receiver) = fake_connection(PORT);
                    writes = Some(receiver);
                    let history = Arc::new(RxHistory::with_conn_id(CAPACITY, new_connection_id()));
                    handle.rx_history = history.clone();
                    if let Some(old) = shared
                        .connections
                        .lock()
                        .unwrap()
                        .insert(PORT.into(), handle)
                    {
                        old.rx_history.close();
                    }
                    let rows = history.push_many(
                        Dir::Rx,
                        (1..=CAPACITY as u64)
                            .map(|seq| line(bytes(arg, seq), seq))
                            .collect(),
                    );
                    reply(json!({
                        "port": PORT, "id": history.conn_id().unwrap(),
                        "rows": rows.iter().map(Arc::as_ref).collect::<Vec<_>>(),
                    }));
                }
                "append" => {
                    let count = arg.parse::<u64>().unwrap();
                    assert!((1..=CAPACITY as u64).contains(&count));
                    let history = shared.connections.lock().unwrap()[PORT].rx_history.clone();
                    let latest = history.latest_seq();
                    for seq in latest + 1..=latest + count {
                        history.push(Dir::Rx, line(b"new fixture row".to_vec(), seq));
                    }
                    reply(
                        json!({ "oldest": history.oldest_seq(), "latest": history.latest_seq() }),
                    );
                }
                _ => panic!("unknown fixture command"),
            }
            assert!(
                writes.as_ref().unwrap().is_empty(),
                "read-only test wrote to a connection"
            );
        }
    })
    .await
    .unwrap();
}
