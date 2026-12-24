import type { WorkerFrame } from "../types.js";

export function count(value: unknown, field: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new Error(`invalid provider usage ${field}`);
  }
  return value;
}

/** One complete provider-turn observation; repeats retain the same identity. */
export function providerUsage(
  usageId: string,
  input: unknown,
  output: unknown,
  cached: unknown,
  cost: unknown,
): WorkerFrame {
  if (!usageId.trim() || usageId.length > 256) throw new Error("invalid provider usage identity");
  const inputTokens = count(input, "input_tokens");
  const outputTokens = count(output, "output_tokens");
  const cachedTokens = cached == null ? null : count(cached, "cached_input_tokens");
  if (cachedTokens !== null && cachedTokens > inputTokens)
    throw new Error("invalid provider usage cache total");
  if (!Number.isSafeInteger(inputTokens + outputTokens))
    throw new Error("provider usage total overflow");
  if (cost != null && (typeof cost !== "number" || !Number.isFinite(cost) || cost < 0)) {
    throw new Error("invalid provider usage cost");
  }
  return {
    type: "usage",
    usage_id: usageId,
    input_tokens: inputTokens,
    cached_input_tokens: cachedTokens,
    output_tokens: outputTokens,
    cost_usd: cost == null ? null : (cost as number),
    source: "provider_reported",
  };
}

/** Anthropic reports cache input separately from ordinary input. */
export function claudeInputTokens(usage: Record<string, unknown>): number {
  return (
    count(usage.input_tokens, "input_tokens") +
    count(usage.cache_read_input_tokens ?? 0, "cache_read_input_tokens") +
    count(usage.cache_creation_input_tokens ?? 0, "cache_creation_input_tokens")
  );
}
