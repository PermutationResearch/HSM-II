import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

test('workspace compares configured models and restores the saved result', async t => {
  const home = mkdtempSync(join(tmpdir(), 'model-comparison-http-'));
  let inspected, reputationSubject;
  const upstream = createServer(async (req, res) => {
    let body = ''; for await (const chunk of req) body += chunk;
    res.setHeader('content-type', 'application/json');
    if (req.url === '/inspect') { inspected = JSON.parse(body); return res.end(JSON.stringify({ suspicious: false, reason: 'allowed', _meta: { enforcement: { mode: 'observe', shadowMode: true } } })); }
    if (req.url.startsWith('/api/sentinel/reputation?')) { reputationSubject = new URL(req.url, 'http://localhost').searchParams.get('query'); return res.end(JSON.stringify({ combinedScore: 12, confidence: 0.4, evidenceStatus: 'thin_file', modelVersion: 'v1', reasonCodes: [] })); }
    if (req.url === '/api/chat') return res.end(JSON.stringify({ message: { content: 'Ollama perspective.' } }));
    return res.end(JSON.stringify({ choices: [{ message: { content: 'OpenAI perspective.' } }] }));
  });
  await new Promise(resolve => upstream.listen(0, '127.0.0.1', resolve));
  const base = `http://127.0.0.1:${upstream.address().port}`;
  const child = spawn(process.execPath, [new URL('../research/local-workspace-server.mjs', import.meta.url).pathname], { env: { ...process.env, NODE_TEST_CONTEXT: '1', MARKET_DESK_HOME: home, MARKET_DESK_STORE: join(home, 'harness.sqlite'), RESEARCH_WORKSPACE_PORT: '0', RESEARCH_OPENAI_BASE_URL: base, RESEARCH_OPENAI_MODEL: 'fixture', RESEARCH_OLLAMA_URL: base, RESEARCH_OLLAMA_MODEL: 'fixture', RESEARCH_SENTINEL_URL: base, RESEARCH_SENTINEL_API_KEY: 'fixture' }, stdio: ['ignore', 'pipe', 'pipe'] });
  t.after(async () => { child.kill('SIGTERM'); await new Promise(resolve => child.once('exit', resolve)); await new Promise(resolve => upstream.close(resolve)); rmSync(home, { recursive: true, force: true }); });
  const url = await new Promise((resolve, reject) => {
    let output = '', error = ''; const timer = setTimeout(() => reject(Error(`Server did not start: ${error}`)), 15000);
    child.stderr.on('data', chunk => { error += chunk; });
    child.stdout.on('data', chunk => { output += chunk; const match = output.match(/Research workspace: (http:\/\/\S+)/); if (match) { clearTimeout(timer); resolve(match[1]); } });
    child.once('exit', code => { clearTimeout(timer); reject(Error(`Server exited ${code}: ${error}`)); });
  });
  const thread_id = 'c407a306-cb3d-4726-bc7c-6572bb8b37cf';
  const response = await fetch(new URL('ask', url), { method: 'POST', headers: { 'content-type': 'application/json', origin: new URL(url).origin }, body: JSON.stringify({ question: 'Explain the outlook', provider: 'openai', compare_provider: 'ollama', thread_id, attachment: { name: 'brief.pdf', text: 'Source text' }, inspect_context: true, reputation_subject: 'tool:publisher:search:v1' }) });
  assert.equal(response.status, 200);
  const events = (await response.text()).trim().split('\n').map(JSON.parse);
  assert.deepEqual(events.find(event => event.name === 'compare_models').data.results.map(result => result.status), ['answered', 'answered']);
  assert.equal(events.find(event => event.name === 'compare_models').data.synthesis.status, 'answered');
  assert.equal(events.find(event => event.name === 'compare_models').data.inspection.status, 'inspected');
  assert.deepEqual(inspected, { prompt: 'Source text', mode: 'observe', shadowMode: true });
  assert.equal(reputationSubject, 'tool:publisher:search:v1');
  assert.equal(events.find(event => event.name === 'compare_models').data.reputation.evidenceStatus, 'thin_file');
  const threads = await (await fetch(new URL('threads', url))).json();
  assert.ok(threads.threads.find(thread => thread.id === thread_id).turns[0].events.some(event => event.name === 'compare_models'));
});
