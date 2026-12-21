use std::sync::{Arc, Mutex, MutexGuard};

use crate::buffer::log_line::{Dir, LogLine};
use crate::buffer::ring_buffer::RingBuffer;

pub struct HistorySnapshot {
    pub rows: Vec<(u64, Dir, Arc<LogLine>)>,
    pub latest_seq: u64,
    pub oldest_seq: Option<u64>,
    pub closed: bool,
}

pub type RangeSnapshot = HistorySnapshot;

struct RxHistoryInner {
    buf: RingBuffer<(u64, Dir, Arc<LogLine>)>,
    committed_seq: u64,
    closed: bool,
}

impl RxHistoryInner {
    fn push(&mut self, dir: Dir, mut line: LogLine, conn_id: Option<&str>) -> Arc<LogLine> {
        let seq = self.committed_seq + 1;
        line.seq = seq;
        line.conn_id = conn_id.map(str::to_owned);
        let line = Arc::new(line);
        self.buf.push((seq, dir, Arc::clone(&line)));
        self.committed_seq = seq;
        line
    }
}

/// 收发历史。行、已提交游标和 reader 关闭状态在同一把锁下发布。
pub struct RxHistory {
    conn_id: Option<String>,
    inner: Mutex<RxHistoryInner>,
    notify: tokio::sync::Notify,
}

impl RxHistory {
    pub fn new(capacity: usize) -> Self {
        RxHistory {
            conn_id: None,
            inner: Mutex::new(RxHistoryInner {
                buf: RingBuffer::new(capacity),
                committed_seq: 0,
                closed: false,
            }),
            notify: tokio::sync::Notify::new(),
        }
    }

    pub fn with_conn_id(capacity: usize, conn_id: String) -> Self {
        Self {
            conn_id: Some(conn_id),
            ..Self::new(capacity)
        }
    }

    pub fn conn_id(&self) -> Option<&str> {
        self.conn_id.as_deref()
    }

