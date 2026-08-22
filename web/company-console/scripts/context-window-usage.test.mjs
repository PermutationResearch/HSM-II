import test from "node:test";
import assert from "node:assert/strict";

import {
  buildContextWindowUsage,
  contextSectionUsage,
  mergeContextSections,
  CONTEXT_COMPACTION_THRESHOLD_PERCENT,
  CONTEXT_WINDOW_TOKENS,
} from "../app/lib/hsm-api-types.ts";

/**
 * Contract proof for the context-window gauge payload (bead hsm-a1nr).
 *
 * The producing side is `buildSystemPrompt` / `buildCompactedContextBundle` in
 * app/lib/agent-chat-server.ts, which record one row per prompt section via
 * `contextSectionUsage` and emit the merged payload on the NDJSON `usage` event.
 * `tokens` is an ESTIMATE (chars/4 — the divisor used by
 * crates/hsm-agent-context/src/estimate.rs), never an exact provider count.
 */

test("contextSectionUsage estimates tokens as ceil(chars / 4)", () => {
  const row = contextSectionUsage("vision", "Company vision", "abcdefg"); // 7 chars
  assert.equal(row.section, "vision");
  assert.equal(row.label, "Company vision");
  assert.equal(row.chars, 7);
  assert.equal(row.tokens, Math.ceil(7 / 4));
  assert.equal(row.tokens, 2);

  assert.equal(contextSectionUsage("date", "Date", "").tokens, 0);
  assert.equal(contextSectionUsage("date", "Date", "abcd").tokens, 1);
  assert.equal(contextSectionUsage("date", "Date", "abcde").tokens, 2);
});

test("mergeContextSections collapses duplicate keys by summing and keeps first-seen order", () => {
  const merged = mergeContextSections([
    contextSectionUsage("identity", "Identity", "x".repeat(10)),
    contextSectionUsage("skill", "Skill execution", "y".repeat(9)),
    contextSectionUsage("policy", "Harness policy", "z".repeat(4)),
    contextSectionUsage("skill", "Skill execution", "y".repeat(3)),
    contextSectionUsage("skill", "Skill execution", "y".repeat(1)),
  ]);

  assert.deepEqual(
    merged.map((row) => row.section),
    ["identity", "skill", "policy"],
  );
  const skill = merged.find((row) => row.section === "skill");
  assert.equal(skill.chars, 9 + 3 + 1);
  // Summed per-push estimates: ceil(9/4) + ceil(3/4) + ceil(1/4) = 3 + 1 + 1.
  assert.equal(skill.tokens, 5);
  assert.equal(skill.label, "Skill execution");
});

test("mergeContextSections does not mutate its input rows", () => {
  const first = contextSectionUsage("memory", "Company memory", "a".repeat(8));
  const second = contextSectionUsage("memory", "Company memory", "b".repeat(8));
  const merged = mergeContextSections([first, second]);
  assert.equal(merged.length, 1);
  assert.equal(merged[0].chars, 16);
  assert.equal(first.chars, 8);
  assert.equal(second.chars, 8);
});

test("payload sections sum to estimated_prompt_tokens and pin the schema constants", () => {
  const raw = [
    contextSectionUsage("identity", "Identity", "You are the operator agent."),
    contextSectionUsage("date", "Date", "\nToday is Tuesday."),
    contextSectionUsage("vision", "Company vision", "v".repeat(2000)),
    contextSectionUsage("policy", "Harness policy", "p".repeat(1200)),
    contextSectionUsage("policy", "Harness policy", "p".repeat(300)),
    contextSectionUsage("memory", "Company memory", "m".repeat(900)),
    contextSectionUsage("bundle", "Context bundle", "b".repeat(5200)),
  ];
  const payload = buildContextWindowUsage(raw, null);

  assert.equal(payload.schema, "company_os.context_window_usage.v1");
  assert.equal(payload.compaction_threshold_percent, 0.85);
  assert.equal(payload.compaction_threshold_percent, CONTEXT_COMPACTION_THRESHOLD_PERCENT);
  assert.equal(payload.window_tokens, 262_144);
  assert.equal(payload.window_tokens, CONTEXT_WINDOW_TOKENS);

  // One row per key, in first-seen order.
  assert.deepEqual(
    payload.sections.map((row) => row.section),
    ["identity", "date", "vision", "policy", "memory", "bundle"],
  );

  const summed = payload.sections.reduce((total, row) => total + row.tokens, 0);
  assert.equal(payload.estimated_prompt_tokens, summed);
  assert.ok(payload.estimated_prompt_tokens > 0);
  assert.ok(payload.estimated_prompt_tokens < payload.window_tokens);
});

test("provider_prompt_tokens is the exact count when reported and null otherwise", () => {
  const raw = [contextSectionUsage("identity", "Identity", "i".repeat(40))];

  const estimatedOnly = buildContextWindowUsage(raw, null);
  assert.equal(estimatedOnly.provider_prompt_tokens, null);
  assert.equal(estimatedOnly.estimated_prompt_tokens, 10);

  const withProvider = buildContextWindowUsage(raw, 12_345);
  assert.equal(withProvider.provider_prompt_tokens, 12_345);
  // The estimate is reported unchanged alongside the exact count.
  assert.equal(withProvider.estimated_prompt_tokens, 10);
});
