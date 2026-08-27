import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { surfaceForTool, surfaceForToolEvent } from "../app/lib/tool-surface-links.ts";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("company tools deep-link to the surface that owns their receipts", () => {
  assert.equal(surfaceForTool("company_daemon_wake")?.href, "/workspace/daemons");
  assert.equal(surfaceForTool("company_workflow_trigger")?.href, "/workspace/daemons");
  assert.equal(surfaceForTool("company_context_canvas_branch")?.href, "/workspace/context-canvas");
  assert.equal(surfaceForTool("company_scenario_run")?.href, "/workspace/scenarios");
  assert.equal(surfaceForTool("company_beads_insight")?.href, "/workspace/beads");
  assert.equal(surfaceForTool("company_task_requires_human")?.href, "/workspace/approvals");
  assert.equal(surfaceForTool("company_memory_search")?.href, "/workspace/files");
  assert.equal(surfaceForTool("company_papercut")?.href, "/workspace/papercuts");
  assert.equal(surfaceForTool("bash"), null, "generic tools get no deep link");
  assert.equal(surfaceForTool(""), null);
  assert.equal(surfaceForTool(null), null);
});

test("governance denials outrank the per-tool mapping", () => {
  const denied = surfaceForToolEvent(
    "company_daemon_wake",
    "403 Forbidden: delegation required for work_packages:daemon",
  );
  assert.equal(denied?.href, "/workspace/governance");
  // A successful call of the same tool keeps its own surface.
  const ok = surfaceForToolEvent("company_daemon_wake", "company_daemon_wake completed");
  assert.equal(ok?.href, "/workspace/daemons");
  // Unrelated errors do not misroute to governance.
  const unrelated = surfaceForToolEvent("company_daemon_wake", "error: connection reset");
  assert.equal(unrelated?.href, "/workspace/daemons");
});

test("the chat transcript renders the deep link", () => {
  const rail = read("app/components/console/WorkspaceRightRail.tsx");
  assert.match(rail, /surfaceForToolEvent/, "tool rows must resolve a surface link");
  assert.match(rail, /surfaceLink\.href/, "tool rows must render the resolved link");
});
