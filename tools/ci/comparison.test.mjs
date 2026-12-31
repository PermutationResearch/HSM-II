import assert from "node:assert/strict";
import test from "node:test";
import { comparisonIssues } from "../knowledge/comparison.mjs";

test("cross-client estimates require paired observations with identical tools and policy", () => {
  const tern = { taskHash: "edit", model: "m", policyHash: "p", tools: 0 };
  const blood = { ...tern, tools: 24, toolsHash: "agent" };
  assert.deepEqual(comparisonIssues([tern], [tern]), []);
  assert.deepEqual(comparisonIssues([blood], [blood]), []);
  assert.ok(comparisonIssues([tern], [blood]).includes("different tool counts (0 vs 24)"));
  assert.ok(comparisonIssues([], []).length);
  assert.ok(comparisonIssues([tern], [tern, tern]).length);
  for (const key of Object.keys(blood)) {
    for (const value of [undefined, key === "tools" ? 26 : "changed"]) {
      assert.ok(comparisonIssues([blood, blood], [blood, { ...blood, [key]: value }]).length, key);
    }
  }
});
