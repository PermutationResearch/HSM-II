// Adaptive eth_getLogs over a block range. Hosted RPCs cap results per query
// (observed: "logs matched by query exceeds limit of 10000", "log query timed out") and rate-limit
// bursts (HTTP 429). Halve the span on the cap, back off on 429, pace calls,
// and record any other failure as a coverage limitation instead of throwing.
// Coverage is returned explicitly so a caller can never mistake a partial
// replay for a complete one.
const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const hex = (n) => `0x${n.toString(16)}`;

export async function fetchLogsAdaptive(rpc, filter, fromBlock, toBlock, {
  span = 50_000, minSpan = 100, paceMs = 1_100, backoffMs = 8_000, maxBackoffs = 20, sleep = defaultSleep,
} = {}) {
  if (!Number.isInteger(fromBlock) || !Number.isInteger(toBlock) || fromBlock > toBlock) throw new RangeError("fromBlock must be <= toBlock");
  const logs = [];
  const limitations = [];
  const covered = [];
  let calls = 0, backoffs = 0, a = fromBlock, current = span;
  while (a <= toBlock) {
    const b = Math.min(a + current - 1, toBlock);
    try {
      if (calls > 0) await sleep(paceMs);
      calls += 1;
      logs.push(...await rpc.call("eth_getLogs", [{ ...filter, fromBlock: hex(a), toBlock: hex(b) }]));
      covered.push([a, b]);
      a = b + 1;
      if (current < span) current = Math.min(current * 2, span);
    } catch (error) {
      const message = String(error?.message ?? error);
      if (/exceeds limit|too many results|response size|query returned more|query timed out|timeout|AbortError/i.test(message) && current > minSpan) { current = Math.max(minSpan, Math.floor(current / 2)); continue; }
      if (/429|rate limit/i.test(message) && backoffs < maxBackoffs) { backoffs += 1; await sleep(backoffMs); continue; }
      limitations.push({ what: `eth_getLogs ${a}-${b}`, error: message });
      a = b + 1;
    }
  }
  return { logs, coverage: { from: fromBlock, to: toBlock, covered, complete: limitations.length === 0, calls, backoffs }, limitations };
}
