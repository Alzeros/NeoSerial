use std::collections::VecDeque;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::{sleep_until, Instant};
use tokio_util::sync::CancellationToken;

use super::matcher::ExpectMatcher;
use super::state::McpShared;
use super::tools::{ErrorResp, HistoryLine};
use crate::buffer::log_line::{Dir, LogLine};
use crate::buffer::rx_history::RxHistory;

pub(super) struct Condition {
    matcher: ExpectMatcher,
    timeout: Duration,
}

pub(super) enum WaitEnd {
    Matched(String),
    Cancelled,
    Closed,
    TimedOut,
}

pub(super) struct Outcome {
    pub end: WaitEnd,
    pub seq1: u64,
    pub elapsed_ms: u64,
    pub dropped: bool,
}

impl Condition {
    pub(super) fn compile(
        patterns: &[String],
        timeout_ms: u64,
        regex: bool,
        case_sensitive: bool,
        is_hex: bool,
    ) -> Result<Self, ErrorResp> {
        if timeout_ms > 600_000 {
            return Err(ErrorResp::new("timeout_ms 超过总等待上限 600000 毫秒"));
        }
        Ok(Self {
            matcher: ExpectMatcher::compile(patterns, regex, case_sensitive, is_hex)
                .map_err(ErrorResp::new)?,
            timeout: Duration::from_millis(timeout_ms.max(50)),
        })
    }

    pub(super) async fn read(
        &self,
        history: &RxHistory,
        seq0: u64,
        ct: &CancellationToken,
        mut collect: impl FnMut(u64, &LogLine),
    ) -> Outcome {
        let start = Instant::now();
        let deadline = start + self.timeout;
        let mut cursor = seq0;
        let mut dropped = false;
        let end = 'wait: loop {
            let notified = history.notify().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let snap = history.since_snapshot(cursor);
            dropped |= snap
                .oldest_seq
                .is_some_and(|oldest| oldest > cursor.saturating_add(1));
            for (seq, dir, line) in snap.rows {
                cursor = seq;
                if dir == Dir::Rx {
                    collect(seq, &line);
                    if let Some(pattern) = self.matcher.find_match(&line) {
                        break 'wait WaitEnd::Matched(pattern.to_owned());
                    }
                }
            }
            // 扫完与关闭标志同一快照内的行，才可判断断连或超时。
            if ct.is_cancelled() {
                break WaitEnd::Cancelled;
            }
            if snap.closed {
                break WaitEnd::Closed;
            }
            if Instant::now() >= deadline {
                break WaitEnd::TimedOut;
            }
            tokio::select! {
                _ = notified => {},
                _ = ct.cancelled() => {},
                _ = sleep_until(deadline) => {},
            }
        };
        Outcome {
            end,
            seq1: cursor,
            elapsed_ms: start.elapsed().as_millis() as u64,
            dropped,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitForReq {
    pub port: String,
    pub expect: Vec<String>,
    pub timeout_ms: u64,
    pub since_seq: Option<u64>,
    pub regex: Option<bool>,
    pub case_sensitive: Option<bool>,
    pub is_hex: Option<bool>,
    pub max_lines: Option<usize>,
}

#[derive(Serialize)]
pub struct WaitForResp {
    pub ok: bool,
    pub matched: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_line: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_seq: Option<u64>,
    pub lines: Vec<HistoryLine>,
    pub timed_out: bool,
    pub truncated: bool,
    pub dropped: bool,
    pub seq0: u64,
    pub seq1: u64,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disconnected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub async fn wait_for(
    shared: &McpShared,
    req: WaitForReq,
    ct: Option<&CancellationToken>,
) -> Result<WaitForResp, ErrorResp> {
    let is_hex = req.is_hex.unwrap_or(false);
    let condition = Condition::compile(
        &req.expect,
        req.timeout_ms,
        req.regex.unwrap_or(false),
        req.case_sensitive.unwrap_or(true),
        is_hex,
    )?;
    let max_lines = req.max_lines.unwrap_or(500);
    if !(1..=2000).contains(&max_lines) {
        return Err(ErrorResp::new("max_lines 须在 1 到 2000 之间"));
    }
    let history = shared
        .connections
        .lock()
        .map_err(|e| ErrorResp::new(e.to_string()))?
        .get(&req.port)
        .map(|h| h.rx_history.clone())
        .ok_or_else(|| ErrorResp::new(format!("端口 {} 未连接", req.port)))?;
    let seq0 = match req.since_seq {
        Some(cursor) => cursor,
        None => history
            .open_cursor()
            .ok_or_else(|| ErrorResp::new(format!("端口 {} 未连接", req.port)))?,
    };
    let ct = ct.cloned().unwrap_or_default();
    let mut tail = VecDeque::new();
    let mut truncated = false;
    let outcome = condition
        .read(&history, seq0, &ct, |seq, line| {
            if tail.len() == max_lines {
                tail.pop_front();
                truncated = true;
            }
            tail.push_back(HistoryLine::from_record(seq, Dir::Rx, line, is_hex));
        })
        .await;
    let cancelled = matches!(outcome.end, WaitEnd::Cancelled);
    let closed = matches!(outcome.end, WaitEnd::Closed);
    let timed_out = matches!(outcome.end, WaitEnd::TimedOut);
    let matched_pattern = match outcome.end {
        WaitEnd::Matched(pattern) => Some(pattern),
        _ => None,
    };
    let matched = matched_pattern.is_some();
    Ok(WaitForResp {
        ok: !cancelled && !closed,
        matched,
        matched_pattern,
        matched_line: tail.back().filter(|_| matched).map(|l| l.text.clone()),
        matched_seq: matched.then_some(outcome.seq1),
        lines: tail.into(),
        timed_out,
        truncated,
        dropped: outcome.dropped,
        seq0,
        seq1: outcome.seq1,
        elapsed_ms: outcome.elapsed_ms,
        disconnected: closed.then_some(true),
        cancelled: cancelled.then_some(true),
        retryable: cancelled.then_some(true),
        error: if cancelled {
            Some(format!("等待已取消，可用 since_seq={} 续等", outcome.seq1))
        } else if closed {
            Some(format!("等待期间端口 {} 已断开", req.port))
        } else {
            None
        },
    })
}
