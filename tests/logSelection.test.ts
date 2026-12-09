import assert from 'node:assert/strict';
import test from 'node:test';
import { selectedLogRowIds } from '../src/lib/logSelection.ts';

// Node has no DOM Range. Express row contents in one text coordinate space so
// the production intersection logic still performs all clipping at the ends.
class TextRange {
  static START_TO_START = 0;
  static END_TO_END = 2;
  startContainer = {};
  endContainer = {};
  startOffset = 0;
  endOffset = 0;
  get collapsed() { return this.startOffset === this.endOffset; }
  selectNodeContents(row: { start: number; end: number }) { this.startOffset = row.start; this.endOffset = row.end; }
  intersectsNode(row: { start: number; end: number }) { return this.endOffset >= row.start && this.startOffset <= row.end; }
  compareBoundaryPoints(which: number, other: TextRange) {
    return which === TextRange.START_TO_START ? this.startOffset - other.startOffset : this.endOffset - other.endOffset;
  }
  setStart(_node: unknown, offset: number) { this.startOffset = offset; }
  setEnd(_node: unknown, offset: number) { this.endOffset = offset; }
}

test('selected row IDs follow the same clipped single range as ordinary log copy', t => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'Range');
  Object.defineProperty(globalThis, 'Range', { configurable: true, value: TextRange });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'Range', previous);
    else Reflect.deleteProperty(globalThis, 'Range');
  });
  const doc = { createRange: () => new TextRange() };
  const rows = [19, 3, 80].map((id, i) => ({
    start: 10 * i, end: 10 * (i + 1), ownerDocument: doc,
    dataset: { logId: String(id) },
  }));
  const outside = {};
  const container = {
    contains: (node: unknown) => node !== outside,
    querySelectorAll(selector: string) { assert.equal(selector, '[data-log-row]'); return rows; },
  } as unknown as HTMLElement;
  const range = new TextRange();
  const selected = (start: number, end: number, count = 1) => {
    range.startOffset = start;
    range.endOffset = end;
    const selection = { rangeCount: count, isCollapsed: range.collapsed, getRangeAt: () => range } as unknown as Selection;
    return selectedLogRowIds(container, selection);
  };
  assert.deepEqual(selected(2, 6), [19]);
  assert.deepEqual(selected(2, 25), [19, 3, 80]);
  assert.deepEqual(selected(10, 20), [3]);
  assert.deepEqual(selected(10, 10), []);
  assert.deepEqual(selected(5, 25, 2), []);
  assert.deepEqual(selectedLogRowIds(container, null), []);
  range.endContainer = outside;
  assert.deepEqual(selected(5, 25), []);
});
