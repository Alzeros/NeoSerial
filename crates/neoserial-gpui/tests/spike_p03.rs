//! P03 五大技术风险 Spike 自动化回归测试。
//!
//! 覆盖：
//! - Spike 1: 万行日志跨行选区（正/反向、跨千行未挂载行、多字节中文 UTF-8 边界、双击选词）
//! - Spike 2: 联想候选过滤、空输入 ↑ 调历史、IME 组合态绝不抢键
//! - Spike 3: HEX 自适应列宽（16 / 8 / 4 / 2 / 1）与子行折行对齐
//! - Spike 5: 后台 Tokio Runtime 万行突增、单帧 `drain_coalesced` 批合并与优雅关闭不阻塞

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neoserial_gpui::spike::bridge::{
    drain_coalesced, make_simulated_line, BridgeBatch, CoalesceStats, StreamRate, TokioBridge,
};
use neoserial_gpui::spike::ime_input::{
    build_mock_suggestions, decide_suggest_key, SuggestKeyDecision,
};
use neoserial_gpui::spike::log_viewport::{
    adaptive_hex_cols, clamp_utf8_boundary, format_hex_subrows, format_visual_subrows,
    word_bounds_at, DisplayMode, SelectionPos, TextSelection,
};

#[test]
fn spike1_cross_line_selection_extracts_across_10k_lines_and_cjk() {
    let mut lines = VecDeque::with_capacity(10_000);
    for seq in 1..=10_000u64 {
        lines.push_back(Arc::new(make_simulated_line(seq, seq as u128 * 2)));
    }

    // 正向跨 5,000 行选区（模拟起点滚出可视区）
    let first_text = format_visual_subrows(&lines[10], DisplayMode::Ascii, 16)[0]
        .0
        .clone();
    let last_text = format_visual_subrows(&lines[5_010], DisplayMode::Ascii, 16)[0]
        .0
        .clone();

    let sel = TextSelection {
        anchor: SelectionPos {
            line_idx: 10,
            sub_row: 0,
            byte_offset: 6,
        },
        head: SelectionPos {
            line_idx: 5_010,
            sub_row: 0,
            byte_offset: last_text.len(),
        },
    };
    let extracted = sel.extract_text(&lines, DisplayMode::Ascii, 16);
    let rows: Vec<&str> = extracted.split('\n').collect();
    assert_eq!(rows.len(), 5_001, "应精确提取全部 5,001 行");
    assert_eq!(rows[0], &first_text[clamp_utf8_boundary(&first_text, 6)..]);
    assert_eq!(*rows.last().unwrap(), last_text.as_str());

    // 反向拖拽（anchor > head）结果应与正向一致
    let rev = TextSelection {
        anchor: sel.head,
        head: sel.anchor,
    };
    assert_eq!(rev.extract_text(&lines, DisplayMode::Ascii, 16), extracted);
}

#[test]
fn spike1_utf8_multibyte_boundary_and_double_click_word() {
    let sample = "#00004 00:00:00.008 RX 中文混排对齐测试: AT+CSQ=25,99 OK";
    // 故意把偏移落到中文 3 字节字符中间，必须安全回退不 panic
    let cjk_pos = sample.find('中').unwrap();
    assert_eq!(clamp_utf8_boundary(sample, cjk_pos + 1), cjk_pos);
    assert_eq!(clamp_utf8_boundary(sample, cjk_pos + 2), cjk_pos);
    assert_eq!(clamp_utf8_boundary(sample, cjk_pos + 3), cjk_pos + 3);

    // 双击命中 AT+CSQ
    let at_pos = sample.find("AT+CSQ").unwrap() + 2;
    let range = word_bounds_at(sample, at_pos);
    assert_eq!(&sample[range], "AT+CSQ");

    // 双击命中中文词块
    let cjk_range = word_bounds_at(sample, cjk_pos + 3);
    assert_eq!(&sample[cjk_range], "中文混排对齐测试");
}

#[test]
fn spike1_hex_multi_subrow_selection() {
    let mut lines = VecDeque::new();
    // seq=3 是 32 字节二进制帧，8 列模式下拆为 4 个视觉子行
    lines.push_back(Arc::new(make_simulated_line(3, 100)));
    let subrows = format_visual_subrows(&lines[0], DisplayMode::Hex, 8);
    assert_eq!(subrows.len(), 4);

    // 选中第 1 子行尾部到第 2 子行头部
    let sel = TextSelection {
        anchor: SelectionPos {
            line_idx: 0,
            sub_row: 1,
            byte_offset: 24,
        },
        head: SelectionPos {
            line_idx: 0,
            sub_row: 2,
            byte_offset: 32,
        },
    };
    let text = sel.extract_text(&lines, DisplayMode::Hex, 8);
    let parts: Vec<&str> = text.split('\n').collect();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0], &subrows[1].0[24..]);
    assert_eq!(parts[1], &subrows[2].0[..32]);
}

