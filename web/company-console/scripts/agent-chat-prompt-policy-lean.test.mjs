import assert from "node:assert/strict";
import test from "node:test";

import { renderAudienceModeSection } from "../app/lib/agent-chat-prompt-policy.mjs";

const full = renderAudienceModeSection("operator_chat", false);
const lean = renderAudienceModeSection("operator_chat", false, "lean");

test("lean operator policy keeps every harness and UI contract the model cannot infer", () => {
  for (const contract of [
    '"status":"waiting_for_interaction"',
    '"interaction":{"mode":"confirm"',
    "company_task_requires_human",
    "company_memory_append",
    "@invite:<persona>",
    "[^1]",
    "assign this to <persona>",
    "Stripe key not configured",
    "leased worker",
    "fenced ```viz block",
    "```viz-html",
  ]) {
    assert.ok(lean.includes(contract), `lean policy lost ${contract}`);
    assert.ok(full.includes(contract), `full policy is the source of ${contract}`);
  }
});

test("lean operator policy drops the phase checklist and the conditional context-map policy", () => {
  for (const removed of ["general_supervisor", "reflection_check", "personalize_answers", "PEEK-style"]) {
    assert.ok(full.includes(removed), `full policy contains ${removed}`);
    assert.ok(!lean.includes(removed), `lean policy still contains ${removed}`);
  }
  assert.ok(lean.length < full.length * 0.45, `lean ${lean.length} chars vs full ${full.length}`);
});

test("the lean variant leaves thin mode, automation, and the default untouched", () => {
  assert.equal(
    renderAudienceModeSection("operator_chat", true, "lean"),
    renderAudienceModeSection("operator_chat", true),
  );
  assert.equal(renderAudienceModeSection("headless", false, "lean"), renderAudienceModeSection("headless", false));
  assert.equal(renderAudienceModeSection("operator_chat", false, "full"), full);
});
