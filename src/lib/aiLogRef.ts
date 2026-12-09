import type { LogLine } from './types';
import type { PartialLogContent } from './logSelection';

export type AiLogMode = 'ascii' | 'utf8' | 'gbk' | 'hex';
const modeLabels = { ascii: 'ASCII', utf8: 'UTF-8', gbk: 'GBK', hex: 'HEX' };
interface SeqRange { start: number; end: number }
interface Locator { seq: number; query: string }
interface SelectedHistory {
  ok: true;
  port: string;
  connId: string;
  minSeq: number;
  maxSeq: number;
  ranges: SeqRange[];
  selectedCount: number;
  span: number;
  wholeRange: boolean;
}
type Unavailable = { ok: false; reason: string };
export interface AiLogRef extends SelectedHistory {
  mode: AiLogMode;
  markerSummary?: string;
  mayTruncateLine?: boolean;
  locators?: Locator[];
}
export type AiLogMenuRef = AiLogRef | Unavailable;

export function resolveAiLogSelection(
  lines: readonly LogLine[], activePort: string | null, activeConnId: string | null,
): SelectedHistory | Unavailable {
  if (!lines.length) return { ok: false, reason: '未选中日志' };
  if (!activePort || !activeConnId) return { ok: false, reason: '当前未连接串口，无法生成 AI 引用' };
  const ids = new Set<string>();
  const seqs = new Set<number>();
  for (const { seq, conn_id } of lines) {
    if (!conn_id || seq === undefined || !Number.isSafeInteger(seq) || seq <= 0) {
      return { ok: false, reason: '所选日志缺少有效序号，请改用普通复制' };
    }
    ids.add(conn_id);
    seqs.add(seq);
  }
  if (ids.size > 1) return { ok: false, reason: '所选日志跨越了重连，请只选择当前连接内的日志' };
  if (!ids.has(activeConnId)) return { ok: false, reason: '所选日志来自旧连接，请只选择当前连接内的日志' };

  const sorted = Array.from(seqs).sort((a, b) => a - b);
  const minSeq = sorted[0], maxSeq = sorted[sorted.length - 1];
  const ranges: SeqRange[] = [];
  let wholeRange = false;
  for (const seq of sorted) {
    const last = ranges.at(-1);
    if (last && seq === last.end + 1) last.end = seq;
    else if (ranges.length === 12) {
      wholeRange = true;
      break;
    } else ranges.push({ start: seq, end: seq });
  }
  return { ok: true, port: activePort, connId: activeConnId, minSeq, maxSeq,
    ranges: wholeRange ? [{ start: minSeq, end: maxSeq }] : ranges,
    selectedCount: seqs.size, span: maxSeq - minSeq + 1, wholeRange };
}

const maxLocatorBytes = 32;

/** Map a range in the decoded, control-filtered view back to whole encoded
 * characters. Keep original GBK bytes, including alternate encodings. */
function decodedSelection(raw: Uint8Array, mode: 'utf8' | 'gbk', part: PartialLogContent) {
  const decoder = new TextDecoder(modeLabels[mode], { fatal: true, ignoreBOM: true });
  let decoded: string;
  try { decoded = decoder.decode(raw); } catch { return; }
  let visible = 0, offset = 0;
  let start = -1, end = -1;
  for (const char of decoded) {
    const before = offset;
    const code = char.codePointAt(0)!;
    if (mode === 'utf8') offset += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    else if (raw[offset] <= 0x80) offset++;
    else offset += raw[offset + 1] >= 0x30 && raw[offset + 1] <= 0x39 ? 4 : 2;

    if (code < 0x20 || (code >= 0x7f && code <= 0x9f) || (mode === 'utf8' && before === 0 && code === 0xfeff)) {
      if (start >= 0) return; // visible characters bridge a hidden byte sequence
      continue;
    }
    if (visible >= part.start) {
      if (start < 0) {
        if (visible !== part.start) return;
        start = before;
      }
      if (offset - start > maxLocatorBytes || visible + char.length > part.start + part.text.length) break;
      if (!part.text.startsWith(char, visible - part.start)) return;
      end = offset;
    }
    visible += char.length;
    if (visible >= part.start + part.text.length) break;
  }
  if (start < 0 || end <= start) return;
  const bytes = raw.subarray(start, end);
  try {
    // Verify the exact bytes the MCP literal matcher will receive. In particular,
    // a GBK display offset is not itself a byte offset.
    const literal = decoder.decode(bytes);
    if (literal && part.text.startsWith(literal)) return bytes;
  } catch { /* A partial or invalid encoded character has no reliable locator. */ }
}

/** Each visual HEX row has padded byte cells, a separator, then its ASCII
 * gutter. Only consume fully selected byte cells or actual gutter characters. */
function hexSelection(raw: Uint8Array, part: PartialLogContent, columns: number) {
  const gutter = columns * 3 + (columns > 8 ? 1 : 0) + 1;
  const stride = gutter + columns + 1;
  const visualRow = Math.floor(part.start / stride);
  const firstByte = visualRow * columns;
  const left = part.start % stride;
  const right = left + part.text.length;
  const inGutter = left >= gutter;
  let start = -1, end = -1;
  for (let j = 0; j < columns && firstByte + j < raw.length; j++) {
    const position = inGutter ? gutter + j : j * 3 + (j >= 8 ? 1 : 0);
    const byte = raw[firstByte + j];
    const cell = inGutter ? (byte >= 32 && byte <= 126 ? String.fromCharCode(byte) : '.') : hexByte(byte);
    if (position < left || position + cell.length > right) continue;
    if (!part.text.startsWith(cell, position - left)) return;
    if (start < 0) start = firstByte + j;
    end = firstByte + j + 1;
  }
  if (start >= 0) return raw.subarray(start, end);
}

