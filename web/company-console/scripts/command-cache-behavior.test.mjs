// Behavior of the singleflight + TTL cache the Beads Viewer route uses to stop
// re-spawning `br`/`bv` on every request. The loader here counts its own calls,
// so each test states one thing: did the work run again, or not?
// Run with:
//   node --disable-warning=ExperimentalWarning --experimental-strip-types --test scripts/command-cache-behavior.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const { SingleflightCache, mapWithConcurrency, resolveTtlMs } = await import("../app/lib/command-cache.ts");

const routeSource = readFileSync(
  join(dirname(fileURLToPath(import.meta.url)), "..", "app", "api", "beads-viewer", "route.ts"),
  "utf8",
);

function countingLoader(value = "result") {
  let calls = 0;
  return {
    get calls() {
      return calls;
    },
    load: async () => {
      calls += 1;
      return value;
    },
  };
}

// A hand-advanced clock: TTL expiry is tested by moving time, never by sleeping.
function fakeClock(start = 1_000) {
  let current = start;
  return { now: () => current, advance: (ms) => (current += ms) };
}

test("a repeat call inside the TTL window does not re-run the work", async () => {
  const clock = fakeClock();
  const cache = new SingleflightCache({ ttlMs: 10_000, now: clock.now });
  const loader = countingLoader("ready ledger");

  assert.equal(await cache.run("k", loader.load), "ready ledger");
  clock.advance(9_999);
  assert.equal(await cache.run("k", loader.load), "ready ledger");
  assert.equal(loader.calls, 1, "second call inside the window was served from cache");
});

test("a call past the TTL window runs the work again", async () => {
  const clock = fakeClock();
  const cache = new SingleflightCache({ ttlMs: 10_000, now: clock.now });
  const loader = countingLoader();

  await cache.run("k", loader.load);
  clock.advance(10_001);
  await cache.run("k", loader.load);
  assert.equal(loader.calls, 2, "an expired entry is refetched, not served stale");
});

test("concurrent callers share one run instead of each starting their own", async () => {
  const cache = new SingleflightCache({ ttlMs: 10_000 });
  let calls = 0;
  let release = () => {};
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  const load = async () => {
    calls += 1;
    await gate;
    return "shared";
  };

  const all = Promise.all([cache.run("k", load), cache.run("k", load), cache.run("k", load)]);
  assert.equal(calls, 1, "three concurrent callers spawned one run");
  release();
  assert.deepEqual(await all, ["shared", "shared", "shared"], "every caller gets the shared result");
});

test("distinct keys do not share a result", async () => {
  const cache = new SingleflightCache({ ttlMs: 10_000 });
  assert.equal(await cache.run("a", async () => "A"), "A");
  assert.equal(await cache.run("b", async () => "B"), "B", "a different command is not served another's output");
});

test("a failed load is not cached", async () => {
  const cache = new SingleflightCache({ ttlMs: 10_000 });
  let calls = 0;
  const failing = async () => {
    calls += 1;
    throw new Error("br exploded");
  };

  await assert.rejects(cache.run("k", failing), /br exploded/);
  await assert.rejects(cache.run("k", failing), /br exploded/);
  assert.equal(calls, 2, "the retry actually re-ran instead of replaying a stored failure");
});

test("invalidate() forces the next call to re-run", async () => {
  const cache = new SingleflightCache({ ttlMs: 10_000 });
  const loader = countingLoader();
  await cache.run("k", loader.load);
  cache.invalidate();
  await cache.run("k", loader.load);
  assert.equal(loader.calls, 2, "a mutation can force fresh reads");
});

test("a zero TTL disables reuse", async () => {
  const cache = new SingleflightCache({ ttlMs: 0 });
  const loader = countingLoader();
  await cache.run("k", loader.load);
  await cache.run("k", loader.load);
  assert.equal(loader.calls, 2, "caching is switchable off for tests and debugging");
  assert.equal(cache.size, 0, "nothing is retained when reuse is disabled");
});

