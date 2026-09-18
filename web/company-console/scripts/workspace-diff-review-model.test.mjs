import assert from "node:assert/strict";
import test from "node:test";

import {
  buildFocusedPatch,
  deliverReviewArtifactAnnotation,
  getLocalPatchStats,
  filePathAtPhysicalDiffLine,
  isBoundedLocalPatch,
  isCompleteUnifiedPatch,
  localPatchByteLength,
  MAX_LOCAL_PATCH_BYTES,
  loadReviewArtifact,
  loadReviewArtifactAnnotations,
  loadLatestReadingDiff,
  riskOrderedFocuses,
  reviseReviewArtifactAnnotation,
  splitReviewArtifactPatchFiles,
  splitUnifiedPatchFiles,
  submitReviewArtifactAnnotation,
  submitStagedReviewArtifactAnnotation,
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

test("risk orders Review Map focuses and builds only manifest-owned exact hunks", () => {
  const lines = TWO_FILE_PATCH.split("\n");
  const firstHeader = lines.findIndex((line) => line.startsWith("@@ -1,2")) + 1;
  const secondHeader = lines.findIndex((line) => line.startsWith("@@ -4")) + 1;
  const manifest = {
    schema: "company-os.diff-manifest/v1",
    patch_digest: "a".repeat(64),
    manifest_digest: "b".repeat(64),
    files: [
      { id: "file:first", old_path: "app/first.ts", new_path: "app/first.ts", display_path: "app/first.ts", status: "modified", binary: false, sensitive: false, sensitive_reasons: [], hunk_ids: ["hunk:first"] },
      { id: "file:second", old_path: "app/second.ts", new_path: "app/second.ts", display_path: "app/second.ts", status: "modified", binary: false, sensitive: false, sensitive_reasons: [], hunk_ids: ["hunk:second"] },
    ],
    hunks: [
      { id: "hunk:first", file_id: "file:first", old_start: 1, old_count: 2, new_start: 1, new_count: 2, header: "", physical_start_line: firstHeader, physical_end_line: firstHeader + 3, additions: 1, deletions: 1, context_rows: 1 },
      { id: "hunk:second", file_id: "file:second", old_start: 4, old_count: 1, new_start: 4, new_count: 2, header: "", physical_start_line: secondHeader, physical_end_line: secondHeader + 2, additions: 1, deletions: 0, context_rows: 1 },
    ],
    changed_rows: 3,
    untrusted_patch_data: true,
  };
  const focused = buildFocusedPatch(TWO_FILE_PATCH, manifest, { hunk_refs: ["hunk:second"] });
  assert.equal(isCompleteUnifiedPatch(focused), true);
  assert.match(focused, /app\/second\.ts/);
  assert.doesNotMatch(focused, /app\/first\.ts/);
  assert.equal(buildFocusedPatch(TWO_FILE_PATCH, manifest, { hunk_refs: ["invented"] }), "");
  assert.deepEqual(riskOrderedFocuses([
    { id: "low", risk: "low" },
    { id: "critical", risk: "critical" },
    { id: "high", risk: "high" },
  ]).map((focus) => focus.id), ["critical", "high", "low"]);
  assert.equal(filePathAtPhysicalDiffLine(TWO_FILE_PATCH, secondHeader), "app/second.ts");
  assert.equal(filePathAtPhysicalDiffLine(TWO_FILE_PATCH, 0), null);
});

test("scoped client reloads and delivers annotations with exact idempotency and no browser bearer access", async () => {
  const previousFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push({ url, init });
    if (init.method === "GET" && String(url).endsWith("/intelligence/reading-diff")) {
      return Response.json({ reading_diff_id: "reading-1", outcome: { outcome: "reading" } });
    }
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
    assert.equal((await loadLatestReadingDiff(scope)).reading_diff_id, "reading-1");
    assert.equal((await loadReviewArtifactAnnotations(scope))[0].delivery.state, "acknowledged");
    const request = {
      path: "app/first.ts",
      side: "additions",
      start_line: 1,
      end_line: 1,
      comment: "keep proof",
      author_idempotency_key: "author-key",
    };
    await submitReviewArtifactAnnotation(scope, request);
    await submitReviewArtifactAnnotation(scope, request);
    await reviseReviewArtifactAnnotation(scope, "annotation-1", { comment: "revised draft" });
    await submitStagedReviewArtifactAnnotation(scope, "annotation-1", { submission_idempotency_key: "submit-key" });
    const delivery = { channel_id: "channel-1", recipient: "worker-1", delivery_idempotency_key: "delivery-key" };
    await deliverReviewArtifactAnnotation(scope, "annotation-1", delivery);
    await deliverReviewArtifactAnnotation(scope, "annotation-1", delivery);
    assert.equal(calls.length, 9);
    assert.equal(calls[3].url, calls[4].url);
    assert.equal(calls[3].init.body, calls[4].init.body);
    assert.match(calls[5].url, /\/annotations\/annotation-1$/);
    assert.equal(calls[5].init.method, "PATCH");
    assert.match(calls[6].url, /\/annotations\/annotation-1\/submit$/);
    assert.equal(calls[6].init.method, "POST");
    assert.equal(calls[7].url, calls[8].url);
    assert.equal(calls[7].init.body, calls[8].init.body);
    for (const call of calls) {
      assert.equal(call.init.headers["x-hsm-principal-token"], undefined);
      assert.equal(call.init.credentials, "same-origin");
    }
  } finally {
    globalThis.fetch = previousFetch;
  }
});
