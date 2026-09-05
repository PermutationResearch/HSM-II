import assert from "node:assert/strict";
import test from "node:test";

import {
  buildOpenvidBrief,
  getOpenvidUploadDir,
  getOpenvidUploadPlan,
  OPENVID_MAX_UPLOAD_BYTES,
  OPENVID_STUDIO_URL,
  validateOpenvidVideo,
} from "../app/lib/openvid-studio-model.ts";

test("Openvid launches at the public browser studio URL", () => {
  assert.equal(OPENVID_STUDIO_URL, "https://openvid.dev/en/editor?mode=video");
});

test("Openvid imports are scoped below a sanitized task directory", () => {
  assert.equal(
    getOpenvidUploadDir("  9a3b/../../task-id  "),
    "presentations/openvid/9a3b-task-id",
  );
  assert.equal(getOpenvidUploadDir(""), "presentations/openvid");
});

test("Openvid upload plan stays on the governed workspace lane without text indexing", () => {
  assert.deepEqual(getOpenvidUploadPlan("task-123"), {
    dir: "presentations/openvid/task-123",
    autoIndex: false,
  });
});

test("accepts bounded MP4, WebM, and MOV exports", () => {
  for (const file of [
    { name: "take.mp4", type: "video/mp4", size: 1024 },
    { name: "take.webm", type: "video/webm", size: 2048 },
    { name: "take.mov", type: "video/quicktime", size: 4096 },
    { name: "take.mp4", type: "application/octet-stream", size: 4096 },
  ]) {
    assert.deepEqual(validateOpenvidVideo(file), { ok: true });
  }
});

test("rejects empty, unsupported, oversized, and non-video exports", () => {
  assert.match(validateOpenvidVideo({ name: "take.mp4", type: "video/mp4", size: 0 }).message, /empty/);
  assert.match(validateOpenvidVideo({ name: "take.pdf", type: "application/pdf", size: 1024 }).message, /MP4/);
  assert.match(
    validateOpenvidVideo({ name: "take.mp4", type: "video/mp4", size: OPENVID_MAX_UPLOAD_BYTES + 1 }).message,
    /12 MiB/,
  );
  assert.match(validateOpenvidVideo({ name: "take.mp4", type: "text/plain", size: 1024 }).message, /video/);
});

test("briefs keep the selected task context concise and explicit", () => {
  assert.equal(
    buildOpenvidBrief({
      id: "task-1",
      display_number: 7,
      title: "Explain the launch plan",
      specification: "Show the decision, owner, and next checkpoint.",
    }),
    "Company OS presentation brief\nTask #7: Explain the launch plan\nObjective / context: Show the decision, owner, and next checkpoint.",
  );
});
