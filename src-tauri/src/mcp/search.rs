use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::buffer::log_line::{Dir, LogLine};
use crate::mcp::matcher::{CompiledPattern, MatchSpan};
use crate::mcp::state::McpShared;
use crate::mcp::tools::ErrorResp;
use crate::util::hex_fmt::format_hex_dump;
use serde::{Deserialize, Serialize};

const MAX_RETURNED_LINES: usize = 2000;
const MAX_RESPONSE_TEXT_BYTES: usize = 128 * 1024;
const MAX_LINE_TEXT_BYTES: usize = 2048;
const HEX_WINDOW_BYTES: usize = 600;

type Row = (u64, Dir, Arc<LogLine>);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchHistoryReq {
    pub port: String,
    #[serde(default, deserialize_with = "deserialize_expected_conn_id")]
    pub expected_conn_id: Option<String>,
    pub query: Option<String>,
    pub exclude: Option<String>,
    pub regex: Option<bool>,
    pub case_sensitive: Option<bool>,
    pub dir: Option<String>,
    pub errors_only: Option<bool>,
    pub since_seq: Option<u64>,
    pub until_seq: Option<u64>,
    pub context_lines: Option<usize>,
    pub order: Option<String>,
    pub max_matches: Option<usize>,
    pub is_hex: Option<bool>,
}

// Only omission opts into a port-only search. An explicit null is an invalid ID.
fn deserialize_expected_conn_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

#[derive(Debug, Serialize)]
pub struct SearchHistoryLine {
    pub dir: String,
    pub text: String,
    pub ts: String,
    pub ts_ms: u64,
    pub index: u64,
    pub seq: u64,
    pub matched: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_truncated: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct SearchHistoryResp {
    pub ok: bool,
    pub total_matches: usize,
    pub returned_matches: usize,
    pub truncated: bool,
    pub dropped: bool,
    pub oldest_seq: Option<u64>,
    pub latest_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_since_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_until_seq: Option<u64>,
    pub lines: Vec<SearchHistoryLine>,
}

pub fn search_history(
    shared: &McpShared,
    req: SearchHistoryReq,
) -> Result<SearchHistoryResp, ErrorResp> {
    let expected_id = req.expected_conn_id.as_deref();
    if expected_id == Some("") {
        return Err(ErrorResp::new("expected_conn_id 必须为非空字符串"));
    }
    let dir = match req
        .dir
        .as_deref()
        .unwrap_or("all")
        .to_ascii_lowercase()
        .as_str()
    {
        "all" => None,
        "rx" => Some(Dir::Rx),
        "tx" => Some(Dir::Tx),
        _ => return Err(ErrorResp::new("dir 必须为 all、rx 或 tx")),
    };
    let newest = match req
        .order
        .as_deref()
        .unwrap_or("newest")
        .to_ascii_lowercase()
        .as_str()
    {
        "newest" => true,
        "oldest" => false,
        _ => return Err(ErrorResp::new("order 必须为 newest 或 oldest")),
    };
    let context = req.context_lines.unwrap_or(0);
    let max_matches = req.max_matches.unwrap_or(50);
    if context > 20 {
        return Err(ErrorResp::new("context_lines 必须在 0 到 20 之间"));
    }
    if !(1..=500).contains(&max_matches) {
        return Err(ErrorResp::new("max_matches 必须在 1 到 500 之间"));
    }
    if matches!((req.since_seq, req.until_seq), (Some(since), Some(until)) if until <= since) {
        return Err(ErrorResp::new("until_seq 必须大于 since_seq"));
    }
    let is_hex = req.is_hex.unwrap_or(false);
    let compile = |pattern: &str| {
        CompiledPattern::compile(
            pattern,
            req.regex.unwrap_or(false),
            req.case_sensitive.unwrap_or(false),
            is_hex,
        )
        .map_err(ErrorResp::new)
    };
    let query = req.query.as_deref().map(compile).transpose()?;
    let exclude = req.exclude.as_deref().map(compile).transpose()?;
    let disconnected = || match expected_id {
        Some(_) => ErrorResp::new("AI 引用已失效：原连接已断开或更换，请重新复制引用"),
        None => ErrorResp::new(format!("端口 {} 未连接", req.port)),
    };
    let (history, running) = shared
        .connections
        .lock()
        .map_err(|_| ErrorResp::new("无法读取端口连接表"))?
        .get(&req.port)
        .map(|h| (Arc::clone(&h.rx_history), Arc::clone(&h.running)))
        .ok_or_else(disconnected)?;
    if expected_id.is_some_and(|id| history.conn_id() != Some(id)) {
        return Err(disconnected());
    }
    let snapshot = history.range_snapshot(req.since_seq, req.until_seq);
    if snapshot.closed || (expected_id.is_some() && !running.load(Ordering::SeqCst)) {
        return Err(disconnected());
    }
    let mut rows = snapshot.rows;
    if let Some(exclude) = exclude {
        rows.retain(|(_, _, line)| exclude.find_span(line).is_none());
    }

    let errors_only = req.errors_only.unwrap_or(false);
    let mut hits: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(idx, (_, direction, line))| {
            if dir.is_some_and(|d| d != *direction)
                || (errors_only && (*direction != Dir::Rx || !line.is_error))
            {
                return None;
            }
            let span = match &query {
                Some(pattern) => Some(pattern.find_span(line)?),
                None => None,
            };
            Some((idx, span))
        })
        .collect();
    if newest {
        hits.reverse();
    }
    let (lines, returned_matches) = select_page(&rows, &hits, context, max_matches, is_hex);
    let truncated = hits.len() > returned_matches;
    // Context can extend past another hit. Resume from the last admitted hit in scan order.
    let cursor = hits[..returned_matches]
        .last()
        .filter(|_| truncated)
        .map(|(idx, _)| rows[*idx].0);
    Ok(SearchHistoryResp {
        ok: true,
        total_matches: hits.len(),
        returned_matches,
        truncated,
        dropped: snapshot
            .oldest_seq
            .is_some_and(|o| o > req.since_seq.unwrap_or(0).saturating_add(1)),
        oldest_seq: snapshot.oldest_seq,
        latest_seq: snapshot.latest_seq,
        next_since_seq: cursor.filter(|_| !newest),
        next_until_seq: cursor
            .filter(|_| newest)
            .and_then(|s| s.checked_sub(1))
            .filter(|&s| s > 0),
        lines,
    })
}

