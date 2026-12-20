use super::state::test_support::{fake_connection, test_shared};
use super::tools::{send, send_and_read, wait_for, WaitForReq};
use crate::buffer::log_line::{Dir, LogLine};
use serde_json::{json, Value};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn line(dir: Dir, text: &str) -> LogLine {
    LogLine::new("00:00:00.000".into(), dir, text.as_bytes().to_vec(), &[], 0)
}

fn request(extra: Value) -> WaitForReq {
    let mut args = json!({"port":"COM1", "timeout_ms":1000, "expect":["OK"]});
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(args).unwrap()
}

#[tokio::test]
async fn wait_only_reports_gaps_that_overtake_the_scan_cursor() {
    use crate::buffer::rx_history::RxHistory;
    use std::sync::Arc;

    for skip_unread in [false, true] {
        let shared = test_shared();
        let (mut handle, _writes) = fake_connection("COM1");
        let history = Arc::new(RxHistory::new(2));
        handle.rx_history = history.clone();
        shared
            .connections
            .lock()
            .unwrap()
            .insert("COM1".into(), handle);
        history.push_many(Dir::Rx, vec![line(Dir::Rx, "1"), line(Dir::Rx, "2")]);
        let wait = wait_for(
            &shared,
            request(json!({"since_seq":0, "expect":["RDY"]})),
            None,
        );
        tokio::pin!(wait);
        // 手动 poll 到 Pending，确保本批已经扫描完，再让生产者淘汰记录。
        tokio::select! {
            biased;
            _ = &mut wait => panic!("首批不应命中"),
            _ = std::future::ready(()) => {},
        }
        if skip_unread {
            history.push(Dir::Rx, line(Dir::Rx, "unread"));
        }
        history.push_many(Dir::Rx, vec![line(Dir::Rx, "3"), line(Dir::Rx, "4")]);
        tokio::select! {
            biased;
            _ = &mut wait => panic!("第二批不应命中"),
            _ = std::future::ready(()) => {},
        }
        history.push(Dir::Rx, line(Dir::Rx, "RDY"));
        let result = wait.await.unwrap();
        assert!(result.matched && !result.truncated);
        assert_eq!(result.dropped, skip_unread);
        assert_eq!(result.lines.len(), 5);
    }
}

