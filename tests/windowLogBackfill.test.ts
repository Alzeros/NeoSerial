import test from 'node:test';
import assert from 'node:assert/strict';
import { WindowLogBackfill } from '../src/lib/windowLogBackfill.ts';
import { LogRetentionBuffer } from '../src/lib/logRetention.ts';
import type { Dir, LogLine, WindowConnState } from '../src/lib/types.ts';

const port = 'COM5';
const state = (conn_id: string | null, bytes = 0): WindowConnState => ({
  ok: true, connected: !!conn_id, port, conn_id, baud: 115200, rx_bytes: bytes, tx_bytes: bytes,
});
const row = (conn_id: string | null, seq: number, dir: Dir = 'rx'): LogLine => ({
  conn_id, seq, dir, ts: '', ts_ms: 0, line_index: 1, raw: [65], ascii: 'A', is_error: false,
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

function setup(limits = { lines: 10, bytes: 128 }) {
  const retained = new LogRetentionBuffer();
  const history: { port: string; id: string | null; resolve: (rows: LogLine[]) => void }[] = [];
  const queries: ((state: WindowConnState) => void)[] = [];
  const connections: (string | null)[] = [];
  const bytes = { rx: 0, tx: 0 };
  let paused = false;
  const logs = new WindowLogBackfill({
    lines: retained.lines, limits: () => limits, paused: () => paused,
    append: batch => retained.append(batch, limits),
    insert: (at, batch) => retained.insert(at, batch, limits),
    getHistory(port, id) {
      const { promise, resolve } = deferred<LogLine[]>();
      history.push({ port, id, resolve });
      return promise;
    },
    getState() {
      const { promise, resolve } = deferred<WindowConnState>();
      queries.push(resolve);
      return promise;
    },
    setConnection: s => connections.push(s.connected ? s.conn_id : null),
    setBytes: (dir, total) => { bytes[dir] = total; },
  });
  const event = (id: string | null, connected = true) =>
    logs.change({ connected, conn_id: id, port, baud_rate: null });
  const seqs = () => retained.lines.map(l => [l.conn_id, l.seq]);
  return { logs, history, queries, connections, bytes, retained, event, seqs, pause: (v: boolean) => { paused = v; } };
}

test('mount restores an existing connection and merges early Rx/Tx with its scoped snapshot', async () => {
  const f = setup();
  const mount = f.logs.initialize();
  f.logs.receive([row('other', 10), row('A', 2, 'tx')]);
  f.queries.shift()!(state('A'));
  await Promise.resolve();
  assert.deepEqual(f.history.map(h => [h.port, h.id]), [[port, 'A']]);
  assert.deepEqual(f.seqs(), [['A', 2]]);
  f.logs.receive([row('A', 4)]);
  f.history[0].resolve([row('A', 1), row('A', 2, 'tx'), row('A', 3), row('A', 4), row('other', 5)]);
  await Promise.resolve();
  f.queries.shift()!(state('A', 60));
  await mount;
  f.logs.receive([row('A', 4), row('A', 3)]);
  assert.deepEqual(f.seqs(), [['A', 1], ['A', 2], ['A', 3], ['A', 4]]);
  assert.deepEqual(f.bytes, { rx: 60, tx: 60 });
});

test('an observed B connection supersedes an in-flight startup snapshot for A', async () => {
  const f = setup();
  const mount = f.logs.initialize();
  void f.event('B');
  f.queries.shift()!(state('A', 999));
  await mount;
  assert.deepEqual(f.connections, ['B']);
  assert.deepEqual(f.history.map(h => h.id), ['B']);
});

test('a close before startup resolves retires only that ID and preserves a different same-port connection', async () => {
  for (const current of ['A', 'B']) {
    const f = setup();
    const mount = f.logs.initialize();
    f.logs.receive([row('A', 1), row('B', 1)]);
    await f.event('A', false);
    assert.deepEqual(f.connections, []);
    f.queries.shift()!(state(current));
    await Promise.resolve();
    if (current === 'B') {
      assert.deepEqual(f.history.map(h => [h.port, h.id]), [[port, 'B']]);
      f.history[0].resolve([row('B', 1)]);
      await Promise.resolve();
      f.queries.shift()!(state('B', 7));
    }
    await mount;
    assert.deepEqual(f.connections, current === 'B' ? ['B'] : []);
    assert.deepEqual(f.seqs(), current === 'B' ? [['B', 1]] : []);
    assert.equal(f.bytes.rx, current === 'B' ? 7 : 0);
  }
});

test('same-port reconnect keeps old displayed rows, first B row, and rejects tardy A history/events', async () => {
  const f = setup();
  const a = f.event('A');
  f.logs.receive([row('A', 1), row('B', 1)]);
  const b = f.event('B');
  await f.event('A', false);
  f.logs.receive([row('A', 2), row('B', 2, 'tx')]);
  f.history[0].resolve([row('A', 90)]);
  await a;
  assert.equal(f.queries.length, 0);
  f.history[1].resolve([row('B', 1), row('B', 2, 'tx')]);
  await Promise.resolve();
  f.queries.shift()!(state('B', 7));
  await b;
  await f.event('A');
  assert.deepEqual(f.connections, ['A', 'B']);
  assert.deepEqual(f.seqs(), [['A', 1], ['B', 1], ['B', 2]]);
  assert.deepEqual(f.bytes, { rx: 7, tx: 7 });
});

test('checks both request generation and returned identity before applying byte counters', async () => {
  const f = setup();
  const a = f.event('A');
  f.history[0].resolve([]);
  await Promise.resolve();
  const b = f.event('B');
  f.history[1].resolve([]);
  await Promise.resolve();
  f.queries[1](state('A', 80));
  await b;
  f.logs.updateBytes('rx', { port, total: 3 });
  f.queries[0](state('A', 99));
  await a;
  assert.deepEqual(f.bytes, { rx: 3, tx: 0 });
});

test('legacy same-port reconnect invalidates its first history token even with no identity in either result', async () => {
  const f = setup();
  const old = f.event(null);
  await f.event(null, false);
  const current = f.event(null);
  f.history[0].resolve([row(null, 0)]);
  await old;
  assert.deepEqual(f.seqs(), []);
  assert.equal(f.queries.length, 0);
  f.history[1].resolve([row(null, 0)]);
  await Promise.resolve();
  f.queries[0]({ ...state(null, 7), connected: true });
  await current;
  assert.deepEqual(f.seqs(), [[null, 0]]);
  assert.deepEqual(f.bytes, { rx: 7, tx: 7 });
});

test('a byte event including a reset wins over an in-flight snapshot in its direction', async () => {
  const f = setup();
  const a = f.event('A');
  f.history[0].resolve([]);
  await Promise.resolve();
  f.logs.updateBytes('tx', { port, total: 0 });
  f.queries[0](state('A', 9));
  await a;
  assert.deepEqual(f.bytes, { rx: 9, tx: 0 });
});

test('only snapshot members suppress late rows; reversed real-time sequences each appear once', async () => {
  const f = setup();
  const a = f.event('A');
  f.history[0].resolve([row('A', 4), row('A', 6), row('A', 6)]);
  await Promise.resolve();
  f.queries[0](state('A'));
  await a;
  f.logs.receive([row('A', 9, 'tx'), row('A', 8), row('A', 5), row('A', 1)]);
  f.logs.receive([row('A', 9, 'tx'), row('A', 8), row('A', 6), row('A', 4)]);
  assert.deepEqual(f.retained.lines.map(l => l.seq), [4, 6, 9, 8, 5, 1]);
});

test('handshake buffering obeys shared byte and row limits across identities; oversized rows retain coordinates', () => {
  const f = setup({ lines: 3, bytes: 2 });
  f.logs.receive([row('A', 1), row('other', 1), row('A', 2), row('A', 3)]);
  f.logs.receive([{ ...row('A', 4), raw: [1, 2, 3] }]);
  void f.event('A');
  assert.deepEqual(f.seqs(), [['A', 2], ['A', 3], ['A', 4]]);
  assert.equal(f.retained.lines[2].omitted_bytes, 3);
  assert.equal(f.retained.rawBytes, 2);
});

test('other unconfirmed identities share one pending budget before any connection is activated', () => {
  for (const limits of [{ lines: 3, bytes: 100 }, { lines: 100, bytes: 3 }]) {
    const f = setup(limits);
    f.logs.receive([row('old', 1), row('A', 1), row('B', 1), row('C', 1)]);
    void f.event('old');
    assert.deepEqual(f.seqs(), []);
    void f.event('B');
    assert.deepEqual(f.seqs(), [['B', 1]]);
  }
});

test('pause during handshake preserves admitted pending rows and merges only missing history around them', async () => {
  const f = setup();
  f.logs.receive([row('A', 2), row('B', 2, 'tx'), row('B', 2, 'tx'), row('B', 6)]);
  f.pause(true);
  const b = f.event('B');
  f.logs.receive([row('B', 9)]);
  f.history[0].resolve([row('B', 1), row('B', 2, 'tx'), row('A', 3), row('B', 3), row('B', 3)]);
  await Promise.resolve();
  f.queries[0](state('B'));
  await b;
  assert.deepEqual(f.seqs(), [['B', 1], ['B', 2], ['B', 3], ['B', 6]]);
  f.pause(false);
  f.logs.receive([row('B', 6), row('B', 3), row('B', 2, 'tx')]);
  assert.deepEqual(f.seqs(), [['B', 1], ['B', 2], ['B', 3], ['B', 6]]);
  assert.equal(f.retained.lines[1].dir, 'tx');
  void f.event('A');
  assert.deepEqual(f.seqs().at(-1), ['A', 2]);
});

test('pause drops live rows, legacy history overlaps by positive line index, and zero indices remain distinct', async () => {
  const f = setup();
  const legacy = (line_index: number) => ({ ...row(null, 0), seq: undefined, conn_id: undefined, line_index });
  f.logs.receive([legacy(0)]);
  const a = f.event(null);
  f.logs.receive([legacy(2)]);
  f.pause(true);
  f.logs.receive([legacy(3)]);
  f.history[0].resolve([legacy(1), legacy(2), legacy(3)]);
  await Promise.resolve();
  f.queries[0]({ ...state(null), connected: true });
  await a;
  f.pause(false);
  f.logs.receive([legacy(1), legacy(0), legacy(0)]);
  assert.deepEqual(f.retained.lines.map(l => l.line_index), [0, 1, 2, 3, 0, 0]);
});