fn select_page(
    rows: &[Row],
    hits: &[(usize, Option<MatchSpan>)],
    context: usize,
    max_matches: usize,
    is_hex: bool,
) -> (Vec<SearchHistoryLine>, usize) {
    let mut included = BTreeMap::<usize, SearchHistoryLine>::new();
    let mut text_bytes = 0;
    let mut returned_matches = 0;
    for (idx, span) in hits.iter().take(max_matches) {
        let window = idx.saturating_sub(context)..(idx + context + 1).min(rows.len());
        let mut pending = Vec::new();
        let mut next_bytes = text_bytes;
        let mut next_count = included.len();
        for i in window {
            let matched = i == *idx;
            if let Some(existing) = included.get(&i) {
                if !matched {
                    continue;
                }
                // A context row promoted to a hit may need a different long-line excerpt.
                next_bytes -= existing.text.len();
            } else {
                next_count += 1;
            }
            let (seq, dir, line) = &rows[i];
            let span = if matched { span.as_ref() } else { None };
            let (text, text_truncated) = render_text(line, is_hex, span);
            next_bytes += text.len();
            pending.push((
                i,
                SearchHistoryLine {
                    dir: match dir {
                        Dir::Rx => "rx",
                        Dir::Tx => "tx",
                    }
                    .into(),
                    text,
                    ts: line.ts.clone(),
                    ts_ms: line.ts_ms,
                    index: line.line_index,
                    seq: *seq,
                    matched,
                    text_truncated,
                },
            ));
        }
        // Even the first complete window fits: at most 41 rows of 2048 bytes each.
        if next_count > MAX_RETURNED_LINES || next_bytes > MAX_RESPONSE_TEXT_BYTES {
            break;
        }
        included.extend(pending);
        text_bytes = next_bytes;
        returned_matches += 1;
    }
    (included.into_values().collect(), returned_matches)
}

