//! 日志筛选、上下文片段、双行时间差与诊断片段导出（1:1 移植自 `src/lib/logDiagnostics.ts`）。

use std::collections::HashMap;

use crate::buffer::log_line::Dir;
use crate::ui_logic::log_retention::RetainedLogLine;

const MAX_SNIPPET_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterDirection {
    #[default]
    All,
    Rx,
    Tx,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogFilter {
    pub direction: FilterDirection,
    pub errors_only: bool,
    pub include: String,
    pub exclude: String,
}

impl LogFilter {
    pub fn is_active(&self) -> bool {
        self.direction != FilterDirection::All
            || self.errors_only
            || !self.include.trim().is_empty()
            || !self.exclude.trim().is_empty()
    }
}

/// 惰性匹配：仅当元数据条件满足且 `include`/`exclude` 非空时才调用 `render_text`，
/// 避免纯方向/错误筛选触发全量解码。
pub fn matches_log(
    line: &RetainedLogLine,
    filter: &LogFilter,
    render_text: impl FnOnce() -> String,
) -> bool {
    match filter.direction {
        FilterDirection::All => {}
        FilterDirection::Rx if line.dir != Dir::Rx => return false,
        FilterDirection::Tx if line.dir != Dir::Tx => return false,
        _ => {}
    }
    if filter.errors_only && !line.is_error {
        return false;
    }
    let include = filter.include.trim().to_lowercase();
    let exclude = filter.exclude.trim().to_lowercase();
    if include.is_empty() && exclude.is_empty() {
        return true;
    }
    let candidate = render_text().to_lowercase();
    (include.is_empty() || candidate.contains(&include))
        && (exclude.is_empty() || !candidate.contains(&exclude))
}

/// 从完整保留时序列表按选中下标与 ±`context`（0..=1000）提取片段下标区间。
pub fn snippet_range(
    total_len: usize,
    selected_indices: &[usize],
    context: Option<i64>,
) -> Result<std::ops::Range<usize>, String> {
    if selected_indices.is_empty() {
        return Ok(0..total_len);
    }
    if selected_indices.iter().any(|&i| i >= total_len) {
        return Err("选中的记录已不在当前缓存中，可能已被淘汰或清空，请重新选择。".into());
    }
    let padding = context.map(|v| v.clamp(0, 1000) as usize).unwrap_or(10);
    let min_i = *selected_indices.iter().min().unwrap();
    let max_i = *selected_indices.iter().max().unwrap();
    let start = min_i.saturating_sub(padding);
    let end = (max_i + padding + 1).min(total_len);
    Ok(start..end)
}

/// 两条记录的真实时间戳差值（毫秒）；任一时间戳缺失（0）返回 `None`。
pub fn elapsed_milliseconds(first: &RetainedLogLine, second: &RetainedLogLine) -> Option<u64> {
    if first.ts_ms == 0 || second.ts_ms == 0 {
        return None;
    }
    Some(first.ts_ms.abs_diff(second.ts_ms))
}

fn single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_newline = false;
    for ch in text.chars() {
        if ch == '\r' || ch == '\n' {
            if !prev_newline {
                out.push(' ');
                prev_newline = true;
            }
        } else {
            prev_newline = false;
            out.push(ch);
        }
    }
    out
}

pub struct SnippetFormatParams<'a> {
    pub captured_at: &'a str,
    pub port: Option<&'a str>,
    pub settings: &'a str,
    pub mode: &'a str,
    pub scope: &'a str,
}

/// 格式化带元数据与人工标记的诊断 TXT 片段，超 32 MiB UTF-8 提前报错。
pub fn format_diagnostic_snippet(
    rows: &[(usize, &RetainedLogLine)],
    params: &SnippetFormatParams<'_>,
    markers: &HashMap<usize, String>,
    mut render: impl FnMut(&RetainedLogLine) -> String,
) -> Result<String, String> {
    let mut output = vec![
        "# NeoSerial 日志片段".to_string(),
        format!("导出快照：{}", params.captured_at),
        format!(
            "端口：{}",
            params
                .port
                .filter(|s| !s.is_empty())
                .unwrap_or("未连接 / 未知")
        ),
        format!("窗口当前设置：{}", single_line(params.settings)),
        "说明：以上为窗口当前设置，历史可能跨连接，不代表每条记录产生时的设备参数。".to_string(),
        format!(
            "显示：{}；日志时间为 UTC+8；时间戳缺失时不推算。",
            params.mode
        ),
        format!("范围：{}；共 {} 条记录", params.scope, rows.len()),
        String::new(),
    ];

    let mut byte_len: usize = output.iter().map(|s| s.len() + 1).sum();
    let mut push_checked = |line: String| -> Result<(), String> {
        byte_len = byte_len.saturating_add(line.len() + 1);
        if byte_len > MAX_SNIPPET_BYTES {
            return Err(
                "日志片段超过 32 MiB UTF-8 文本大小限制，请缩小选择范围或减少上下文。".into(),
            );
        }
        output.push(line);
        Ok(())
    };

    for &(row_idx, line) in rows {
        if let Some(mark) = markers.get(&row_idx) {
            if !mark.trim().is_empty() {
                push_checked(format!("--- 标记：{} ---", single_line(mark)))?;
            }
        }
        let direction = match line.dir {
            Dir::Tx => "Tx",
            Dir::Rx => "Rx",
        };
        let ts = if line.ts.is_empty() {
            "时间未知"
        } else {
            line.ts.as_str()
        };
        let idx_str = if line.line_index > 0 {
            line.line_index.to_string()
        } else {
            "?".to_string()
        };
        let meta = format!("#{idx_str} [{direction}] {ts}");
        let content = render(line);
        if content.is_empty() {
            push_checked(meta)?;
        } else {
            push_checked(format!("{meta} | {content}"))?;
        }
    }

    let mut joined = output.join("\n");
    joined.push('\n');
    Ok(joined)
}

