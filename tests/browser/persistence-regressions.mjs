import assert from 'node:assert/strict';
import { withHeadlessBrowser } from './headless.mjs';

await withHeadlessBrowser(async ({ call, evaluate, until, click, fresh, delay }) => {
  await fresh('main');
  await evaluate(`persistenceTest.reply('get_mcp_only_connections',[{port:'COM98',baud:115200,conn_id:'background-98'}]);
    persistenceTest.emit('mcp-connections-changed',{})`);
  const plus = `document.querySelector('[data-diagnostic-action="new-window"]')`;
  await until(`${plus}.title.includes('后台连接')`);
  const { x, y, left, bottom } = await evaluate(`(() => {
    const r = ${plus}.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2, left: r.left, bottom: r.bottom };
  })()`);
  const mouse = (type, x, y) => call('Input.dispatchMouseEvent', {
    type, x, y, ...(type === 'mouseMoved' ? {} : { button: 'left', clickCount: 1 }),
  });
  await mouse('mouseMoved', x, y);
  const portButton = `persistenceTest.button('打开 COM98')`;
  await until(`Boolean(${portButton})`);
  const target = await evaluate(`(() => {
    const r = ${portButton}.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  })()`);
  // A diagonal move can leave the button just before crossing into the menu.
  await mouse('mouseMoved', left - 5, bottom - 2);
  await mouse('mouseMoved', target.x, target.y);
  await delay(350);
  assert.ok(await evaluate(`Boolean(${portButton})`), 'the port menu must survive moving from + to a port');
  await mouse('mousePressed', target.x, target.y);
  await mouse('mouseReleased', target.x, target.y);
  await until(`persistenceTest.calls.some(c=>c.cmd==='open_port_window' && c.args.port==='COM98')`);
  await until(`!${portButton}`);
  console.log('PASS: the title-bar port menu stays open along the pointer path and opens the selected background connection');

  await fresh('main');
  const quick = 'persistenceTest.stores.scriptModules[0].pages[0].commands[0]';
  await evaluate(`${quick}.command='EDITED';persistenceTest.tick()`);
  await evaluate(`document.querySelector('button[title="收起脚本面板"]').click();persistenceTest.tick()`);
  await evaluate(`document.querySelector('button[title="展开脚本面板"]').click();persistenceTest.tick()`);
  await until(`persistenceTest.sequence()[0].pages[0].commands[0].command==='EDITED'`);
  assert.equal(await evaluate(`${quick}.command`), 'EDITED');
  assert.equal(await evaluate(`persistenceTest.calls.filter(c=>c.cmd==='load_sequence_auto').length`), 1, 'showing the panel does not reload from disk');
  console.log('PASS: quick-command edits survive a hide/show cycle inside the debounce window');

  await evaluate(`persistenceTest.stores.scriptModules.find(m=>m.type==='data_processing').tools.find(t=>t.kind==='codec').config.input='UNSAVED CODEC';persistenceTest.tick()`);
  await evaluate(`document.querySelector('button[title="收起脚本面板"]').click();persistenceTest.tick()`);
  await until(`persistenceTest.sequence().find(m=>m.type==='data_processing').tools.find(t=>t.kind==='codec').config.input==='UNSAVED CODEC'`);
  console.log('PASS: data-tool edits are saved even while the panel stays hidden');

  const saves = await evaluate(`persistenceTest.calls.filter(c=>c.cmd==='save_sequence_auto').length`);
  await evaluate(`persistenceTest.remoteCommand('REMOTE')`);
  await until(`${quick}.command==='REMOTE'`);
  await evaluate(`document.querySelector('button[title="展开脚本面板"]').click();persistenceTest.tick()`);
  await delay(950);
  assert.equal(await evaluate(`${quick}.command`), 'REMOTE');
  assert.equal(await evaluate(`persistenceTest.calls.filter(c=>c.cmd==='save_sequence_auto').length`), saves, 'remote reload does not echo-save');
  console.log('PASS: hidden panels keep cross-window synchronization without an autosave loop');

  await fresh('main');
  await evaluate(`(() => {
    window.frameOwnershipWarnings = [];
    const warn = console.warn.bind(console);
    console.warn = (...args) => {
      if (args.some(arg => /ownership_invalid_(mutation|binding)/.test(String(arg)))) frameOwnershipWarnings.push(args.map(String).join(' '));
      warn(...args);
    };
    window.frameTool = () => persistenceTest.stores.scriptModules.find(module => module.type === 'data_processing').tools.find(tool => tool.kind === 'frame_builder');
    window.savedFrameTool = () => persistenceTest.sequence().find(module => module.type === 'data_processing').tools.find(tool => tool.kind === 'frame_builder');
  })()`);
  await click('数据处理');
  await click('随机字符串');
  const editFrameLength = async length => {
    await evaluate(`(() => {
      const input = document.querySelector('input[aria-label="数据长度（字节）"]');
      input.value = ${length}; input.dispatchEvent(new Event('input', { bubbles: true }));
      return persistenceTest.tick();
    })()`);
  };
  await editFrameLength(32);
  assert.equal(await evaluate('frameTool().config.data.length'), 32);
  await click('存为模板');
  await evaluate(`(() => {
    const input = document.querySelector('input[placeholder="模板名称"]');
    input.value = '绑定检查'; input.dispatchEvent(new Event('input', { bubbles: true }));
    return persistenceTest.tick();
  })()`);
  await click('保存');
  await editFrameLength(64);
  await click('绑定检查');
  assert.equal(await evaluate('frameTool().config.data.length'), 32, 'template loading updates the shared config');
  await until(`savedFrameTool().config.data.length === 32 && savedFrameTool().templates.some(template => template.name === '绑定检查')`);
  await evaluate(`document.querySelector('button[title="收起脚本面板"]').click();persistenceTest.tick()`);
  await evaluate(`document.querySelector('button[title="展开脚本面板"]').click();persistenceTest.tick()`);
  await click('数据处理');
  assert.equal(await evaluate(`document.querySelector('input[aria-label="数据长度（字节）"]').value`), '32', 'remount keeps the edited config');
  await evaluate(`window.previousFrameTool = frameTool(); persistenceTest.remoteCommand('FRAME RELOAD')`);
  await until('frameTool() !== previousFrameTool');
  await editFrameLength(48);
  await until('savedFrameTool().config.data.length === 48');
  assert.deepEqual(await evaluate('frameOwnershipWarnings'), [], 'real form edits, template loads and reloaded tools have no ownership warnings');
  console.log('PASS: frame form bindings preserve templates, autosave and edits after remount/reload without ownership warnings');

  await fresh('main');
  await evaluate(`${quick}.command='SWITCH NOW';persistenceTest.tick()`);
  await evaluate(`persistenceTest.emit('flush-shared-drafts', { id: 'test' })`);
  await until(`persistenceTest.sequence()[0].pages[0].commands[0].command==='SWITCH NOW'`, 600);
  assert.ok(await evaluate(`persistenceTest.calls.filter(c=>c.cmd==='save_sequence_auto').at(-1).args.base.length > 0`));
  console.log('PASS: switching flushes pending edits with their original baseline');

  await fresh('settings');
  await evaluate(`persistenceTest.reply('interface_status',{version:'0.4.0', compatible:true, shared:true, notice:'已保留两版迁移备份。', ports:['COM7'],release_id:'serial-7',busy:false})`);
  await click('关于');
  await until(`!!persistenceTest.button('切换至原生版')`);
  assert.ok(await evaluate(`persistenceTest.button('同时打开') !== undefined`));
  await call('Emulation.setDeviceMetricsOverride', { width: 680, height: 500, deviceScaleFactor: 1, mobile: false });
  assert.ok(await evaluate(`(() => {
    const page = document.querySelector('[data-about-page]');
    const clip = page.parentElement.getBoundingClientRect();
    return page.textContent.includes('当前使用经典版 Tauri')
      && page.textContent.includes('当前使用')
      && page.textContent.includes('Rust 原生界面，无需 WebView2')
      && page.textContent.includes('界面成熟，细节与兼容性更稳')
      && ['切换至原生版', '同时打开', '检查更新'].every(label => {
        const button = persistenceTest.button(label);
        const bounds = button?.getBoundingClientRect();
        return bounds && bounds.top >= clip.top && bounds.bottom <= clip.bottom;
      });
  })()`), 'the main actions are visible at the default settings window size');
  const details = `document.getElementById('interface-switch-details')`;
  assert.ok(await evaluate(`${details}.hidden`));
  await click('切换说明与迁移记录');
  assert.ok(await evaluate(`!${details}.hidden && ${details}.textContent.includes('已保留两版迁移备份')`));
  await click('切换说明与迁移记录');
  await call('Emulation.clearDeviceMetricsOverride');
  await click('切换至原生版');
  await until(`!!persistenceTest.button('断开并切换')`);
  assert.equal(await evaluate(`persistenceTest.calls.some(c=>c.cmd==='open_native_interface')`), false);
  assert.equal(await evaluate(`!!persistenceTest.button('断开并切换')`), true);
  await evaluate(`persistenceTest.reply('plugin:window|get_all_windows',['main','win-1','settings'])`);
  await evaluate(`persistenceTest.listen('flush-shared-drafts',({payload})=>{window.flushId=payload.id}).then(()=>true)`);
  await click('同时打开');
  await until(`!!window.flushId`);
  await evaluate(`persistenceTest.emit('shared-draft-saved',{id:flushId,label:'main'})`);
  assert.equal(await evaluate(`persistenceTest.calls.some(c=>c.cmd==='open_native_interface')`),false,'wait for other serial windows');
  await evaluate(`persistenceTest.emit('shared-draft-saved',{id:flushId,label:'win-1'})`);
  await until(`persistenceTest.calls.some(c=>c.cmd==='open_native_interface' && c.args.keep)`);
  await evaluate(`persistenceTest.reply('interface_status',{version:null, compatible:false, shared:true, notice:'',ports:[], busy:false})`);
  await click('重新检测');
  await until(`!!persistenceTest.button('获取原生版')`);
  await click('获取原生版');
  await until(`persistenceTest.calls.some(c=>c.cmd==='open_url' && c.args.url==='https://github.com/Alzeros/NeoSerial/releases')`);
  console.log('PASS: switch guards live ports and guides missing installations to Releases');
  await evaluate(`persistenceTest.reply('interface_status',{version:'0.4.0',compatible:true,shared:true,notice:'',ports:[],busy:false});
    persistenceTest.reply('plugin:window|get_all_windows',[])`);
  await click('重新检测');
  await until(`!!persistenceTest.button('切换至原生版')`);
  await click('切换至原生版');
  await until(`!!persistenceTest.button('确认切换')`);
  assert.equal(await evaluate(`persistenceTest.calls.some(c=>c.cmd==='open_native_interface' && c.args.keep===false)`), false, 'requires explicit confirmation even with no open port');
  await click('确认切换');
  await until(`persistenceTest.calls.some(c=>c.cmd==='open_native_interface' && c.args.keep===false)`);
  await evaluate(`persistenceTest.reply('get_mcp_status',{running:false,port:null,error:'MCP 端口 34594 正由原生版 GPUI 使用。'});
    persistenceTest.reply('set_mcp_running',{running:true,port:34594})`);
  await click('扩展');
  await click('MCP 服务');
  await until(`!!persistenceTest.button('重新尝试启动')`);
  assert.ok(await evaluate(`document.body.textContent.includes('34594 正由原生版')`));
  await click('重新尝试启动');
  await until(`document.querySelector('input[aria-label="MCP 服务地址"]')?.value === 'http://127.0.0.1:34594/mcp'`);
  await evaluate(`persistenceTest.reply('set_mcp_running',{running:false,port:null})`);
  await click('停止服务');
  await until(`!!persistenceTest.button('启动服务')`);
  assert.equal(await evaluate('persistenceTest.saved().mcp.auto_start'),true);
  console.log('PASS: active switches request exit, occupied MCP can retry or stop without changing startup preferences');
  await click('通用');
  await evaluate(`persistenceTest.remoteSettings({presets:{baud_rates:[9600,115200,921600,1843200]}})`);
  await until(`document.body.textContent.includes('1843200')`, 2500);
  assert.equal(await evaluate(`persistenceTest.button('应用').disabled`), true);
  console.log('PASS: shared baud presets refresh an open preferences window without marking it dirty');

  await fresh('settings');
  await click('雾灰松');
  await evaluate(`persistenceTest.holdNext('patch_settings')`);
  await click('应用');
  await until(`persistenceTest.calls.some(c=>c.cmd==='patch_settings')`);
  assert.equal(await evaluate(`persistenceTest.button('应用').disabled && persistenceTest.button('保存').disabled`), true, 'serialize settings writes');
  await click('深海夜航');
  await evaluate('persistenceTest.release()');
  await until(`persistenceTest.saved().presets.theme==='preset-2' && !persistenceTest.button('应用').disabled`);
  assert.equal(await evaluate('persistenceTest.stores.theme.value'), 'preset-2', 'saved stores reflect the submitted value, not later edits');
  await click('应用');
  await until(`persistenceTest.saved().presets.theme==='preset-3' && persistenceTest.button('应用').disabled`);
  console.log('PASS: later edits stay dirty and are persisted by a second apply');

  await fresh('settings');
  await click('雾灰松');
  await evaluate(`persistenceTest.holdNext('patch_settings')`);
  await click('保存');
  await until(`persistenceTest.calls.some(c=>c.cmd==='patch_settings')`);
  await click('深海夜航');
  await evaluate('persistenceTest.release()');
  await until(`persistenceTest.saved().presets.theme==='preset-2' && !persistenceTest.button('应用').disabled`);
  assert.equal(await evaluate(`persistenceTest.calls.filter(c=>c.cmd==='plugin:window|hide').length`), 0, 'do not close with newer unsaved edits');
  await click('保存');
  await until(`persistenceTest.calls.some(c=>c.cmd==='plugin:window|hide')`);
  assert.equal(await evaluate('persistenceTest.saved().presets.theme'), 'preset-3');
  console.log('PASS: save keeps the window open when edits arrive during the write');

  await fresh('settings');
  await click('雾灰松');
  await click('扩展');
  await click('指令联想');
  await evaluate(`[...document.querySelectorAll('button[aria-expanded]')].find(b=>b.textContent.includes('知识库服务器')).click();persistenceTest.tick()`);
  const baseInput = "document.querySelector('input[placeholder*=\"http://127.0.0.1:8200\"]')";
  const keyInput = "document.querySelector('input[autocomplete=\"off\"]')";
  const input = async (selector, value) => {
    await evaluate(`(()=>{const el=${selector};el.value=${JSON.stringify(value)};el.dispatchEvent(new Event('input',{bubbles:true}));})()`);
    await evaluate('persistenceTest.tick()');
  };
  await input(baseInput, 'http://127.0.0.1:8201');
  await input(keyInput, 'isolated-test-key-1');
  await evaluate(`persistenceTest.holdNext('kb_set_api_key')`);
  await click('应用');
  await until(`persistenceTest.calls.some(c=>c.cmd==='kb_set_api_key')`);
  await input(baseInput, 'http://127.0.0.1:8202');
  await input(keyInput, 'isolated-test-key-2');
  await evaluate('persistenceTest.release()');
  await until(`persistenceTest.saved().command_index.base_url==='http://127.0.0.1:8201' && !persistenceTest.button('应用').disabled`);
  assert.equal(await evaluate(`${baseInput}.value`), 'http://127.0.0.1:8202', 'retain the newer address');
  assert.equal(await evaluate(`${keyInput}.value`), 'isolated-test-key-2', 'retain the newer credential input');
  await click('应用');
  await until(`persistenceTest.saved().command_index.base_url==='http://127.0.0.1:8202' && persistenceTest.button('应用').disabled`);
  assert.deepEqual(await evaluate(`persistenceTest.calls.filter(c=>c.cmd==='kb_set_api_key').map(c=>c.args.key)`), ['isolated-test-key-1', 'isolated-test-key-2']);
  assert.equal(await evaluate(`${baseInput}.value`), '');
  assert.equal(await evaluate(`${keyInput}.value`), '');
  console.log('PASS: snapshot precedes credential IPC and newer address/key inputs are not cleared');

  await fresh('settings');
  await click('雾灰松');
  await evaluate(`persistenceTest.failNext('patch_settings')`);
  await click('应用');
  await until(`document.body.innerText.includes('isolated save failure')`);
  assert.equal(await evaluate('persistenceTest.saved().presets.theme'), 'preset-1');
  assert.equal(await evaluate(`persistenceTest.button('应用').disabled`), false);
  await click('应用');
  await until(`persistenceTest.saved().presets.theme==='preset-2' && persistenceTest.button('应用').disabled`);
  console.log('PASS: failed saves retain the draft and can be retried');

  await fresh('settings');
  await click('关于');
  const sourceField = 'document.querySelector("#update-source-url")';
  const sourceToggle = 'persistenceTest.button("自定义更新地址")';
  const customSource = 'http://updates.corp.example/neoserial/latest.json';
  assert.equal(await evaluate(`Boolean(${sourceField})`), false, 'the custom source starts collapsed');
  assert.equal(await evaluate(`${sourceToggle}.getAttribute('aria-expanded')`), 'false');
  assert.ok(await evaluate(`${sourceToggle}.innerText.includes('默认源')`));
  await click('自定义更新地址');
  assert.equal(await evaluate(`${sourceField}?.value`), '');
  await input(sourceField, customSource);
  await click('自定义更新地址');
  await until(`!${sourceField}`);
  assert.equal(await evaluate("persistenceTest.calls.filter(c => c.cmd === 'patch_settings').length"), 0);
  assert.equal(await evaluate("persistenceTest.button('应用').disabled"), false);
  await click('应用');
  await until(`persistenceTest.saved().updater?.source_url === ${JSON.stringify(customSource)} && persistenceTest.button('应用').disabled`);
  assert.deepEqual(await evaluate("persistenceTest.calls.find(c => c.cmd === 'patch_settings').args.patch"), { updater: { source_url: customSource } });
  await until(`${sourceToggle}.innerText.includes('已配置')`);

  await click('取消');
  await evaluate('persistenceTest.reopenSettings({section:"about", ext_module:null, anchor:null})');
  await until(`Boolean(${sourceToggle})`);
  assert.equal(await evaluate(`${sourceToggle}.getAttribute('aria-expanded')`), 'false');
  await click('自定义更新地址');
  await until(`${sourceField}?.value === ${JSON.stringify(customSource)}`);
  await input(sourceField, '');
  await click('保存');
  await until('persistenceTest.saved().updater?.source_url === "" && !document.querySelector("#update-source-url")');
  console.log('PASS: the update URL starts collapsed and can be applied while collapsed or cleared with Save');
});
