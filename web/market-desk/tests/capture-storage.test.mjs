import assert from 'node:assert/strict';
import {storageDecision} from '../capture-storage.mjs';
const MiB=1024*1024;
assert.equal(storageDecision(100*MiB).paused,true,'raw capture must stop before exhausted disk causes checkpoint failure');
assert.equal(storageDecision(null).paused,true,'unknown capacity cannot establish room for durable writes');
assert.equal(storageDecision(300*MiB,true).paused,true,'do not oscillate between pause and resume near the reserve');
assert.equal(storageDecision(2500*MiB,true).paused,false,'capture can resume after enough room is restored');
console.log('capture storage: low/unknown capacity pauses capture; recovered space resumes');

const { createStorageMonitor } = await import('../capture-storage.mjs');
let bytes = 100 * MiB, calls = 0;
const transitions = [];
const monitor = createStorageMonitor('/test', {
  probe: async () => { calls++; return { bavail: bytes, bsize: 1 }; },
  onChange: state => transitions.push(state.paused),
});
try {
  await monitor.start();
  assert.equal(monitor.snapshot().paused, true);
  bytes = 2500 * MiB;
  await monitor.check();
  assert.equal(monitor.snapshot().paused, false);
  bytes = 100 * MiB;
  await monitor.check();
  assert.equal(monitor.snapshot().paused, true);
  assert.deepEqual(transitions, [true, false, true]);
} finally { await monitor.close(); }
const beforeClosedCheck = calls;
await monitor.check();
assert.equal(calls, beforeClosedCheck, 'closed storage monitor cannot probe or restart');
console.log('capture storage: awaitable probe, transitions, and shutdown passed');
