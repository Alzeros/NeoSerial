//! 右键「复制 AI 引用」的选区解析、边界定位器与 MCP `search_history(...)` 指令生成。
//!
//! 1:1 移植自 `src/lib/aiLogRef.ts`，与 `tests/aiLogRef.test.ts` 及后端 `mcp/search.rs` 完全对齐。

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::ui_logic::log_retention::RetainedLogLine;

const MAX_LOCATOR_BYTES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiLogMode {
    Ascii,
    Utf8,
    Gbk,
    Hex,
}

impl AiLogMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ascii => "ASCII",
            Self::Utf8 => "UTF-8",
            Self::Gbk => "GBK",
            Self::Hex => "HEX",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeqRange {
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locator {
    pub seq: u64,
    pub query: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialLogContent {
    /// 以渲染后字符（UTF-16/char）计的起点偏移与选定子串。
    pub start: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedHistory {
    pub port: String,
    pub conn_id: String,
    pub min_seq: u64,
    pub max_seq: u64,
    pub ranges: Vec<SeqRange>,
    pub selected_count: usize,
    pub span: u64,
    pub whole_range: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiLogRef {
    pub history: SelectedHistory,
    pub mode: AiLogMode,
    pub marker_summary: Option<String>,
    pub may_truncate_line: bool,
    pub locators: Vec<Locator>,
}

/// 校验选中日志的物理连接身份与提交序号，合并为最多 12 段连续区间（超 12 段显式扩展为整个区间）。
pub fn resolve_ai_log_selection(
    lines: &[&RetainedLogLine],
    active_port: Option<&str>,
    active_conn_id: Option<&str>,
) -> Result<SelectedHistory, String> {
    if lines.is_empty() {
        return Err("未选中日志".into());
    }
    let (Some(port), Some(active_id)) = (
        active_port.filter(|s| !s.is_empty()),
        active_conn_id.filter(|s| !s.is_empty()),
    ) else {
        return Err("当前未连接串口，无法生成 AI 引用".into());
    };

    let mut ids = HashSet::new();
    let mut seqs = BTreeSet::new();
    for line in lines {
        let Some(cid) = line.conn_id.as_deref().filter(|s| !s.is_empty()) else {
            return Err("所选日志缺少有效序号，请改用普通复制".into());
        };
        if line.seq == 0 {
            return Err("所选日志缺少有效序号，请改用普通复制".into());
        }
        ids.insert(cid);
        seqs.insert(line.seq);
    }

    if ids.len() > 1 {
        return Err("所选日志跨越了重连，请只选择当前连接内的日志".into());
    }
    if !ids.contains(active_id) {
        return Err("所选日志来自旧连接，请只选择当前连接内的日志".into());
    }

    let min_seq = *seqs.first().unwrap();
    let max_seq = *seqs.last().unwrap();
    let mut ranges: Vec<SeqRange> = Vec::new();
    let mut whole_range = false;
    for seq in &seqs {
        if let Some(last) = ranges.last_mut() {
            if *seq == last.end + 1 {
                last.end = *seq;
                continue;
            }
        }
        if ranges.len() == 12 {
            whole_range = true;
            break;
        }
        ranges.push(SeqRange {
            start: *seq,
            end: *seq,
        });
    }

    Ok(SelectedHistory {
        port: port.to_string(),
        conn_id: active_id.to_string(),
        min_seq,
        max_seq,
        ranges: if whole_range {
            vec![SeqRange {
                start: min_seq,
                end: max_seq,
            }]
        } else {
            ranges
        },
        selected_count: seqs.len(),
        span: max_seq - min_seq + 1,
        whole_range,
    })
}

fn may_truncate(line: &RetainedLogLine, mode: AiLogMode) -> bool {
    if line.omitted_bytes.is_some() {
        return true;
    }
    match mode {
        AiLogMode::Ascii => line.ascii_text().len() > 2048,
        _ => {
            let rows = line.raw_bytes().len().div_ceil(16);
            rows.saturating_mul(50).saturating_sub(1) > 2048
        }
    }
}

fn format_hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_unique_subslice(haystack: &[u8], needle: &[u8], expected_offset: usize) -> bool {
    if needle.is_empty() || expected_offset + needle.len() > haystack.len() {
        return false;
    }
    let mut count = 0usize;
    let mut matched_expected = false;
    for i in 0..=haystack.len() - needle.len() {
        if &haystack[i..i + needle.len()] == needle {
            count += 1;
            if i == expected_offset {
                matched_expected = true;
            }
            if count > 1 {
                return false;
            }
        }
    }
    count == 1 && matched_expected
}

fn decoded_selection_bytes<'a>(
    raw: &'a [u8],
    mode: AiLogMode,
    part: &PartialLogContent,
) -> Option<(usize, &'a [u8])> {
    let decoded = match mode {
        AiLogMode::Utf8 => std::str::from_utf8(raw).ok()?.to_string(),
        AiLogMode::Gbk => {
            let (cow, _, had_errors) = encoding_rs::GBK.decode(raw);
            if had_errors {
                return None;
            }
            cow.into_owned()
        }
        _ => return None,
    };

    let mut visible = 0usize;
    let mut offset = 0usize;
    let mut start: Option<usize> = None;
    let mut end = 0usize;
    let part_utf16_len = part.text.encode_utf16().count();
    let mut selected = part.text.chars();

    for ch in decoded.chars() {
        let before = offset;
        let code = ch as u32;
        if mode == AiLogMode::Utf8 {
            offset += ch.len_utf8();
        } else if offset < raw.len() && raw[offset] <= 0x80 {
            offset += 1;
        } else if offset + 1 < raw.len() && (0x30..=0x39).contains(&raw[offset + 1]) {
            offset += 4;
        } else {
            offset += 2;
        }

        if code < 0x20
            || (0x7f..=0x9f).contains(&code)
            || (mode == AiLogMode::Utf8 && before == 0 && code == 0xfeff)
        {
            if start.is_some() {
                return None;
            }
            continue;
        }

        let ch_u16 = ch.len_utf16();
        if visible >= part.start {
            if start.is_none() {
                if visible != part.start {
                    return None;
                }
                start = Some(before);
            }
            let st = start.unwrap();
            if offset - st > MAX_LOCATOR_BYTES || visible + ch_u16 > part.start + part_utf16_len {
                break;
            }
            if selected.next() != Some(ch) {
                return None;
            }
            end = offset;
        }
        visible += ch_u16;
        if visible >= part.start + part_utf16_len {
            break;
        }
    }

    let st = start?;
    if end <= st || end > raw.len() {
        return None;
    }
    let bytes = &raw[st..end];
    let literal = match mode {
        AiLogMode::Utf8 => std::str::from_utf8(bytes).ok()?.to_string(),
        AiLogMode::Gbk => {
            let (cow, _, had_err) = encoding_rs::GBK.decode(bytes);
            if had_err {
                return None;
            }
            cow.into_owned()
        }
        _ => return None,
    };
    if !literal.is_empty() && part.text.starts_with(&literal) {
        Some((st, bytes))
    } else {
        None
    }
}

fn hex_selection_bytes<'a>(
    raw: &'a [u8],
    part: &PartialLogContent,
    columns: usize,
) -> Option<(usize, &'a [u8])> {
    let columns = columns.max(1);
    let gutter = columns * 3 + if columns > 8 { 1 } else { 0 } + 1;
    let stride = gutter + columns + 1;
    let visual_row = part.start / stride;
    let first_byte = visual_row * columns;
    let left = part.start % stride;
    let right = left + part.text.len();
    let in_gutter = left >= gutter;

    let mut start: Option<usize> = None;
    let mut end = 0usize;
    for j in 0..columns {
        if first_byte + j >= raw.len() {
            break;
        }
        let pos = if in_gutter {
            gutter + j
        } else {
            j * 3 + if j >= 8 { 1 } else { 0 }
        };
        let byte = raw[first_byte + j];
        let cell = if in_gutter {
            let ch = if (0x20..=0x7e).contains(&byte) {
                byte as char
            } else {
                '.'
            };
            ch.to_string()
        } else {
            format!("{byte:02X}")
        };
        if pos < left || pos + cell.len() > right {
            continue;
        }
        let rel = pos - left;
        if !part.text.get(rel..)?.starts_with(&cell) {
            return None;
        }
        if start.is_none() {
            start = Some(first_byte + j);
        }
        end = first_byte + j + 1;
    }
    let st = start?;
    Some((st, &raw[st..end]))
}

/// 为可能被 `search_history` 截断的超长行计算唯一边界定位器。
pub fn log_locator(
    line: &RetainedLogLine,
    mode: AiLogMode,
    part: &PartialLogContent,
    columns: usize,
) -> Option<Locator> {
    if line.seq == 0
        || line.omitted_bytes.is_some()
        || part.text.is_empty()
        || !may_truncate(line, mode)
    {
        return None;
    }
    if mode == AiLogMode::Ascii {
        let query: String = part.text.chars().take(MAX_LOCATOR_BYTES).collect();
        let ascii = line.ascii_text();
        let first = ascii.find(&query)?;
        let last = ascii.rfind(&query)?;
        if first == part.start && last == part.start {
            return Some(Locator {
                seq: line.seq,
                query,
            });
        }
        return None;
    }

    let raw = line.raw_bytes();
    let (offset, bytes) = match mode {
        AiLogMode::Hex => hex_selection_bytes(raw, part, columns)?,
        AiLogMode::Utf8 | AiLogMode::Gbk => decoded_selection_bytes(raw, mode, part)?,
        AiLogMode::Ascii => unreachable!(),
    };
    if bytes.is_empty() || !is_unique_subslice(raw, bytes, offset) {
        return None;
    }
    Some(Locator {
        seq: line.seq,
        query: format_hex_bytes(bytes),
    })
}

fn single_line_json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value)
        .unwrap_or_default()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn range_label(r: SeqRange) -> String {
    if r.start == r.end {
        r.start.to_string()
    } else {
        format!("{}-{}", r.start, r.end)
    }
}

/// 在右键菜单打开瞬间快照查询坐标、最多 3 条裁剪标记和边界定位器。
pub fn snapshot_ai_log_ref(
    history: SelectedHistory,
    lines: &[(usize, &RetainedLogLine)],
    mode: AiLogMode,
    markers: &HashMap<usize, String>,
    mut locator_for: impl FnMut(usize, &RetainedLogLine) -> Option<Locator>,
) -> AiLogRef {
    let mut marked: Vec<(u64, &str)> = lines
        .iter()
        .filter_map(|&(idx, line)| markers.get(&idx).map(|m| (line.seq, m.as_str())))
        .collect();
    marked.sort_by_key(|(seq, _)| *seq);

    let labels: Vec<String> = marked
        .iter()
        .take(3)
        .map(|(seq, text)| {
            let collapsed: String = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(60)
                .collect();
            format!(
                "#{seq}{}",
                single_line_json(&serde_json::Value::String(collapsed))
            )
        })
        .collect();
    let marker_summary = if labels.is_empty() {
        None
    } else {
        let mut s = labels.join("、");
        if marked.len() > 3 {
            s.push_str(&format!("（共{}条）", marked.len()));
        }
        Some(s)
    };

    let mut locators = Vec::new();
    for &(idx, line) in lines {
        if let Some(loc) = locator_for(idx, line) {
            locators.push(loc);
            if locators.len() == 2 {
                break;
            }
        }
    }

    let may_truncate_line =
        history.whole_range || lines.iter().any(|(_, line)| may_truncate(line, mode));

    AiLogRef {
        history,
        mode,
        marker_summary,
        may_truncate_line,
        locators,
    }
}

fn history_call(ref_obj: &AiLogRef, range: SeqRange, locator: Option<&Locator>) -> String {
    let length = range.end - range.start + 1;
    // 使用结构体固定字段顺序，不依赖工作区是否启用了 serde_json/preserve_order。
    #[derive(serde::Serialize)]
    struct Arguments<'a> {
        port: &'a str,
        expected_conn_id: &'a str,
        since_seq: u64,
        until_seq: u64,
        order: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_matches: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        is_hex: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        query: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        regex: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        case_sensitive: Option<bool>,
    }
    let args = Arguments {
        port: &ref_obj.history.port,
        expected_conn_id: &ref_obj.history.conn_id,
        since_seq: range.start - 1,
        until_seq: range.end,
        order: "oldest",
        max_matches: (length > 50).then_some(length.min(500)),
        is_hex: (ref_obj.mode != AiLogMode::Ascii).then_some(true),
        query: locator.map(|loc| loc.query.as_str()),
        regex: locator.map(|_| false),
        case_sensitive: locator.map(|_| true),
    };
    format!("search_history({})", single_line_json(&args))
}

