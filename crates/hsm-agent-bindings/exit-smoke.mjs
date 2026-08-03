// The property npm packaging depends on: a consumer that opens a session and
// finishes its work EXITS. Deliberately no process.exit() — that is what masked
// this for so long, since node-smoke.mjs ends in one.
//
// A live ThreadsafeFunction is a libuv handle, so without the unref in
// JsAgentSession::new the session holds Node's event loop open forever and this
// file hangs instead of returning. Non-vacuity: delete that unref and this
// never terminates.
import assert from 'node:assert/strict';

const { openAgentSession } = await import('./index.mjs');
const session = openAgentSession((instruction) => `exit:${instruction}`);
assert.equal(await session.prompt('one'), 'exit:one');
assert.equal(await session.prompt('two'), 'exit:two');
console.log('ok   two turns ran and the process is free to exit on its own');