#[test]
fn spike2_ime_composing_never_hijacks_keys_and_suggest_works() {
    // 组合态中无论按什么键都必须 PassThrough 给 IME，严防误发或抢键
    for key in ["enter", "up", "down", "tab", "escape"] {
        assert_eq!(
            decide_suggest_key(key, true, true, 5, Some(2), false),
            SuggestKeyDecision::PassThrough,
            "IME 组合态下按 {key} 绝不能被联想拦走"
        );
    }

    // 非组合态、空输入按 ↑ 调出历史
    assert_eq!(
        decide_suggest_key("up", false, false, 0, None, true),
        SuggestKeyDecision::OpenHistory
    );
    // 弹层打开时无高亮按 Enter 放行（直接发送）；有高亮按 Enter 补全
    assert_eq!(
        decide_suggest_key("enter", false, true, 4, None, false),
        SuggestKeyDecision::PassThrough
    );
    assert_eq!(
        decide_suggest_key("enter", false, true, 4, Some(1), false),
        SuggestKeyDecision::Accept(1)
    );
    // Tab 默认补全最后一条或当前高亮项
    assert_eq!(
        decide_suggest_key("tab", false, true, 4, None, false),
        SuggestKeyDecision::Accept(3)
    );
    assert_eq!(
        decide_suggest_key("escape", false, true, 4, Some(0), false),
        SuggestKeyDecision::Dismiss
    );

    // 候选词库过滤同时覆盖历史与中文指令
    let history = vec!["AT+CSQ".to_string(), "中文历史".to_string()];
    let cjk = build_mock_suggestions("中文", &history, false);
    assert!(cjk.iter().any(|i| i.command == "中文历史" && i.is_history));
    assert!(cjk
        .iter()
        .any(|i| i.command == "中文测试指令" && !i.is_history));
}

#[test]
fn spike3_adaptive_hex_cols_breakpoints_and_alignment() {
    let char_w = 7.8;
    // 宽窗 -> 16 列
    assert_eq!(adaptive_hex_cols(1200.0, char_w), 16);
    // 中等宽度 -> 8 列
    assert_eq!(adaptive_hex_cols(620.0, char_w), 8);
    // 较窄 -> 4 列
    assert_eq!(adaptive_hex_cols(420.0, char_w), 4);
    // 极窄 -> 2 列或 1 列保底（320px: payload=12 >= 10 -> 2 列；260px: payload=4 < 10 -> 1 列）
    assert_eq!(adaptive_hex_cols(320.0, char_w), 2);
    assert_eq!(adaptive_hex_cols(260.0, char_w), 1);

    // 校验非整除长度（10 字节按 8 列拆 2 行）右侧 ASCII 竖线严格对齐
    let rows = format_hex_subrows(b"0123456789", 8);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].find('|'),
        rows[1].find('|'),
        "末行补齐后分隔符应对齐"
    );
}

#[test]
fn spike5_tokio_bridge_burst_coalescing_and_graceful_shutdown() {
    let mut bridge = TokioBridge::start().expect("启动后台 tokio runtime 应成功");
    let rx = bridge.receiver();

    // 突增注入 10,000 行
    bridge.trigger_burst(10_000);
    // 稍微等待让若干批进入通道以验证帧级合并效果
    std::thread::sleep(Duration::from_millis(60));

    let mut stats = CoalesceStats::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    while stats.lines_drained < 10_000 && Instant::now() < deadline {
        match rx.recv_blocking() {
            Ok(first) => {
                let merged = drain_coalesced(first, &rx, 512, &mut stats);
                assert!(!merged.is_empty());
            }
            Err(_) => break,
        }
    }

    assert_eq!(stats.lines_drained, 10_000, "10,000 行应完整送达零丢失");
    assert_eq!(bridge.dropped_batches(), 0, "正常消费时背压丢弃应为 0");
    assert!(
        stats.batches_drained > stats.wakeups || stats.max_batches_per_wakeup >= 2,
        "高频突发应触发帧级多批合并: {stats:?}"
    );

    // 切换连续流再优雅关闭，验证关闭迅速且不挂死
    bridge.set_rate(StreamRate::Stress2000);
    std::thread::sleep(Duration::from_millis(35));
    let t0 = Instant::now();
    bridge.shutdown();
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "tokio runtime 应在 1s 内优雅退出"
    );
    // 通道已关闭
    let mut drained_after_close = 0usize;
    while let Ok(BridgeBatch::Lines(b)) = rx.try_recv() {
        drained_after_close += b.len();
    }
    assert!(
        rx.is_closed(),
        "关闭后通道应标记 closed (residual={drained_after_close})"
    );
}
