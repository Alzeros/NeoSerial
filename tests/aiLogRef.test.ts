import assert from 'node:assert/strict';
import test from 'node:test';
import { resolveAiLogSelection, snapshotAiLogRef, formatAiLogRef, logLocator, type AiLogMode } from '../src/lib/aiLogRef.ts';
import type { LogLine } from '../src/lib/types.ts';

const port = 'COM5';
const connId = 'e41baab1c3f74920ba23ae68ccbb2756.7';
function row(seq: number, ascii = 'ok', raw = Array.from(Buffer.from(ascii))) {
  return { seq, conn_id: connId, line_index: 123, dir: 'rx' as const, ts: '', ts_ms: 0, is_error: false, ascii, raw };
}
function selection(seqs: number[], activePort = port, id = connId) {
  const ref = resolveAiLogSelection(seqs.map(seq => ({ ...row(seq), conn_id: id })), activePort, id);
  assert.ok(ref.ok);
  return ref;
}
function calls(text: string) {
  // A complete JSON object follows each search_history(, including escaped quotes in arguments.
  return Array.from(text.matchAll(/search_history\((\{(?:[^"{}]|"(?:\\.|[^"\\])*")*\})\)/g), match => JSON.parse(match[1]));
}
function format(seqs: number[], mode: AiLogMode = 'ascii') {
  return formatAiLogRef({ ...selection(seqs), mode });
}

test('invalid selections distinguish missing coordinates, disconnect, old and mixed connections', () => {
  const cases: [LogLine[], string | null, string | null, RegExp][] = [
    [[], port, connId, /选/], [[row(10)], null, connId, /未连接/], [[row(10)], port, null, /未连接/],
    [[row(1)], port, 'new', /旧连接/],
    [[row(1), { ...row(1), conn_id: 'old' }], port, connId, /跨越了重连/],
  ];
  for (const seq of [undefined, 0, -1, 1.25, Number.MAX_SAFE_INTEGER + 1]) cases.push([[{ ...row(1), seq }], port, connId, /有效序号/]);
  for (const conn_id of [null, undefined, '']) cases.push([[{ ...row(1), conn_id }], port, connId, /有效序号/]);
  for (const [lines, activePort, activeId, reason] of cases) {
    const ref = resolveAiLogSelection(lines, activePort, activeId);
    assert.equal(ref.ok, false);
    assert.match(ref.reason, reason);
  }
});

test('continuous queries use inclusive bounds, page sizes and fixed-identity cursor instructions', () => {
  for (const length of [1, 50, 51, 500, 501]) {
    const text = format(Array.from({ length }, (_, i) => 10 + i));
    assert.deepEqual(calls(text), [{ port, expected_conn_id: connId, since_seq: 9, until_seq: 9 + length,
      order: 'oldest', ...(length > 50 ? { max_matches: Math.min(500, length) } : {}) }]);
    for (const term of ['truncated', 'next_since_seq', 'dropped', 'oldest_seq', 'expected_conn_id']) assert.ok(text.includes(term));
  }
});

test('out-of-order and duplicated selected seqs produce exact sparse calls', () => {
  const ref = selection([900, 180, 899, 100, 898, 100]);
  assert.equal(ref.selectedCount, 5);
  assert.equal(ref.span, 801);
  assert.equal(ref.minSeq, 100);
  assert.equal(ref.maxSeq, 900);
  const text = formatAiLogRef({ ...ref, mode: 'gbk' });
  assert.match(text, /选中:100,180,898-900/);
  assert.match(text, /已选\s*5\s*行，区间共\s*801\s*条/);
  assert.deepEqual(calls(text).map(args => [args.since_seq, args.until_seq, args.is_hex]), [[99, 100, true], [179, 180, true], [897, 900, true]]);
});

test('twelve ranges remain exact and thirteen ranges explicitly expand before and after copy', () => {
  const seqs = Array.from({ length: 13 }, (_, i) => i * 2 + 1);
  const exact = selection(seqs.slice(0, 12));
  assert.equal(exact.wholeRange, false);
  assert.equal(calls(formatAiLogRef({ ...exact, mode: 'ascii' })).length, 12);
  const expanded = selection(seqs);
  assert.equal(expanded.wholeRange, true);
  assert.deepEqual(expanded.ranges, [{ start: 1, end: 25 }]);
  assert.equal(expanded.selectedCount, 13);
  assert.equal(expanded.span, 25);
  const text = formatAiLogRef({ ...expanded, mode: 'ascii' });
  assert.match(text, /整个区间.*含未选行/);
  assert.match(text, /已选\s*13\s*行，区间共\s*25\s*条/);
  assert.deepEqual(calls(text).map(a => [a.since_seq, a.until_seq]), [[0,25]]);
});

test('view encoding determines byte retrieval and decoding instructions', () => {
  for (const [mode, label] of [['ascii', 'ASCII'], ['hex', 'HEX'], ['utf8', 'UTF-8'], ['gbk', 'GBK']] as const) {
    const text = format([1], mode);
    assert.ok(text.includes(label));
    assert.equal(calls(text)[0].is_hex, mode === 'ascii' ? undefined : true);
    if (mode === 'utf8' || mode === 'gbk') assert.ok(text.includes('解码'));
    assert.doesNotMatch(text, /text_truncated|省略号|普通复制/);
  }
});

test('a partial selection in a long line yields a unique, bounded literal', () => {
  const prefix = 'x'.repeat(3000);
  const tail = '+CME ERROR: 13';
  const line = row(180, prefix + tail);
  const part = { start: prefix.length, text: tail };
  const locator = logLocator(line, 'ascii', part);
  assert.deepEqual(locator, { seq: 180, query: tail });
  const text = formatAiLogRef({ ...selection([180]), mode: 'ascii', locators: [locator!] });
  assert.deepEqual(calls(text)[0], { port, expected_conn_id: connId, since_seq: 179, until_seq: 180, order: 'oldest', query: tail, regex: false, case_sensitive: true });
  const multi = formatAiLogRef({ ...selection([180,181]), mode: 'ascii', locators: [locator!] });
  assert.equal(calls(multi)[0].query, undefined);
  assert.equal(calls(multi)[1].until_seq, 180);
  assert.equal(calls(multi)[1].query, tail);
  assert.ok(multi.indexOf('text_truncated') < multi.lastIndexOf('search_history('));
  assert.equal(logLocator(row(180, prefix + tail + tail), 'ascii', part), undefined);
  assert.equal(logLocator({ ...line, omitted_bytes: 99999 }, 'ascii', part), undefined);
  assert.equal(logLocator(row(180, tail), 'ascii', { start: 0, text: tail }), undefined);
  assert.match(formatAiLogRef({ ...selection([180]), mode: 'ascii', mayTruncateLine: true }), /text_truncated.*片段.*普通复制/);
  const long = '!' + 'y'.repeat(60);
  assert.equal(logLocator(row(180, prefix + long), 'ascii', { ...part, text: long })?.query, long.slice(0, 32));
});

test('UTF-8 and GBK literals match unique raw bytes and end on complete characters', () => {
  const raw = Array(800).fill(65);
  const utf8 = '汉'.repeat(9) + '😀😀';
  const body = row(9, '', [...raw, ...Buffer.from(utf8)]);
  const locator = logLocator(body, 'utf8', { start: 800, text: utf8 });
  assert.equal(locator?.query, Buffer.from('汉'.repeat(9) + '😀').toString('hex').toUpperCase().match(/../g)!.join(' '));
  const gbk = [0xc4, 0xe3, 0xba, 0xc3]; // 你好
  assert.equal(logLocator(row(9, '', [...raw, ...gbk]), 'gbk', { start: 800, text: '你好' })?.query, 'C4 E3 BA C3');
  assert.equal(logLocator(row(9, '', [...raw, ...gbk, ...gbk]), 'gbk', { start: 800, text: '你好' }), undefined);
  // Filtered control bytes can join text on screen. Never match a different raw occurrence.
  const filtered = row(9, '', [...raw, 66, 1, 67, 66, 67]);
  for (const mode of ['utf8', 'gbk'] as const) {
    assert.equal(logLocator(filtered, mode, { start: 800, text: 'BC' }), undefined);
    assert.equal(logLocator(filtered, mode, { start: 802, text: 'BC' })?.query, '42 43');
  }
  assert.equal(logLocator(body, 'utf8', { start: 828, text: '\ude00' }), undefined);
});

test('HEX locator respects displayed column, byte boundaries and repeated bytes', () => {
  const raw = [...Array(800).fill(0), 0xde, 0xad, 0xfa, 0xce];
  const line = row(1, '', raw);
  const start = (800 / 4) * 18; // 4 hex cells + separator + 4 ASCII characters + newline
  assert.equal(logLocator(line, 'hex', { start, text: 'DE AD FA CE' }, 4)?.query, 'DE AD FA CE');
  assert.equal(logLocator(line, 'hex', { start: start + 1, text: 'E A' }, 4), undefined);
  assert.equal(logLocator(line, 'hex', { start: 0, text: '00 00' }, 4), undefined);
});

test('escaped metadata and sorted bounded markers keep the clipboard on one physical line', () => {
  const ref = selection([1,2,3,4], 'COM"\n\\', 'connection\u2028id');
  const lines = [4,2,3,1].map(seq => row(seq));
  const markers = new Map(lines.map((line, i) => [line, ['fourth', '😀'.repeat(61), 'three', '  one\r\n "quoted"  '][i]]));
  const snapshot = snapshotAiLogRef(ref, lines, 'ascii', markers, () => undefined);
  markers.clear();
  const text = formatAiLogRef(snapshot);
  assert.doesNotMatch(text, /[\r\n\u2028\u2029]/);
  assert.deepEqual(calls(text)[0].port, 'COM"\n\\');
  assert.deepEqual(calls(text)[0].expected_conn_id, 'connection\u2028id');
  assert.ok(text.includes('#1' + JSON.stringify('one "quoted"')));
  assert.ok(text.includes('😀'.repeat(60)) && !text.includes('😀'.repeat(61)));
  assert.ok(text.indexOf('#1') < text.indexOf('#2') && text.indexOf('#2') < text.indexOf('#3'));
  assert.doesNotMatch(text, /fourth/);
  assert.match(text, /共\s*4\s*条/);
});

test('truncation guidance accompanies long rows, placeholders and hidden whole-range rows only', () => {
  const lines = [row(1)];
  const build = (line: LogLine, mode: AiLogMode) => formatAiLogRef(
    snapshotAiLogRef(selection([1]), [line], mode, new Map([[line, '放卡']]), () => undefined));
  const small = build(lines[0], 'gbk');
  assert.doesNotMatch(small, /text_truncated|省略号/);
  assert.match(small, /#1"放卡"/);
  assert.match(build({ ...lines[0], omitted_bytes: 100000 }, 'ascii'), /text_truncated.*普通复制/);
  const long = build(row(1, '', Array(800).fill(0)), 'utf8');
  assert.match(long, /省略号/);
  assert.match(long, /text_truncated/);
  const seqs = Array.from({ length: 1000 }, (_, i) => 2 * i + 1);
  const expanded = snapshotAiLogRef(selection(seqs), seqs.map(seq => row(seq)), 'hex', new Map(), () => undefined);
  assert.equal(expanded.ranges.length, 1);
  assert.match(formatAiLogRef(expanded), /text_truncated/);
});
