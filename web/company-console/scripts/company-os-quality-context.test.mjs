import assert from "node:assert/strict";
import test from "node:test";

import { selectCompanyOsQualityContextForPrompt } from "../app/lib/company-os-quality-context.ts";

test("Company Console selects bounded consolidated quality context from the canonical pack", () => {
  const context = selectCompanyOsQualityContextForPrompt({
    task: "Navigate to the frontend, inspect it in the browser, and verify the screenshot",
    harness: "claude-code",
    limit: 4,
  });
  assert.ok(context);
  assert.equal(context.schema, "hsm.company_os_quality_context.v1");
  assert.equal(context.packVersion, "2026-08-22.1");
  assert.equal(context.readOnly, true);
  assert.equal(context.harness, "claude-code");
  assert.ok(context.selected > 0 && context.selected <= 4);
  assert.equal(new Set(context.consolidationGroups).size, context.consolidationGroups.length);
  assert.ok(context.consolidationGroups.some((group) => group.includes("browser")));
  assert.match(context.rendered, /instruction_authority=none/);
});

test("Company Console injects nothing when no quality candidate positively matches", () => {
  assert.equal(selectCompanyOsQualityContextForPrompt({ task: "xyqv zzqj" }), null);
});
