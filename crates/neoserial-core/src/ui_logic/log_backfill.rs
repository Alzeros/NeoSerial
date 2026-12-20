//! 窗口日志历史回填、实时事件暂存与跨重连去重状态机。
//!
//! 1:1 复刻原 `src/lib/windowLogBackfill.ts` 全部竞态与去重语义，改为纯同步驱动状态机，
//! 便于 GPUI 异步任务与 Rust 单元测试共用同一状态转移逻辑。

use std::collections::{HashSet, VecDeque};

use crate::buffer::log_line::Dir;
use crate::connection::ConnectionState;
use crate::services::connection::WindowConnState;
use crate::ui_logic::log_retention::{
    LogLimits, LogRetentionBuffer, MAX_LOG_LINES_LIMIT, RetainedLogLine,
};

const RETIRED_CONNECTION_LIMIT: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveConnection {
    token: u64,
    port: String,
    id: Option<String>,
}

/// 有限容量的 FIFO 集合（插入超限时按最老顺序淘汰，与 JS `Set` 插入序一致）。
#[derive(Default, Debug)]
struct BoundedSet<T: Eq + std::hash::Hash + Clone> {
    set: HashSet<T>,
    order: VecDeque<T>,
}

impl<T: Eq + std::hash::Hash + Clone> BoundedSet<T> {
    fn contains(&self, value: &T) -> bool {
        self.set.contains(value)
    }

    fn remember(&mut self, value: T, limit: usize) {
        if self.set.insert(value.clone()) {
            self.order.push_back(value);
            if self.set.len() > limit {
                if let Some(oldest) = self.order.pop_front() {
                    self.set.remove(&oldest);
                }
            }
        }
    }

    fn clear(&mut self) {
        self.set.clear();
        self.order.clear();
    }
}

/// 正数键 = 已提交 `seq`；负数键 = 旧版 `line_index`（仅在无 `conn_id` 时使用）。
fn dedup_key(line: &RetainedLogLine) -> Option<i64> {
    if line.conn_id.is_some() {
        if line.seq > 0 {
            return i64::try_from(line.seq).ok();
        }
    } else if line.line_index > 0 {
        return i64::try_from(line.line_index).ok().map(|v| -v);
    }
    None
}

/// 连接变更后需要宿主异步拉取的回填请求句柄。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackfillRequest {
    pub token: u64,
    pub port: String,
    pub conn_id: Option<String>,
    pub initial: bool,
}

/// 拉完历史后准备拉取字节计数器的代际令牌。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CounterSyncToken {
    pub token: u64,
    pub rx_version: u64,
    pub tx_version: u64,
}

/// 窗口挂载初始化查询令牌。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InitToken(u64);

/// 窗口日志回填与去重控制器（持有窗口的 `LogRetentionBuffer`）。
pub struct WindowLogBackfill {
    pub buffer: LogRetentionBuffer,
    active: Option<ActiveConnection>,
    version: u64,
    disposed: bool,
    retired: BoundedSet<String>,
    pending: LogRetentionBuffer,
    live: BoundedSet<i64>,
    covered: BoundedSet<i64>,
    live_count: usize,
    rx_byte_version: u64,
    tx_byte_version: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub current_state: Option<ConnectionState>,
}

impl Default for WindowLogBackfill {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowLogBackfill {
    pub fn new() -> Self {
        Self {
            buffer: LogRetentionBuffer::new(),
            active: None,
            version: 0,
            disposed: false,
            retired: BoundedSet::default(),
            pending: LogRetentionBuffer::new(),
            live: BoundedSet::default(),
            covered: BoundedSet::default(),
            live_count: 0,
            rx_byte_version: 0,
            tx_byte_version: 0,
            rx_bytes: 0,
            tx_bytes: 0,
            current_state: None,
        }
    }

