import assert from "node:assert/strict";
import test from "node:test";
import { run } from "../src/index.js";

const within = (promise) => {
  let timer;
  const late = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error("hung")), 2000);
  });
  return Promise.race([promise, late]).finally(() => clearTimeout(timer));
};
const ok = (needs = [], value = 1) => ({ needs, work: async () => value });
const bad = (needs = []) => ({
  needs,
  work: async () => {
    throw new Error("boom");
  },
});

test("dependents of a failure are skipped, others run", async () => {
  const results = await within(run({ a: bad(), b: ok(["a"]), c: ok(["b"]), d: ok() }));
  assert.equal(results.a.status, "failed");
  assert.match(String(results.a.error?.message ?? results.a.error), /boom/);
  assert.deepEqual(
    ["b", "c", "d"].map((n) => results[n].status),
    ["skipped", "skipped", "done"],
  );
});

test("skipped work never starts", async () => {
  let started = false;
  await within(
    run({
      a: bad(),
      b: {
        needs: ["a"],
        work: async () => {
          started = true;
        },
      },
    }),
  );
  assert.equal(started, false);
});

test("a job that throws synchronously is a failure", async () => {
  const results = await within(
    run({
      a: {
        work: () => {
          throw new Error("sync");
        },
      },
      b: ok(),
    }),
  );
  assert.deepEqual([results.a.status, results.b.status], ["failed", "done"]);
});

test("a cycle rejects before any work starts", async () => {
  let started = false;
  const jobs = {
    free: {
      work: async () => {
        started = true;
      },
    },
    a: ok(["b"]),
    b: ok(["a"]),
  };
  await assert.rejects(within((async () => run(jobs))()), (error) => !/hung/.test(error.message));
  assert.equal(started, false);
});

test("a self dependency rejects", async () => {
  await assert.rejects(
    within((async () => run({ a: ok(["a"]) }))()),
    (error) => !/hung/.test(error.message),
  );
});

test("problems are reported as a rejected promise", async () => {
  const promise = run({ a: ok(["missing"]) });
  await assert.rejects(promise, /missing/);
});

test("a shared dependency is not a cycle, and the limit holds", async () => {
  let active = 0;
  let most = 0;
  const slow = (needs) => ({
    needs,
    work: async () => {
      most = Math.max(most, ++active);
      await new Promise((resolve) => setTimeout(resolve, 5));
      active--;
    },
  });
  const results = await within(
    run({ a: slow([]), b: slow(["a"]), c: slow(["a"]), e: slow(["a"]), d: slow(["b", "c"]) }),
  );
  assert.equal(results.d.status, "done");
  assert.equal(most, 2);
});

test("all results are present when everything after a failure is skipped", async () => {
  const results = await within(run({ c: ok(["b"]), b: ok(["a"]), a: bad() }, { limit: 1 }));
  assert.deepEqual(Object.keys(results).sort(), ["a", "b", "c"]);
});
