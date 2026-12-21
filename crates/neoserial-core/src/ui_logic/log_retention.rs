//! 日志双上限（行数 + 原始字节数）FIFO 保留缓存与超长行占位省略。
//!
//! 1:1 对齐原 `src/lib/logRetention.ts` 契约，并采用 `VecDeque` 实现 O(1) 头部淘汰。

use std::collections::VecDeque;
use std::sync::Arc;

use crate::buffer::log_line::{Dir, LogLine};

pub const DEFAULT_MAX_LOG_LINES: usize = 5_000;
pub const MIN_LOG_LINES: usize = 1_000;
pub const MAX_LOG_LINES_LIMIT: usize = 10_000;

pub const LOG_MIB: usize = 1024 * 1024;
pub const DEFAULT_MAX_LOG_BYTES: usize = 4 * LOG_MIB;
pub const MIN_LOG_BYTES: usize = LOG_MIB;
pub const MAX_LOG_BYTES_LIMIT: usize = 16 * LOG_MIB;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogLimits {
    pub lines: usize,
    pub bytes: usize,
}

impl Default for LogLimits {
    fn default() -> Self {
        Self {
            lines: DEFAULT_MAX_LOG_LINES,
            bytes: DEFAULT_MAX_LOG_BYTES,
        }
    }
}

/// 将设置中的行数/字节数上限收敛到合法区间（缺失或异常值回落默认）。
pub fn resolve_log_limits(
    ring_buffer_capacity: Option<usize>,
    log_buffer_max_bytes: Option<usize>,
) -> LogLimits {
    let lines = ring_buffer_capacity
        .map(|v| v.clamp(MIN_LOG_LINES, MAX_LOG_LINES_LIMIT))
        .unwrap_or(DEFAULT_MAX_LOG_LINES);
    let bytes = log_buffer_max_bytes
        .map(|v| v.clamp(MIN_LOG_BYTES, MAX_LOG_BYTES_LIMIT))
        .unwrap_or(DEFAULT_MAX_LOG_BYTES);
    LogLimits { lines, bytes }
}

/// 千分位整数格式化（用于超长行省略提示文本）。
fn format_with_commas(n: usize) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        let rem = bytes.len() - idx;
        if idx > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

/// 界面日志缓存中的单条记录。
///
/// 正常行零拷贝持有 `Arc<LogLine>`；超过字节上限的超大行转为省略占位，
/// 保留时间/方向/坐标元数据且不修改原始 `Arc<LogLine>`。
#[derive(Clone, Debug)]
pub struct RetainedLogLine {
    pub seq: u64,
    pub conn_id: Option<String>,
    pub ts: String,
    pub ts_ms: u64,
    pub dir: Dir,
    pub is_error: bool,
    pub line_index: u64,
    /// 若内容超限被省略，此处记录被省略的原始字节数，且 `source` 不再持有大缓冲。
    pub omitted_bytes: Option<usize>,
    /// 正常行直接共享底层 `Arc<LogLine>`（零拷贝）；省略行则为 `None`。
    source: Option<Arc<LogLine>>,
    omitted_ascii: Option<String>,
}

impl RetainedLogLine {
    pub fn from_arc(line: Arc<LogLine>) -> Self {
        Self {
            seq: line.seq,
            conn_id: line.conn_id.clone(),
            ts: line.ts.clone(),
            ts_ms: line.ts_ms,
            dir: line.dir,
            is_error: line.is_error,
            line_index: line.line_index,
            omitted_bytes: None,
            source: Some(line),
            omitted_ascii: None,
        }
    }

    /// 构造保留元数据但丢弃大 payload 的省略占位记录（不修改原始 `LogLine`）。
    pub fn omitted(&self) -> Self {
        let raw_len = self.omitted_bytes.unwrap_or_else(|| self.raw_bytes().len());
        Self {
            seq: self.seq,
            conn_id: self.conn_id.clone(),
            ts: self.ts.clone(),
            ts_ms: self.ts_ms,
            dir: self.dir,
            is_error: self.is_error,
            line_index: self.line_index,
            omitted_bytes: Some(raw_len),
            source: None,
            omitted_ascii: Some(format!(
                "日志内容过大，已省略 {} 字节。",
                format_with_commas(raw_len)
            )),
        }
    }

    pub fn raw_bytes(&self) -> &[u8] {
        match &self.source {
            Some(line) => &line.raw,
            None => &[],
        }
    }

    pub fn ascii_text(&self) -> &str {
        if let Some(msg) = &self.omitted_ascii {
            msg.as_str()
        } else if let Some(line) = &self.source {
            line.ascii.as_str()
        } else {
            ""
        }
    }

