// Dialogue branch Console surface contract (bead hsm-durable-dialogue-storage-emn, Task 9).
//
// Pins the client surface to the governed Rust endpoints: company-scoped
// thread/rewind/fork URLs, receipt-backed mutation feedback, canonical-ledger
// safety framing, and registration in the surface directory (not primary nav).
//
// Run: node --test scripts/dialogue-branch-surface-contract.test.mjs

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("viewer targets the company-scoped dialogue endpoints", () => {
  const viewer = read("app/components/workspace/DialogueThreadViewer.tsx");
  assert.match(viewer, /\/api\/company\/companies\/\$\{companyId\}\/dialogue\/sessions\//);
  assert.match(viewer, /\/thread\?limit=/, "reads the bounded thread window");
  assert.match(viewer, /"rewind"/, "drives the rewind endpoint");
  assert.match(viewer, /"fork"/, "drives the fork endpoint");
  assert.match(viewer, /\/compact-continue/, "drives the durable Compact & Continue endpoint");
  // Mutations are POSTed and surface the receipt id the Rust side returns.
  assert.match(viewer, /method:\s*"POST"/);
  assert.match(viewer, /receipt_id/);
});

test("viewer keeps the canonical-ledger-safe and receipt-backed framing", () => {
  const viewer = read("app/components/workspace/DialogueThreadViewer.tsx");
  assert.match(viewer, /nothing is deleted/i, "rewind is described as non-destructive");
  assert.match(viewer, /source is untouched/i, "fork is described as leaving the source intact");
  assert.match(viewer, /Preserve this source/i, "compaction is described as preserving the source");
  assert.match(viewer, /idempotency_key:\s*idempotencyKey/, "ambiguous retries reuse a durable idempotency key");
  assert.match(viewer, /loss_report:\s*compactLossReport/, "the operator can record compaction loss");
  assert.match(viewer, /target_session_id/, "the operator may select a continuation session");
  assert.match(viewer, /latest_receipt_id/, "the committed continuation receipt is rendered");
});

test("dialogue surface is registered in the directory, not the primary nav", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  const primary = shell.slice(
    shell.indexOf("const WORKSPACE_NAV_PRIMARY"),
    // WORKSPACE_NAV_MORE was deleted; the primary list is exactly its own array literal.
    shell.indexOf("];", shell.indexOf("const WORKSPACE_NAV_PRIMARY")),
  );
  assert.doesNotMatch(primary, /dialogue/i, "new surface must not enter the four-step primary nav");
  assert.match(shell, /href:\s*"\/workspace\/dialogue"/, "surface directory must list the dialogue route");
});

test("page follows the shared workspace page pattern", () => {
  const page = read("app/workspace/dialogue/page.tsx");
  assert.match(page, /WorkspacePagePattern/);
  assert.match(page, /createWorkspaceRouteState/);
  assert.match(page, /DialogueThreadViewer/);
});