    /// 窗口挂载时发起首次状态查询，返回版本号令牌。
    pub fn begin_initialize(&self) -> Option<InitToken> {
        if self.version != 0 || self.disposed {
            return None;
        }
        Some(InitToken(self.version))
    }

    /// 只有实际接受的连接事件才推进版本，宿主据此忽略延迟到达的旧连接事件。
    pub fn version(&self) -> u64 {
        self.version
    }

    /// 使清空前仍在途的历史失效，保留当前连接的实时数据去重表。
    pub fn clear_display(&mut self) {
        self.buffer.clear();
        self.pending.clear();
        self.live_count = 0;
        if let Some(active) = &mut self.active {
            self.version += 1;
            active.token = self.version;
        }
    }

    /// 应用首次状态查询结果；若期间已收到新连接事件则自动忽略。
    pub fn apply_initialize(
        &mut self,
        token: InitToken,
        state: WindowConnState,
        paused: bool,
        limits: LogLimits,
    ) -> Option<BackfillRequest> {
        if self.disposed || self.version != token.0 {
            return None;
        }
        self.on_connection_change(
            ConnectionState {
                connected: state.connected,
                port: state.port,
                conn_id: state.conn_id,
                baud_rate: state.baud,
            },
            true,
            paused,
            limits,
        )
    }

    /// 处理连接状态变化（含挂载、新连、重连、断开、接管）。
    /// 返回 `Some(BackfillRequest)` 时调用方应拉取该连接的 `get_window_history` 并调用 `apply_history`。
    pub fn on_connection_change(
        &mut self,
        state: ConnectionState,
        initial: bool,
        paused: bool,
        limits: LogLimits,
    ) -> Option<BackfillRequest> {
        if self.disposed {
            return None;
        }
        let id = state.conn_id.clone();
        if state.connected {
            let port = state.port.as_deref()?;
            if let Some(ref cid) = id {
                if self.retired.contains(cid) {
                    return None;
                }
            }
            if let (Some(cid), Some(prev)) = (&id, &self.active) {
                if prev.id.as_deref() == Some(cid.as_str()) && prev.port == port {
                    return None;
                }
            }
        } else {
            if let Some(ref cid) = id {
                if self.active.as_ref().and_then(|a| a.id.as_deref()) != Some(cid.as_str()) {
                    self.retired.remember(cid.clone(), RETIRED_CONNECTION_LIMIT);
                    return None;
                }
            }
            if let Some(ref prev) = self.active {
                if prev.id != id
                    || state
                        .port
                        .as_deref()
                        .is_some_and(|p| p != prev.port.as_str())
                {
                    return None;
                }
            }
        }

        if let Some(prev_id) = self.active.as_ref().and_then(|a| a.id.clone()) {
            self.retired.remember(prev_id, RETIRED_CONNECTION_LIMIT);
        }

        self.version += 1;
        let token = self.version;
        self.live.clear();
        self.covered.clear();
        self.live_count = 0;

        let next_active = if state.connected {
            state.port.clone().map(|port| ActiveConnection {
                token,
                port,
                id: id.clone(),
            })
        } else {
            None
        };
        self.active = next_active.clone();
        self.current_state = Some(state);

        let conn = next_active?;
        self.drain_pending(conn.id.as_deref(), paused, limits);
        Some(BackfillRequest {
            token,
            port: conn.port,
            conn_id: conn.id,
            initial,
        })
    }

    /// 合并异步拉回的历史快照，并返回计数器同步令牌；若连接已被取代返回 `None`。
    pub fn apply_history(
        &mut self,
        req: &BackfillRequest,
        rows: Vec<RetainedLogLine>,
        limits: LogLimits,
    ) -> Option<CounterSyncToken> {
        if self.disposed {
            return None;
        }
        let active = self.active.as_ref()?;
        if active.token != req.token {
            return None;
        }
        if !rows.is_empty() {
            self.merge_history(rows, req.conn_id.as_deref(), limits);
        }
        Some(CounterSyncToken {
            token: req.token,
            rx_version: self.rx_byte_version,
            tx_version: self.tx_byte_version,
        })
    }

