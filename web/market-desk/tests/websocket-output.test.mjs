import assert from 'node:assert/strict';
import { once } from 'node:events';
import { Writable } from 'node:stream';
import { finished } from 'node:stream/promises';
import { sendBounded } from '../websocket-output.mjs';

// A real Writable models TCP backpressure: its first write remains outstanding.
const stalled = new Writable({ highWaterMark: 4, write(_chunk, _encoding, _done) {} });
const closed = once(stalled, 'close');
const healthyFrames = [];
const healthy = new Writable({ write(chunk, _encoding, done) { healthyFrames.push(chunk.toString()); done(); } });
for (let i = 0; i < 4; i++) {
  assert.equal(sendBounded(stalled, Buffer.from('fill'), { maxBufferedBytes: 16 }), true,
    'backpressure alone does not reject a frame already accepted within the cap');
  assert.equal(sendBounded(healthy, Buffer.from(`fill${i}`), { maxBufferedBytes: 16 }), true);
}
assert.equal(stalled.writableLength, 16, 'stalled writes stop at the configured budget');
assert.equal(sendBounded(stalled, Buffer.from('overflow'), { maxBufferedBytes: 16 }), false,
  'disconnect the slow peer before another snapshot grows its queue beyond the cap');
assert.equal(stalled.destroyed, true);
await closed;
assert.equal(sendBounded(stalled, Buffer.from('later'), { maxBufferedBytes: 16 }), false);
assert.deepEqual(healthyFrames, ['fill0', 'fill1', 'fill2', 'fill3'], 'healthy peers keep receiving ordered frames');
healthy.end();
await finished(healthy);

const oversized = new Writable({ write(_chunk, _encoding, done) { done(); } });
const oversizedClosed = once(oversized, 'close');
assert.equal(sendBounded(oversized, Buffer.alloc(1024 * 1024 + 1)), false,
  'an oversized single frame cannot bypass the default one MiB budget');
await oversizedClosed;

const throwingPeer = { writable: true, destroyed: false, writableLength: 0,
  write() { throw new Error('connection closed during write'); }, destroy() { this.destroyed = true; } };
assert.equal(sendBounded(throwingPeer, Buffer.from('frame')), false, 'a peer failure must not interrupt broadcasts to others');
assert.equal(throwingPeer.destroyed, true);
console.log('websocket output: stalled-peer byte bound, healthy-peer delivery, oversized frames and write failure passed');
