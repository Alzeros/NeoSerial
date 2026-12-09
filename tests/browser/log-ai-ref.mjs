import assert from 'node:assert/strict';
import { withHeadlessBrowser } from './headless.mjs';
import { buildHarness, withEndpoint } from './log-ai-ref-server.mjs';

const executable = await buildHarness();
const validate = 'validate_ai_log_ref';
const seqs = (from, to) => Array.from({ length: to - from + 1 }, (_, i) => from + i);
function queries(clipboard) {
  assert.doesNotMatch(clipboard, /[\r\n]/);
  const calls = [...clipboard.matchAll(/search_history\((\{(?:[^"{}]|"(?:\\.|[^"\\])*")*\})\)/g)]
    .map(match => JSON.parse(match[1]));
  assert.ok(calls.length, 'clipboard contains an executable search_history call');
  return calls;
}
function stale(result) {
  assert.match(result.error, /失效/);
  assert.equal(result.lines, undefined);
  assert.doesNotMatch(JSON.stringify(result), /(?:B|restart)-row-/);
}

await withHeadlessBrowser(async ({ base, fresh, evaluate, call, until }) => {
  // --headless=new uses Chromium's non-platform-backed HeadlessClipboard. The
  // helper launches a new browser with its own profile and debugging port.
  const { userAgent } = await call('Browser.getVersion');
  assert.match(userAgent, /HeadlessChrome\//);
  await call('Emulation.setFocusEmulationEnabled', { enabled: true });
  await call('Browser.grantPermissions', {
    origin: base, permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'],
  });
  const read = () => evaluate('navigator.clipboard.readText()');
  const mouse = (type, point, button, buttons) => call('Input.dispatchMouseEvent', {
    type, ...point, button, buttons, clickCount: 1,
  });
  const evaluations = "persistenceTest.calls.filter(c=>c.cmd==='validate_ai_log_ref')";
  async function setup() {
    await fresh('main');
    await evaluate("import('/tests/browser/log-ai-ref-page.mjs').then(p=>{window.p=p})");
    await evaluate("persistenceTest.reply('get_window_history', []); persistenceTest.reply('validate_ai_log_ref',{ok:true});");
    await evaluate("persistenceTest.remoteSettings({ui:{show_log_tools:true}})");
  }
  async function clickItem() {
    assert.equal(await evaluate('p.menu()?.disabled'), false, 'copy AI reference is enabled');
    const point = await evaluate('(()=>{const r=p.menu().getBoundingClientRect(); return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
    await mouse('mousePressed', point, 'left', 1);
    await mouse('mouseReleased', point, 'left', 0);
  }
  async function copy(fixture, min, max, { word, drag = false, menuLabel } = {}) {
    await evaluate("navigator.clipboard.writeText('pending AI reference')");
    if (drag) {
      const [start, end] = await evaluate('p.dragEndpoints()');
      await mouse('mousePressed', start, 'left', 1);
      await mouse('mouseMoved', end, 'left', 1);
      await mouse('mouseReleased', end, 'left', 0);
      assert.match(await evaluate('getSelection().toString()'), /A-row-100[\s\S]*A-row-110/);
      await mouse('mousePressed', start, 'right', 2);
      await mouse('mouseReleased', start, 'right', 0);
    } else {
      await evaluate(`p.openSelection(${JSON.stringify(word)})`);
    }
    if (menuLabel) assert.match(await evaluate('p.menu().textContent'), menuLabel);
    const before = await evaluate(`${evaluations}.length`);
    await clickItem();
    await until(`${evaluations}.length === ${before + 1}`);
    assert.deepEqual(await evaluate(`${evaluations}.at(-1).args`), {
      port: fixture.port, connId: fixture.id, minSeq: min, maxSeq: max,
    });
    await until("navigator.clipboard.readText().then(s=>s!=='pending AI reference')");
    await until("document.querySelector('[data-notification][data-kind=success]')?.textContent.includes('AI 引用已复制')");
    const text = await read();
    for (const args of queries(text)) {
      assert.equal(args.port, fixture.port);
      assert.equal(args.expected_conn_id, fixture.id);
      assert.equal(args.order, 'oldest');
    }
    return text;
  }
  async function disabled(reason) {
    await evaluate('p.openSelection()');
    assert.equal(await evaluate('p.menu()?.disabled'), true);
    assert.match(await evaluate('p.menu().title'), reason);
    await evaluate("document.dispatchEvent(new MouseEvent('mousedown',{bubbles:true}))");
  }
  async function rejectsCopy(message, prepare) {
    const previous = await read();
    await evaluate(prepare);
    await evaluate('p.openSelection()');
    await clickItem();
    await until(`document.querySelector('[data-notification][data-kind=error]')?.textContent.includes(${JSON.stringify(message)})`);
    assert.equal(await read(), previous, 'failure preserves the previous clipboard');
  }
  await setup();
  let original;
  await withEndpoint(executable, async ({ control, search }) => {
    const a = await control('connect A');
    await evaluate(`window.a=${JSON.stringify(a)}; void 0`);
    await evaluate('p.connection(a.port,a.id)');
    await evaluate('p.show(a.rows.slice(0,80))');
    const byteText = await copy(a, 1, 80);
    assert.match(byteText, /next_since_seq/);
    const [all] = queries(byteText);
    assert.equal(all.max_matches, 80);
    const first = await search(all);
    assert.equal(first.truncated, true);
    assert.equal(first.dropped, false);
    assert.ok(first.lines.length > 0 && first.lines.length < all.max_matches);
    const next = { ...all, since_seq: first.next_since_seq };
    const collected = [...first.lines];
    let page = first;
    while (page.truncated) {
      assert.equal(page.next_since_seq, collected.at(-1).seq);
      page = await search({ ...all, since_seq: page.next_since_seq });
      assert.equal(page.dropped, false);
      assert.ok(page.lines.length && collected.length + page.lines.length <= 80);
      collected.push(...page.lines);
    }
    assert.deepEqual(collected.map(line => line.seq), seqs(1, 80));
    assert.deepEqual(collected.map(line => line.text), a.rows.slice(0, 80).map(line => line.ascii));
    console.log('PASS  80 × 2 KiB clipboard selection resumes at the byte-budget cursor');

    const tail = '+CME ERROR: 13';
    await evaluate('p.show(a.rows.slice(80,81))');
    const [locator] = queries(await copy(a, 81, 81, { word: tail }));
    assert.deepEqual([locator.query, locator.regex, locator.case_sensitive, locator.since_seq, locator.until_seq],
      [tail, false, true, 80, 81]);
    const located = await search(locator);
    assert.equal(located.lines.length, 1);
    assert.equal(located.lines[0].text_truncated, true);
    assert.ok(located.lines[0].text.includes(tail));
    for (const [seq, mode, encoding, expected] of [
      [82, 'utf8', 'UTF-8', '设备上线'], [83, 'gbk', 'GBK', '设备离线'],
    ]) {
      await evaluate(`p.show(a.rows.slice(${seq-1},${seq}),'${mode}')`);
      assert.equal(await evaluate("document.querySelector('[data-log-content]').textContent.trim()"), expected);
      const text = await copy(a, seq, seq);
      assert.ok(text.includes(encoding));
      const [args] = queries(text);
      assert.equal(args.is_hex, true);
      const { lines } = await search(args);
      assert.deepEqual(lines.map(line => line.seq), [seq]);
      const hex = lines[0].text.replace(/\s/g, '');
      assert.match(hex, /^(?:[0-9a-f]{2})+$/i);
      assert.equal(new TextDecoder(encoding, { fatal: true }).decode(Buffer.from(hex, 'hex')), expected);
    }
    await evaluate("p.show(a.rows.slice(83,92))");
    await evaluate("p.filter('visible')");
    assert.equal(await evaluate("document.querySelectorAll('[data-log-row]').length"), 4);
    const sparse = queries(await copy(a, 84, 92));
    assert.deepEqual(sparse.map(q => [q.since_seq, q.until_seq]), [[83, 84], [86, 88], [91, 92]]);
    const selected = [];
    for (const q of sparse) selected.push(...(await search(q)).lines);
    assert.deepEqual(selected.map(line => line.seq), [84, 87, 88, 92]);
    assert.ok(selected.every(line => line.text.endsWith(' visible')));
    await evaluate("p.filter('')");
    await evaluate(`(async()=>{
      await p.show([]);
      for(const row of a.rows.slice(84,109)){
        persistenceTest.stores.paused.value=row.seq%2===0;
        await persistenceTest.emit('rx-lines',[row]);
      }
      persistenceTest.stores.paused.value=false;
      await persistenceTest.tick();
    })()`);
    assert.equal(await evaluate("document.querySelectorAll('[data-log-row]').length"), 13);
    const whole = await copy(a, 85, 109, { menuLabel: /整个区间.*含未选行.*13\s*\/\s*25/ });
    assert.match(whole, /整个区间.*含未选行/);
    const wholeCalls = queries(whole);
    assert.equal(wholeCalls.length, 1);
    assert.deepEqual((await search(wholeCalls[0])).lines.map(line => line.seq), seqs(85, 109));
    console.log('PASS  long-line locator, UTF-8/GBK, exact sparse calls and explicit whole-range copy');

    await evaluate('p.show(a.rows.slice(99))');
    for (const message of ['MCP 服务未运行', '最早 seq: 101']) {
      await rejectsCopy(message, `persistenceTest.reply('${validate}',{ok:false,error:${JSON.stringify(message)}})`);
    }
    await rejectsCopy('isolated save failure', `persistenceTest.failNext('${validate}')`);
    await evaluate(`persistenceTest.reply('${validate}',{ok:true})`);
    await rejectsCopy('fixture clipboard denial', "Object.defineProperty(navigator.clipboard,'writeText',{configurable:true,value:async()=>{throw Error('fixture clipboard denial')}})");
    await evaluate('delete navigator.clipboard.writeText');

    original = await copy(a, 100, 110, { drag: true });
    const [range] = queries(original);
    const found = await search(range);
    assert.equal(found.dropped, false);
    assert.deepEqual(found.lines.map(line => line.text), a.rows.slice(99).map(line => line.ascii));
    assert.deepEqual(found.lines.map(line => line.seq), seqs(100, 110));

    const eviction = await control(`append ${next.since_seq + 1}`); // oldest = next cursor + 2
    const gap = await search(next);
    assert.equal(gap.dropped, true);
    assert.equal(gap.oldest_seq, eviction.oldest);
    assert.ok(gap.oldest_seq > next.since_seq + 1 && gap.oldest_seq <= next.until_seq);
    await control(`append ${101 - eviction.oldest}`);
    const partial = await search(queries(await read())[0]);
    assert.equal(partial.dropped, true);
    assert.equal(partial.oldest_seq, 101);
    assert.deepEqual(partial.lines.map(line => line.seq), seqs(101, 110));

    const b = await control('connect B');
    assert.equal(b.port, a.port);
    assert.notEqual(b.id, a.id);
    assert.equal(await read(), original);
    stale(await search(queries(await read())[0], false));
    stale(await search(next, false));
    // Prove the replacement really contains different data at the same coordinates.
    const replacement = await search({ ...range, expected_conn_id: b.id });
    assert.deepEqual(replacement.lines.map(line => line.text), b.rows.slice(99).map(line => line.ascii));
    console.log('PASS  eviction before paste and between pages, stale paste and continuation after reconnect');
  });

  // The original clipboard survives the actual Rust process exit. The new
  // process gets the same logical port and connection number on first use.
  await withEndpoint(executable, async ({ control, search }) => {
    const a = await control('connect restart');
    assert.equal(await read(), original);
    const [old] = queries(await read());
    assert.equal(a.port, old.port);
    assert.equal(a.id.split('.')[1], old.expected_conn_id.split('.')[1]);
    assert.notEqual(a.id.split('.')[0], old.expected_conn_id.split('.')[0]);
    stale(await search(old, false));
    const replacement = await search({ ...old, expected_conn_id: a.id });
    assert.deepEqual(replacement.lines.map(line => line.text), a.rows.slice(99).map(line => line.ascii));
    console.log('PASS  clipboard preserved across process restart and rejected on a reused port and ordinal');

    const b = await control('connect B');
    await setup();
    await evaluate(`window.a=${JSON.stringify({ ...a, rows: a.rows.slice(99,100) })};window.b=${JSON.stringify({ ...b, rows: b.rows.slice(0,1) })};void 0`);
    await evaluate("persistenceTest.holdNext('get_window_history'); window.releaseA=persistenceTest.release; p.connection(a.port,a.id)");
    await evaluate("persistenceTest.holdNext('get_window_history'); window.releaseB=persistenceTest.release; p.connection(b.port,b.id)");
    await evaluate("persistenceTest.emit('rx-lines',b.rows)");
    await evaluate("persistenceTest.reply('get_window_history',b.rows); releaseB();");
    await until("persistenceTest.calls.filter(c=>c.cmd==='get_window_conn_state').length>=2");
    await evaluate("persistenceTest.reply('get_window_history',a.rows); releaseA();");
    await evaluate("persistenceTest.emit('connection-state',{connected:false,port:a.port,conn_id:a.id})");
    await evaluate("persistenceTest.emit('rx-lines',b.rows)");
    assert.equal(await evaluate('persistenceTest.stores.connected.value'), true);
    assert.equal(await evaluate('persistenceTest.stores.currentConnId.value'), b.id);
    assert.deepEqual(await evaluate('persistenceTest.stores.logLines.map(r=>[r.conn_id,r.seq])'), [[b.id, 1]]);
    const [bQuery] = queries(await copy(b, 1, 1));
    assert.equal((await search(bQuery)).lines[0].text, b.rows[0].ascii);

    await evaluate('p.show(a.rows)');
    await disabled(/旧连接/);
    await evaluate('p.show([{...b.rows[0],seq:0}])');
    await disabled(/有效序号/);
    await evaluate('p.show([...a.rows,...b.rows])');
    await disabled(/跨越.*重连/);
    await evaluate('p.connection(b.port,b.id,false)');
    await disabled(/未连接/);
    console.log('PASS  delayed old history/disconnect, duplicate B row, disabled actions and visible copy errors');
  });

}, { timeoutMs: 180000 });
