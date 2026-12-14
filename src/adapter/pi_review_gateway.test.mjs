import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createInterface } from 'node:readline';
import test from 'node:test';

const model = 'synthetic/reviewer';
const fakeOmp = String.raw`
  const readline = await import('node:readline');
  let inferenceCount = 0;
  console.log(JSON.stringify({ready: true, version: 'synthetic'}));
  for await (const line of readline.createInterface({input: process.stdin})) {
    const request = JSON.parse(line);
    let body;
    if (request.method === 'GET' && request.path === '/v1/pi/models') {
      body = {models: [{id: 'reviewer', provider: 'synthetic'}]};
    } else if (request.method === 'POST' && request.path === '/v1/pi/stream' && request.body?.stream === true) {
      const message = {role: 'assistant', provider: 'synthetic', model: 'reviewer',
        content: [{type: 'text', text: JSON.stringify({inferenceCount: ++inferenceCount, request})}],
        stopReason: 'stop'};
      body = 'data: ' + JSON.stringify({type: 'start', partial: message}) + '\n\n' +
        'data: ' + JSON.stringify({type: 'done', reason: 'stop', message}) + '\n\n' +
        'data: [DONE]\n\n';
    } else {
      console.log(JSON.stringify({id: request.id, status: 404, body: {}}));
      continue;
    }
    console.log(JSON.stringify({id: request.id, status: 200, body}));
  }
`;

test('review gateways refuse another bearer and another model before inference', { timeout: 10000 }, async (t) => {
  const script = await readFile(new URL('./pi_review_gateway.mjs', import.meta.url), 'utf8');
  async function gateway() {
    const child = spawn(process.execPath, ['--input-type=module', '-e', script, '--', model, '', process.execPath, '--input-type=module', '-e', fakeOmp], {
      cwd: '/', env: {}, stdio: ['pipe', 'pipe', 'pipe'],
    });
    const exited = once(child, 'exit');
    child.stderr.resume();
    t.after(async () => {
      child.stdin.end();
      const timer = setTimeout(() => child.kill('SIGKILL'), 1000);
      try { await exited; } finally { clearTimeout(timer); }
    });
    const lines = createInterface({ input: child.stdout });
    const [line] = await Promise.race([
      once(lines, 'line'),
      exited.then(() => { throw new Error('gateway exited before readiness'); }),
    ]);
    const ready = JSON.parse(line);
    assert.match(ready.token, /^[0-9a-f]{64}$/);
    assert.ok(Number.isInteger(ready.port) && ready.port > 0);
    return ready;
  }

  const first = await gateway();
  const second = await gateway();
  assert.notEqual(first.token, second.token);
  const url = `http://127.0.0.1:${first.port}/v1/pi/stream`;
  async function send(token, modelId) {
    return fetch(url, {
      method: 'POST',
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: JSON.stringify({ modelId, context: { messages: [] }, options: {} }),
    });
  }

  const wrongBearer = await send(second.token, model);
  assert.ok(!wrongBearer.ok, 'another worker must be refused');
  await wrongBearer.text();
  const wrongModel = await send(first.token, 'synthetic/other');
  assert.ok(!wrongModel.ok, 'a changed model must be refused');
  await wrongModel.text();

  const allowed = await send(first.token, model);
  assert.equal(allowed.status, 200);
  assert.match(allowed.headers.get('content-type'), /text\/event-stream/);
  const sse = await allowed.text();
  assert.match(sse, /\[DONE\]/);
  assert.ok(!sse.includes(first.token) && !sse.includes(second.token));
  const events = sse.split('\n').filter((line) => line.startsWith('data: '))
    .map((line) => line.slice(6)).filter((data) => data !== '[DONE]').map(JSON.parse);
  const text = events.flatMap((event) => event.message?.content ?? [])
    .find((part) => part.type === 'text')?.text;
  const observed = JSON.parse(text);
  assert.equal(observed.inferenceCount, 1, 'refused requests must not reach inference');
  assert.equal(observed.request.body.model, model);
  const forwarded = JSON.stringify(observed.request);
  assert.ok(!forwarded.includes(first.token) && !forwarded.includes(second.token), 'worker credentials must not be forwarded');
});
