import { LogRetentionBuffer, MAX_LOG_LINES_LIMIT, type LogLimits } from './logRetention.ts';
import type { ConnectionState, Dir, LogLine, WindowConnState } from './types';

type Connection = { port: string; id: string | null };
const RETIRED_CONNECTION_LIMIT = 64;

interface WindowLogs {
  lines: readonly LogLine[];
  limits(): LogLimits;
  paused(): boolean;
  append(rows: LogLine[]): void;
  insert(at: number, rows: LogLine[]): void;
  getHistory(port: string, id: string | null): Promise<LogLine[]>;
  getState(): Promise<WindowConnState>;
  setConnection(state: ConnectionState, initial: boolean): void;
  setBytes(dir: Dir, total: number): void;
}

// Positive keys are committed sequences. Negative keys are legacy line indices
// and only participate in deduplication within this window connection.
function key(line: LogLine): number | undefined {
  if (line.conn_id) {
    if (line.seq != null && Number.isSafeInteger(line.seq) && line.seq > 0) return line.seq;
  } else if (Number.isSafeInteger(line.line_index) && line.line_index > 0) {
    return -line.line_index;
  }
}

function remember<T>(set: Set<T>, value: T, limit: number) {
  set.add(value);
  if (set.size > limit) set.delete(set.values().next().value!);
}

export class WindowLogBackfill {
  private io: WindowLogs;
  private active: Connection | null = null;
  private version = 0;
  private disposed = false;
  private retired = new Set<string>();
  private pending = new LogRetentionBuffer();
  private live = new Set<number>();
  private covered = new Set<number>();
  private liveCount = 0;
  private byteVersion = { rx: 0, tx: 0 };

  constructor(io: WindowLogs) { this.io = io; }

  async initialize() {
    // Listeners may already have handled a transition while being registered.
    if (this.version !== 0 || this.disposed) return;
    const version = this.version;
    const s = await this.io.getState();
    if (version !== this.version || this.disposed) return;
    await this.change({ connected: s.connected, port: s.port, conn_id: s.conn_id, baud_rate: s.baud }, true);
  }

  async change(s: ConnectionState, initial = false) {
    if (this.disposed) return;
    const id = s.conn_id ?? null;
    const previous = this.active;
    if (s.connected) {
      if (!s.port || (id && this.retired.has(id))) return;
      if (id && previous?.id === id && previous.port === s.port) return;
    } else {
      // A close can be delivered before startup discovers the owner of the port.
      // Retire that ID without cancelling a pending query for a different owner.
      if (id && id !== previous?.id) {
        remember(this.retired, id, RETIRED_CONNECTION_LIMIT);
        return;
      }
      if (previous && (previous.id !== id || (s.port && s.port !== previous.port))) return;
    }

    if (previous?.id) remember(this.retired, previous.id, RETIRED_CONNECTION_LIMIT);
    this.version++;
    this.live.clear();
    this.covered.clear();
    this.liveCount = 0;
    const connection = s.connected && s.port ? { port: s.port, id } : null;
    this.active = connection;
    this.io.setConnection({ ...s, conn_id: id }, initial);
    if (!connection) return;

    this.drainPending(id);
    try {
      const rows = await this.io.getHistory(connection.port, id);
      // Every transition creates a fresh token, even legacy reconnects on the same port.
      if (connection !== this.active) return;
      if (rows?.length) this.mergeHistory(rows, id);

      const before = { ...this.byteVersion };
      const counters = await this.io.getState();
      if (connection !== this.active || !counters.connected ||
          counters.port !== connection.port || (counters.conn_id ?? null) !== id) return;
      for (const dir of ['rx', 'tx'] as const) {
        const total = counters[`${dir}_bytes`];
        if (total != null && before[dir] === this.byteVersion[dir]) this.io.setBytes(dir, total);
      }
    } catch (error) {
      if (connection === this.active) throw error;
    }
  }

  updateBytes(dir: Dir, update: { port: string; total: number }) {
    if (this.disposed || (this.active && this.active.port !== update.port)) return;
    this.byteVersion[dir]++;
    this.io.setBytes(dir, update.total);
  }

  receive(rows: LogLine[]) {
    if (this.disposed || this.io.paused()) return;
    this.accept(rows);
  }

  private accept(rows: LogLine[]) {
    const fresh: LogLine[] = [];
    const pending: LogLine[] = [];
    for (const row of rows) {
      if (row.conn_id && row.conn_id !== this.active?.id) {
        if (!this.retired.has(row.conn_id)) pending.push(row);
        continue;
      }
      const k = key(row);
      if (this.active && k !== undefined) {
        if (this.live.has(k) || this.covered.has(k)) continue;
        remember(this.live, k, MAX_LOG_LINES_LIMIT);
      }
      fresh.push(row);
    }
    if (pending.length) this.pending.append(pending, this.io.limits());
    this.liveCount = Math.min(MAX_LOG_LINES_LIMIT, this.liveCount + fresh.length);
    if (!fresh.length) return;
    // Pending rows were received before pause. Reveal them when their owner is known.
    if (this.io.paused()) this.io.insert(this.io.lines.length, fresh);
    else this.io.append(fresh);
  }

  private drainPending(id: string | null) {
    if (!this.pending.lines.length) return;
    const ready = this.pending.lines.filter(row => row.conn_id === id);
    const remaining = this.pending.lines.filter(row => row.conn_id !== id && !this.retired.has(row.conn_id!));
    this.pending.clear();
    if (remaining.length) this.pending.append(remaining, this.io.limits());
    this.accept(ready);
  }

  private mergeHistory(rows: LogLine[], id: string | null) {
    // Keep the live objects (and their UI marks). Insert missing runs around
    // them, accounting for head eviction by measuring positions from the end.
    const tail = this.io.lines.slice(Math.max(0, this.io.lines.length - this.liveCount));
    let at = 0;
    let batch: LogLine[] = [];
    const flush = () => {
      if (batch.length) this.io.insert(Math.max(0, this.io.lines.length - (tail.length - at)), batch);
      batch = [];
    };
    for (const row of rows) {
      if (row.conn_id && row.conn_id !== id) continue;
      const k = key(row);
      if (k !== undefined) {
        if (this.covered.has(k)) continue;
        remember(this.covered, k, MAX_LOG_LINES_LIMIT);
        if (this.live.has(k)) continue;
        let next = at;
        while (next < tail.length) {
          const other = key(tail[next]);
          if (other === undefined || Math.sign(other) !== Math.sign(k) || Math.abs(other) >= Math.abs(k)) break;
          next++;
        }
        if (next !== at) { flush(); at = next; }
      }
      batch.push(row);
    }
    flush();
  }

  dispose() {
    this.disposed = true;
    this.active = null;
    this.pending.clear();
    this.live.clear();
    this.covered.clear();
    this.retired.clear();
  }
}
