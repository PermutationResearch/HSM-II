import assert from "node:assert/strict";
import test from "node:test";

import {
  getLocalPatchStats,
  isBoundedLocalPatch,
  isCompleteUnifiedPatch,
  localPatchByteLength,
  MAX_LOCAL_PATCH_BYTES,
  splitUnifiedPatchFiles,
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
