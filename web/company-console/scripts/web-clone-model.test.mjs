import assert from "node:assert/strict";
import test from "node:test";

import {
  buildWebCloneExecutionRequest,
  buildWebCloneTaskPayload,
  createdWebCloneTaskId,
  deriveWebCloneSlug,
  getWebCloneWorkspacePath,
  normalizeWebCloneSlug,
  validateWebCloneSourceUrl,
} from "../app/lib/web-clone-model.ts";

test("source URL validation normalizes fragments and rejects unsafe source references", () => {
  assert.deepEqual(
    validateWebCloneSourceUrl("  https://www.example.com/pricing?utm_source=brief#hero  "),
    { ok: true, value: "https://www.example.com/pricing?utm_source=brief" },
  );
  assert.match(validateWebCloneSourceUrl("example.com").message, /complete http/i);
  assert.match(validateWebCloneSourceUrl("ftp://example.com").message, /Only http/i);
  assert.match(validateWebCloneSourceUrl("https://user:password@example.com").message, /embedded credentials/i);
  assert.match(validateWebCloneSourceUrl("https://example.com/?access_token=secret").message, /credential-like/i);
});

test("website project names stay deterministic and task-scoped", () => {
  assert.equal(deriveWebCloneSlug("https://www.example.com/solutions/ai"), "example-com-solutions-ai");
  assert.equal(normalizeWebCloneSlug("  Launch / Site  ", "https://example.com"), "launch-site");
  assert.equal(getWebCloneWorkspacePath("Launch / Site"), "website-clones/launch-site-clone");
  assert.equal(getWebCloneWorkspacePath("../../"), "website-clones/company-site-clone");
});

test("task payload links the source-first capability to one auditable workspace", () => {
  const payload = buildWebCloneTaskPayload({
    sourceUrl: "https://example.com/pricing",
    siteSlug: "example-pricing",
    requirements: "Use company-owned copy and keep the pricing comparison interaction.",
  });

  assert.equal(payload.title, "Build website: example-pricing");
  assert.deepEqual(payload.workspace_attachment_paths, ["website-clones/example-pricing-clone"]);
  assert.deepEqual(payload.capability_refs, [
    { kind: "skill", ref: "web-clone" },
    { kind: "mode", ref: "website:source-first" },
  ]);
  assert.equal(payload.source, "website-studio");
  assert.equal(payload.source_ref, "https://example.com/pricing");
  assert.match(payload.specification, /source\/license/i);
  assert.match(payload.specification, /Remove trackers, pixels, credentials/);
  assert.match(payload.specification, /Do not publish, deploy/);
});

test("execution request names web-clone explicitly and task responses are parsed conservatively", () => {
  assert.deepEqual(buildWebCloneExecutionRequest("example-pricing"), {
    skill_slug: "web-clone",
    prompt: "Execute the source-first web-clone workflow for example-pricing. Work only in the task-scoped workspace and stop before publication or other external effects.",
  });
  assert.equal(createdWebCloneTaskId({ task: { id: " task-123 " } }), "task-123");
  assert.equal(createdWebCloneTaskId({ id: "task-456" }), "task-456");
  assert.equal(createdWebCloneTaskId({ task: { id: "" } }), null);
  assert.equal(createdWebCloneTaskId(null), null);
});
