import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("shared workspace page pattern encodes state, requirements, evidence, recovery, and one action", () => {
  const component = read("app/components/workspace/WorkspacePagePattern.tsx");
  const contract = read("app/lib/workspace-page-contract.ts");

  assert.match(contract, /WorkspaceRouteState/);
  assert.match(contract, /primaryAction/);
  assert.match(contract, /requirements/);
  assert.match(contract, /evidence/);
  assert.match(contract, /recovery/);
  assert.match(contract, /ready|needs_input|blocked|degraded/);

  assert.match(component, /aria-labelledby=\{headingId\}/);
  assert.match(component, /One obvious next action/);
  assert.match(component, /Current state/);
  assert.match(component, /Requirements/);
  assert.match(component, /Evidence/);
  assert.match(component, /Recovery/);
});

test("high-traffic workspace routes use the shared page pattern", () => {
  const runs = read("app/workspace/runs/page.tsx");
  const search = read("app/components/workspace/CompanySearchSurface.tsx");
  const routines = read("app/components/workspace/RoutineEnginePanel.tsx");

  for (const source of [runs, search, routines]) {
    assert.match(source, /WorkspacePagePattern/);
    assert.match(source, /routeState/);
  }

  assert.match(runs, /Open latest run|Start a task/);
  assert.match(search, /Focus search/);
  assert.match(routines, /Run routine/);
});

test("workspace page pattern has minimalist CSS hooks and accessible focus semantics", () => {
  const css = read("app/globals.css");

  assert.match(css, /\.pc-page-pattern/);
  assert.match(css, /\.pc-page-pattern__summary/);
  assert.match(css, /\.pc-page-pattern__section/);
  assert.match(css, /focus-visible/);
});