test("the entry cap bounds memory", async () => {
  const cache = new SingleflightCache({ ttlMs: 10_000, maxEntries: 2 });
  await cache.run("a", async () => "A");
  await cache.run("b", async () => "B");
  await cache.run("c", async () => "C");
  assert.equal(cache.size, 2, "the oldest entry is evicted rather than growing without bound");
});

test("mapWithConcurrency keeps input order and respects the limit", async () => {
  let running = 0;
  let peak = 0;
  const items = [10, 20, 30, 40, 50, 60, 70];

  const results = await mapWithConcurrency(items, 3, async (item) => {
    running += 1;
    peak = Math.max(peak, running);
    await new Promise((resolve) => setImmediate(resolve));
    running -= 1;
    return item * 2;
  });

  assert.deepEqual(results, [20, 40, 60, 80, 100, 120, 140], "results follow input order, not completion order");
  assert.ok(peak > 1, `work actually overlapped (peak ${peak})`);
  assert.ok(peak <= 3, `never exceeded the limit (peak ${peak})`);
});

test("mapWithConcurrency handles an empty list", async () => {
  assert.deepEqual(await mapWithConcurrency([], 4, async () => "x"), []);
});

// --- TTL configuration ----------------------------------------------------

test("an unset or unusable TTL variable falls back instead of reading as zero", () => {
  assert.equal(resolveTtlMs(undefined, 10_000), 10_000, "unset falls back");
  assert.equal(resolveTtlMs("", 10_000), 10_000, 'Number("") is 0 -- blank must not disable the cache');
  assert.equal(resolveTtlMs("   ", 10_000), 10_000, "whitespace is blank");
  assert.equal(resolveTtlMs("abc", 10_000), 10_000, "unparseable falls back");
  assert.equal(resolveTtlMs("-5", 10_000), 10_000, "a negative TTL falls back");
});

test("an explicit TTL is honoured, including a deliberate zero", () => {
  assert.equal(resolveTtlMs("500", 10_000), 500);
  assert.equal(resolveTtlMs("0", 10_000), 0, "0 deliberately disables reuse for tests and debugging");
});

// --- the route actually uses it -------------------------------------------

test("the read fan-out runs concurrently and through the cache", () => {
  assert.match(
    routeSource,
    /async function buildCommands\([^)]*\): Promise<Record<string, JsonCommandResult>>/s,
    "the fan-out must be async to overlap subprocesses",
  );
  assert.match(routeSource, /mapWithConcurrency\(specs, BEADS_COMMAND_CONCURRENCY/, "spawns are bounded, not unbounded");
  assert.match(routeSource, /readJsonCommand\(spec\.command/, "each read goes through the cached reader");
  assert.doesNotMatch(
    routeSource,
    /specs\.map\(\(spec\) => \[spec\.key, parseJsonCommand/,
    "the sequential spawnSync fan-out must not come back",
  );
});

test("the cache key names everything the result depends on", () => {
  const key = routeSource.match(/function commandCacheKey\([^)]*\)[^{]*\{[^}]*\}/s);
  assert.ok(key, "commandCacheKey must exist");
  for (const part of ["cwd", "command", "args", "okStatuses"]) {
    assert.match(key[0], new RegExp(part), `${part} belongs in the key or results bleed between commands`);
  }
});

test("a mutation invalidates the cached reads", () => {
  assert.match(
    routeSource,
    /runBeadsAction\(repoRootFromCwd\(\), spec\);\n(\s*\/\/[^\n]*\n)*\s*beadsCommandCache\.invalidate\(\);/,
    "a write must clear the read cache, or the operator cannot see their own change",
  );
});

test("the governed mutation path still runs synchronously", () => {
  assert.match(
    routeSource,
    /function runBeadsAction\([\s\S]*?parseJsonCommand\(spec\.command/,
    "caching and concurrency are read-path only; the mutation path is untouched",
  );
});
