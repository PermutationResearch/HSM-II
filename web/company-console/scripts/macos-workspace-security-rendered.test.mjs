import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MacWorkspaceSecurityView } from "../app/components/console/MacWorkspaceSecurityPanel.tsx";

const company = "11111111-1111-4111-8111-111111111111";
const run = "22222222-2222-4222-8222-222222222222";
const fixture = () => ({
  schema: "company_os.macos_workspace_security_snapshot.v1",
  companyId: company,
  platform: "macos",
  runtimeIntegration: "blocked",
  activationAvailable: false,
  gate: { state: "pending", evidenceRef: null },
  desiredPolicies: [],
  sync: { status: "not_connected", acks: [] },
  telemetry: { status: "not_connected", events: [] },
  completeness: { limit: 100, returned: 0, truncated: false },
});
const render = (props) =>
  renderToStaticMarkup(
    React.createElement(MacWorkspaceSecurityView, {
      snapshot: fixture(),
      companySelected: true,
      companySlug: "fixture-company",
      loading: false,
      refreshing: false,
      error: null,
      onRefresh() {},
      ...props,
    }),
  );

test("disconnected telemetry and saved intent never render as enforcement success", () => {
  const html = render({});
  assert.match(html, /Runtime integration blocked/);
  assert.match(html, /No authenticated host acknowledgement/);
  assert.match(html, /No host security telemetry/);
  assert.match(html, /does not establish that no security events occurred/);
  assert.doesNotMatch(html, /0 violations|Protected|Enable runtime|Activate workspace/);
});

test("passed baseline gate leaves integration blocked and reference text inert", () => {
  const html = render({
    snapshot: { ...fixture(), gate: { state: "passed", evidenceRef: "operator-label" } },
  });
  assert.match(html, /Package 0 gate: passed/);
  assert.match(html, /Runtime integration blocked/);
  assert.match(html, /Gate evidence reference: operator-label/);
  assert.doesNotMatch(html, /href="operator-label"|Enable|Activate|enforcement verified/);
});

test("real diagnostic run links retain company scope and bounded evidence notice", () => {
  const snapshot = fixture();
  snapshot.telemetry = {
    status: "server_receipts_only",
    events: [
      {
        eventId: company,
        source: "server_diagnostic",
        kind: "workspace_baseline_terminal",
        decision: "observed",
        reasonCode: null,
        observedAt: "2026-11-28T12:00:00Z",
        taskId: company,
        runId: run,
        callId: null,
        dispatchGeneration: null,
      },
    ],
  };
  snapshot.completeness = { limit: 100, returned: 1, truncated: true };
  const html = render({ snapshot });
  assert.match(html, /Fixed diagnostic settled/);
  assert.match(html, new RegExp(`/workspace/companies/fixture-company/runs/${run}`));
  assert.match(html, /Host security telemetry is not connected/);
  assert.match(html, /older records are outside this bounded view/);
  assert.doesNotMatch(render({ snapshot, companySlug: null }), /Inspect recorded run/);
});

test("missing selection, loading, refresh and unavailable states cannot show cached status", () => {
  for (const props of [
    { companySelected: false },
    { loading: true },
    { error: "Mac security status is unavailable." },
  ]) {
    const html = render(props);
    assert.doesNotMatch(html, /Package 0 gate:/);
  }
  assert.match(render({ companySelected: false }), /disabled=""/);
  assert.match(render({ loading: true }), /Loading Mac security status/);
  assert.match(render({ refreshing: true }), /Refreshing…/);
  assert.match(render({ error: "Mac security status is unavailable." }), /role="alert"/);
});
