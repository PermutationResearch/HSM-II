import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "../../..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("unified company search covers every durable operator source", () => {
  const rust = read("src/company_os/company_search.rs");
  const supplemental = read("src/company_os/company_search/supplemental.rs");
  const route = read("web/company-console/app/api/company-search/route.ts");
  const model = read("web/company-console/app/lib/company-search.ts");

  for (const [variant, slug, table] of [
    ["WorkspaceFile", "workspace_file", "memory_artifacts"],
    ["Document", "document", "memory_artifacts"],
    ["Activity", "activity", "task_events"],
    ["Comment", "comment", "company_os_review_annotations"],
    ["Connector", "connector", "company_connectors"],
  ]) {
    assert.match(rust, new RegExp(`SearchKind::${variant}\\s*=>\\s*"${slug}"`));
    assert.match(supplemental, new RegExp(table));
    assert.match(route, new RegExp(`"${slug}"`));
    assert.match(model, new RegExp(`\\|\\s*"${slug}"`));
  }

  assert.doesNotMatch(route, /UNSEARCHED_KINDS/);
  assert.match(supplemental, /company_id\s*=\s*\$1/);
  assert.match(supplemental, /contains_pii/);
  assert.match(supplemental, /redacted_text/);
});

test("workspace search treats effect cleanup cancellation as a handled outcome", () => {
  const surface = read("web/company-console/app/components/workspace/CompanySearchSurface.tsx");

  assert.match(surface, /catch(?:\s*\([^)]*\))?\s*\{/);
  assert.match(surface, /controller\.signal\.aborted/);
  assert.match(surface, /if\s*\(!controller\.signal\.aborted\)\s*setResults\(\[\]\)/);
});

test("stale product maps no longer call shipped diff review a gap", () => {
  const map = read("docs/company-os/TASK_OS_SYSTEM_MAP.md");
  const guide = read("docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md");

  assert.match(map, /\| Diff review \| Live \|/);
  assert.match(map, /\| Diff viewer tied to task\/run review \| Live/);
  assert.doesNotMatch(guide, /split\/unified diff viewer plugin is not implemented yet/i);
});
