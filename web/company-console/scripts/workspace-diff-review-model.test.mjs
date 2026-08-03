import assert from "node:assert/strict";
import test from "node:test";

import {
  deliverReviewArtifactAnnotation,
  getLocalPatchStats,
  isBoundedLocalPatch,
  isCompleteUnifiedPatch,
  localPatchByteLength,
  MAX_LOCAL_PATCH_BYTES,
  loadReviewArtifact,
  loadReviewArtifactAnnotations,
  splitReviewArtifactPatchFiles,
  splitUnifiedPatchFiles,
  submitReviewArtifactAnnotation,
} from "../app/components/workspace/workspace-diff-review-model.ts";

const TWO_FILE_PATCH = `diff --git a/app/first.ts b/app/first.ts
--- a/app/first.ts
+++ b/app/first.ts
@@ -1,2 +1,2 @@
-export const state = "draft";
+export const state = "reviewed";
 export const source = "local";
diff --git a/app/second.ts b/app/second.ts
--- a/app/second.ts
+++ b/app/second.ts
@@ -4 +4,2 @@
 export const ready = true;
+export const preview = true;
`;

test("partitions a valid local patch into navigable file sections", () => {
  assert.equal(isCompleteUnifiedPatch(TWO_FILE_PATCH), true);
  assert.deepEqual(
    splitUnifiedPatchFiles(TWO_FILE_PATCH).map(({ id, label }) => ({ id, label })),
    [
      { id: "0:app/first.ts", label: "app/first.ts" },
      { id: "1:app/second.ts", label: "app/second.ts" },
    ],
  );
  assert.deepEqual(getLocalPatchStats(TWO_FILE_PATCH), { files: 2, added: 2, removed: 1 });
});

test("rejects incomplete input instead of inventing a reviewable patch", () => {
  const incomplete = "diff --git a/app/first.ts b/app/first.ts\njust some text";

  assert.equal(isCompleteUnifiedPatch(incomplete), false);
  assert.deepEqual(splitUnifiedPatchFiles(incomplete), []);
  assert.deepEqual(getLocalPatchStats(incomplete), { files: 0, added: 0, removed: 0 });
});

test("rejects a multi-file patch when any displayed section is malformed", () => {
  const partiallyFormed = `${TWO_FILE_PATCH}\ndiff --git a/app/third.ts b/app/third.ts\n--- a/app/third.ts\n+++ b/app/third.ts\n+not-a-hunk\n`;

  assert.equal(isCompleteUnifiedPatch(partiallyFormed), false);
  assert.deepEqual(splitUnifiedPatchFiles(partiallyFormed), []);
  assert.deepEqual(getLocalPatchStats(partiallyFormed), { files: 0, added: 0, removed: 0 });
});

test("enforces the 512 KiB UTF-8 local input limit at the boundary", () => {
  const exactlyAtLimit = "a".repeat(MAX_LOCAL_PATCH_BYTES);
  const overLimit = `${exactlyAtLimit}a`;

  assert.equal(localPatchByteLength(exactlyAtLimit), MAX_LOCAL_PATCH_BYTES);
  assert.equal(isBoundedLocalPatch(exactlyAtLimit), true);
  assert.equal(isBoundedLocalPatch(overLimit), false);
  assert.equal(localPatchByteLength("é"), 2);
});

test("extracts text hunks while retaining non-renderable files as proof-only UI states", () => {
  const mixed = `${TWO_FILE_PATCH}diff --git a/assets/logo.bin b/assets/logo.bin\nBinary files differ\n`;
  assert.equal(isCompleteUnifiedPatch(mixed), false);
  assert.deepEqual(splitReviewArtifactPatchFiles(mixed).map((file) => file.label), ["app/first.ts", "app/second.ts"]);
});

test("scoped client reloads and delivers annotations with exact idempotency and no browser bearer access", async () => {
  const previousFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push({ url, init });
    if (init.method === "GET" && String(url).endsWith("/annotations")) {
      return Response.json({ annotations: [{ id: "annotation-1", delivery: { state: "acknowledged" } }] });
    }
    if (init.method === "GET") return Response.json({ artifact: { id: "artifact-1" } });
    if (String(url).endsWith("/delivery")) {
      return Response.json({
        delivery: { annotation_id: "annotation-1", message_id: "message-1", delivered: true, authority: "annotation_only" },
        governance: { approval_authority: false, task_mutation_authority: false },
      });
    }
    return Response.json({
      annotation: { id: "annotation-1", authority: "annotation_only" },
      governance: { approval_authority: false, task_mutation_authority: false },
    });
  };
  try {
    const scope = { companyId: "company-1", taskId: "task-1", runId: "run-1", artifactId: "artifact-1" };
    assert.equal((await loadReviewArtifact(scope)).id, "artifact-1");
    assert.equal((await loadReviewArtifactAnnotations(scope))[0].delivery.state, "acknowledged");
    const request = {
      path: "app/first.ts",
      side: "additions",
      start_line: 1,
      end_line: 1,
      comment: "keep proof",
      author_idempotency_key: "author-key",
      submission_idempotency_key: "submit-key",
    };
    await submitReviewArtifactAnnotation(scope, request);
    await submitReviewArtifactAnnotation(scope, request);
    const delivery = { channel_id: "channel-1", recipient: "worker-1", delivery_idempotency_key: "delivery-key" };
    await deliverReviewArtifactAnnotation(scope, "annotation-1", delivery);
    await deliverReviewArtifactAnnotation(scope, "annotation-1", delivery);
    assert.equal(calls.length, 6);
    assert.equal(calls[2].url, calls[3].url);
    assert.equal(calls[2].init.body, calls[3].init.body);
    assert.equal(calls[4].url, calls[5].url);
    assert.equal(calls[4].init.body, calls[5].init.body);
    for (const call of calls) {
      assert.equal(call.init.headers["x-hsm-principal-token"], undefined);
      assert.equal(call.init.credentials, "same-origin");
    }
  } finally {
    globalThis.fetch = previousFetch;
  }
});