/// 只在查询条件改变时编译。全词边界沿用旧版 JavaScript 的 ASCII \b 语义。
#[derive(Default)]
pub struct LogSearch(Option<regex::Regex>);

impl LogSearch {
    pub fn new(query: &str, case_sensitive: bool, whole_word: bool) -> Self {
        if query.is_empty() {
            return Self::default();
        }
        let mut pattern = regex::escape(query);
        if whole_word {
            pattern = format!(r"(?-u:\b){pattern}(?-u:\b)");
        }
        Self(
            regex::RegexBuilder::new(&pattern)
                .case_insensitive(!case_sensitive)
                .build()
                .ok(),
        )
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.0.as_ref().is_some_and(|re| re.is_match(text))
    }

    pub fn ranges(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        self.0
            .iter()
            .flat_map(|re| re.find_iter(text).map(|m| m.range()))
            .collect()
    }
}

pub fn find_search_matches(
    text: &str,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
) -> Vec<std::ops::Range<usize>> {
    LogSearch::new(query, case_sensitive, whole_word).ranges(text)
}

/// 与 LogView.svelte 的 renderHex 一致。查询和导出始终用 16 列，视口可缩到 8/4/2/1 列。
pub fn render_log_hex(raw: &[u8], columns: usize) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let columns = columns.clamp(1, 16);
    let mut out = String::with_capacity(raw.len() * 5);
    for chunk in raw.chunks(columns) {
        for j in 0..columns {
            if j == 8 {
                out.push(' ');
            }
            if let Some(&b) = chunk.get(j) {
                out.push(DIGITS[usize::from(b >> 4)] as char);
                out.push(DIGITS[usize::from(b & 15)] as char);
                out.push(' ');
            } else {
                out.push_str("   ");
            }
        }
        out.push(' ');
        out.extend(chunk.iter().map(|&b| {
            if (32..=126).contains(&b) {
                b as char
            } else {
                '.'
            }
        }));
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
    out
}

