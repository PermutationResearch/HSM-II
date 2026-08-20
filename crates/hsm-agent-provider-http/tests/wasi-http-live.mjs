import assert from 'node:assert/strict';
import http from 'node:http';
import { once } from 'node:events';
import { spawn } from 'node:child_process';

const componentPath = process.argv[2];
assert.ok(componentPath, 'usage: node wasi-http-live.mjs <component.wasm>');

let received;
const server = http.createServer(async (request, response) => {
  let body = '';
  request.setEncoding('utf8');
  for await (const chunk of request) body += chunk;
  received = { method: request.method, headers: request.headers, body };
  response.writeHead(200, { 'content-type': 'text/plain' });
  response.write('wasi ');
  setTimeout(() => response.end('http live'), 20);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const endpoint = `http://127.0.0.1:${server.address().port}/provider?q=1`;

try {
  const child = spawn('wasmtime', ['-S', 'http=y', componentPath, endpoint], {
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let stdout = '';
  let stderr = '';
  child.stdout.setEncoding('utf8').on('data', (chunk) => { stdout += chunk; });
  child.stderr.setEncoding('utf8').on('data', (chunk) => { stderr += chunk; });
  const [code] = await once(child, 'close');
  assert.equal(code, 0, stderr);
  assert.match(stdout, /wasi http live/);
  assert.equal(received.method, 'POST');
  assert.equal(received.headers['x-hsm-wasi-proof'], 'live');
  const payload = JSON.parse(received.body);
  assert.equal(payload.prompt, 'wasi-http');
  assert.equal(payload.padding.length, 1_200_000);
  console.log(JSON.stringify({
    wasiHttp: true,
    host: 'wasmtime',
    streamed: true,
    requestBackpressure: true,
  }));
} finally {
  server.closeAllConnections();
  server.close();
  await once(server, 'close');
}
