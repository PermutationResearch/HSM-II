import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { workspaceNavActive } from "../app/lib/workspace-nav.ts";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("Recurring overrides is a simple read-only Proof surface", () => {
  const page = read("app/workspace/learn/page.tsx");
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(page, /Recurring overrides/);
  assert.match(page, /Possible lesson/);
  assert.match(page, /Review \$\{count\} decisions/);
  assert.match(page, /Nothing changes automatically/);
  assert.match(page, /Outcome evidence is still pending/);
  assert.match(page, /does not establish success/);
  assert.match(page, /useCompanyDecisionStories/);
  assert.doesNotMatch(page, /useMutation|method:\s*["']POST["']/);
  assert.match(shell, /href: "\/workspace\/learn", label: "Lessons"/);
  assert.equal(workspaceNavActive("/workspace/learn", "/workspace/quality"), true);
  assert.equal(workspaceNavActive("/workspace/learn", "/workspace/operate"), false);
});

test("the decision query reads evidence and has no policy-mutation client", () => {
  const types = read("app/lib/hsm-api-types.ts");
  const queries = read("app/lib/decision-episode-queries.ts");

  assert.match(types, /export type HsmDecisionStory/);
  assert.match(queries, /useCompanyDecisionStories/);
  assert.match(queries, /decision-episodes/);
  assert.match(queries, /\/story/);
  assert.match(queries, /recurring overrides are review signals, not policy changes/i);
  assert.doesNotMatch(queries, /useMutation|method:\s*["']POST["']/);
});
