import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const cwd = fileURLToPath(new URL('../../src-tauri/', import.meta.url));
const marker = 'AI_REF_FIXTURE ';
const version = '2026-07-28';

export async function buildHarness() {
  const { stdout } = await promisify(execFile)('cargo', [
    'test', '--locked', '--lib', '--no-run', '--message-format=json-render-diagnostics',
  ], { cwd, windowsHide: true, maxBuffer: 16 * 1024 * 1024 });
  const artifact = stdout.trim().split(/\r?\n/).map(line => JSON.parse(line))
    .find(record => record.target?.name === 'neoserial_lib' && record.profile?.test && record.executable);
  assert.ok(artifact, 'Cargo emitted the library test executable');
  return artifact.executable;
}

async function readRpc(response, id) {
  assert.equal(response.status, 200);
  if (response.headers.get('content-type')?.startsWith('application/json')) return response.json();
  assert.match(response.headers.get('content-type') ?? '', /^text\/event-stream/);
  let pending = '';
  for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
    pending += chunk;
    let boundary;
    while ((boundary = /\r?\n\r?\n/.exec(pending))) {
      const frame = pending.slice(0, boundary.index);
      pending = pending.slice(boundary.index + boundary[0].length);
      const data = frame.split(/\r?\n/).filter(line => line.startsWith('data:'))
        .map(line => line.slice(5).trimStart()).join('\n');
      if (data) {
        const rpc = JSON.parse(data);
        if (rpc.id === id) return rpc;
      }
    }
  }
  assert.fail('MCP stream ended before the JSON-RPC response');
}

export async function withEndpoint(executable, test) {
  const child = spawn(executable, [
    '--exact', 'mcp::ai_ref_harness::serve_browser_fixture', '--ignored', '--nocapture',
  ], { cwd, windowsHide: true, stdio: ['pipe', 'pipe', 'inherit'], env: { ...process.env, NEOSERIAL_AI_REF_FIXTURE: '1' } });
  const exited = new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('close', resolve);
  });
  const reader = createInterface({ input: child.stdout, crlfDelay: Infinity })[Symbol.asyncIterator]();
  async function reply() {
    let deadline;
    try {
      const timeout = new Promise((_, reject) => {
        deadline = setTimeout(() => reject(new Error('Rust fixture stopped responding')), 15000);
      });
      for (;;) {
        const { value, done } = await Promise.race([reader.next(), timeout]);
        assert.ok(!done, 'Rust fixture exited before replying');
        const start = value.indexOf(marker); // libtest can prefix its test name
        if (start >= 0) return JSON.parse(value.slice(start + marker.length));
      }
    } finally {
      clearTimeout(deadline);
    }
  }
  try {
    const { port } = await reply();
    assert.ok(Number.isInteger(port) && port > 0 && port <= 65535);
    let nextId = 0;
    async function rpc(method, params = {}) {
      const id = ++nextId;
      const response = await fetch(`http://127.0.0.1:${port}/mcp`, {
        method: 'POST', signal: AbortSignal.timeout(10000),
        headers: {
          'Content-Type': 'application/json', Accept: 'application/json, text/event-stream',
          'Mcp-Method': method, 'MCP-Protocol-Version': version,
          ...(params.name && { 'Mcp-Name': params.name }),
        },
        body: JSON.stringify({ jsonrpc: '2.0', id, method, params: { ...params, _meta: {
          'io.modelcontextprotocol/protocolVersion': version,
          'io.modelcontextprotocol/clientCapabilities': {},
          'io.modelcontextprotocol/clientInfo': { name: 'ai-ref-browser-test', version: '1' },
        } } }),
      });
      const message = await readRpc(response, id);
      assert.equal(message.id, id);
      assert.ok(message.result, JSON.stringify(message.error));
      return message.result;
    }
    const { tools } = await rpc('tools/list');
    assert.equal(tools.find(tool => tool.name === 'search_history')?.inputSchema.properties.expected_conn_id?.type,
      'string', 'server advertises identity-checked reads');
    await test({
      async control(command) {
        child.stdin.write(command + '\n');
        return reply();
      },
      async search(args, ok = true) {
        const result = await rpc('tools/call', { name: 'search_history', arguments: args });
        const data = result.structuredContent;
        assert.equal(result.isError, !ok, JSON.stringify(data?.error));
        assert.equal(data.ok, ok);
        assert.deepEqual(JSON.parse(result.content[0].text), data);
        return data;
      },
    });
  } finally {
    child.stdin.end();
    const deadline = setTimeout(() => child.kill(), 3000);
    try { assert.equal(await exited, 0, 'Rust fixture exited cleanly'); }
    finally { clearTimeout(deadline); }
  }
}
