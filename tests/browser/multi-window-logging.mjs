import assert from 'node:assert/strict';
import { withHeadlessBrowser } from './headless.mjs';

await withHeadlessBrowser(async ({ base, evaluate, until, fresh }) => {
  await fresh('main');

  // Connect main window to COM5
  await evaluate(`(()=>{
    const s = persistenceTest.stores;
    s.availablePorts.value = [{ port: 'COM5', device: 'Port 5' }, { port: 'COM6', device: 'Port 6' }];
    s.connectionParams.port = 'COM5';
    s.windowPort.value = 'COM5';
    s.currentPort.value = 'COM5';
    s.connected.value = true;
    return persistenceTest.tick();
  })()`);

  // Mount second independent window (win-1) connected to COM6 in an iframe
  await evaluate(`(()=>{
    const frame = document.createElement('iframe');
    frame.id = 'win-1';
    frame.src = '${base}/tests/browser/persistence-regressions.html?window=win-1&run=win1';
    frame.style.cssText = 'position:fixed;right:0;bottom:0;width:640px;height:400px;z-index:999;';
    document.body.append(frame);
  })()`);
  await until(`document.querySelector('#win-1')?.contentWindow?.persistenceTest?.run === 'win1'`, 30000);
  await evaluate(`(()=>{
    const w = document.querySelector('#win-1').contentWindow.persistenceTest;
    w.stores.availablePorts.value = [{ port: 'COM5', device: 'Port 5' }, { port: 'COM6', device: 'Port 6' }];
    w.stores.connectionParams.port = 'COM6';
    w.stores.windowPort.value = 'COM6';
    w.stores.currentPort.value = 'COM6';
    w.stores.connected.value = true;
    return w.tick();
  })()`);

  // Expand file/log panel in both windows
  await evaluate(`document.querySelector('button[title="展开文件发送 / 日志保存"]').click(); persistenceTest.tick()`);
  await evaluate(`document.querySelector('#win-1').contentDocument.querySelector('button[title="展开文件发送 / 日志保存"]').click(); document.querySelector('#win-1').contentWindow.persistenceTest.tick()`);

  // Window 1 (COM5) selects and starts logging its own file
  await evaluate(`persistenceTest.reply('plugin:dialog|save', '/isolated/com5.log'); persistenceTest.reply('start_logging', '/isolated/com5.log');`);
  await evaluate(`[...document.querySelectorAll('button')].find(b => b.textContent.includes('点击选择日志保存路径')).click()`);
  await until(`persistenceTest.stores.loggingPath.value === '/isolated/com5.log'`);
  assert.match(
    await evaluate(`persistenceTest.calls.filter(c => c.cmd === 'plugin:dialog|save').at(-1).args.options.defaultPath`),
    /^neoserial_COM5_\d{8}_\d{6}\.log$/,
  );
  await evaluate(`persistenceTest.button('开始记录').click()`);
  await until(`persistenceTest.stores.loggingActive.value === true`);
  assert.deepEqual(
    await evaluate(`persistenceTest.calls.filter(c => c.cmd === 'start_logging').at(-1).args`),
    { port: 'COM5', path: '/isolated/com5.log' },
  );

  // Even if a COM5 logging-changed event reaches Window 2 (COM6), Window 2 must ignore it
  await evaluate(`(()=>{
    const w = document.querySelector('#win-1').contentWindow.persistenceTest;
    return w.emit('logging-changed', { port: 'COM5', active: true, path: '/isolated/com5.log', error: null }).then(() => w.tick());
  })()`);
  assert.equal(await evaluate(`document.querySelector('#win-1').contentWindow.persistenceTest.stores.loggingActive.value`), false);
  assert.equal(await evaluate(`document.querySelector('#win-1').contentWindow.persistenceTest.stores.loggingPath.value`), null);

  // Window 2 (COM6) independently selects and starts its own file
  await evaluate(`(()=>{
    const w = document.querySelector('#win-1').contentWindow.persistenceTest;
    w.reply('plugin:dialog|save', '/isolated/com6.log');
    w.reply('start_logging', '/isolated/com6.log');
    [...document.querySelector('#win-1').contentDocument.querySelectorAll('button')].find(b => b.textContent.includes('点击选择日志保存路径')).click();
  })()`);
  await until(`document.querySelector('#win-1').contentWindow.persistenceTest.stores.loggingPath.value === '/isolated/com6.log'`);
  assert.match(
    await evaluate(`document.querySelector('#win-1').contentWindow.persistenceTest.calls.filter(c => c.cmd === 'plugin:dialog|save').at(-1).args.options.defaultPath`),
    /^neoserial_COM6_\d{8}_\d{6}\.log$/,
  );
  await evaluate(`document.querySelector('#win-1').contentWindow.persistenceTest.button('开始记录').click()`);
  await until(`document.querySelector('#win-1').contentWindow.persistenceTest.stores.loggingActive.value === true`);
  assert.deepEqual(
    await evaluate(`document.querySelector('#win-1').contentWindow.persistenceTest.calls.filter(c => c.cmd === 'start_logging').at(-1).args`),
    { port: 'COM6', path: '/isolated/com6.log' },
  );

  // Both windows simultaneously retain their own distinct log paths and active states
  assert.equal(await evaluate(`persistenceTest.stores.loggingPath.value`), '/isolated/com5.log');
  assert.equal(await evaluate(`persistenceTest.stores.loggingActive.value`), true);
  assert.equal(await evaluate(`document.querySelector('#win-1').contentWindow.persistenceTest.stores.loggingPath.value`), '/isolated/com6.log');
  assert.equal(await evaluate(`document.querySelector('#win-1').contentWindow.persistenceTest.stores.loggingActive.value`), true);

  // Stopping COM6 in Window 2 does not stop COM5 in Window 1
  await evaluate(`document.querySelector('#win-1').contentWindow.persistenceTest.button('停止').click()`);
  await until(`document.querySelector('#win-1').contentWindow.persistenceTest.stores.loggingActive.value === false`);
  await evaluate(`persistenceTest.emit('logging-changed', { port: 'COM6', active: false, path: '/isolated/com6.log', error: null }).then(() => persistenceTest.tick())`);
  assert.equal(await evaluate(`persistenceTest.stores.loggingActive.value`), true);
  assert.equal(await evaluate(`persistenceTest.stores.loggingPath.value`), '/isolated/com5.log');
  console.log('PASS: multi-window logging paths, start/stop IPC calls, and events stay strictly isolated per port');

  // Unconnected pre-arm: switching port dropdown auto-stops the previous pre-armed port and clears local path
  await fresh('win-prearm');
  await evaluate(`(()=>{
    const s = persistenceTest.stores;
    s.availablePorts.value = [{ port: 'COM5', device: 'Port 5' }, { port: 'COM6', device: 'Port 6' }];
    s.connectionParams.port = 'COM5';
    return persistenceTest.tick();
  })()`);
  await evaluate(`document.querySelector('button[title="展开文件发送 / 日志保存"]').click(); persistenceTest.tick()`);
  await evaluate(`persistenceTest.reply('plugin:dialog|save', '/isolated/prearm-com5.log'); persistenceTest.reply('start_logging', '/isolated/prearm-com5.log');`);
  await evaluate(`[...document.querySelectorAll('button')].find(b => b.textContent.includes('点击选择日志保存路径')).click()`);
  await until(`persistenceTest.stores.loggingPath.value === '/isolated/prearm-com5.log'`);
  await evaluate(`persistenceTest.button('开始记录').click()`);
  await until(`persistenceTest.stores.loggingActive.value === true`);
  assert.deepEqual(
    await evaluate(`persistenceTest.calls.filter(c => c.cmd === 'start_logging').at(-1).args`),
    { port: 'COM5', path: '/isolated/prearm-com5.log' },
  );

  // Switch dropdown from COM5 -> COM6 while still unconnected
  await evaluate(`persistenceTest.stores.connectionParams.port = 'COM6'; persistenceTest.tick()`);
  await until(`persistenceTest.calls.some(c => c.cmd === 'stop_logging' && c.args?.port === 'COM5')`);
  await until(`persistenceTest.stores.loggingActive.value === false && persistenceTest.stores.loggingPath.value === null`);
  assert.equal(
    await evaluate(`persistenceTest.calls.filter(c => c.cmd === 'get_logging_status').at(-1).args.port`),
    'COM6',
  );
  console.log('PASS: unconnected pre-armed logger auto-stops and resets when switching selected port');
});
