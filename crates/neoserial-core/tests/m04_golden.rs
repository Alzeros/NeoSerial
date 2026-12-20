//! fixtures/m04.json 来自 v0.3.13 的 logDiagnostics.ts、aiLogRef.ts、mcpActivity.ts
//! 和 LogView.svelte 的 renderHex。固定时钟后直接比较原始输出，不需要 Node 或窗口。

use neoserial_core::buffer::log_line::{Dir, LogLine};
use neoserial_core::mcp::activity::McpActivity;
use neoserial_core::ui_logic::ai_log_ref::*;
use neoserial_core::ui_logic::log_diagnostics::*;
use neoserial_core::ui_logic::log_retention::RetainedLogLine;
use neoserial_core::ui_logic::mcp_activity::{ActivityTone, activity_summary};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/m04.json")).unwrap()
}

fn record(i: u64, raw: Vec<u8>) -> RetainedLogLine {
    let dir = if i == 0 { Dir::Tx } else { Dir::Rx };
    let mut line = LogLine::new(
        format!("10:00:00.{i:03}"),
        dir,
        raw,
        &["error".into()],
        i + 1,
    );
    line.conn_id = Some("fixture-A".into());
    line.seq = i + 1;
    line.ts_ms = 1000 + i * 13;
    RetainedLogLine::from_arc(Arc::new(line))
}

fn rows(data: &Value) -> Vec<RetainedLogLine> {
    data["texts"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, t)| record(i as u64, t.as_str().unwrap().as_bytes().to_vec()))
        .collect()
}

#[test]
fn filtered_rows_elapsed_and_context_match_ts() {
    let data = fixture();
    let lines = rows(&data);
    let filter = LogFilter {
        direction: FilterDirection::Rx,
        errors_only: true,
        include: "error:".into(),
        exclude: "ok".into(),
    };
    let filtered: Vec<_> = lines
        .iter()
        .filter(|l| matches_log(l, &filter, || l.ascii_text().to_owned()))
        .map(|l| l.seq)
        .collect();
    assert_eq!(serde_json::json!(filtered), data["filtered"]);
    assert_eq!(
        elapsed_milliseconds(&lines[3], &lines[1]),
        data["elapsed"].as_u64()
    );
    let range = snippet_range(lines.len(), &[3, 1], Some(1)).unwrap();
    let rows: Vec<_> = range.map(|i| (i, &lines[i])).collect();
    let params = SnippetFormatParams {
        captured_at: "2026-12-19T01:00:00.000Z",
        port: Some("COM98"),
        settings: "波特率 115200 / 数据位 Eight / 校验 None / 停止位 1 / 流控 None",
        mode: "ascii / utf8",
        scope: "选中记录及前后上下文（含被筛选隐藏的记录）",
    };
    let markers = HashMap::from([(3, "超时\n复现".into())]);
    let text =
        format_diagnostic_snippet(&rows, &params, &markers, |l| l.ascii_text().to_owned()).unwrap();
    assert_eq!(text, data["snippet"]);
}

#[test]
fn sparse_selection_and_partial_hex_reference_match_ts() {
    let data = fixture();
    let lines = rows(&data);
    let selected = [&lines[3], &lines[1]];
    let history = resolve_ai_log_selection(&selected, Some("COM98"), Some("fixture-A")).unwrap();
    let markers = HashMap::from([(3, "超时\n复现".into())]);
    let reference = snapshot_ai_log_ref(
        history,
        &[(3, selected[0]), (1, selected[1])],
        AiLogMode::Ascii,
        &markers,
        |_, _| None,
    );
    assert_eq!(format_ai_log_ref(&reference), data["ai"]);

    let mut raw = vec![0; 800];
    raw.extend([0xde, 0xad, 0xfa, 0xce]);
    let long = record(4, raw);
    let history = resolve_ai_log_selection(&[&long], Some("COM98"), Some("fixture-A")).unwrap();
    let part = PartialLogContent {
        start: 3600,
        text: "DE AD FA CE".into(),
    };
    let reference =
        snapshot_ai_log_ref(history, &[(4, &long)], AiLogMode::Hex, &markers, |_, l| {
            log_locator(l, AiLogMode::Hex, &part, 4)
        });
    assert_eq!(format_ai_log_ref(&reference), data["hexAI"]);
}

#[test]
fn narrow_hex_matches_ts_and_highlights_one_logical_hit_across_visual_rows() {
    let data = fixture();
    let raw = data["hexText"].as_str().unwrap().as_bytes();
    let canonical = render_log_hex(raw, 16);
    for (i, cols) in [1, 2, 4, 8, 16].into_iter().enumerate() {
        let body = render_log_hex(raw, cols);
        assert_eq!(body, data["hex"][i]);
        let rows: Vec<_> = body.lines().collect();
        for query in ["43 44 45 46", "CDEF", "..1234", "!?"] {
            let hits = find_search_matches(&canonical, query, false, false);
            assert_eq!(hits.len(), 1);
            let marks = hex_search_marks(&hits, raw.len(), cols);
            let highlighted: String = marks.into_iter().map(|(i, r)| &rows[i][r]).collect();
            assert_eq!(highlighted, query);
        }
    }
}

#[test]
fn activity_summary_matches_ts() {
    let data = fixture();
    let mut activity = McpActivity::default();
    let id = activity.start("search_history", Some("COM98".into()), 10);
    activity.finish(id, true, 20);
    let summary = activity_summary(&activity.snapshot(), Some("COM98"), 90020);
    assert_eq!(summary.text, data["activity"]["text"]);
    assert_eq!(summary.detail, data["activity"]["detail"]);
    assert_eq!(summary.tone, ActivityTone::Idle);
}
