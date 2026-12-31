// Require comparable request envelopes before ranking clients by cost.
// Metadata must come from observations, never from an assumed launch default.
export function comparisonIssues(left, right) {
  if (!left.length || left.length !== right.length) return ["unpaired tasks"];
  const issues = new Set();
  for (const [i, a] of left.entries()) {
    const b = right[i];
    if (![a, b].every((r) => Number.isSafeInteger(r.tools) && r.tools >= 0)) {
      issues.add("missing tool counts");
    } else if (a.tools !== b.tools) {
      issues.add(`different tool counts (${a.tools} vs ${b.tools})`);
    }
    for (const key of ["taskHash", "model", "policyHash", "toolsHash"]) {
      if (key === "toolsHash" && a.tools === 0 && b.tools === 0) continue;
      if (![a, b].every((r) => typeof r[key] === "string" && r[key].trim())) {
        issues.add(`missing ${key}`);
      } else if (a[key] !== b[key]) {
        issues.add(`different ${key}`);
      }
    }
  }
  return [...issues];
}

// OMP records one duration per inference, including tool continuations.
// Keep model waiting out of local overhead. Reject incomplete or overlapping
// streams instead of giving the UI credit for unobserved provider work.
export function turnTimings(startedAt, elapsed, calls) {
  const start = Date.parse(startedAt);
  if (!Number.isFinite(start) || !Number.isFinite(elapsed) || elapsed <= 0 || !calls.length)
    return null;
  let last = start;
  let inference = 0;
  for (const { timestamp, duration } of calls) {
    if (
      !Number.isFinite(timestamp) ||
      !Number.isFinite(duration) ||
      duration < 0 ||
      timestamp < last - 1
    )
      return null;
    last = timestamp + duration;
    inference += duration;
  }
  if (last > start + elapsed + 1) return null;
  const dispatchMs = calls[0].timestamp - start;
  const modelMs = Math.round(inference);
  const remainderMs = elapsed - dispatchMs - modelMs;
  if (dispatchMs < 0 || remainderMs < 0) return null;
  return { dispatchMs, modelMs, remainderMs };
}

// An OMP stream can finish with text or a tool call but no usage receipt.
// Never count an unmetered response as a free completion. Keep predictions
// separate from the work requested by the user.
export function sessionUsage(events) {
  const totals = {
    assistant: { calls: 0, output: 0, usd: 0, missing: 0, reasoning: 0, reasoningCalls: 0 },
    predictions: { calls: 0, output: 0, usd: 0, missing: 0, reasoning: 0, reasoningCalls: 0 },
  };
  for (const event of events) {
    const assistant = event.type === "message" && event.message?.role === "assistant";
    const prediction = event.type === "model_usage" && event.purpose === "composer-prediction";
    if (!assistant && !prediction) continue;
    const group = assistant ? totals.assistant : totals.predictions;
    const usage = assistant ? event.message.usage : event.usage;
    group.calls++;
    if (
      !Number.isSafeInteger(usage?.output) ||
      usage.output <= 0 ||
      !Number.isFinite(usage.cost?.total) ||
      usage.cost.total < 0
    ) {
      group.missing++;
      continue;
    }
    // Reasoning is part of output on this OMP route. Keep a subtotal with
    // explicit coverage. Missing counters are unknown, even on short replies.
    const reasoning = usage.reasoningTokens;
    if (Number.isSafeInteger(reasoning) && reasoning >= 0 && reasoning <= usage.output) {
      group.reasoning += reasoning;
      group.reasoningCalls++;
    }
    group.output += usage.output;
    group.usd += usage.cost.total;
  }
  for (const group of Object.values(totals)) {
    if (!group.reasoningCalls) group.reasoning = null;
    if (group.missing) group.output = group.usd = null;
  }
  return totals;
}
