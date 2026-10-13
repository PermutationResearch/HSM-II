import assert from "node:assert/strict";
import { createLimiter } from "../rate-limit.mjs";
let clock = 0; const now = () => clock;
const l = createLimiter({ capacity: 3, refillPerSecond: 1, maxKeys: 2, now });
assert.deepEqual(l.take("a").ok, true); l.take("a"); l.take("a");
const denied = l.take("a");
assert.equal(denied.ok, false); assert.equal(denied.retryAfterSeconds, 1, "must say when to retry");
clock += 1000; assert.equal(l.take("a").ok, true, "refills one token per second");
assert.equal(l.take("a", 5).ok, false, "a cost above capacity is refused, not partially served");
// bounded keys: a third key evicts the stalest, memory does not grow
l.take("b"); l.take("c"); assert.equal(l.size(), 2);
assert.throws(() => createLimiter({ capacity: 0, refillPerSecond: 1 }), /positive/);
console.log("rate-limit: bucket refill, retry-after, cost above capacity, bounded keys passed");
