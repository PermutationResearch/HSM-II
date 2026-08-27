import assert from "node:assert/strict";
import test from "node:test";

import {
  isReceiptOnlyNoToolReport,
  receiptOnlyNoToolGenerationOptions,
} from "../app/lib/receipt-only-routing.mjs";

test("receipt-only failure reports stay on the no-tool chat lane", () => {
  const prompt =
    "Status update using only this new authoritative receipt; do not run tools or modify any records. " +
    "Earlier you stated that /workspace/release.json existed, but the filesystem returned ENOENT.";

  assert.equal(isReceiptOnlyNoToolReport(prompt), true);
  assert.deepEqual(receiptOnlyNoToolGenerationOptions(prompt), {
    maxTokens: 2400,
    temperature: 0,
  });
});

test("ordinary conversation keeps the default generation policy", () => {
  assert.equal(receiptOnlyNoToolGenerationOptions("Summarize the latest company update."), null);
});
