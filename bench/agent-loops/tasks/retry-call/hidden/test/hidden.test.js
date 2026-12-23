import assert from "node:assert/strict";
import test from "node:test";
import { retry } from "../src/index.js";

function failing(
  options,
  wrap = async (e) => {
    throw e;
  },
) {
  const calls = [];
  const waits = [];
  const run = retry(
    (n) => {
      calls.push(n);
      return wrap(new Error(`e${n}`));
    },
    {
      sleep: async (ms) => {
        waits.push(ms);
      },
      ...options,
    },
  );
  return { calls, waits, run };
}

test("the number of calls and the last error", async () => {
  const { calls, run } = failing({ attempts: 3 });
  await assert.rejects(run, /e3/);
  assert.deepEqual(calls, [1, 2, 3]);
});

test("gives up at once when told to, without waiting", async () => {
  const { calls, waits, run } = failing({ shouldRetry: () => false });
  await assert.rejects(run, /e1/);
  assert.deepEqual([calls, waits], [[1], []]);
});

test("waits double, up to the limit, and not after the last call", async () => {
  const { waits, run } = failing({ attempts: 6, delay: 100, maxDelay: 500 });
  await assert.rejects(run);
  assert.deepEqual(waits, [100, 200, 400, 500, 500]);
});

test("one attempt never waits", async () => {
  const { waits, run } = failing({ attempts: 1 });
  await assert.rejects(run, /e1/);
  assert.deepEqual(waits, []);
});

test("a plain value and a plain throw work too", async () => {
  assert.equal(await retry(() => 4), 4);
  const { calls, run } = failing({ attempts: 2 }, (e) => {
    throw e;
  });
  await assert.rejects(run, /e2/);
  assert.deepEqual(calls, [1, 2]);
});

test("attempts below 1 rejects", async () => {
  let called = false;
  const promise = retry(
    () => {
      called = true;
    },
    { attempts: 0 },
  );
  await assert.rejects(promise, RangeError);
  assert.equal(called, false);
});
