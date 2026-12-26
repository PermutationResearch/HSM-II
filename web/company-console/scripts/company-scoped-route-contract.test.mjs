import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { relative, resolve } from "node:path";
import test from "node:test";

const ROOT = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(ROOT, path), "utf8");

const ROUTES = [
  "app/workspace/companies/[companySlug]/runs/[runId]/page.tsx",
  "app/workspace/companies/[companySlug]/agents/[agentId]/page.tsx",
  "app/workspace/companies/[companySlug]/workflows/[workflowId]/page.tsx",
];

test("canonical company-scoped route grammar is explicit and encoded", () => {
  const helper = read("app/lib/company-scoped-routes.ts");

  assert.match(helper, /\/workspace\/companies\/\$\{encodeSegment\(companySlug\)\}/);
  assert.match(helper, /encodeURIComponent\(value\)/);
  assert.match(helper, /"runs" \| "agents" \| "workflows"/);
  assert.match(helper, /companyScopedRunHref/);
  assert.match(helper, /companyScopedAgentHref/);
  assert.match(helper, /companyScopedWorkflowHref/);
  assert.match(helper, /querySuffix/);
});

test("all three detail route pages resolve a slug before rendering detail data", () => {
  for (const route of ROUTES) {
    assert.ok(existsSync(resolve(ROOT, route)), `${route} must exist`);
    const source = read(route);
    assert.match(source, /import .*Page from "@\/app\/workspace\/(runs|agents|workflows)\/\[/);
  }
  for (const detail of [
    "app/workspace/runs/[runId]/page.tsx",
    "app/workspace/agents/[agentId]/page.tsx",
    "app/workspace/workflows/[workflowId]/page.tsx",
  ]) {
    const source = read(detail);
    assert.match(source, /useCompanyScope\(companySlug \|\| null\)/);
    assert.match(source, /CompanyScopeChooser/);
    assert.match(source, /company(?:\.|\?\.)id/);
  }
});

test("detail fetch components receive route scope and legacy pages fail closed", () => {
  const runTimeline = read("app/components/console/VerifiedRunTimeline.tsx");
  const runPage = read("app/workspace/runs/[runId]/page.tsx");
  const agentPage = read("app/workspace/agents/[agentId]/page.tsx");
  const workflowPage = read("app/workspace/workflows/[workflowId]/page.tsx");

  assert.match(runTimeline, /VerifiedRunTimeline\(\{ runId, companyId \}/);
  assert.match(runTimeline, /fetchRunStory\(apiBase, companyId!, runId\)/);
  assert.match(runPage, /CompanyScopeChooser[^\n]+resource="runs"/);
  assert.match(agentPage, /CompanyScopeChooser[^\n]+resource="agents"/);
  assert.match(workflowPage, /CompanyScopeChooser[^\n]+resource="workflows"/);
  for (const source of [runPage, agentPage, workflowPage]) {
    assert.doesNotMatch(source, /companies\[0\]/, "detail shims must not select the first company");
  }
});

test("generated detail links use the helper and preserve query state", () => {
  const sources = [
    "app/workspace/runs/page.tsx",
    "app/workspace/agents/page.tsx",
    "app/workspace/issues/page.tsx",
    "app/components/console/RunTimelineChart.tsx",
    "app/components/console/AgentRunsPanel.tsx",
    "app/components/console/WorkspaceProjectsNav.tsx",
    "app/components/console/WorkspaceRightRail.tsx",
    "app/components/workspace/WorkflowDefinitionCatalog.tsx",
    "app/components/workspace/VoiceToVerifiedTaskPanel.tsx",
  ].map(read);

  for (const source of sources) {
    assert.match(source, /companyScoped(?:Run|Agent|Workflow)Href/);
  }
  assert.match(
    read("app/workspace/agents/[agentId]/page.tsx"),
    /new URLSearchParams\(searchParams\.toString\(\)\)/,
  );
  assert.match(
    read("app/components/console/CompanyScopedRoute.tsx"),
    /detailHref\(resource, company\.slug, resourceId, query\)/,
  );
});

test("production app has no interpolated unscoped object-detail hrefs", () => {
  const violations = [];
  const detailHref = /\/workspace\/(?:runs|agents|workflows)\/[${]/;
  for (const entry of readdirSync(resolve(ROOT, "app"), { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const path = relative(ROOT, resolve(entry.parentPath, entry.name));
    const source = read(path);
    if (!detailHref.test(source)) continue;
    source.split("\n").forEach((line, index) => {
      if (detailHref.test(line)) violations.push(path + ":" + (index + 1) + ":" + line);
    });
  }
  assert.deepEqual(violations, [], "unscoped detail interpolation remains");
});