fn centered_window(len: usize, width: usize, span: Option<&MatchSpan>) -> Range<usize> {
    let center = span.map_or(0, |s| s.start + s.len() / 2);
    let start = center.saturating_sub(width / 2).min(len - width);
    start..start + width
}

fn render_text(line: &LogLine, is_hex: bool, span: Option<&MatchSpan>) -> (String, Option<bool>) {
    let (len, window, excerpt) = if is_hex {
        // The dump pads every 16-byte row to 49 characters, plus a newline between rows.
        if line.raw.len().div_ceil(16) <= (MAX_LINE_TEXT_BYTES + 1) / 50 {
            return (line.hex(), None);
        }
        let len = line.raw.len();
        let window = centered_window(len, HEX_WINDOW_BYTES, span);
        let excerpt = format_hex_dump(&line.raw[window.clone()]);
        (len, window, excerpt)
    } else {
        let len = line.ascii.len();
        if len <= MAX_LINE_TEXT_BYTES {
            return (line.ascii.clone(), None);
        }
        let mut window = centered_window(len, MAX_LINE_TEXT_BYTES - 6, span);
        // Reserve only the ellipses actually needed. LogLine::ascii contains printable ASCII.
        if window.start == 0 {
            window.end = MAX_LINE_TEXT_BYTES - 3;
        } else if window.end == len {
            window.start = len - (MAX_LINE_TEXT_BYTES - 3);
        }
        let excerpt = line.ascii[window.clone()].to_owned();
        (len, window, excerpt)
    };
    let prefix = if window.start > 0 { "..." } else { "" };
    let suffix = if window.end < len { "..." } else { "" };
    (format!("{prefix}{excerpt}{suffix}"), Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::log_line::{Dir, LogLine};
    use crate::buffer::rx_history::RxHistory;
    use crate::mcp::state::test_support::{fake_connection, test_shared};
    use serde_json::{json, Value};
    use std::sync::Arc;

    fn fixture(capacity: usize) -> (Arc<McpShared>, Arc<RxHistory>) {
        let shared = test_shared();
        let (mut handle, _) = fake_connection("COM7");
        let history = Arc::new(RxHistory::new(capacity));
        handle.rx_history = history.clone();
        shared
            .connections
            .lock()
            .unwrap()
            .insert("COM7".into(), handle);
        (shared, history)
    }

    fn request(mut args: Value) -> SearchHistoryReq {
        args["port"] = json!("COM7");
        serde_json::from_value(args).unwrap()
    }

    fn push(history: &RxHistory, dir: Dir, raw: &[u8]) {
        let index = 100 + history.latest_seq();
        let mut line = LogLine::new(
            "00:00:00.123".into(),
            dir,
            raw.to_vec(),
            &["ERROR".into()],
            index,
        );
        line.ts_ms = 123;
        history.push(dir, line);
    }

    fn matches(resp: &SearchHistoryResp) -> Vec<u64> {
        let seqs: Vec<_> = resp
            .lines
            .iter()
            .filter(|l| l.matched)
            .map(|l| l.seq)
            .collect();
        assert_eq!(seqs.len(), resp.returned_matches);
        assert!(resp.lines.windows(2).all(|pair| pair[0].seq < pair[1].seq));
        assert!(resp.lines.len() <= 2000);
        assert!(resp.lines.iter().all(|l| l.text.len() <= 2048));
        assert!(resp.lines.iter().map(|l| l.text.len()).sum::<usize>() <= 128 * 1024);
        seqs
    }

    #[test]
    fn exclude_removes_noise_before_context_and_seq_bounds_clip_windows() {
        let (shared, history) = fixture(8);
        for (dir, text) in [
            (Dir::Rx, "outside"),
            (Dir::Tx, "AT"),
            (Dir::Rx, "heartbeat ERROR"),
            (Dir::Rx, "progress"),
            (Dir::Rx, "ERROR 42"),
            (Dir::Tx, "ERROR"),
            (Dir::Rx, "outside"),
        ] {
            push(&history, dir, text.as_bytes());
        }
        let page = search_history(
            &shared,
            request(json!({
                "query":"error", "exclude":"^heart", "regex":true, "dir":"RX", "errors_only":true,
                "context_lines":2, "since_seq":1, "until_seq":6
            })),
        )
        .unwrap();
        assert_eq!(matches(&page), [5]);
        assert_eq!(
            page.lines.iter().map(|l| l.seq).collect::<Vec<_>>(),
            [2, 4, 5, 6]
        );
        assert_eq!((&*page.lines[0].dir, &*page.lines[0].text), ("tx", "AT"));
        assert_eq!(
            (&*page.lines[0].ts, page.lines[0].ts_ms, page.lines[0].index),
            ("00:00:00.123", 123, 101)
        );
        assert!(!page.truncated);
        let line = serde_json::to_value(&page.lines[0]).unwrap();
        assert!(line.get("text_truncated").is_none());
    }

    #[test]
    fn adjacent_matches_resume_in_both_directions_even_when_already_shown_as_context() {
        let (shared, history) = fixture(8);
        for text in ["AT", "ERROR A", "ERROR B", "OK"] {
            push(&history, Dir::Rx, text.as_bytes());
        }
        for (order, first_seq, second_seq) in [("Oldest", 2, 3), ("NEWEST", 3, 2)] {
            let mut args =
                json!({"order":order, "context_lines":2, "max_matches":1, "errors_only":true});
            let first = search_history(&shared, request(args.clone())).unwrap();
            assert_eq!(first.total_matches, 2);
            assert_eq!(matches(&first), [first_seq]);
            assert_eq!(first.lines.len(), 4);
            assert!(first.truncated);
            if order == "Oldest" {
                assert_eq!(
                    (first.next_since_seq, first.next_until_seq),
                    (Some(2), None)
                );
                args["since_seq"] = json!(first.next_since_seq);
            } else {
                assert_eq!(
                    (first.next_since_seq, first.next_until_seq),
                    (None, Some(2))
                );
                args["until_seq"] = json!(first.next_until_seq);
            }
            let next = search_history(&shared, request(args)).unwrap();
            assert_eq!(matches(&next), [second_seq]);
            assert!(!next.truncated);
            assert_eq!((next.next_since_seq, next.next_until_seq), (None, None));
        }
    }

    #[test]
    fn byte_budget_charges_overlapping_windows_once_and_never_returns_a_partial_window() {
        let (shared, history) = fixture(100);
        for _ in 0..100 {
            push(&history, Dir::Rx, &[b'x'; 2048]);
        }
        for (order, expected_range) in [("oldest", 1..=62), ("newest", 39..=100)] {
            let page = search_history(
                &shared,
                request(json!({
                    "order":order, "context_lines":2, "max_matches":500
                })),
            )
            .unwrap();
            assert_eq!(page.total_matches, 100);
            assert_eq!(matches(&page), expected_range.collect::<Vec<_>>());
            assert_eq!(page.lines.len(), 64);
            assert!(page.truncated);
            assert_eq!(
                (page.next_since_seq, page.next_until_seq),
                if order == "oldest" {
                    (Some(62), None)
                } else {
                    (None, Some(38))
                }
            );
        }
    }

    #[test]
    fn line_budget_allows_only_whole_context_windows() {
        let (shared, history) = fixture(2200);
        for seq in 1..=2091 {
            let raw: &[u8] = if (seq - 1) % 41 == 20 { b"ERROR" } else { b"." };
            push(&history, Dir::Rx, raw);
        }
        let page = search_history(
            &shared,
            request(json!({
                "order":"oldest","errors_only":true,"context_lines":20,"max_matches":500
            })),
        )
        .unwrap();
        assert_eq!(matches(&page).len(), 48);
        assert_eq!(page.lines.len(), 48 * 41);
        assert_eq!(page.total_matches, 51);
        assert_eq!(page.next_since_seq, Some(48 * 41 - 20));
        assert!(page.truncated);
    }

    #[test]
    fn long_text_and_hex_tail_matches_survive_clipping_and_pagination() {
        for hex in [false, true] {
            let (shared, history) = fixture(4);
            let mut bytes = vec![b'x'; 32 * 1024];
            bytes.extend_from_slice(if hex { b"\xAA\xBB" } else { b"ERROR" });
            for _ in 0..2 {
                push(&history, Dir::Rx, &bytes);
            }
            let mut args = json!({"order":"oldest", "is_hex":hex, "context_lines":1,
                "query":if hex {"aa bb$"} else {"error$"}, "regex":true, "max_matches":1});
            let first = search_history(&shared, request(args.clone())).unwrap();
            assert_eq!(matches(&first), [1]);
            assert!(first.truncated);
            assert_eq!(first.next_since_seq, Some(1));
            let marker = if hex { "AA BB" } else { "ERROR" };
            assert!(first.lines[0].text.starts_with("..."));
            assert!(first.lines[0].text.contains(marker));
            assert_eq!(first.lines[0].text_truncated, Some(true));
            assert!(first.lines[1].text.ends_with("..."));
            args["since_seq"] = json!(1);
            let next = search_history(&shared, request(args.clone())).unwrap();
            assert_eq!(matches(&next), [2]);
            assert!(next.lines[0].text.contains(marker));
            assert!(!next.truncated);
            args["since_seq"] = json!(0);
            args["max_matches"] = json!(2);
            let merged = search_history(&shared, request(args)).unwrap();
            assert_eq!(matches(&merged), [1, 2]);
            assert!(merged.lines.iter().all(|l| l.text.contains(marker)));
        }
    }

    #[test]
    fn hex_dump_boundary_preserves_short_rows_and_caps_long_rows() {
        let (shared, history) = fixture(2);
        for len in [640, 641] {
            push(&history, Dir::Rx, &vec![0xAA; len]);
        }
        let page =
            search_history(&shared, request(json!({"is_hex":true,"query":"aa aa"}))).unwrap();
        assert_eq!(matches(&page), [1, 2]);
        assert_eq!(
            page.lines[0].text,
            crate::util::hex_fmt::format_hex_dump(&[0xAA; 640])
        );
        assert_eq!(page.lines[0].text_truncated, None);
        assert_eq!(page.lines[1].text_truncated, Some(true));
    }

    #[test]
    fn port_only_defaults_to_latest_fifty_and_reports_snapshot_bounds_and_eviction() {
        let (shared, history) = fixture(60);
        let empty = search_history(&shared, request(json!({}))).unwrap();
        assert!(empty.ok && matches(&empty).is_empty());
        assert_eq!(
            (empty.oldest_seq, empty.latest_seq, empty.dropped),
            (None, 0, false)
        );
        for _ in 0..61 {
            push(&history, Dir::Rx, b".");
        }
        let page = search_history(&shared, request(json!({}))).unwrap();
        assert_eq!(matches(&page), (12..=61).collect::<Vec<_>>());
        assert_eq!(
            (page.oldest_seq, page.latest_seq, page.dropped),
            (Some(2), 61, true)
        );
        let page = search_history(&shared, request(json!({"since_seq":1,"until_seq":2}))).unwrap();
        assert_eq!(matches(&page), [2]);
        assert_eq!((page.latest_seq, page.dropped), (61, false));
    }

    #[test]
    fn expected_conn_id_accepts_an_opaque_string_and_rejects_explicit_non_strings() {
        assert_eq!(request(json!({})).expected_conn_id, None);
        let req = request(json!({"expected_conn_id":"Old-instance"}));
        assert_eq!(req.expected_conn_id.as_deref(), Some("Old-instance"));
        for id in [Value::Null, json!(7)] {
            let args = json!({"port":"COM7", "expected_conn_id":id});
            assert!(serde_json::from_value::<SearchHistoryReq>(args).is_err());
        }
    }

    #[test]
    fn validates_before_port_lookup() {
        let shared = test_shared();
        for args in [
            json!({"expected_conn_id":""}),
            json!({"dir":"both"}),
            json!({"order":"desc"}),
            json!({"context_lines":21}),
            json!({"max_matches":0}),
            json!({"max_matches":501}),
            json!({"query":""}),
            json!({"exclude":""}),
            json!({"query":"(","regex":true}),
            json!({"exclude":"GG","is_hex":true}),
            json!({"since_seq":4,"until_seq":3}),
            json!({"since_seq":4,"until_seq":4}),
        ] {
            let err = search_history(&shared, request(args)).unwrap_err();
            assert!(!err.ok && !err.error.is_empty() && !err.error.contains("未连接"));
        }
        assert_eq!(
            search_history(&shared, request(json!({})))
                .unwrap_err()
                .error,
            "端口 COM7 未连接"
        );
    }
}