    pub fn source_arc(&self) -> Option<&Arc<LogLine>> {
        self.source.as_ref()
    }
}

/// 行数 + 原始字节双上限保留缓存（O(1) 字节统计、O(1) 头部淘汰）。
#[derive(Default, Debug)]
pub struct LogRetentionBuffer {
    lines: VecDeque<RetainedLogLine>,
    raw_bytes: usize,
    evicted: usize,
}

impl LogRetentionBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn lines(&self) -> &VecDeque<RetainedLogLine> {
        &self.lines
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn raw_bytes(&self) -> usize {
        self.raw_bytes
    }

    /// 自上次清空以来实际淘汰的记录数，排除去重、暂停和暂存的记录。
    pub fn evicted(&self) -> usize {
        self.evicted
    }

    fn prepare(&mut self, line: RetainedLogLine, limits: LogLimits) -> RetainedLogLine {
        let record = if line.raw_bytes().len() > limits.bytes {
            line.omitted()
        } else {
            line
        };
        self.raw_bytes += record.raw_bytes().len();
        record
    }

    fn enforce(&mut self, limits: LogLimits) -> usize {
        let mut dropped = 0usize;
        while !self.lines.is_empty()
            && (self.lines.len() > limits.lines || self.raw_bytes > limits.bytes)
        {
            if let Some(front) = self.lines.pop_front() {
                self.raw_bytes = self.raw_bytes.saturating_sub(front.raw_bytes().len());
                dropped += 1;
            }
        }
        self.evicted = self.evicted.saturating_add(dropped);
        dropped
    }

    /// 批量追加并返回本次被淘汰的头部行数。
    pub fn append(
        &mut self,
        batch: impl IntoIterator<Item = RetainedLogLine>,
        limits: LogLimits,
    ) -> usize {
        for line in batch {
            let prepared = self.prepare(line, limits);
            self.lines.push_back(prepared);
        }
        self.enforce(limits)
    }

    /// 在指定索引插入一批历史行并返回本次被淘汰的头部行数。
    pub fn insert(
        &mut self,
        at: usize,
        batch: impl IntoIterator<Item = RetainedLogLine>,
        limits: LogLimits,
    ) -> usize {
        let prepared: Vec<RetainedLogLine> = batch
            .into_iter()
            .map(|line| self.prepare(line, limits))
            .collect();
        if prepared.is_empty() {
            return 0;
        }
        let pos = at.min(self.lines.len());
        if pos == self.lines.len() {
            self.lines.extend(prepared);
        } else if pos == 0 {
            for item in prepared.into_iter().rev() {
                self.lines.push_front(item);
            }
        } else {
            let tail = self.lines.split_off(pos);
            self.lines.extend(prepared);
            self.lines.extend(tail);
        }
        self.enforce(limits)
    }

