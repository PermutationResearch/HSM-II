// Smoke test for the Node addon (bead hsm-nanocodex-bindings-e5n).
//
// Build first, then run:
//   cargo build -p hsm-agent-bindings --features node
//   node crates/hsm-agent-bindings/node-smoke.mjs
//
// The addon is loaded straight from the cargo artifact; there is no npm
// packaging step yet, deliberately — this proves the binding works before any
// packaging opinion is baked in.

import { createRequire } from 'node:module';
import { copyFileSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import assert from 'node:assert/strict';

const require = createRequire(import.meta.url);
const repoRoot = resolve(import.meta.dirname, '../..');
const built = join(repoRoot, 'target/debug/libhsm_agent_bindings.dylib');

// Node only loads native addons named *.node, and cargo emits *.dylib.
const staging = mkdtempSync(join(tmpdir(), 'hsm-agent-node-'));
const addonPath = join(staging, 'hsm_agent.node');
copyFileSync(built, addonPath);
const { openAgentSession } = await import('./index.mjs');
const AgentSession = function (cb) { return openAgentSession(addonPath, cb); };

let failures = 0;
function check(name, fn) {
  return fn().then(
    () => console.log(`ok   ${name}`),
    (error) => {
      failures += 1;
      console.error(`FAIL ${name}: ${error && error.message}`);
    },
  );
}

await check('a JS callback becomes the turn body', async () => {
  const session = AgentSession((instruction) => `js:${instruction}`);
  assert.equal(await session.prompt('hello'), 'js:hello');
  assert.equal(await session.prompt('again'), 'js:again');
});

await check('turns run strictly in submission order', async () => {
  const seen = [];
  const session = AgentSession((instruction) => {
    seen.push(instruction);
    return instruction.toUpperCase();
  });
  const results = [];
  for (const word of ['a', 'b', 'c']) {
    results.push(await session.prompt(word));
  }
  assert.deepEqual(seen, ['a', 'b', 'c']);
  assert.deepEqual(results, ['A', 'B', 'C']);
});

await check('events cross as the kernel\'s own JSON', async () => {
  const session = AgentSession((i) => `js:${i}`);
  await session.prompt('go');
  const encoded = await session.pollEvent(200);
  assert.ok(encoded, 'expected an event');
  const event = JSON.parse(encoded);
  assert.equal(event.protocol_version, 1);
  assert.equal(event.type, 'run.started');
  assert.equal(event.seq, 1);
  assert.ok(typeof event.session_id === 'string');
});

await check('poll status tells idle from closed', async () => {
  const session = AgentSession((i) => `js:${i}`);
  const idle = await session.pollEventStatus(20);
  assert.equal(idle.status, 'timed_out');
  // napi maps Option::None to undefined, not null.
  assert.ok(idle.event == null, `expected nullish, got ${idle.event}`);
  await session.prompt('go');
  const got = await session.pollEventStatus(200);
  assert.equal(got.status, 'event');
  assert.ok(got.event);
});

await check('an empty prompt carries its stable code', async () => {
  const session = AgentSession((i) => i);
  await assert.rejects(() => session.prompt(''), (error) => {
    // The code is the message prefix so JS can branch without parsing prose.
    assert.ok(error.message.startsWith('empty_prompt:'), error.message);
    return true;
  });
});

await check('a throwing callback fails the turn instead of hanging', async () => {
  // The deadlock this shape exists to avoid would show up here as a hang, not
  // a rejection, so this test is the real proof that prompt() being async is
  // doing its job.
  const session = AgentSession(() => {
    throw new Error('js blew up');
  });
  await assert.rejects(() => session.prompt('go'));
  // The session is still usable afterwards.
  const ok = AgentSession((i) => `recovered:${i}`);
  assert.equal(await ok.prompt('next'), 'recovered:next');
});

console.log(failures === 0 ? '\nall node smoke tests passed' : `\n${failures} failed`);
process.exit(failures === 0 ? 0 : 1);
