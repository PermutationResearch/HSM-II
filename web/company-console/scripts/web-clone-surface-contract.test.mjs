import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const repoRoot = resolve(root, "../..");
const read = (path) => readFileSync(resolve(root, path), "utf8");
const readRepo = (path) => readFileSync(resolve(repoRoot, path), "utf8");

test("Website Studio is reachable from the shared workspace directory and breadcrumb", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  const page = read("app/workspace/web-clone/page.tsx");

  assert.match(shell, /\/workspace\/web-clone/);
  assert.match(shell, /Website studio/);
  assert.match(shell, /Website Studio/);
  assert.match(page, /WebCloneStudioPanel/);
});

test("Website Studio keeps creation and execution as separate governed actions", () => {
  const component = read("app/components/workspace/WebCloneStudioPanel.tsx");

  assert.match(component, /\/api\/company\/companies\/\$\{companyId\}\/tasks/);
  assert.match(component, /buildWebCloneTaskPayload/);
  assert.match(component, /data-testid="web-clone-create-task"/);
  assert.match(component, /executeViaController/);
  assert.match(component, /buildWebCloneExecutionRequest/);
  assert.match(component, /data-testid="web-clone-start-run"/);
  assert.match(component, /Publication approval/);
  assert.match(component, /Human gate required/);
});

test("the repo skill and Company OS bootstrap share the evidence-first contract", () => {
  const skill = readRepo("skills/web-clone/SKILL.md");
  const bootstrap = readRepo("src/company_os/http_companies.rs");
  const tasks = readRepo("src/company_os/http_tasks.rs");
  const streamServer = read("app/lib/agent-chat-stream-server.ts");

  assert.match(skill, /source-first/i);
  assert.match(skill, /license/i);
  assert.match(skill, /tracker|analytics/i);
  assert.match(bootstrap, /web_clone_bootstrap_contract/);
  assert.match(bootstrap, /ensure_web_clone_skill/);
  assert.match(bootstrap, /'web-clone'/);
  assert.match(bootstrap, /'human_gated'/);
  assert.match(bootstrap, /WHERE company_skills\.lifecycle <> 'promoted'/);
  assert.match(readRepo("src/company_os/http_worker.rs"), /task_requests_web_clone/);
  assert.match(tasks, /validate_web_clone_source_ref/);
  assert.match(tasks, /validate_outbound_url/);
  assert.match(streamServer, /"web-clone"/);
});