#[tokio::test]
async fn send_tools_reject_stopped_or_reader_closed_handles_before_enqueue() {
    for reader_closed in [false, true] {
        let shared = test_shared();
        let (handle, writes) = fake_connection("COM1");
        if reader_closed {
            handle.rx_history.close();
        } else {
            handle
                .running
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        shared
            .connections
            .lock()
            .unwrap()
            .insert("COM1".into(), handle);
        let req = serde_json::from_value(json!({"port":"COM1","text":"AT"})).unwrap();
        assert_eq!(send(&shared, req).err().unwrap().error, "端口 COM1 未连接");
        let req = serde_json::from_value(json!({
            "port":"COM1","text":"AT","expect":["OK"],"timeout_ms":50
        }))
        .unwrap();
        assert_eq!(
            send_and_read(&shared, req, None).await.err().unwrap().error,
            "端口 COM1 未连接"
        );
        assert!(matches!(
            writes.try_recv(),
            Err(crossbeam_channel::TryRecvError::Empty)
        ));
    }
}

#[tokio::test]
async fn hex_wait_reports_evicted_history_separately_from_output_truncation() {
    use crate::buffer::rx_history::RxHistory;
    use std::sync::Arc;

    let shared = test_shared();
    let (mut handle, writes) = fake_connection("COM1");
    handle.rx_history = Arc::new(RxHistory::new(2));
    let history = handle.rx_history.clone();
    shared
        .connections
        .lock()
        .unwrap()
        .insert("COM1".into(), handle);
    history.push(Dir::Rx, line(Dir::Rx, "evicted"));
    history.push(Dir::Tx, line(Dir::Tx, "outgoing"));
    let binary = LogLine::new("00:00:00.125".into(), Dir::Rx, vec![0xaa, 0x55], &[], 7);
    let hex_text = binary.hex();
    history.push(Dir::Rx, binary);
    let r = wait_for(
        &shared,
        request(json!({
            "expect":["aa55"], "is_hex":true, "max_lines":1, "since_seq":0
        })),
        None,
    )
    .await
    .unwrap();
    assert!(r.matched && r.dropped && !r.truncated);
    assert_eq!(r.lines[0].index, 7);
    assert_eq!(r.matched_line.as_ref(), Some(&hex_text));
    assert!(writes.try_recv().is_err());
}

#[tokio::test]
async fn wait_for_keeps_tail_and_stops_at_match_even_when_closed() {
    let shared = test_shared();
    let (handle, _rx) = fake_connection("COM1");
    let history = handle.rx_history.clone();
    shared
        .connections
        .lock()
        .unwrap()
        .insert("COM1".into(), handle);
    history.push(Dir::Tx, line(Dir::Tx, "OK"));
    history.push_many(
        Dir::Rx,
        ["boot", "line2", "OK", "+URC"]
            .map(|s| line(Dir::Rx, s))
            .to_vec(),
    );
    history.close();

    let r = wait_for(
        &shared,
        request(json!({"since_seq":0,"max_lines":2,"expect":["OK","K"]})),
        None,
    )
    .await
    .unwrap();
    assert!(r.ok && r.matched && r.truncated && !r.dropped);
    assert_eq!(r.lines.iter().map(|l| l.seq).collect::<Vec<_>>(), [3, 4]);
    assert_eq!((r.seq1, r.matched_seq), (4, Some(4)));
    assert_eq!(r.matched_pattern.as_deref(), Some("OK"));
    let r = wait_for(
        &shared,
        request(json!({"since_seq":4,"expect":["+URC"]})),
        None,
    )
    .await
    .unwrap();
    assert_eq!((r.seq1, r.matched_line.as_deref()), (5, Some("+URC")));
    let end = wait_for(&shared, request(json!({"since_seq":5})), None)
        .await
        .unwrap();
    assert!(!end.ok && !end.timed_out && end.disconnected == Some(true));
}

#[tokio::test]
async fn wait_for_timeout_and_cancellation_keep_a_resumable_cursor() {
    let shared = test_shared();
    let (handle, _rx) = fake_connection("COM1");
    let history = handle.rx_history.clone();
    shared
        .connections
        .lock()
        .unwrap()
        .insert("COM1".into(), handle);
    let seq = history.push(Dir::Rx, line(Dir::Rx, "OK")).seq;
    let timed = wait_for(&shared, request(json!({"timeout_ms":50})), None)
        .await
        .unwrap();
    assert!(timed.ok && !timed.matched && timed.timed_out);
    assert_eq!((timed.seq0, timed.seq1), (seq, seq));
    let ct = CancellationToken::new();
    let wait = wait_for(&shared, request(json!({})), Some(&ct));
    let (result, ()) = tokio::join!(wait, async {
        tokio::task::yield_now().await;
        history.push(Dir::Rx, line(Dir::Rx, "noise"));
        ct.cancel();
    });
    let r = result.unwrap();
    assert!(!r.ok && r.cancelled == Some(true) && r.retryable == Some(true));
    assert_eq!(r.seq1, seq + 1);
}

#[tokio::test]
async fn sent_commands_get_immediate_reply_and_leave_following_urc_available() {
    for expect in [false, true] {
        let shared = test_shared();
        let (handle, rx) = fake_connection("COM1");
        let history = handle.rx_history.clone();
        history.push(Dir::Tx, line(Dir::Tx, "previous command"));
        let previous_ok = history.push(Dir::Rx, line(Dir::Rx, "OK")).seq;
        shared
            .connections
            .lock()
            .unwrap()
            .insert("COM1".into(), handle);
        let mut args = json!({"port":"COM1", "text":"AT", "timeout_ms":80});
        if expect {
            args["expect"] = json!(["OK"]);
        }
        let device = std::thread::spawn(move || {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            history.push_many(Dir::Rx, vec![line(Dir::Rx, "OK"), line(Dir::Rx, "+URC")]);
        });
        let r = send_and_read(&shared, serde_json::from_value(args).unwrap(), None)
            .await
            .unwrap();
        device.join().unwrap();
        assert_eq!(r.seq0, previous_ok);
        if expect {
            assert_eq!(r.matched, Some(true));
            assert_eq!(r.responses, ["OK"]);
            assert!(!r.timed_out);
            assert_eq!(r.seq1, previous_ok + 1);
            let next = wait_for(
                &shared,
                request(json!({"since_seq":r.seq1, "expect":["+URC"]})),
                None,
            )
            .await
            .unwrap();
            assert_eq!(next.matched_seq, Some(previous_ok + 2));
        } else {
            assert_eq!(r.responses, ["OK", "+URC"]);
            assert!(r.timed_out);
            assert!(serde_json::to_value(r).unwrap().get("matched").is_none());
        }
    }
}

#[tokio::test]
async fn total_timeout_ends_during_a_continuous_stream() {
    let shared = test_shared();
    let (handle, _rx) = fake_connection("COM1");
    let history = handle.rx_history.clone();
    shared
        .connections
        .lock()
        .unwrap()
        .insert("COM1".into(), handle);
    let args = json!({"port":"COM1", "text":"AT", "timeout_ms":80, "expect":["DONE"]});
    let run = send_and_read(&shared, serde_json::from_value(args).unwrap(), None);
    let feeder = async {
        loop {
            history.push(Dir::Rx, line(Dir::Rx, "tick"));
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
    };
    // 首次 poll 先让工具完成入队，再开始投喂；看门狗只防止退化为静默超时。
    let response = tokio::select! {
        biased;
        result = run => result.unwrap(),
        _ = feeder => unreachable!(),
        _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("心跳刷新了总超时"),
    };
    assert!(response.sent && response.ok && response.timed_out);
    assert_eq!(response.matched, Some(false));
    assert!(!response.responses.is_empty());
}

#[tokio::test]
async fn expect_preserves_evidence_on_post_send_cancel_and_close() {
    for cancel in [false, true] {
        let shared = test_shared();
        let (handle, writes) = fake_connection("COM1");
        let history = handle.rx_history.clone();
        shared
            .connections
            .lock()
            .unwrap()
            .insert("COM1".into(), handle);
        let args = json!({"port":"COM1", "text":"AT", "timeout_ms":5000, "expect":["OK"]});
        let ct = CancellationToken::new();
        let response = send_and_read(&shared, serde_json::from_value(args).unwrap(), Some(&ct));
        tokio::pin!(response);
        // 首次 poll 同步完成入队并开始等待，让终止条件确定地发生在入队之后。
        tokio::select! {
            biased;
            _ = &mut response => panic!("无输入时提前结束等待"),
            _ = std::future::ready(()) => {},
        }
        assert!(writes.try_recv().is_ok());
        history.push(Dir::Rx, line(Dir::Rx, "partial"));
        if cancel {
            ct.cancel();
        } else {
            history.close();
        }
        let r = response.await.unwrap();
        assert!(r.sent && !r.ok && !r.timed_out);
        assert_eq!(r.responses, ["partial"]);
        assert_eq!(r.matched, Some(false));
        assert_eq!(r.retryable, Some(false));
        assert_eq!(r.cancelled, cancel.then_some(true));
        assert_eq!(r.disconnected, (!cancel).then_some(true));
        assert!(writes.try_recv().is_err());
    }
}
