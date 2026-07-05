import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(ROOT, path), "utf8");
}

test("Browser Agent Lab exposes a safe browser-local execution lane", () => {
  const page = read("app/workspace/browser-lab/page.tsx");
  const model = read("app/lib/browser-agent-lab.ts");
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(shell, /\/workspace\/browser-lab/, "workspace nav must expose Browser Agent Lab");
  assert.match(shell, /Browser Agent Lab/, "breadcrumbs must name Browser Agent Lab");
  assert.match(page, /data-testid="browser-agent-lab"/, "page must expose a stable browser-lab anchor");
  assert.match(page, /data-testid="browser-agent-lab-receipts"/, "page must expose receipt anchor");
  assert.match(page, /data-testid="browser-agent-lab-event-log"/, "page must expose event-log anchor");
  assert.match(page, /localStorage/, "lab runs must resume from browser-local storage");
  assert.match(page, /restoreCheckpoint/, "lab must expose checkpoint restore");

  [
    "browser_workspace",
    "resumable_stream",
    "checkpoint",
    "policy_boundary",
    "reputation_boundary",
    "beads_task",
    "evidence",
    "learning",
  ].forEach((receipt) => assert.match(model, new RegExp(receipt), `missing receipt ${receipt}`));

  [
    "intent_captured",
    "policy_checked",
    "workspace_created",
    "checkpoint_created",
    "tool_started",
    "tool_finished",
    "evidence_attached",
    "bead_created",
    "learning_saved",
    "run_completed",
  ].forEach((event) => assert.match(model, new RegExp(event), `missing event ${event}`));

  assert.match(model, /browser-local only/i, "model must declare browser-local boundary");
  assert.match(page, /no connector secrets, no company writes, no trust promotion/i, "page must show safety boundary");
});