/// 生成单行可粘贴给 AI 客户端的 MCP `search_history(...)` 引用文本。
pub fn format_ai_log_ref(ref_obj: &AiLogRef) -> String {
    let h = &ref_obj.history;
    let scope = if h.whole_range {
        "整个区间，含未选行:"
    } else {
        "选中:"
    };
    let port_escaped = single_line_json(&serde_json::Value::String(h.port.clone()));
    let port_inner = &port_escaped[1..port_escaped.len() - 1];
    let ranges_text = h
        .ranges
        .iter()
        .copied()
        .map(range_label)
        .collect::<Vec<_>>()
        .join(",");

    let mut header = vec![
        format!("NeoSerial {port_inner}"),
        format!("{scope}{ranges_text}"),
    ];
    if h.selected_count as u64 != h.span {
        header.push(format!("已选{}行，区间共{}条", h.selected_count, h.span));
    }
    header.push(ref_obj.mode.label().to_string());
    if let Some(ref ms) = ref_obj.marker_summary {
        if !ms.is_empty() {
            header.push(format!("标记:{ms}"));
        }
    }

    let direct = if h.selected_count == 1 {
        ref_obj.locators.iter().find(|loc| loc.seq == h.min_seq)
    } else {
        None
    };

    let calls: Vec<String> = h
        .ranges
        .iter()
        .copied()
        .map(|r| history_call(ref_obj, r, direct))
        .collect();

    let mut out = vec![format!("[{}] {}。", header.join(" | "), calls.join("、"))];
    if ref_obj.mode != AiLogMode::Ascii {
        if ref_obj.mode == AiLogMode::Hex {
            out.push("保留 HEX 字节。".into());
        } else {
            out.push(format!("逐行按 {} 解码。", ref_obj.mode.label()));
        }
        if ref_obj.may_truncate_line {
            out.push("省略号非字节，片段首尾可能缺字节。".into());
        }
    }
    out.push("缺 expected_conn_id 或引用失效时请重新接入或复制，勿仅按端口重试。dropped 报缺失范围及 oldest_seq。truncated 用 next_since_seq 替换 since_seq，其余不变。扩展沿用原身份。".into());
    if ref_obj.may_truncate_line {
        out.push(if direct.is_some() {
            "text_truncated 为命中片段。".into()
        } else {
            "text_truncated 为行内片段，需原文可用普通复制。".into()
        });
    }
    if direct.is_none() {
        for loc in &ref_obj.locators {
            out.push(format!(
                "若 #{} 返回 text_truncated=true，再查 {}。",
                loc.seq,
                history_call(
                    ref_obj,
                    SeqRange {
                        start: loc.seq,
                        end: loc.seq
                    },
                    Some(loc)
                )
            ));
        }
    }
    out.join("")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::buffer::log_line::{Dir, LogLine};

    const PORT: &str = "COM5";
    const CONN_ID: &str = "e41baab1c3f74920ba23ae68ccbb2756.7";

    fn row_with(seq: u64, conn_id: Option<&str>, ascii: &str, raw: Vec<u8>) -> RetainedLogLine {
        let mut l = LogLine::new(String::new(), Dir::Rx, raw, &[], 123);
        l.seq = seq;
        l.conn_id = conn_id.map(str::to_string);
        l.ascii = ascii.to_string();
        RetainedLogLine::from_arc(Arc::new(l))
    }

    fn row(seq: u64, ascii: &str) -> RetainedLogLine {
        row_with(seq, Some(CONN_ID), ascii, ascii.as_bytes().to_vec())
    }

    #[test]
    fn invalid_selections_distinguish_disconnect_old_and_mixed_connections() {
        assert!(
            resolve_ai_log_selection(&[], Some(PORT), Some(CONN_ID))
                .unwrap_err()
                .contains("选")
        );
        let r1 = row(1, "ok");
        assert!(
            resolve_ai_log_selection(&[&r1], None, Some(CONN_ID))
                .unwrap_err()
                .contains("未连接")
        );
        assert!(
            resolve_ai_log_selection(&[&r1], Some(PORT), Some("new"))
                .unwrap_err()
                .contains("旧连接")
        );
        let r_old = row_with(1, Some("old"), "ok", b"ok".to_vec());
        assert!(
            resolve_ai_log_selection(&[&r1, &r_old], Some(PORT), Some(CONN_ID))
                .unwrap_err()
                .contains("跨越了重连")
        );
        let r_no_seq = row_with(0, Some(CONN_ID), "ok", b"ok".to_vec());
        assert!(
            resolve_ai_log_selection(&[&r_no_seq], Some(PORT), Some(CONN_ID))
                .unwrap_err()
                .contains("有效序号")
        );
    }

    #[test]
    fn sparse_and_13_range_expansion_and_formatting() {
        let rows: Vec<RetainedLogLine> = [900, 180, 899, 100, 898, 100]
            .into_iter()
            .map(|s| row(s, "ok"))
            .collect();
        let refs: Vec<&RetainedLogLine> = rows.iter().collect();
        let hist = resolve_ai_log_selection(&refs, Some(PORT), Some(CONN_ID)).unwrap();
        assert_eq!(
            (hist.selected_count, hist.span, hist.min_seq, hist.max_seq),
            (5, 801, 100, 900)
        );
        let text = format_ai_log_ref(&AiLogRef {
            history: hist,
            mode: AiLogMode::Gbk,
            marker_summary: None,
            may_truncate_line: false,
            locators: vec![],
        });
        assert!(text.contains("选中:100,180,898-900"));
        assert!(text.contains("已选5行，区间共801条"));
        assert!(text.contains("\"is_hex\":true"));

        // 13 non-adjacent ranges collapse into whole range
        let rows13: Vec<RetainedLogLine> = (0..13).map(|i| row(i * 2 + 1, "ok")).collect();
        let refs13: Vec<&RetainedLogLine> = rows13.iter().collect();
        let exp = resolve_ai_log_selection(&refs13, Some(PORT), Some(CONN_ID)).unwrap();
        assert!(exp.whole_range);
        assert_eq!(exp.ranges, vec![SeqRange { start: 1, end: 25 }]);
    }

    #[test]
    fn locators_handle_ascii_utf8_gbk_hex_and_uniqueness() {
        let prefix = "x".repeat(3000);
        let tail = "+CME ERROR: 13";
        let long_line = row(180, &format!("{prefix}{tail}"));
        let loc = log_locator(
            &long_line,
            AiLogMode::Ascii,
            &PartialLogContent {
                start: 3000,
                text: tail.into(),
            },
            16,
        )
        .unwrap();
        assert_eq!(
            loc,
            Locator {
                seq: 180,
                query: tail.into()
            }
        );

        // Duplicate occurrence rejected
        let dup_line = row(180, &format!("{prefix}{tail}{tail}"));
        assert!(
            log_locator(
                &dup_line,
                AiLogMode::Ascii,
                &PartialLogContent {
                    start: 3000,
                    text: tail.into()
                },
                16,
            )
            .is_none()
        );

        // GBK literal locator
        let mut raw = vec![65u8; 800];
        raw.extend_from_slice(&[0xc4, 0xe3, 0xba, 0xc3]); // 你好
        let gbk_line = row_with(9, Some(CONN_ID), "", raw);
        let gbk_loc = log_locator(
            &gbk_line,
            AiLogMode::Gbk,
            &PartialLogContent {
                start: 800,
                text: "你好".into(),
            },
            16,
        )
        .unwrap();
        assert_eq!(gbk_loc.query, "C4 E3 BA C3");

        // HEX locator respects column & rejects unaligned slice
        let mut hraw = vec![0u8; 800];
        hraw.extend_from_slice(&[0xde, 0xad, 0xfa, 0xce]);
        let hex_line = row_with(1, Some(CONN_ID), "", hraw);
        let start = (800 / 4) * 18;
        assert_eq!(
            log_locator(
                &hex_line,
                AiLogMode::Hex,
                &PartialLogContent {
                    start,
                    text: "DE AD FA CE".into()
                },
                4,
            )
            .unwrap()
            .query,
            "DE AD FA CE"
        );
        assert!(
            log_locator(
                &hex_line,
                AiLogMode::Hex,
                &PartialLogContent {
                    start: start + 1,
                    text: "E A".into()
                },
                4,
            )
            .is_none()
        );
    }

    #[test]
    fn escaped_metadata_and_markers_stay_single_line() {
        let rows: Vec<RetainedLogLine> = [4, 2, 3, 1]
            .into_iter()
            .map(|s| row_with(s, Some("connection\u{2028}id"), "ok", b"ok".to_vec()))
            .collect();
        let refs: Vec<&RetainedLogLine> = rows.iter().collect();
        let hist = resolve_ai_log_selection(&refs, Some("COM\"\n\\"), Some("connection\u{2028}id"))
            .unwrap();
        let indexed: Vec<(usize, &RetainedLogLine)> = rows.iter().enumerate().collect();
        let mut markers = HashMap::new();
        markers.insert(0, "fourth".into());
        markers.insert(1, "😀".repeat(61));
        markers.insert(2, "three".into());
        markers.insert(3, "  one\r\n \"quoted\"  ".into());

        let snap = snapshot_ai_log_ref(hist, &indexed, AiLogMode::Ascii, &markers, |_, _| None);
        let text = format_ai_log_ref(&snap);
        assert!(!text.contains('\n') && !text.contains('\r') && !text.contains('\u{2028}'));
        assert!(text.contains("#1\"one \\\"quoted\\\"\""));
        assert!(text.contains(&"😀".repeat(60)));
        assert!(!text.contains(&"😀".repeat(61)));
        assert!(text.contains("共4条"));
    }
}
