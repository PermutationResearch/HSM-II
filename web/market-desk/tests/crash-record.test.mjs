// What a workspace process does when something fails outside a request (crash-record.mjs). Each case runs a real
// Node process, so the handlers are the ones Node calls.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';

const MODULE = new URL('../research/crash-record.mjs', import.meta.url).href;
const run = body => spawnSync(process.execPath, ['--input-type=module', '-e', `import { recordCrashes } from ${JSON.stringify(MODULE)};
recordCrashes({ redact: text => text.replaceAll('sekret', '<token>'), version: 'host abc123', stop: async () => { console.log('stopped cleanly'); } });
${body}`], { encoding: 'utf8', timeout: 20000 });

test('a stray rejected promise is recorded and the process keeps serving', () => {
  const child = run(`Promise.reject(new Error('lost promise for /sekret/chat')); setTimeout(() => console.log('still serving'), 100);`);
  assert.equal(child.status, 0, child.stderr);
  assert.match(child.stdout, /still serving/);
  assert.match(child.stderr, /^\d{4}-\d\d-\d\dT[\d:.]+Z unhandled rejection, still serving \(host abc123\): Error: lost promise for \/<token>\/chat/, 'dated, names the code, token removed');
  assert.equal(child.stderr.includes('sekret'), false);
});

test('an uncaught exception is recorded, running work is stopped, and the process exits 1', () => {
  const child = run(`setTimeout(() => { throw new Error('boom near sekret'); }, 10); setInterval(() => {}, 1000);`);
  assert.equal(child.status, 1);
  assert.match(child.stdout, /stopped cleanly/);
  assert.match(child.stderr, /^\d{4}-\d\d-\d\dT[\d:.]+Z uncaught exception, stopping \(host abc123\): Error: boom near <token>/);
  assert.equal(child.stderr.includes('sekret'), false);
});

test('a stop that hangs or fails does not keep a crashed process alive', () => {
  const hung = spawnSync(process.execPath, ['--input-type=module', '-e', `import { recordCrashes } from ${JSON.stringify(MODULE)};
recordCrashes({ stop: () => new Promise(() => {}), stopWithinMs: 200 }); setTimeout(() => { throw new Error('boom'); }, 10); setInterval(() => {}, 1000);`], { encoding: 'utf8', timeout: 20000 });
  assert.equal(hung.status, 1, 'the bound ends it');
  const failing = spawnSync(process.execPath, ['--input-type=module', '-e', `import { recordCrashes } from ${JSON.stringify(MODULE)};
recordCrashes({ stop: async () => { throw new Error('stop failed'); } }); setTimeout(() => { throw new Error('boom'); }, 10); setInterval(() => {}, 1000);`], { encoding: 'utf8', timeout: 20000 });
  assert.equal(failing.status, 1);
});