/// 将固定 16 列命中区间投影到窄视口。每个完整标准行 67 字节，ASCII 预览从第 50 字节开始。
pub fn hex_search_marks(
    hits: &[std::ops::Range<usize>],
    raw_len: usize,
    columns: usize,
) -> Vec<(usize, std::ops::Range<usize>)> {
    let mut marks = Vec::new();
    if hits.is_empty() {
        return marks;
    }
    let cols = match columns {
        1 | 2 | 4 | 8 => columns,
        _ => 16,
    };
    for (row, first) in (0..raw_len).step_by(cols).enumerate() {
        let base = first / 16 * 67;
        let offset = first % 16;
        let mut project = |start: usize, len: usize, dest: usize| {
            let from = hits.partition_point(|r| r.end <= start);
            for hit in &hits[from..] {
                if hit.start >= start + len {
                    break;
                }
                let left = dest + hit.start.max(start) - start;
                let right = dest + hit.end.min(start + len) - start;
                marks.push((row, left..right));
            }
        };
        if cols == 16 {
            project(base, 66, 0);
        } else {
            project(base + offset * 3 + usize::from(offset >= 8), cols * 3, 0);
            if offset == 0 {
                project(base + 49, 1, cols * 3);
            }
            project(base + 50 + offset, cols.min(raw_len - first), cols * 3 + 1);
        }
    }
    marks
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::buffer::log_line::LogLine;

    fn row(index: u64, ascii: &str, dir: Dir, is_error: bool, ts_ms: u64) -> RetainedLogLine {
        let mut l = LogLine::new(
            format!("12:00:00.{index:03}"),
            dir,
            ascii.as_bytes().to_vec(),
            &[],
            index,
        );
        l.ascii = ascii.into();
        l.is_error = is_error;
        l.ts_ms = ts_ms;
        RetainedLogLine::from_arc(Arc::new(l))
    }

    #[test]
    fn filters_compose_lazily_and_match_literally() {
        let rec = row(1, "[OK] +CME ERROR", Dir::Rx, true, 1001);
        let base = LogFilter::default();
        assert!(matches_log(
            &rec,
            &LogFilter {
                include: "[ok]".into(),
                ..base.clone()
            },
            || rec.ascii_text().to_string()
        ));
        assert!(!matches_log(
            &rec,
            &LogFilter {
                include: ".*".into(),
                ..base.clone()
            },
            || rec.ascii_text().to_string()
        ));
        assert!(!matches_log(
            &rec,
            &LogFilter {
                direction: FilterDirection::Rx,
                errors_only: true,
                include: "cme".into(),
                exclude: "[ok]".into(),
            },
            || rec.ascii_text().to_string()
        ));

        let mut conversions = 0usize;
        let normal = row(2, "OK", Dir::Rx, false, 1002);
        assert!(matches_log(
            &normal,
            &LogFilter {
                direction: FilterDirection::Rx,
                ..base.clone()
            },
            || {
                conversions += 1;
                "OK".into()
            }
        ));
        assert!(!matches_log(
            &normal,
            &LogFilter {
                errors_only: true,
                include: "OK".into(),
                ..base.clone()
            },
            || {
                conversions += 1;
                "OK".into()
            }
        ));
        assert_eq!(conversions, 0, "元数据过滤不得触发正文解码");
    }

    #[test]
    fn snippet_range_elapsed_and_32mib_limit() {
        assert_eq!(snippet_range(30, &[12], Some(2)).unwrap(), 10..15);
        assert_eq!(snippet_range(30, &[18, 12], Some(1)).unwrap(), 11..20);
        assert_eq!(snippet_range(30, &[], Some(10)).unwrap(), 0..30);
        assert_eq!(snippet_range(30, &[12], Some(-5)).unwrap(), 12..13);
        assert_eq!(snippet_range(30, &[12], None).unwrap(), 2..23);
        assert!(snippet_range(30, &[30], Some(2)).is_err());

        let r1 = row(1, "", Dir::Rx, false, 1_727_999_999_900);
        let r2 = row(2, "", Dir::Rx, false, 1_728_000_000_150);
        let r0 = row(0, "", Dir::Rx, false, 0);
        assert_eq!(elapsed_milliseconds(&r1, &r2), Some(250));
        assert_eq!(elapsed_milliseconds(&r2, &r1), Some(250));
        assert_eq!(elapsed_milliseconds(&r0, &r1), None);

        let lines = vec![
            row(1, "AT", Dir::Tx, false, 1001),
            row(2, "OK", Dir::Rx, false, 1002),
        ];
        let mut markers = HashMap::new();
        markers.insert(1usize, "重启后\n首次响应".to_string());
        let refs: Vec<(usize, &RetainedLogLine)> = lines.iter().enumerate().collect();
        let text = format_diagnostic_snippet(
            &refs,
            &SnippetFormatParams {
                captured_at: "2026-10-28T08:00:00.000Z",
                port: Some("COM8"),
                settings: "115200 / Eight / None / 1 / None",
                mode: "ascii / utf8",
                scope: "选中记录及前后上下文",
            },
            &markers,
            |l| l.ascii_text().to_string(),
        )
        .unwrap();
        assert!(text.contains("COM8"));
        assert!(text.contains("#1 [Tx] 12:00:00.001 | AT"));
        assert!(text.contains("--- 标记：重启后 首次响应 ---"));
        assert!(text.contains("#2 [Rx] 12:00:00.002 | OK"));

        let oversize = format_diagnostic_snippet(
            &[(0, &lines[0])],
            &SnippetFormatParams {
                captured_at: "t",
                port: None,
                settings: "s",
                mode: "hex",
                scope: "s",
            },
            &HashMap::new(),
            |_| "A".repeat(32 * 1024 * 1024),
        );
        assert!(oversize.unwrap_err().contains("32 MiB"));
    }

    #[test]
    fn search_matches_case_and_whole_word() {
        let s = "AT+CSQ ok OK okay 中文OK";
        assert_eq!(find_search_matches(s, "ok", false, false).len(), 4);
        assert_eq!(find_search_matches(s, "ok", true, false).len(), 2);
        assert_eq!(find_search_matches(s, "ok", false, true).len(), 3);
    }
}
