import { spawn } from 'node:child_process';
import { randomBytes, timingSafeEqual } from 'node:crypto';
import { createServer } from 'node:http';
import { isAbsolute } from 'node:path';

// This process is a single review's credential boundary, not a general proxy.
const [model, effort, command, ...prefix] = process.argv.slice(1);
const MAX_BYTES = 16 * 1024 * 1024;
const STARTUP_MS = 30_000;
const INFERENCE_MS = 10 * 60_000;
const object = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);
if (!model || !/^[^/@,:\s]+\/[^@,:\s]+$/.test(model) || !isAbsolute(command || '') || effort === undefined) process.exit(1);

const token = randomBytes(32).toString('hex');
const child = spawn(command, [...prefix, 'auth-gateway', 'stdio'], {
  cwd: '/', env: process.env, stdio: ['pipe', 'pipe', 'ignore'],
});
let server;
let stopped = false;
let ready = false;
let nextId = 0;
let fragments = [];
let bytes = 0;
const pending = new Map();

function stop(code = 1) {
  if (stopped) return;
  stopped = true;
  for (const { reject, timer } of pending.values()) {
    clearTimeout(timer);
    reject(new Error('gateway unavailable'));
  }
  pending.clear();
  server?.closeAllConnections();
  server?.close();
  child.kill('SIGKILL');
  process.exit(code);
}
process.stdin.resume();
process.stdin.on('end', () => stop(0));
process.stdin.on('error', () => stop());
process.stdout.on('error', () => stop());
process.on('SIGTERM', () => stop());
process.on('SIGINT', () => stop());
process.on('exit', () => child.kill('SIGKILL'));
child.on('error', () => stop());
child.on('exit', () => stop());
child.stdin.on('error', () => stop());
child.stdout.on('error', () => stop());

let resolveReady;
const gatewayReady = new Promise((resolve) => { resolveReady = resolve; });
const startupTimer = setTimeout(() => stop(), STARTUP_MS);
child.stdout.on('data', (chunk) => {
  // A complete model catalogue can span many reads. Copy each line once.
  while (chunk.length) {
    const end = chunk.indexOf(10);
    const part = end < 0 ? chunk : chunk.subarray(0, end);
    bytes += part.length;
    if (bytes > MAX_BYTES) return stop();
    fragments.push(part);
    if (end < 0) return;
    const line = fragments.length === 1 ? part : Buffer.concat(fragments, bytes);
    fragments = [];
    bytes = 0;
    chunk = chunk.subarray(end + 1);
    let value;
    try { value = JSON.parse(line.toString('utf8')); } catch { return stop(); }
    if (!ready) {
      if (!object(value) || value.ready !== true || typeof value.version !== 'string') return stop();
      ready = true;
      resolveReady();
      continue;
    }
    if (!object(value) || !pending.has(value.id)) return stop();
    const request = pending.get(value.id);
    pending.delete(value.id);
    clearTimeout(request.timer);
    request.resolve(value);
  }
});

function request(method, path, body, timeout) {
  if (stopped || pending.size >= 8) return Promise.reject(new Error('gateway unavailable'));
  const id = ++nextId;
  const line = JSON.stringify({ id, method, path, ...(body === undefined ? {} : { body }) }) + '\n';
  if (Buffer.byteLength(line) > MAX_BYTES) return Promise.reject(new Error('request too large'));
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => stop(), timeout);
    pending.set(id, { resolve, reject, timer });
    child.stdin.write(line);
  });
}

function respond(res, status, value) {
  if (res.destroyed) return;
  res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
  res.end(JSON.stringify(value));
}
function authorized(req) {
  const actual = Buffer.from(req.headers.authorization || '');
  const expected = Buffer.from(`Bearer ${token}`);
  return actual.length === expected.length && timingSafeEqual(actual, expected);
}
async function readBody(req) {
  const chunks = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > MAX_BYTES) throw new Error('request too large');
    chunks.push(chunk);
  }
  return JSON.parse(Buffer.concat(chunks).toString('utf8'));
}