    /// 回填后应用 `get_window_conn_state` 字节计数器（期间若收到实时/清零更新则该方向跳过覆盖）。
    pub fn apply_counters(&mut self, sync: CounterSyncToken, counters: &WindowConnState) {
        if self.disposed {
            return;
        }
        let Some(active) = &self.active else {
            return;
        };
        if active.token != sync.token
            || !counters.connected
            || counters.port.as_deref() != Some(active.port.as_str())
            || counters.conn_id != active.id
        {
            return;
        }
        if let Some(rx) = counters.rx_bytes {
            if self.rx_byte_version == sync.rx_version {
                self.rx_bytes = rx;
            }
        }
        if let Some(tx) = counters.tx_bytes {
            if self.tx_byte_version == sync.tx_version {
                self.tx_bytes = tx;
            }
        }
    }

    pub fn update_bytes(&mut self, dir: Dir, port: &str, total: u64) {
        if self.disposed {
            return;
        }
        if let Some(active) = &self.active {
            if active.port != port {
                return;
            }
        }
        match dir {
            Dir::Rx => {
                self.rx_byte_version += 1;
                self.rx_bytes = total;
            }
            Dir::Tx => {
                self.tx_byte_version += 1;
                self.tx_bytes = total;
            }
        }
    }

    /// 接收实时到来的 Rx/Tx 批次。暂停时丢弃；未确认归属连接的行暂存 `pending`。
    pub fn receive(&mut self, rows: Vec<RetainedLogLine>, paused: bool, limits: LogLimits) {
        if self.disposed || paused {
            return;
        }
        self.accept(rows, paused, limits);
    }

    fn accept(&mut self, rows: Vec<RetainedLogLine>, paused: bool, limits: LogLimits) {
        let mut fresh = Vec::new();
        let mut pending = Vec::new();
        let active_id = self.active.as_ref().and_then(|a| a.id.as_deref());
        let has_active = self.active.is_some();

        for row in rows {
            if let Some(ref cid) = row.conn_id {
                if Some(cid.as_str()) != active_id {
                    if !self.retired.contains(cid) {
                        pending.push(row);
                    }
                    continue;
                }
            }
            if has_active {
                if let Some(k) = dedup_key(&row) {
                    if self.live.contains(&k) || self.covered.contains(&k) {
                        continue;
                    }
                    self.live.remember(k, MAX_LOG_LINES_LIMIT);
                }
            }
            fresh.push(row);
        }

        if !pending.is_empty() {
            self.pending.append(pending, limits);
        }
        self.live_count = (self.live_count + fresh.len()).min(MAX_LOG_LINES_LIMIT);
        if fresh.is_empty() {
            return;
        }
        if paused {
            let at = self.buffer.len();
            self.buffer.insert(at, fresh, limits);
        } else {
            self.buffer.append(fresh, limits);
        }
    }

    fn drain_pending(&mut self, id: Option<&str>, paused: bool, limits: LogLimits) {
        if self.pending.is_empty() {
            return;
        }
        let mut ready = Vec::new();
        let mut remaining = Vec::new();
        for row in self.pending.lines().iter().cloned() {
            if row.conn_id.as_deref() == id {
                ready.push(row);
            } else if let Some(ref cid) = row.conn_id {
                if !self.retired.contains(cid) {
                    remaining.push(row);
                }
            }
        }
        self.pending.clear();
        if !remaining.is_empty() {
            self.pending.append(remaining, limits);
        }
        self.accept(ready, paused, limits);
    }

