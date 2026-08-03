import assert from "node:assert/strict";
import test from "node:test";
import { readFile } from "node:fs/promises";

const panelPath = new URL("../app/components/workspace/WorkspaceDiffReviewPanel.tsx", import.meta.url);
const modelPath = new URL("../app/components/workspace/workspace-diff-review-model.ts", import.meta.url);
const approvalsPath = new URL("../app/workspace/approvals/page.tsx", import.meta.url);

test("workspace diff review consumes broker proof and preserves governance boundaries", async () => {
  const [source, model] = await Promise.all([readFile(panelPath, "utf8"), readFile(modelPath, "utf8")]);

  assert.match(source, /@pierre\/diffs\/react/);
  assert.match(source, /loadReviewArtifact/);
  assert.match(source, /submitReviewArtifactAnnotation/);
  assert.match(source, /loadReviewArtifactAnnotations/);
  assert.match(source, /deliverReviewArtifactAnnotation/);
  assert.match(source, /workspace_capability_fingerprint/);
  assert.match(source, /changed_file_proof_key/);
  assert.match(source, /file_lease_fence_digest/);
  assert.match(source, /broker-authoritative/);
  assert.match(source, /approval.*approvals workflow/i);
  assert.match(source, /Open governed approvals/);
  assert.match(source, /endSide.*additions/s);
  assert.match(source, /enableLineSelection: true/);
  assert.match(source, /controlledSelection: true/);
  assert.match(source, /onLineSelected:/);
  assert.match(source, /metrics=\{VIRTUAL_PATCH_METRICS\}/);
  assert.match(source, /aria-label="Changed files"/);
  assert.match(source, /aria-live="polite"/);
  assert.match(source, /Retry reuses the same idempotency keys/);
  assert.match(source, /Authoritative redacted state reloads after reconnect/);
  assert.match(source, /Prepare canonical delivery/);
  assert.match(source, /8,192 UTF-8 bytes/);
  assert.match(source, /Delivery channel UUID/);
  assert.match(source, /Delivery recipient principal/);
  assert.match(model, /credentials: "same-origin"/);
  assert.match(model, /\/annotations/);
  assert.match(model, /author_idempotency_key/);
  assert.match(model, /submission_idempotency_key/);
  assert.match(model, /delivery_idempotency_key/);
  assert.match(model, /state: "delivered" \| "acknowledged"/);
  assert.doesNotMatch(source + model, /x-hsm-principal-token/i, "browser code must not handle the principal bearer");
  assert.doesNotMatch(source + model, /https?:\/\//);
});

test("review decisions re-enter the canonical task approval policy with exact task correlation", async () => {
  const [panel, approvals] = await Promise.all([readFile(panelPath, "utf8"), readFile(approvalsPath, "utf8")]);

  assert.match(panel, /\/workspace\/approvals\?focus=\$\{encodeURIComponent\(artifact\.task_id\)\}/);
  assert.match(approvals, /new URLSearchParams\(window\.location\.search\)\.get\("focus"\)/);
  assert.match(approvals, /taskItems\.find\(\(item\) => String\(item\.id\) === focusTaskId\)/);
  assert.match(approvals, /\/api\/company\/tasks\/\$\{taskId\}\/decision/);
  assert.match(approvals, /decision_mode: "auto" \| "blocked"/);
  assert.match(approvals, /actor: "approvals_ui"/);
  assert.match(approvals, /"approved_in_ui" : "rejected_in_ui"/);
  assert.match(approvals, /taskId: String\(task\.id\), decision_mode: "auto"/);
  assert.match(approvals, /taskId: String\(task\.id\), decision_mode: "blocked"/);
});
