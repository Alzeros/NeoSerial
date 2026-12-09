import test from 'node:test';
import assert from 'node:assert/strict';
import {
  MAX_NOTIFICATIONS,
  addNotification,
  normalizeError,
  summarizeDetail,
  type Notification,
} from '../src/lib/notificationModel.ts';

test('normalizes rejected strings and Error instances without losing diagnostic details', () => {
  assert.equal(normalizeError('COM3: access denied'), 'COM3: access denied');
  const error = new Error('write failed');
  assert.equal(normalizeError(error), error.stack);
  const noStack = new Error('permission denied');
  noStack.stack = undefined;
  assert.match(normalizeError(noStack), /permission denied/);
});

test('normalizes structured rejections as readable JSON, retaining context', () => {
  const error = { message: 'disk full', path: '/logs/session.log', code: 28 };
  assert.deepEqual(JSON.parse(normalizeError(error)), error);
  assert.equal(normalizeError(42), '42');
  assert.equal(normalizeError(false), 'false');
  assert.equal(normalizeError(123n), '123');
});

test('unknown, cyclic and non-serializable errors cannot break failure feedback', () => {
  for (const value of [undefined, null, '', '   ']) {
    assert.ok(normalizeError(value).trim().length > 0);
  }
  const cyclic: { message: string; self?: unknown; count: bigint } = { message: 'cycle', count: 10n };
  cyclic.self = cyclic;
  const text = normalizeError(cyclic);
  assert.match(text, /cycle/);
  assert.match(text, /10/);
  assert.match(text, /Circular/);
  assert.doesNotThrow(() => normalizeError({ toJSON() { throw new Error('broken serializer'); } }));
  assert.doesNotThrow(() => normalizeError(Object.create(null)));
});

test('summarizes a structured failure as its port and message', () => {
  const detail = JSON.stringify({ message: '串口读取错误: 设备不识别此命令。(os error 22)', port: 'COM14', source: 'read' }, null, 2);
  assert.equal(summarizeDetail(detail), 'COM14 · 串口读取错误: 设备不识别此命令。(os error 22)');
});

test('summarizes structured failures without a message as one-line JSON', () => {
  assert.equal(summarizeDetail(JSON.stringify({ code: 28, path: '/logs/session.log' }, null, 2)), '{"code":28,"path":"/logs/session.log"}');
});

test('summarizes plain text and stack traces by their first line', () => {
  assert.equal(summarizeDetail('COM3: access denied'), 'COM3: access denied');
  assert.equal(summarizeDetail('Error: write failed\n    at send (send.ts:1:1)'), 'Error: write failed');
  assert.equal(summarizeDetail('\n   \n'), '');
});

test('falls back to the first line for brace-leading text that is not JSON', () => {
  assert.equal(summarizeDetail('{not json\nsecond line'), '{not json');
});

test('omits the port when the message already names it', () => {
  assert.equal(summarizeDetail(JSON.stringify({ message: 'COM3: access denied', port: 'COM3' })), 'COM3: access denied');
});

test('repeated identical errors update one card and move it to the front', () => {
  let items: Notification[] = [];
  items = addNotification(items, { id: 1, kind: 'error', title: '连接失败', detail: 'busy' });
  items = addNotification(items, { id: 2, kind: 'error', title: '发送失败', detail: 'offline' });
  const before = items;
  items = addNotification(items, { id: 3, kind: 'error', title: '连接失败', detail: 'busy' });
  assert.equal(items.length, 2);
  assert.equal(items[0].id, 1);
  assert.equal(items[0].count, 2);
  assert.equal(items[1].id, 2);
  assert.equal(before[1].count, 1, 'Does not mutate the previous render snapshot');
});

test('errors with the same title but different details stay separate', () => {
  let items: Notification[] = [];
  items = addNotification(items, { id: 1, kind: 'error', title: '操作', detail: 'one' });
  items = addNotification(items, { id: 2, kind: 'error', title: '操作', detail: 'two' });
  assert.deepEqual(items.map(item => item.id), [2, 1]);
});

test('a success never merges with an error that shares its title and details', () => {
  let items: Notification[] = [];
  items = addNotification(items, { id: 1, kind: 'error', title: '操作', detail: 'two' });
  items = addNotification(items, { id: 2, kind: 'success', title: '操作', detail: 'two' });
  assert.deepEqual(items.map(item => [item.kind, item.count]), [['error', 1], ['success', 1]]);
});

test('the latest success replaces the previous one', () => {
  let items: Notification[] = [];
  items = addNotification(items, { id: 1, kind: 'success', title: '日志片段已复制' });
  items = addNotification(items, { id: 2, kind: 'success', title: 'AI 引用已复制', detail: 'COM1 seq:5' });
  assert.deepEqual(items.map(item => item.id), [2]);
});

test('an identical success restarts instead of counting', () => {
  let items: Notification[] = [];
  items = addNotification(items, { id: 1, kind: 'success', title: 'AI 引用已复制', detail: 'COM1 seq:5' });
  items = addNotification(items, { id: 2, kind: 'success', title: 'AI 引用已复制', detail: 'COM1 seq:5' });
  assert.deepEqual(items.map(item => [item.id, item.count]), [[2, 1]]);
});

test('a success never evicts errors', () => {
  let items: Notification[] = [];
  for (let id = 1; id <= 3; id++) {
    items = addNotification(items, { id, kind: 'error', title: `failure ${id}`, detail: 'disk full' });
  }
  items = addNotification(items, { id: 4, kind: 'success', title: '日志片段已复制' });
  assert.deepEqual(items.map(item => item.id), [3, 2, 1, 4]);
});

test('a new error keeps the pending success', () => {
  let items: Notification[] = [];
  items = addNotification(items, { id: 1, kind: 'success', title: '日志片段已复制' });
  items = addNotification(items, { id: 2, kind: 'error', title: '发送失败', detail: 'offline' });
  assert.deepEqual(items.map(item => item.id), [2, 1]);
});

test('notifications stay bounded, replace the oldest, and use no expiration timers', () => {
  let items: Notification[] = [];
  for (let index = 1; index <= 1000; index++) {
    items = addNotification(items, { id: index, kind: 'error', title: `failure ${index}`, detail: 'disk full' });
    assert.ok(items.length <= MAX_NOTIFICATIONS);
  }
  assert.equal(MAX_NOTIFICATIONS, 3);
  assert.deepEqual(items.map(item => item.id), [1000, 999, 998]);
  assert.equal(items[0].count, 1);
  assert.equal('expiresAt' in items[0], false);
});