function hexByte(byte: number) { return byte.toString(16).toUpperCase().padStart(2, '0'); }

function mayTruncate(line: LogLine, mode: AiLogMode): boolean {
  if (line.omitted_bytes !== undefined) return true;
  // search_history returns up to 2048 text bytes, or padded 50-character HEX rows of 16 bytes.
  return mode === 'ascii' ? line.ascii.length > 2048 : Math.ceil(line.raw.length / 16) * 50 - 1 > 2048;
}

export function logLocator(line: LogLine, mode: AiLogMode, part: PartialLogContent, columns = 16): Locator | undefined {
  if (!line.seq || line.omitted_bytes !== undefined || !part.text || !mayTruncate(line, mode)) return;
  if (mode === 'ascii') {
    const query = part.text.slice(0, maxLocatorBytes);
    if (line.ascii.indexOf(query) === part.start && line.ascii.lastIndexOf(query) === part.start) {
      return { seq: line.seq, query };
    }
    return;
  }
  const raw = Uint8Array.from(line.raw);
  const bytes = mode === 'hex' ? hexSelection(raw, part, columns) : decodedSelection(raw, mode, part);
  if (!bytes?.length) return;
  // MCP's literal HEX matcher searches all raw byte offsets (even unaligned ones).
  for (let i = raw.indexOf(bytes[0]); i >= 0; i = raw.indexOf(bytes[0], i + 1)) {
    if (i !== bytes.byteOffset && bytes.every((byte, j) => raw[i + j] === byte)) return;
  }
  return { seq: line.seq, query: Array.from(bytes, hexByte).join(' ') };
}

function singleLineJson(value: unknown) {
  return JSON.stringify(value).replace(/\u2028/g, '\\u2028').replace(/\u2029/g, '\\u2029');
}
function rangeLabel({ start, end }: SeqRange) { return start === end ? String(start) : `${start}-${end}`; }

/** Keep only query coordinates, up to three bounded marker labels and the two
 * partial range boundaries. No row, raw buffer or DOM range survives opening. */
export function snapshotAiLogRef(ref: SelectedHistory, lines: readonly LogLine[], mode: AiLogMode,
  markers: ReadonlyMap<LogLine, string>, locatorFor: (line: LogLine) => Locator | undefined): AiLogRef {
  const marked = lines.filter(line => markers.has(line)).sort((a, b) => a.seq! - b.seq!);
  const labels = marked.slice(0, 3).map(line => {
    const body = Array.from(markers.get(line)!.replace(/\s+/gu, ' ').trim()).slice(0, 60).join('');
    return `#${line.seq}${singleLineJson(body)}`;
  });
  const locators: Locator[] = [];
  for (const line of lines) {
    const locator = locatorFor(line);
    if (locator) locators.push(locator);
    if (locators.length === 2) break;
  }
  return { ...ref, mode, locators, mayTruncateLine: ref.wholeRange || lines.some(line => mayTruncate(line, mode)),
    markerSummary: labels.join('、') + (marked.length > 3 ? `（共${marked.length}条）` : '') };
}

function historyCall(ref: AiLogRef, { start, end }: SeqRange, locator?: Locator) {
  const length = end - start + 1;
  const args = { port: ref.port, expected_conn_id: ref.connId, since_seq: start - 1, until_seq: end, order: 'oldest',
    ...(length > 50 && { max_matches: Math.min(length, 500) }), ...(ref.mode !== 'ascii' && { is_hex: true }),
    ...(locator && { query: locator.query, regex: false, case_sensitive: true }) };
  return `search_history(${singleLineJson(args)})`;
}

export function formatAiLogRef(ref: AiLogRef): string {
  const scope = ref.wholeRange ? '整个区间，含未选行:' : '选中:';
  const header = [`NeoSerial ${singleLineJson(ref.port).slice(1, -1)}`, scope + ref.ranges.map(rangeLabel).join(',')];
  if (ref.selectedCount !== ref.span) header.push(`已选${ref.selectedCount}行，区间共${ref.span}条`);
  header.push(modeLabels[ref.mode]);
  if (ref.markerSummary) header.push(`标记:${ref.markerSummary}`);

  const locators = ref.locators ?? [];
  const direct = ref.selectedCount === 1 ? locators.find(item => item.seq === ref.minSeq) : undefined;
  const calls = ref.ranges.map(range => historyCall(ref, range, direct));
  const instructions = [`[${header.join(' | ')}] ${calls.join('、')}。`];
  if (ref.mode !== 'ascii') {
    instructions.push(ref.mode === 'hex' ? '保留 HEX 字节。' : `逐行按 ${modeLabels[ref.mode]} 解码。`);
    if (ref.mayTruncateLine) instructions.push('省略号非字节，片段首尾可能缺字节。');
  }
  instructions.push('缺 expected_conn_id 或引用失效时请重新接入或复制，勿仅按端口重试。dropped 报缺失范围及 oldest_seq。truncated 用 next_since_seq 替换 since_seq，其余不变。扩展沿用原身份。');
  if (ref.mayTruncateLine) instructions.push(direct ? 'text_truncated 为命中片段。' : 'text_truncated 为行内片段，需原文可用普通复制。');
  if (!direct) {
    for (const locator of locators) {
      instructions.push(`若 #${locator.seq} 返回 text_truncated=true，再查 ${historyCall(ref, { start: locator.seq, end: locator.seq }, locator)}。`);
    }
  }
  return instructions.join('');
}