// OMP starts tools on toolcall_end. A synthetic done-only stream drops
// those calls even if the final message contains their arguments.
function nativeStream(result) {
  if (result.status !== 200 || typeof result.body !== 'string') throw new Error('no stream');
  const frames = [];
  let done = false;
  for (const line of result.body.split('\n')) {
    if (!line.startsWith('data: ') || line === 'data: [DONE]') continue;
    const event = JSON.parse(line.slice(6));
    const message = event.type === 'done' ? event.message : event.partial;
    if (done || event.type === 'error' || message?.role !== 'assistant' ||
        `${message.provider}/${message.model}` !== model) throw new Error('invalid gateway event');
    delete message.credentialId;
    delete message.errorMessage;
    if (event.type === 'done') {
      if (!['stop', 'length', 'toolUse'].includes(message.stopReason)) throw new Error('inference failed');
      done = true;
    }
    frames.push(`data: ${JSON.stringify(event)}\n\n`);
  }
  if (!done) throw new Error('incomplete gateway response');
  return frames.join('') + 'data: [DONE]\n\n';
}

try {
  await gatewayReady;
  const catalogue = await request('GET', '/v1/pi/models', undefined, STARTUP_MS);
  if (catalogue.status !== 200 || !Array.isArray(catalogue.body?.models)) throw new Error('catalogue unavailable');
  const matches = catalogue.body.models.filter((entry) => object(entry) && `${entry.provider}/${entry.id}` === model);
  if (matches.length !== 1) throw new Error('model unavailable');
  const selected = matches[0];
  const publicModel = {};
  for (const key of ['id', 'provider', 'name', 'api', 'reasoning', 'input', 'cost', 'contextWindow', 'maxTokens']) {
    if (selected[key] !== undefined) publicModel[key] = selected[key];
  }
  clearTimeout(startupTimer);
  server = createServer(async (req, res) => {
    res.on('error', () => {});
    if (!authorized(req)) return respond(res, 401, { error: 'unauthorized' });
    if (req.method === 'GET' && req.url === '/v1/pi/models') return respond(res, 200, { models: [publicModel] });
    if (req.method !== 'POST' || req.url !== '/v1/pi/stream') return respond(res, 404, { error: 'not found' });
    try {
      const input = await readBody(req);
      if (!object(input) || input.modelId !== model || !object(input.context) || !Array.isArray(input.context.messages) ||
          (input.context.tools !== undefined && !Array.isArray(input.context.tools)) ||
          (input.context.systemPrompt !== undefined && !Array.isArray(input.context.systemPrompt)) ||
          (input.options !== undefined && !object(input.options))) {
        return respond(res, 400, { error: 'invalid request' });
      }
      const context = { messages: input.context.messages };
      for (const key of ['systemPrompt', 'tools']) if (input.context[key] !== undefined) context[key] = input.context[key];
      const options = {};
      for (const key of ['temperature', 'topP', 'topK', 'minP', 'presencePenalty', 'frequencyPenalty', 'repetitionPenalty', 'stopSequences', 'maxTokens', 'toolChoice', 'reasoning', 'thinkingBudgets']) {
        if (input.options?.[key] !== undefined) options[key] = input.options[key];
      }
      if (effort) options.reasoning = effort;
      const result = await request('POST', '/v1/pi/stream', { model, context, options, stream: true }, INFERENCE_MS);
      const stream = nativeStream(result);
      res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-store' });
      res.end(stream);
    } catch {
      respond(res, 502, { error: 'inference unavailable' });
    }
  });
  server.on('error', () => stop());
  server.maxConnections = 16;
  server.requestTimeout = STARTUP_MS;
  server.headersTimeout = STARTUP_MS;
  server.listen(0, '127.0.0.1', () => {
    process.stdout.write(JSON.stringify({ port: server.address().port, token }) + '\n');
  });
} catch {
  stop();
}