    fn lock(&self) -> MutexGuard<'_, RxHistoryInner> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub fn push(&self, dir: Dir, line: LogLine) -> Arc<LogLine> {
        let committed = self.lock().push(dir, line, self.conn_id());
        self.notify.notify_waiters();
        committed
    }

    /// 整批提交后一次唤醒所有已注册的等待者。
    pub fn push_many(&self, dir: Dir, lines: Vec<LogLine>) -> Vec<Arc<LogLine>> {
        if lines.is_empty() {
            return Vec::new();
        }
        let mut committed = Vec::with_capacity(lines.len());
        {
            let mut inner = self.lock();
            for line in lines {
                committed.push(inner.push(dir, line, self.conn_id()));
            }
        }
        self.notify.notify_waiters();
        committed
    }

    pub fn since_snapshot(&self, after_seq: u64) -> HistorySnapshot {
        self.range_snapshot(Some(after_seq), None)
    }

    /// (since_seq, until_seq] 区间内的行，以及同一时刻整个缓冲的边界。
    pub fn range_snapshot(&self, since_seq: Option<u64>, until_seq: Option<u64>) -> RangeSnapshot {
        let inner = self.lock();
        let oldest_seq = inner.buf.front().map(|row| row.0);
        // 保留的序号连续，直接跳到区间起点。旧游标被淘汰时从队首开始。
        let skip = match (since_seq, oldest_seq) {
            (Some(since), Some(oldest)) => since.saturating_sub(oldest - 1),
            _ => 0,
        };
        let rows = inner
            .buf
            .iter()
            .skip(usize::try_from(skip).unwrap_or(usize::MAX))
            .take_while(|row| row.0 <= until_seq.unwrap_or(u64::MAX))
            .cloned()
            .collect();
        HistorySnapshot {
            rows,
            latest_seq: inner.committed_seq,
            oldest_seq,
            closed: inner.closed,
        }
    }

    pub fn since(&self, after_seq: u64) -> (Vec<(u64, Dir, Arc<LogLine>)>, u64) {
        let snap = self.since_snapshot(after_seq);
        (snap.rows, snap.latest_seq)
    }

    pub fn latest_seq(&self) -> u64 {
        self.lock().committed_seq
    }

    /// 同时读取最早保留序号、最新提交序号及关闭状态，无需复制历史行。
    pub fn bounds_snapshot(&self) -> (Option<u64>, u64, bool) {
        let inner = self.lock();
        (
            inner.buf.front().map(|row| row.0),
            inner.committed_seq,
            inner.closed,
        )
    }

    /// 从现在开始等待时，在同一临界区确认 reader 仍开放并取得游标。
    pub fn open_cursor(&self) -> Option<u64> {
        let inner = self.lock();
        (!inner.closed).then_some(inner.committed_seq)
    }

    pub fn oldest_seq(&self) -> Option<u64> {
        self.lock().buf.front().map(|row| row.0)
    }

    pub fn close(&self) {
        self.lock().closed = true;
        self.notify.notify_waiters();
    }

    /// 等待者先 enable，再取快照，以免在检查游标和等待之间漏掉广播。
    pub fn notify(&self) -> &tokio::sync::Notify {
        &self.notify
    }

    #[cfg(test)]
    pub fn clear(&self) {
        self.lock().buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::log_line::{Dir, LogLine};

    fn rx(content: &[u8]) -> LogLine {
        LogLine::new("08:00:00.000".into(), Dir::Rx, content.to_vec(), &[], 0)
    }
    fn tx(content: &[u8]) -> LogLine {
        LogLine::new("08:00:00.000".into(), Dir::Tx, content.to_vec(), &[], 0)
    }

    #[test]
    fn push_and_push_many_return_the_arcs_stored_with_history_coordinates() {
        let h = RxHistory::with_conn_id(3, "session.7".into());
        assert_eq!(h.conn_id(), Some("session.7"));
        let mut stale = tx(b"AT");
        stale.seq = 42;
        stale.conn_id = Some("session.6".into());
        let single = h.push(Dir::Tx, stale);
        let batch = h.push_many(Dir::Rx, vec![rx(b"OK"), rx(b"RDY")]);
        let snap = h.since_snapshot(0);
        assert_eq!(batch.len(), 2);
        assert_eq!(snap.rows.len(), 3);
        let returned = std::iter::once(&single).chain(&batch);
        for ((seq, _, stored), returned) in snap.rows.iter().zip(returned) {
            assert!(Arc::ptr_eq(stored, returned));
            assert_eq!(returned.seq, *seq);
            assert_eq!(returned.conn_id.as_deref(), h.conn_id());
        }
        assert_eq!((single.seq, batch[0].seq, batch[1].seq), (1, 2, 3));
        assert_eq!(batch[0].raw, b"OK");
        assert_eq!(batch[1].raw, b"RDY");
    }

    #[test]
    fn bounds_snapshot_tracks_eviction_and_close_in_unbound_history() {
        let h = RxHistory::new(1);
        assert_eq!(h.conn_id(), None);
        assert_eq!(h.bounds_snapshot(), (None, 0, false));
        let batch = h.push_many(Dir::Rx, vec![rx(b"first"), rx(b"last")]);
        assert_eq!(batch.len(), 2);
        assert_eq!((batch[0].seq, batch[0].conn_id.as_deref()), (1, None));
        assert_eq!(h.bounds_snapshot(), (Some(2), 2, false));
        h.close();
        assert_eq!(h.bounds_snapshot(), (Some(2), 2, true));
    }

    #[test]
    fn concurrent_push_and_push_many_publish_contiguous_committed_seqs() {
        const ROUNDS: usize = 128;
        const BATCH: usize = 16;
        let total = ROUNDS * (BATCH + 1);
        let h = RxHistory::new(total);
        let start = std::sync::Barrier::new(3);
        std::thread::scope(|scope| {
            let batches = scope.spawn(|| {
                start.wait();
                for _ in 0..ROUNDS {
                    h.push_many(Dir::Rx, vec![rx(b"rx"); BATCH]);
                }
            });
            let singles = scope.spawn(|| {
                start.wait();
                for _ in 0..ROUNDS {
                    h.push(Dir::Tx, tx(b"tx"));
                }
            });
            start.wait();
            let mut cursor = 0;
            loop {
                let finished = batches.is_finished() && singles.is_finished();
                let published = h.latest_seq();
                let (rows, latest) = h.since(cursor);
                for (seq, _, _) in rows {
                    cursor += 1;
                    assert_eq!(seq, cursor);
                }
                assert_eq!(latest, cursor);
                assert!(published <= cursor, "latest_seq exposed an uncommitted row");
                if finished {
                    assert_eq!(cursor, total as u64);
                    break;
                }
                std::thread::yield_now();
            }
        });
    }

    #[test]
    fn push_wakes_both_registered_waiters() {
        let h = RxHistory::new(2);
        let first = h.notify().notified();
        let second = h.notify().notified();
        tokio::pin!(first, second);
        assert!(!first.as_mut().enable());
        assert!(!second.as_mut().enable());
        h.push(Dir::Rx, rx(b"RDY"));
        assert!(first.as_mut().enable());
        assert!(second.as_mut().enable());
    }

    #[test]
    fn close_wakes_waiters_and_preserves_the_final_row() {
        let h = RxHistory::new(2);
        assert_eq!(h.open_cursor(), Some(0));
        h.push(Dir::Rx, rx(b"RDY"));
        assert_eq!(h.open_cursor(), Some(1));
        let first = h.notify().notified();
        let second = h.notify().notified();
        tokio::pin!(first, second);
        assert!(!first.as_mut().enable());
        assert!(!second.as_mut().enable());
        h.close();
        assert!(first.as_mut().enable());
        assert!(second.as_mut().enable());
        h.close(); // monitor fallback
        assert_eq!(h.open_cursor(), None);
        let snap = h.since_snapshot(0);
        assert!(snap.closed);
        assert_eq!(snap.latest_seq, 1);
        assert_eq!(snap.oldest_seq, Some(1));
        assert_eq!(snap.rows.len(), 1);
        assert_eq!(snap.rows[0].2.ascii, "RDY");
    }

    #[test]
    fn range_snapshot_shares_rows_and_reports_whole_buffer_bounds() {
        let h = RxHistory::new(3);
        h.push_many(Dir::Rx, vec![rx(b"a"), rx(b"b"), rx(b"c"), rx(b"d")]);
        let since = h.since_snapshot(1);
        let range = h.range_snapshot(Some(2), Some(3));
        assert!(!range.closed);
        assert_eq!(range.oldest_seq, Some(2));
        assert_eq!(range.latest_seq, 4);
        assert_eq!(range.rows.len(), 1);
        assert_eq!(range.rows[0].0, 3);
        assert!(std::sync::Arc::ptr_eq(&range.rows[0].2, &since.rows[1].2));
        assert_eq!(h.range_snapshot(None, Some(2)).rows.len(), 1);
        assert_eq!(h.range_snapshot(Some(3), None).rows.len(), 1);
        assert_eq!(h.range_snapshot(None, None).rows.len(), 3);
        assert!(h.range_snapshot(Some(4), Some(3)).rows.is_empty());
        assert!(h.since_snapshot(u64::MAX).rows.is_empty());
        h.clear();
        assert_eq!(range.rows[0].2.ascii, "c");
        let empty = h.since_snapshot(0);
        assert!(empty.rows.is_empty());
        assert_eq!(empty.oldest_seq, None);
        assert_eq!(empty.latest_seq, 4);
    }

    #[test]
    fn test_seq_monotonic_from_1() {
        let h = RxHistory::new(100);
        let s1 = h.push(Dir::Rx, rx(b"OK")).seq;
        let s2 = h.push(Dir::Tx, tx(b"AT")).seq;
        assert_eq!(s1, 1);
        assert_eq!(s2, 2);
        assert_eq!(h.latest_seq(), 2);
    }

    /// push_many:连续 seq、按插入序可见、可与逐行 push 混用、空批为 no-op。
    #[test]
    fn test_push_many_contiguous_seqs() {
        let h = RxHistory::new(100);
        h.push_many(Dir::Rx, vec![rx(b"a"), rx(b"b"), rx(b"c")]);
        let (rows, latest) = h.since(0);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].0, 1);
        assert_eq!(rows[1].0, 2);
        assert_eq!(rows[2].0, 3);
        assert_eq!(
            rows.iter().map(|(_, d, _)| *d).collect::<Vec<_>>(),
            vec![Dir::Rx, Dir::Rx, Dir::Rx]
        );
        assert_eq!(latest, 3);

        // 与逐行 push 混用,seq 接续单调
        h.push(Dir::Tx, tx(b"d"));
        let (rows, latest) = h.since(3);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, 4);
        assert_eq!(rows[0].1, Dir::Tx);
        assert_eq!(latest, 4);

        // 空批 no-op(seq 不前进)
        let before = h.latest_seq();
        assert!(h.push_many(Dir::Rx, Vec::new()).is_empty());
        assert_eq!(h.latest_seq(), before);
    }

    /// push_many 容量溢出:整批进环缓冲,超出容量的最旧行被挤出(与逐行一致)。
    #[test]
    fn test_push_many_overflow_drops_oldest() {
        let h = RxHistory::new(3);
        h.push(Dir::Rx, rx(b"old1")); // seq1
        h.push_many(Dir::Rx, vec![rx(b"a"), rx(b"b"), rx(b"c"), rx(b"d")]); // seq2..5
        let (rows, _) = h.since(0);
        // 容量 3:只剩 b,c,d
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter()
                .map(|(_, _, l)| l.ascii.clone())
                .collect::<Vec<_>>(),
            vec!["b", "c", "d"]
        );
    }

    #[test]
    fn test_since_filters_after_seq() {
        let h = RxHistory::new(100);
        h.push(Dir::Rx, rx(b"line1")); // seq1
        let mid = h.push(Dir::Tx, tx(b"line2")).seq; // seq2
        h.push(Dir::Rx, rx(b"line3")); // seq3
        let (rows, latest) = h.since(mid);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, 3);
        assert_eq!(rows[0].1, Dir::Rx);
        assert_eq!(rows[0].2.ascii, "line3");
        assert_eq!(latest, 3);
    }

    #[test]
    fn test_since_empty_when_no_new() {
        let h = RxHistory::new(100);
        h.push(Dir::Rx, rx(b"only"));
        let (rows, latest) = h.since(h.latest_seq());
        assert!(rows.is_empty());
        assert_eq!(latest, 1);
    }

    #[test]
    fn test_capacity_overflow_drops_oldest() {
        let h = RxHistory::new(2);
        let s1 = h.push(Dir::Rx, rx(b"a")).seq; // seq1
        h.push(Dir::Tx, tx(b"b")); // seq2
        h.push(Dir::Rx, rx(b"c")); // seq3,a 被挤出
        let (rows, _) = h.since(0);
        assert_eq!(rows.len(), 2);
        // 最旧的 a(seq1)已不在
        assert!(rows.iter().all(|(s, _, _)| *s != s1));
        // 但 since(0) 仍只返回 buffer 内现存的(seq2,seq3)
        assert_eq!(rows[0].2.ascii, "b");
        assert_eq!(rows[0].1, Dir::Tx);
        assert_eq!(rows[1].2.ascii, "c");
        assert_eq!(rows[1].1, Dir::Rx);
    }

    /// oldest_seq 反映 buffer 内实际最旧行:未溢出时=1,溢出后随之前移。
    /// get_history_since 靠它判断"游标之后的行是否已被挤出"。
    #[test]
    fn test_oldest_seq_tracks_eviction() {
        let h = RxHistory::new(2);
        assert_eq!(h.oldest_seq(), None); // 空 buffer
        h.push(Dir::Rx, rx(b"a")); // seq1
        assert_eq!(h.oldest_seq(), Some(1));
        h.push(Dir::Tx, tx(b"b")); // seq2,未满
        assert_eq!(h.oldest_seq(), Some(1));
        h.push(Dir::Rx, rx(b"c")); // seq3,seq1 被挤出
        assert_eq!(h.oldest_seq(), Some(2));
        h.push(Dir::Rx, rx(b"d")); // seq4,seq2 被挤出
        assert_eq!(h.oldest_seq(), Some(3));
        // 游标停在 seq1 的 agent:oldest(3) > seq+1(2) → 中间有洞(seq2 丢了)
        assert!(h.oldest_seq().unwrap() > 1 + 1);
    }

    #[test]
    fn test_latest_seq_zero_when_empty() {
        let h = RxHistory::new(100);
        assert_eq!(h.latest_seq(), 0);
        let (rows, latest) = h.since(0);
        assert!(rows.is_empty());
        assert_eq!(latest, 0);
    }

    #[test]
    fn test_clear() {
        let h = RxHistory::new(100);
        h.push(Dir::Rx, rx(b"x"));
        h.clear();
        assert_eq!(h.latest_seq(), 1); // seq 不回退,但 buffer 空
        let (rows, _) = h.since(0);
        assert!(rows.is_empty());
    }

    /// tx+rx 混合:since 返回全部行(含 tx),send_and_read 语义靠调用方过滤 tx。
    /// 这里验证 history 本身不过滤——完整保留 tx+rx,过滤责任在 send_and_read。
    #[test]
    fn test_mixed_tx_rx_kept_together() {
        let h = RxHistory::new(100);
        let s0 = h.latest_seq();
        h.push(Dir::Tx, tx(b"AT")); // seq1: 发的命令
        h.push(Dir::Rx, rx(b"")); // seq2: 空行
        h.push(Dir::Rx, rx(b"OK")); // seq3: 模组响应
        let (rows, latest) = h.since(s0);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].1, Dir::Tx); // tx 也在
        assert_eq!(rows[1].1, Dir::Rx);
        assert_eq!(rows[2].1, Dir::Rx);
        assert_eq!(latest, 3);
        // 调用方过滤 tx 只取 rx:模拟 send_and_read 的行为
        let rx_only: Vec<_> = rows.into_iter().filter(|(_, d, _)| *d == Dir::Rx).collect();
        assert_eq!(rx_only.len(), 2);
        assert_eq!(rx_only[1].2.ascii, "OK");
    }

    use std::time::Duration;
    use tokio::time::timeout;

    // 验证"先查后等、醒来重查"模式:等待时被 push 唤醒,重查能拿到新行。
    #[tokio::test]
    async fn test_notify_wakes_waiter() {
        let h = std::sync::Arc::new(RxHistory::new(100));
        // 先查:此刻无数据,seq0=0
        let (rows, seq0) = h.since(0);
        assert!(rows.is_empty());
        // 异步等 notify,带 1s 超时(避免永远挂起)
        let notified = h.notify().notified();
        // 另一线程 50ms 后 push
        let h2 = h.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            h2.push(Dir::Rx, rx(b"late"));
        });
        // 等待被唤醒(应在 ~50ms 后,push 调 notify_waiters)
        timeout(Duration::from_secs(1), notified)
            .await
            .expect("notify 未唤醒");
        // 醒来重查
        let (rows2, _) = h.since(seq0);
        assert_eq!(rows2.len(), 1);
        assert_eq!(rows2[0].2.ascii, "late");
    }

    // 验证超时路径:无人 push 时 timeout 正常到期,不漏唤醒也不死等。
    #[tokio::test]
    async fn test_timeout_when_no_push() {
        let h = RxHistory::new(100);
        let seq0 = h.latest_seq();
        let notified = h.notify().notified();
        let r = timeout(Duration::from_millis(50), notified).await;
        assert!(r.is_err(), "无 push 时应超时");
        let (rows, _) = h.since(seq0);
        assert!(rows.is_empty());
    }
}
