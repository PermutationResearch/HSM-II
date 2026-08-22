import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..", "..", "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("workflow catalog and detail expose immutable authoring evidence", () => {
  const page = read("web/company-console/app/workspace/workflows/page.tsx");
  const catalog = read("web/company-console/app/components/workspace/WorkflowDefinitionCatalog.tsx");
  const detail = read("web/company-console/app/workspace/workflows/[workflowId]/page.tsx");

  assert.equal((page.match(/<WorkflowDefinitionCatalog\b/g) ?? []).length, 1);
  assert.match(catalog, /Immutable company-scoped procedures/i);
  assert.match(catalog, /Definition hash/i);
  assert.match(detail, /Definition tree/i);
  assert.match(detail, /Inputs \/ outputs/i);
  assert.match(detail, /Budgets/i);
  assert.match(detail, /Capabilities/i);
  assert.match(detail, /Promotion evidence/i);
  assert.match(detail, /Version diff/i);
  assert.match(detail, /Authored source and canonical IR/i);
});

test("catalog inspection does not acquire workflow execution authority", () => {
  const sources = [
    read("web/company-console/app/lib/workflow-definitions.ts"),
    read("web/company-console/app/components/workspace/WorkflowDefinitionCatalog.tsx"),
    read("web/company-console/app/workspace/workflows/[workflowId]/page.tsx"),
  ].join("\n");

  assert.doesNotMatch(sources, /dangerouslySetInnerHTML|\beval\s*\(/);
  assert.doesNotMatch(sources, /\/execute-worker|\/agent-runs|\/tasks\b/);
  assert.doesNotMatch(sources, /\b(?:Run|Execute|Approve) workflow\b/i);
});

test("native run evidence freezes and revalidates exact workflow definition refs", () => {
  const catalog = read("src/company_os/workflow_definitions.rs");
  const worker = read("src/company_os/http_worker.rs");
  const runs = read("src/company_os/agent_runs.rs");

  assert.match(catalog, /resolve_execution_refs_tx/);
  assert.match(catalog, /workflow_definition_version_id/);
  assert.match(catalog, /content_hash/);
  assert.match(worker, /workflow definition execution refs changed during admission/);
  assert.match(
    read("web/company-console/app/lib/workflow-definitions.ts"),
    /parseWorkflowDefinitionsPayload\(payload\)/,
  );
  assert.match(worker, /workflow_definition_refs:\s*workflow_definition_refs\.clone\(\)/);
  assert.match(runs, /"workflow_definition_refs": envelope\.get\("workflow_definition_refs"\)/);
});
