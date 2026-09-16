import { test } from "node:test";
import assert from "node:assert/strict";
import { fetchLogsAdaptive } from "../scripts/lib/logs.mjs";

// A mock node that caps results at 10 logs per query (1 log per block),
// rate-limits the third call once, and fails hard on one specific block.
function mockRpc({ capAt = 10, rateLimitOnCall = 3, poisonBlock = null } = {}) {
  let calls = 0;
  return {
    calls: () => calls,
    async call(method, [filter]) {
      calls += 1;
      assert.equal(method, "eth_getLogs");
      const from = Number(filter.fromBlock), to = Number(filter.toBlock);
      if (calls === rateLimitOnCall) throw new Error("http 429");
      if (to - from + 1 > capAt) throw new Error("rpc eth_getLogs: -32000 logs matched by query exceeds limit of 10000");
      if (poisonBlock !== null && from <= poisonBlock && poisonBlock <= to) throw new Error("rpc eth_getLogs: -32000 unknown block");
      return Array.from({ length: to - from + 1 }, (_, i) => ({ blockNumber: `0x${(from + i).toString(16)}` }));
    },
  };
}
const noSleep = async () => {};

test("halves the span on the provider cap and backs off on 429, then covers the whole range", async () => {
  const rpc = mockRpc();
  const r = await fetchLogsAdaptive(rpc, { address: "0x" + "1".repeat(40) }, 100, 163, { span: 64, minSpan: 4, sleep: noSleep });
  assert.equal(r.logs.length, 64, "one log per block, none lost or duplicated");
  assert.equal(new Set(r.logs.map((l) => l.blockNumber)).size, 64);
  assert.equal(r.coverage.complete, true);
  assert.equal(r.coverage.backoffs, 1);
  assert.deepEqual(r.limitations, []);
  assert.ok(r.calls === undefined && r.coverage.calls >= 8, "span shrank to <= 10 blocks per call");
});

test("a hard failure becomes a coverage limitation with the exact uncovered range, never a throw", async () => {
  const rpc = mockRpc({ capAt: 1000, rateLimitOnCall: 0, poisonBlock: 150 });
  const r = await fetchLogsAdaptive(rpc, {}, 100, 199, { span: 10, sleep: noSleep });
  assert.equal(r.coverage.complete, false);
  assert.equal(r.limitations.length, 1);
  assert.match(r.limitations[0].what, /^eth_getLogs 150-159$/);
  assert.equal(r.logs.length, 90, "the other 90 blocks are still covered");
  assert.ok(!r.coverage.covered.some(([a, b]) => a <= 150 && 150 <= b), "the failed range is not reported as covered");
});

test("a provider-side query timeout shrinks the span instead of dropping coverage", async () => {
  let calls = 0;
  const rpc = { async call(_m, [f]) { calls += 1; const from = Number(f.fromBlock), to = Number(f.toBlock); if (to - from + 1 > 20) throw new Error("rpc eth_getLogs: -32000 log query timed out"); return [{ blockNumber: f.fromBlock }]; } };
  const r = await fetchLogsAdaptive(rpc, {}, 0, 79, { span: 80, minSpan: 5, sleep: noSleep });
  assert.equal(r.coverage.complete, true);
  assert.equal(r.logs.length, 4, "four 20-block spans after two halvings");
  assert.deepEqual(r.limitations, []);
});

test("rejects an inverted range", async () => {
  await assert.rejects(() => fetchLogsAdaptive(mockRpc(), {}, 10, 5), /fromBlock/);
});