    /// 上限调低后立即省略存量超大行并裁剪，返回是否发生了变化（及淘汰数）。
    pub fn trim(&mut self, limits: LogLimits) -> (bool, usize) {
        let mut omitted_any = false;
        for slot in self.lines.iter_mut() {
            let cost = slot.raw_bytes().len();
            if cost > limits.bytes {
                self.raw_bytes = self.raw_bytes.saturating_sub(cost);
                *slot = slot.omitted();
                omitted_any = true;
            }
        }
        let dropped = self.enforce(limits);
        (omitted_any || dropped > 0, dropped)
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.raw_bytes = 0;
        self.evicted = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(n: u64, size: usize) -> (Arc<LogLine>, RetainedLogLine) {
        let raw = vec![b'A'; size];
        let mut line = LogLine::new(n.to_string(), Dir::Rx, raw, &[], n);
        line.ascii = "A".repeat(size);
        let arc = Arc::new(line);
        let retained = RetainedLogLine::from_arc(Arc::clone(&arc));
        (arc, retained)
    }

    #[test]
    fn old_missing_and_invalid_limits_resolve_to_bounded_values() {
        assert_eq!(
            resolve_log_limits(None, None),
            LogLimits {
                lines: 5000,
                bytes: 4 * LOG_MIB
            }
        );
        assert_eq!(
            resolve_log_limits(Some(100_000), None),
            LogLimits {
                lines: 10_000,
                bytes: 4 * LOG_MIB
            }
        );
        assert_eq!(
            resolve_log_limits(Some(0), Some(0)),
            LogLimits {
                lines: 1000,
                bytes: LOG_MIB
            }
        );
        assert_eq!(
            resolve_log_limits(None, Some(100 * LOG_MIB)).bytes,
            16 * LOG_MIB
        );
    }

    #[test]
    fn byte_and_row_limits_independently_evict_oldest_records() {
        let mut buf = LogRetentionBuffer::new();
        let limits = LogLimits {
            lines: 10,
            bytes: 10,
        };
        buf.append([row(1, 3).1, row(2, 4).1, row(3, 3).1], limits);
        assert_eq!(buf.raw_bytes(), 10);

        buf.append([row(4, 1).1], limits);
        let ids: Vec<u64> = buf.lines().iter().map(|l| l.line_index).collect();
        assert_eq!(ids, vec![2, 3, 4]);
        assert_eq!(buf.raw_bytes(), 8);

        let (changed, dropped) = buf.trim(LogLimits {
            lines: 2,
            bytes: 10,
        });
        assert!(changed);
        assert_eq!(dropped, 1);
        let ids: Vec<u64> = buf.lines().iter().map(|l| l.line_index).collect();
        assert_eq!(ids, vec![3, 4]);
        assert_eq!(buf.raw_bytes(), 4);
    }

    #[test]
    fn history_insertion_preserves_chronological_order_and_byte_accounting() {
        let mut buf = LogRetentionBuffer::new();
        let limits = LogLimits {
            lines: 10,
            bytes: 10,
        };
        let (arc3, r3) = row(3, 3);
        buf.append([r3, row(4, 3).1], limits);
        buf.insert(0, [row(1, 3).1, row(2, 3).1], limits);
        let ids: Vec<u64> = buf.lines().iter().map(|l| l.line_index).collect();
        assert_eq!(ids, vec![2, 3, 4]);
        assert!(Arc::ptr_eq(buf.lines()[1].source_arc().unwrap(), &arc3));
        assert_eq!(buf.raw_bytes(), 9);

        buf.insert(1, [row(5, 2).1], limits);
        let ids: Vec<u64> = buf.lines().iter().map(|l| l.line_index).collect();
        assert_eq!(ids, vec![5, 3, 4]);
        assert_eq!(buf.raw_bytes(), 8);
    }

    #[test]
    fn oversized_payload_becomes_metadata_preserving_notice_without_mutating_source() {
        let mut buf = LogRetentionBuffer::new();
        let (arc_big, r_big) = row(2, 11);
        buf.append(
            [row(1, 3).1, r_big],
            LogLimits {
                lines: 10,
                bytes: 10,
            },
        );
        assert_eq!(buf.len(), 2);
        assert_eq!(buf.lines()[1].omitted_bytes, Some(11));
        assert_eq!(buf.lines()[1].ts, "2");
        assert_eq!(buf.lines()[1].dir, Dir::Rx);
        assert!(buf.lines()[1].raw_bytes().is_empty());
        assert!(buf.lines()[1].ascii_text().contains("已省略 11 字节"));
        assert_eq!(buf.raw_bytes(), 3);
        assert_eq!(arc_big.raw.len(), 11, "不得修改原始 Arc<LogLine>");
    }

    #[test]
    fn lowering_byte_limit_omits_existing_oversized_row_and_prunes_immediately() {
        let mut buf = LogRetentionBuffer::new();
        buf.append(
            [row(1, 3).1, row(2, 11).1, row(3, 4).1],
            LogLimits {
                lines: 10,
                bytes: 20,
            },
        );
        let (changed, _) = buf.trim(LogLimits {
            lines: 10,
            bytes: 10,
        });
        assert!(changed);
        let ids: Vec<u64> = buf.lines().iter().map(|l| l.line_index).collect();
        assert_eq!(ids, vec![1, 2, 3]);
        assert_eq!(buf.lines()[1].omitted_bytes, Some(11));
        assert_eq!(buf.raw_bytes(), 7);
        assert!(
            !buf.trim(LogLimits {
                lines: 10,
                bytes: 10
            })
            .0
        );
    }

    #[test]
    fn clear_and_large_bursts_remain_bounded() {
        let mut buf = LogRetentionBuffer::new();
        buf.append(
            (0..20_000u64).map(|i| row(i, 1).1),
            LogLimits {
                lines: 10_000,
                bytes: 7_000,
            },
        );
        assert_eq!(buf.len(), 7_000);
        assert_eq!(buf.raw_bytes(), 7_000);
        assert_eq!(buf.lines()[0].line_index, 13_000);

        buf.clear();
        assert_eq!(buf.len(), 0);
        assert_eq!(buf.raw_bytes(), 0);

        buf.append(
            (0..20u64).map(|i| row(i, 11).1),
            LogLimits {
                lines: 5,
                bytes: 10,
            },
        );
        assert_eq!(buf.len(), 5);
        assert_eq!(buf.raw_bytes(), 0);
    }
}