    fn merge_history(&mut self, rows: Vec<RetainedLogLine>, id: Option<&str>, limits: LogLimits) {
        let start = self.buffer.len().saturating_sub(self.live_count);
        let tail_keys: Vec<Option<i64>> = self
            .buffer
            .lines()
            .iter()
            .skip(start)
            .map(dedup_key)
            .collect();
        let tail_len = tail_keys.len();

        let mut at = 0usize;
        let mut batch: Vec<RetainedLogLine> = Vec::new();

        let flush =
            |buffer: &mut LogRetentionBuffer, batch: &mut Vec<RetainedLogLine>, at: usize| {
                if !batch.is_empty() {
                    let insert_pos = buffer.len().saturating_sub(tail_len - at);
                    buffer.insert(insert_pos, std::mem::take(batch), limits);
                }
            };

        for row in rows {
            if row.conn_id.is_some() && row.conn_id.as_deref() != id {
                continue;
            }
            if let Some(k) = dedup_key(&row) {
                if self.covered.contains(&k) {
                    continue;
                }
                self.covered.remember(k, MAX_LOG_LINES_LIMIT);
                if self.live.contains(&k) {
                    continue;
                }
                let mut next = at;
                while next < tail_len {
                    let Some(other) = tail_keys[next] else {
                        break;
                    };
                    if other.signum() != k.signum() || other.unsigned_abs() >= k.unsigned_abs() {
                        break;
                    }
                    next += 1;
                }
                if next != at {
                    flush(&mut self.buffer, &mut batch, at);
                    at = next;
                }
            }
            batch.push(row);
        }
        flush(&mut self.buffer, &mut batch, at);
    }

