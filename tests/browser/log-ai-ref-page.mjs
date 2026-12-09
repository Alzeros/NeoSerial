// Loaded inside the disposable Chromium page, after the existing mocked App mounts.
const ui = window.persistenceTest;
const rows = () => [...document.querySelectorAll('[data-log-content]')];
export const menu = () => document.querySelector('[data-log-ctx-copy-ai-ref]');

export async function show(records, encoding = 'ascii') {
  ui.stores.clearLogLines();
  ui.stores.textEncoding.value = encoding;
  ui.stores.appendLogLines(records);
  await ui.tick();
}

export async function connection(port, conn_id, connected = true) {
  const state = { port, conn_id, connected, baud_rate: 115200 };
  ui.reply('get_window_conn_state', state);
  await ui.emit('connection-state', state);
  await ui.tick();
}

export function openSelection(word) {
  const contents = rows();
  const first = contents[0], last = contents.at(-1);
  if (!first) throw new Error('No log rows to select');
  const range = document.createRange();
  if (word) {
    // Select text in the actual rendered node, including the offset in a long row.
    const walker = document.createTreeWalker(first, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode()) && !node.data.includes(word)) {}
    if (!node) throw new Error('Locator is absent from the rendered row');
    const offset = node.data.indexOf(word);
    range.setStart(node, offset);
    range.setEnd(node, offset + word.length);
  } else {
    range.setStart(first, 0);
    range.setEnd(last, last.childNodes.length);
  }
  getSelection().removeAllRanges();
  getSelection().addRange(range);
  first.dispatchEvent(new MouseEvent('contextmenu', {
    bubbles: true, cancelable: true, clientX: 200, clientY: 180, button: 2,
  }));
  return ui.tick();
}

// CDP mouse input uses these endpoints for the ordinary multi-row drag.
export function dragEndpoints() {
  return [rows()[0], rows().at(-1)].map((element, i) => {
    const range = document.createRange();
    range.selectNodeContents(element);
    const rect = range.getBoundingClientRect();
    return { x: i === 0 ? rect.left + 1 : rect.right - 1, y: rect.top + rect.height / 2 };
  });
}

export async function filter(text) {
  if (!document.querySelector('[data-log-include]')) {
    document.querySelector('[data-log-tools-toggle]').click();
    await ui.tick();
  }
  const input = document.querySelector('[data-log-include]');
  input.value = text;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  await ui.tick();
}
