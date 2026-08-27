import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { workspaceNavActive } from "../app/lib/workspace-nav.ts";
import { surfaceForTool } from "../app/lib/tool-surface-links.ts";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("Papercuts is a first-class Proof-family inbox", () => {
  const page = read("app/workspace/papercuts/page.tsx");
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(page, /WorkspacePagePattern/);
  assert.match(page, /Recurring friction/);
  assert.match(page, /occurrence_count/);
  assert.match(page, /Promote to task/);
  assert.match(page, /Resolve/);
  assert.match(page, /latest_run_id/);
  assert.match(page, /latest_step_index/);
  assert.match(page, /latest_tool_call_id/);
  assert.match(page, /usePapercutOccurrences/);
  assert.match(page, /source task/);
  assert.match(page, /promoted task/);
  assert.match(shell, /href: "\/workspace\/papercuts", label: "Papercuts"/);
  assert.equal(workspaceNavActive("/workspace/papercuts", "/workspace/quality"), true);
  assert.equal(workspaceNavActive("/workspace/papercuts", "/workspace/operate"), false);
});

test("typed papercut client owns list, resolve, and governed promotion calls", () => {
  const types = read("app/lib/hsm-api-types.ts");
  const queries = read("app/lib/papercut-queries.ts");

  assert.match(types, /export type HsmPapercutRow/);
  assert.match(types, /export type HsmPapercutStats/);
  assert.match(types, /export type HsmPapercutOccurrence/);
  assert.match(queries, /useHsmPapercuts/);
  assert.match(queries, /useResolvePapercut/);
  assert.match(queries, /usePromotePapercut/);
  assert.match(queries, /usePapercutOccurrences/);
  assert.match(queries, /papercuts\/\$\{encodeURIComponent\(papercutId \?\? ""\)\}\/occurrences/);
  assert.match(queries, /papercuts\/\$\{encodeURIComponent\(papercutId\)\}\/resolve/);
  assert.match(queries, /papercuts\/\$\{encodeURIComponent\(papercutId\)\}\/promote-task/);
  assert.match(queries, /\["hsm", "papercuts", apiBase, companyId\]/);
  assert.match(queries, /\["hsm", "tasks", apiBase, companyId\]/);
});

test("company_papercut receipts deep-link to the recurring-friction inbox", () => {
  assert.deepEqual(surfaceForTool("company_papercut"), {
    href: "/workspace/papercuts",
    label: "Open papercuts",
  });
});
