import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..", "..", "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("preview route is explicitly admitted as a read-only POST", () => {
  const api = read("src/company_os/workflow_authoring_preview.rs");
  const admission = read("src/company_os/http_ops.rs");
  const classifications = JSON.parse(
    read("config/company-os-mutation-auth-classifications.json"),
  );
  const route = classifications.routes.find(
    (entry) => entry.path === "/api/company/companies/:company_id/workflows/preview",
  );

  assert.match(api, /\.route\([\s\S]*workflows\/preview[\s\S]*post\(post_workflow_definition_preview\)/);
  assert.match(admission, /template\("\/api\/company\/companies\/\*\/workflows\/preview"\)/);
  assert.equal(route?.method, "POST");
  assert.equal(route?.handler, "post_workflow_definition_preview");
  assert.equal(route?.classification, "read_only_operation");
  assert.deepEqual(route?.evidence, [
    "compile_workflow_markdown",
    "WorkflowTreePreview::from_definition",
  ]);
});

test("authoring panel is mounted once and exposes accessible read-only inspection", () => {
  const page = read("web/company-console/app/workspace/workflows/page.tsx");
  const component = read(
    "web/company-console/app/components/workspace/WorkflowAuthoringPreview.tsx",
  );

  assert.equal((page.match(/<WorkflowAuthoringPreview\b/g) ?? []).length, 1);
  assert.match(component, /<label[^>]*htmlFor=/);
  assert.match(component, /<textarea[^>]*id=/);
  assert.match(component, /aria-live="polite"/);
  assert.match(component, /<ol\b/);
  assert.match(component, /<li\b/);
  assert.match(component, /Validate preview/i);
});

test("preview surface contains no persistence or execution authority", () => {
  const sources = [
    read("src/company_os/workflow_authoring_preview.rs"),
    read("web/company-console/app/lib/workflow-authoring-preview.ts"),
    read("web/company-console/app/components/workspace/WorkflowAuthoringPreview.tsx"),
  ].join("\n");

  assert.doesNotMatch(sources, /dangerouslySetInnerHTML|\beval\s*\(/);
  assert.doesNotMatch(
    sources,
    /\/tasks\b|\/memory\b|\/agent-runs\b|\/execute\b|\/approve\b|\/resume\b/,
  );
  assert.doesNotMatch(sources, /\b(?:Save|Run|Execute|Approve) workflow\b/i);
});