    pub fn dispose(&mut self) {
        self.disposed = true;
        self.active = None;
        self.pending.clear();
        self.live.clear();
        self.covered.clear();
        self.retired.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::buffer::log_line::LogLine;

    const PORT: &str = "COM5";

    fn limits() -> LogLimits {
        LogLimits {
            lines: 10,
            bytes: 128,
        }
    }

    fn conn_state(conn_id: Option<&str>, bytes: u64) -> WindowConnState {
        WindowConnState {
            ok: true,
            port: Some(PORT.to_string()),
            connected: conn_id.is_some(),
            conn_id: conn_id.map(str::to_string),
            baud: Some(115200),
            tx_bytes: Some(bytes),
            rx_bytes: Some(bytes),
        }
    }

    fn row(conn_id: Option<&str>, seq: u64, dir: Dir) -> RetainedLogLine {
        let mut l = LogLine::new(String::new(), dir, vec![65], &[], 1);
        l.seq = seq;
        l.conn_id = conn_id.map(str::to_string);
        l.ascii = "A".into();
        RetainedLogLine::from_arc(Arc::new(l))
    }

    fn row_raw(conn_id: Option<&str>, seq: u64, raw: Vec<u8>) -> RetainedLogLine {
        let mut l = LogLine::new(String::new(), Dir::Rx, raw, &[], 1);
        l.seq = seq;
        l.conn_id = conn_id.map(str::to_string);
        RetainedLogLine::from_arc(Arc::new(l))
    }

    fn legacy(line_index: u64) -> RetainedLogLine {
        let mut l = LogLine::new(String::new(), Dir::Rx, vec![65], &[], line_index);
        l.seq = 0;
        l.conn_id = None;
        RetainedLogLine::from_arc(Arc::new(l))
    }

    fn event(
        bf: &mut WindowLogBackfill,
        id: Option<&str>,
        connected: bool,
        paused: bool,
        lim: LogLimits,
    ) -> Option<BackfillRequest> {
        bf.on_connection_change(
            ConnectionState {
                connected,
                conn_id: id.map(str::to_string),
                port: Some(PORT.to_string()),
                baud_rate: None,
            },
            false,
            paused,
            lim,
        )
    }

    fn seqs(bf: &WindowLogBackfill) -> Vec<(Option<String>, u64)> {
        bf.buffer
            .lines()
            .iter()
            .map(|l| (l.conn_id.clone(), l.seq))
            .collect()
    }

    #[test]
    fn clear_during_backfill_invalidates_snapshot_but_live_rx_continues() {
        let mut bf = WindowLogBackfill::new();
        let lim = limits();
        let req = event(&mut bf, Some("A"), true, false, lim).unwrap();
        bf.receive(vec![row(Some("A"), 1, Dir::Rx)], false, lim);
        bf.clear_display();
        assert!(
            bf.apply_history(&req, vec![row(Some("A"), 1, Dir::Rx)], lim)
                .is_none()
        );
        bf.receive(vec![row(Some("A"), 2, Dir::Rx)], false, lim);
        assert_eq!(seqs(&bf), vec![(Some("A".into()), 2)]);
    }

    #[test]
    fn eviction_tracks_bytes_not_duplicates_or_pending_events() {
        let mut bf = WindowLogBackfill::new();
        let lim = LogLimits {
            lines: 10,
            bytes: 5,
        };
        let req = event(&mut bf, Some("A"), true, false, lim).unwrap();
        let a = row_raw(Some("A"), 1, vec![1; 3]);
        bf.apply_history(&req, vec![a.clone()], lim).unwrap();
        bf.receive(vec![a, row_raw(Some("B"), 1, vec![3; 4])], false, lim);
        assert_eq!(bf.buffer.evicted(), 0);
        bf.receive(vec![row_raw(Some("A"), 2, vec![2; 3])], false, lim);
        assert_eq!(bf.buffer.evicted(), 1);
        let revision = bf.version();
        event(&mut bf, Some("old"), false, false, lim);
        assert_eq!(bf.version(), revision);
        assert_eq!(seqs(&bf), vec![(Some("A".into()), 2)]);
    }

    #[test]
    fn mount_restores_connection_and_merges_early_rx_tx_with_scoped_snapshot() {
        let mut bf = WindowLogBackfill::new();
        let lim = limits();
        let init = bf.begin_initialize().unwrap();
        bf.receive(
            vec![row(Some("other"), 10, Dir::Rx), row(Some("A"), 2, Dir::Tx)],
            false,
            lim,
        );
        let req = bf
            .apply_initialize(init, conn_state(Some("A"), 0), false, lim)
            .unwrap();
        assert_eq!(
            (req.port.as_str(), req.conn_id.as_deref()),
            (PORT, Some("A"))
        );
        assert_eq!(seqs(&bf), vec![(Some("A".into()), 2)]);

        bf.receive(vec![row(Some("A"), 4, Dir::Rx)], false, lim);
        let sync = bf
            .apply_history(
                &req,
                vec![
                    row(Some("A"), 1, Dir::Rx),
                    row(Some("A"), 2, Dir::Tx),
                    row(Some("A"), 3, Dir::Rx),
                    row(Some("A"), 4, Dir::Rx),
                    row(Some("other"), 5, Dir::Rx),
                ],
                lim,
            )
            .unwrap();
        bf.apply_counters(sync, &conn_state(Some("A"), 60));
        bf.receive(
            vec![row(Some("A"), 4, Dir::Rx), row(Some("A"), 3, Dir::Rx)],
            false,
            lim,
        );
        assert_eq!(
            seqs(&bf),
            vec![
                (Some("A".into()), 1),
                (Some("A".into()), 2),
                (Some("A".into()), 3),
                (Some("A".into()), 4),
            ]
        );
        assert_eq!((bf.rx_bytes, bf.tx_bytes), (60, 60));
    }

    #[test]
    fn observed_b_connection_supersedes_in_flight_startup_snapshot_for_a() {
        let mut bf = WindowLogBackfill::new();
        let lim = limits();
        let init = bf.begin_initialize().unwrap();
        let req_b = event(&mut bf, Some("B"), true, false, lim).unwrap();
        assert_eq!(req_b.conn_id.as_deref(), Some("B"));
        assert!(
            bf.apply_initialize(init, conn_state(Some("A"), 999), false, lim)
                .is_none()
        );
        assert_eq!(
            bf.current_state.as_ref().and_then(|s| s.conn_id.as_deref()),
            Some("B")
        );
    }

    #[test]
    fn close_before_startup_retires_only_that_id_and_preserves_other() {
        for current in ["A", "B"] {
            let mut bf = WindowLogBackfill::new();
            let lim = limits();
            let init = bf.begin_initialize().unwrap();
            bf.receive(
                vec![row(Some("A"), 1, Dir::Rx), row(Some("B"), 1, Dir::Rx)],
                false,
                lim,
            );
            assert!(event(&mut bf, Some("A"), false, false, lim).is_none());
            let req = bf.apply_initialize(init, conn_state(Some(current), 0), false, lim);
            if current == "B" {
                let req = req.unwrap();
                let sync = bf
                    .apply_history(&req, vec![row(Some("B"), 1, Dir::Rx)], lim)
                    .unwrap();
                bf.apply_counters(sync, &conn_state(Some("B"), 7));
                assert_eq!(seqs(&bf), vec![(Some("B".into()), 1)]);
                assert_eq!(bf.rx_bytes, 7);
            } else {
                assert!(req.is_none());
                assert!(seqs(&bf).is_empty());
                assert_eq!(bf.rx_bytes, 0);
            }
        }
    }

    #[test]
    fn same_port_reconnect_rejects_tardy_a_history_and_events() {
        let mut bf = WindowLogBackfill::new();
        let lim = limits();
        let req_a = event(&mut bf, Some("A"), true, false, lim).unwrap();
        bf.receive(
            vec![row(Some("A"), 1, Dir::Rx), row(Some("B"), 1, Dir::Rx)],
            false,
            lim,
        );
        let req_b = event(&mut bf, Some("B"), true, false, lim).unwrap();
        assert!(event(&mut bf, Some("A"), false, false, lim).is_none());
        bf.receive(
            vec![row(Some("A"), 2, Dir::Rx), row(Some("B"), 2, Dir::Tx)],
            false,
            lim,
        );
        assert!(
            bf.apply_history(&req_a, vec![row(Some("A"), 90, Dir::Rx)], lim)
                .is_none()
        );
        let sync = bf
            .apply_history(
                &req_b,
                vec![row(Some("B"), 1, Dir::Rx), row(Some("B"), 2, Dir::Tx)],
                lim,
            )
            .unwrap();
        bf.apply_counters(sync, &conn_state(Some("B"), 7));
        assert!(event(&mut bf, Some("A"), true, false, lim).is_none());
        assert_eq!(
            seqs(&bf),
            vec![
                (Some("A".into()), 1),
                (Some("B".into()), 1),
                (Some("B".into()), 2),
            ]
        );
        assert_eq!((bf.rx_bytes, bf.tx_bytes), (7, 7));
    }

    #[test]
    fn byte_update_including_reset_wins_over_in_flight_snapshot() {
        let mut bf = WindowLogBackfill::new();
        let lim = limits();
        let req = event(&mut bf, Some("A"), true, false, lim).unwrap();
        let sync = bf.apply_history(&req, vec![], lim).unwrap();
        bf.update_bytes(Dir::Tx, PORT, 0);
        bf.apply_counters(sync, &conn_state(Some("A"), 9));
        assert_eq!((bf.rx_bytes, bf.tx_bytes), (9, 0));
    }

    #[test]
    fn legacy_same_port_reconnect_invalidates_old_token() {
        let mut bf = WindowLogBackfill::new();
        let lim = limits();
        let old = event(&mut bf, None, true, false, lim).unwrap();
        event(&mut bf, None, false, false, lim);
        let cur = event(&mut bf, None, true, false, lim).unwrap();
        assert!(
            bf.apply_history(&old, vec![row(None, 0, Dir::Rx)], lim)
                .is_none()
        );
        let sync = bf
            .apply_history(&cur, vec![row(None, 0, Dir::Rx)], lim)
            .unwrap();
        let mut st = conn_state(None, 7);
        st.connected = true;
        bf.apply_counters(sync, &st);
        assert_eq!(seqs(&bf), vec![(None, 0)]);
        assert_eq!((bf.rx_bytes, bf.tx_bytes), (7, 7));
    }

    #[test]
    fn handshake_buffering_obeys_shared_limits_and_oversized_keeps_coordinates() {
        let mut bf = WindowLogBackfill::new();
        let lim = LogLimits { lines: 3, bytes: 2 };
        bf.receive(
            vec![
                row(Some("A"), 1, Dir::Rx),
                row(Some("other"), 1, Dir::Rx),
                row(Some("A"), 2, Dir::Rx),
                row(Some("A"), 3, Dir::Rx),
            ],
            false,
            lim,
        );
        bf.receive(vec![row_raw(Some("A"), 4, vec![1, 2, 3])], false, lim);
        let _ = event(&mut bf, Some("A"), true, false, lim);
        assert_eq!(
            seqs(&bf),
            vec![
                (Some("A".into()), 2),
                (Some("A".into()), 3),
                (Some("A".into()), 4),
            ]
        );
        assert_eq!(bf.buffer.lines()[2].omitted_bytes, Some(3));
        assert_eq!(bf.buffer.raw_bytes(), 2);
    }

    #[test]
    fn pause_during_handshake_preserves_pending_and_merges_missing_history() {
        let mut bf = WindowLogBackfill::new();
        let lim = limits();
        bf.receive(
            vec![
                row(Some("A"), 2, Dir::Rx),
                row(Some("B"), 2, Dir::Tx),
                row(Some("B"), 2, Dir::Tx),
                row(Some("B"), 6, Dir::Rx),
            ],
            false,
            lim,
        );
        let req = event(&mut bf, Some("B"), true, true, lim).unwrap();
        bf.receive(vec![row(Some("B"), 9, Dir::Rx)], true, lim);
        let sync = bf
            .apply_history(
                &req,
                vec![
                    row(Some("B"), 1, Dir::Rx),
                    row(Some("B"), 2, Dir::Tx),
                    row(Some("A"), 3, Dir::Rx),
                    row(Some("B"), 3, Dir::Rx),
                    row(Some("B"), 3, Dir::Rx),
                ],
                lim,
            )
            .unwrap();
        bf.apply_counters(sync, &conn_state(Some("B"), 0));
        assert_eq!(
            seqs(&bf),
            vec![
                (Some("B".into()), 1),
                (Some("B".into()), 2),
                (Some("B".into()), 3),
                (Some("B".into()), 6),
            ]
        );
        bf.receive(
            vec![
                row(Some("B"), 6, Dir::Rx),
                row(Some("B"), 3, Dir::Rx),
                row(Some("B"), 2, Dir::Tx),
            ],
            false,
            lim,
        );
        assert_eq!(bf.buffer.len(), 4);
        assert_eq!(bf.buffer.lines()[1].dir, Dir::Tx);
        let _ = event(&mut bf, Some("A"), true, false, lim);
        assert_eq!(seqs(&bf).last(), Some(&(Some("A".into()), 2)));
    }

    #[test]
    fn legacy_positive_line_index_dedups_and_zero_indices_stay_distinct() {
        let mut bf = WindowLogBackfill::new();
        let lim = limits();
        bf.receive(vec![legacy(0)], false, lim);
        let req = event(&mut bf, None, true, false, lim).unwrap();
        bf.receive(vec![legacy(2)], false, lim);
        bf.receive(vec![legacy(3)], true, lim);
        let _ = bf.apply_history(&req, vec![legacy(1), legacy(2), legacy(3)], lim);
        bf.receive(vec![legacy(1), legacy(0), legacy(0)], false, lim);
        let ids: Vec<u64> = bf.buffer.lines().iter().map(|l| l.line_index).collect();
        assert_eq!(ids, vec![0, 1, 2, 3, 0, 0]);
    }
}
