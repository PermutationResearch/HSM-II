import assert from "node:assert/strict";
import test from "node:test";

import {
  beginPromptDraft,
  promptDraftSubmission,
} from "../app/lib/runtime-policy-prompt-draft.ts";

const firstProjection = {
  activePolicy: {
    memory_injection_enabled: true,
    prompt_program: {
      schema: "hsm.company_os.prompt_program.v1",
      layers: [{ kind: "company", version: "company-v1", content: "FIRST" }],
    },
  },
  activePolicyDigest: `sha256:${"1".repeat(64)}`,
  activeLayers: [{ kind: "company", version: "company-v1", content: "FIRST" }],
};

test("prompt draft freezes policy and digest when editing begins", () => {
  const draft = beginPromptDraft(firstProjection);
  firstProjection.activePolicy.memory_injection_enabled = false;
  firstProjection.activePolicyDigest = `sha256:${"2".repeat(64)}`;
  firstProjection.activeLayers[0].content = "POLL REBASE";

  const submission = promptDraftSubmission(draft, [
    { kind: "company", version: "company-v2", content: "EDITED" },
  ]);

  assert.equal(submission.activePolicyDigest, `sha256:${"1".repeat(64)}`);
  assert.equal(submission.activePolicy.memory_injection_enabled, true);
  assert.equal(submission.layers[0].content, "EDITED");
  assert.equal(draft.layers[0].content, "FIRST");
});

test("subsequent polling cannot replace an existing draft baseline", () => {
  const draft = beginPromptDraft(firstProjection);
  const refreshed = {
    activePolicy: { memory_injection_enabled: false },
    activePolicyDigest: `sha256:${"3".repeat(64)}`,
    activeLayers: [],
  };

  assert.strictEqual(beginPromptDraft(refreshed, draft), draft);
});
